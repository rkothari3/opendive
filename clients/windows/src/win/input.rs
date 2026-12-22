use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use opendive_client_core::backend::Input;
use opendive_client_core::plan::{Held, PlannedEvent};
use opendive_client_core::privacy::{TargetBinding, WindowInfo};
use opendive_client_core::protocol::Mode;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Console::GetConsoleWindow;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationValuePattern,
    UIA_DataItemControlTypeId, UIA_SelectionItemPatternId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEINPUT, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CWP_SKIPDISABLED, CWP_SKIPINVISIBLE, CWP_SKIPTRANSPARENT, ChildWindowFromPointEx, GA_ROOT, GA_ROOTOWNER,
    GUITHREADINFO, GWL_EXSTYLE, GetAncestor, GetClientRect, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
    GetSystemMetrics, GetWindowLongW, GetWindowThreadProcessId, PostMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_TRANSPARENT, WindowFromPoint,
};

use super::{capture, probe};
use crate::background::{self, Msg};
use crate::keys::{self, EXTRA_INFO, Record};
use crate::winlist;

use crate::keys::KEEP_FRAMES;
const SETTLE: Duration = Duration::from_millis(40);

pub struct WinInput {
    exclude: Vec<String>,
    ours: Vec<u32>,
    held: Held,
    frames: VecDeque<(u32, Vec<(isize, WindowInfo)>)>,
    bound: Option<TargetBinding>,
    front: keys::Front,
    line: (u64, u64),
    open_edit: Option<isize>,
    /// Typing pace rung (`keys::PACES`) per app exe name, for this client session.
    paces: HashMap<String, usize>,
}

impl WinInput {
    pub fn exclude(&mut self, names: &str) {
        self.exclude = capture::excluded_names(names);
    }
}

impl Default for WinInput {
    fn default() -> Self {
        Self {
            exclude: capture::excluded_apps(),
            ours: own_apps(),
            held: Held::default(),
            frames: VecDeque::new(),
            bound: None,
            front: keys::Front::default(),
            line: (0, 0),
            open_edit: None,
            paces: HashMap::new(),
        }
    }
}

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("input: {what}: {e}")
}

fn owned_by(h: HWND, target: TargetBinding) -> bool {
    !h.0.is_null() && probe::pid_of(h) == target.pid && probe::start_time(target.pid) == Some(target.start_time)
}

fn focus_window(target: TargetBinding) -> Result<HWND, String> {
    let windows = probe::windows();
    let top = winlist::paint_order(&windows, target)
        .last()
        .map(|(h, _)| probe::hwnd(*h))
        .ok_or("off_target_window")?;
    let top = probe::hwnd(probe::owner_of(top).1);
    // SAFETY: plain queries on a window of the target.
    unsafe {
        let thread = GetWindowThreadProcessId(top, None);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let candidates = if GetGUIThreadInfo(thread, &mut gui).is_ok() {
            [gui.hwndFocus, gui.hwndCaret, gui.hwndActive].map(|h| h.0 as isize)
        } else {
            [0; 3]
        };
        let h = probe::hwnd(winlist::first_window(&candidates, top.0 as isize));
        if !owned_by(h, target) {
            return Err("off_target_window".into());
        }
        Ok(h)
    }
}

fn post(h: HWND, msg: u32, wparam: usize, lparam: isize) -> Result<(), String> {
    // SAFETY: PostMessageW copies the values; the window was checked to be the target's.
    unsafe { PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(lparam)) }.map_err(err("post"))
}

fn window_under(at: POINT, target: TargetBinding) -> Result<HWND, String> {
    // SAFETY: plain queries; results are checked before use.
    unsafe {
        let top = WindowFromPoint(at);
        if owned_by(top, target) {
            return Ok(top);
        }
        let (x, y) = (at.x as f64, at.y as f64);
        let mut h = probe::windows()
            .iter()
            .find(|(_, w)| {
                let [wx, wy, ww, wh] = w.rect;
                w.owner == target && w.on_screen && x >= wx && y >= wy && x < wx + ww && y < wy + wh
            })
            .map(|(h, _)| probe::hwnd(*h))
            .ok_or("off_target_window")?;
        loop {
            let mut client = at;
            let _ = ScreenToClient(h, &mut client);
            let child = ChildWindowFromPointEx(h, client, CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT);
            if child.0.is_null() || child == h {
                break;
            }
            h = child;
        }
        if !owned_by(h, target) {
            return Err("off_target_window".into());
        }
        Ok(h)
    }
}

fn typing_window(target: TargetBinding) -> Result<HWND, String> {
    let h = focus_window(target)?;
    if password_window(h) {
        return Err(keys::PASSWORD.into());
    }
    Ok(h)
}

const INTERRUPTED: &str = "bad_command: interrupted by the user";

fn background(
    events: &[PlannedEvent],
    target: TargetBinding,
    exclude: &[String],
    stopped: &dyn Fn() -> bool,
) -> Result<&'static str, String> {
    keys::Reach {
        app: target.pid,
        ours: false,
        admin: probe::needs_admin(target.pid),
        excluded: capture::is_excluded(target.pid, exclude),
        bound: true,
    }
    .allowed()?;
    let msgs = background::messages(events)?;
    let mut focus: Option<HWND> = None;
    let mut captured: Option<HWND> = None;
    let mut at = 0;
    for (i, &m) in msgs.iter().enumerate() {
        if stopped() {
            for up in background::releases(&msgs[..i], &msgs[i..]) {
                let _ = match up {
                    Msg::Mouse { msg, .. } => captured.map_or(Ok(()), |h| post(h, msg, 0, at)),
                    Msg::Key { msg, vk } => focus.map_or(Ok(()), |h| {
                        // SAFETY: a pure mapping call.
                        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) };
                        let extended = keys::EXTENDED_VKS.contains(&vk);
                        post(h, msg, vk as usize, background::key_lparam(msg, scan, extended))
                    }),
                    _ => Ok(()),
                };
            }
            return Err(INTERRUPTED.into());
        }
        match m {
            Msg::Mouse { msg, x, y, wparam } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                let h = match captured {
                    Some(h) => h,
                    None => window_under(screen, target)?,
                };
                let mut client = screen;
                let mut area = RECT::default();
                // SAFETY: valid window and out pointers.
                let enabled = unsafe {
                    let _ = ScreenToClient(h, &mut client);
                    let _ = GetClientRect(h, &mut area);
                    IsWindowEnabled(GetAncestor(h, GA_ROOT)).as_bool()
                };
                let inside = client.x >= 0 && client.y >= 0 && client.x < area.right && client.y < area.bottom;
                let press = !matches!(msg, background::WM_MOUSEMOVE) && captured.is_none();
                if press && !enabled {
                    return Err("off_target_window: the app is waiting on a dialog".into());
                }
                if press && !inside {
                    return Err("bad_command: background mode cannot click a title bar or window frame".into());
                }
                if captured.is_none() && !inside {
                    continue;
                }
                at = background::point_lparam(client.x, client.y);
                post(h, msg, wparam, at)?;
                captured = (wparam != 0).then_some(h);
            }
            Msg::Wheel { msg, x, y, delta } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                let h = window_under(screen, target)?;
                post(
                    h,
                    msg,
                    ((delta as u16) as usize) << 16,
                    background::point_lparam(screen.x, screen.y),
                )?;
            }
            Msg::Key { msg, vk } => {
                let h = match focus {
                    Some(h) => h,
                    None => *focus.insert(typing_window(target)?),
                };
                // SAFETY: a pure mapping call.
                let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) };
                let extended = keys::EXTENDED_VKS.contains(&vk);
                post(h, msg, vk as usize, background::key_lparam(msg, scan, extended))?;
            }
            Msg::Char { unit } => {
                let h = match focus {
                    Some(h) => h,
                    None => *focus.insert(typing_window(target)?),
                };
                post(h, background::WM_CHAR, unit as usize, 1)?;
            }
            Msg::Sleep { ms } => std::thread::sleep(Duration::from_millis(ms)),
        }
    }
    Ok("pid-events-unverified")
}

fn input(r: &Record) -> Option<INPUT> {
    Some(match *r {
        Record::Mouse { dx, dy, data, flags } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data as u32,
                    dwFlags: MOUSE_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Key { vk, scan, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: match vk {
                        0 => scan,
                        // SAFETY: a pure mapping call.
                        vk => unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 },
                    },
                    dwFlags: KEYBD_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Sleep { .. } => return None,
    })
}

fn send(records: &[Record]) -> usize {
    let inputs: Vec<INPUT> = records.iter().filter_map(input).collect();
    if inputs.is_empty() {
        return records.len();
    }
    // SAFETY: a slice of fully initialized INPUT records.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize }
}

fn screen_and_layout() -> (keys::VirtualScreen, HKL) {
    // SAFETY: system metrics and the foreground thread's layout are plain reads.
    unsafe {
        let screen = [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ];
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        (screen, GetKeyboardLayout(thread))
    }
}

fn layout_fn(layout: HKL) -> impl Fn(char) -> Option<i16> {
    move |c| {
        let mut units = [0u16; 2];
        // SAFETY: VkKeyScanExW is a pure lookup in the layout.
        (c.encode_utf16(&mut units).len() == 1).then(|| unsafe { VkKeyScanExW(units[0], layout) })
    }
}

fn app_of(h: HWND) -> u32 {
    // SAFETY: a plain query; a null or stale handle gives null.
    probe::owner_of(unsafe { GetAncestor(h, GA_ROOT) }).0
}

fn own_apps() -> Vec<u32> {
    let parents = super::ax::parents();
    let mut apps = keys::hosts(
        std::process::id(),
        &|p| parents.get(&p).copied(),
        &probe::start_time,
        &|p| probe::image_path(p).is_some_and(|path| winlist::exe_matches(&path, "explorer")),
    );
    // SAFETY: plain queries; no console gives a null window.
    let console = unsafe { GetAncestor(GetConsoleWindow(), GA_ROOTOWNER) };
    if !console.0.is_null() {
        apps.push(probe::pid_of(console));
    }
    apps
}

fn reach(h: HWND, target: Option<TargetBinding>, exclude: &[String], ours: &[u32]) -> keys::Reach {
    let app = app_of(h);
    keys::Reach {
        app,
        ours: ours.contains(&app),
        admin: probe::needs_admin(app),
        excluded: capture::is_excluded(app, exclude),
        bound: target.is_some_and(|t| app == t.pid && probe::start_time(app) == Some(t.start_time)),
    }
}

fn window_at(x: f64, y: f64) -> HWND {
    // SAFETY: a plain query.
    unsafe {
        WindowFromPoint(POINT {
            x: x.floor() as i32,
            y: y.floor() as i32,
        })
    }
}

fn is_password(e: windows::core::Result<IUIAutomationElement>) -> bool {
    // SAFETY: a property read on a live element.
    e.is_ok_and(|e| unsafe { e.CurrentIsPassword() }.map_or(true, |b| b.as_bool()))
}

fn uia() -> windows::core::Result<IUIAutomation> {
    // SAFETY: COM is initialized by `win::init`.
    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
}

fn on_password_field() -> bool {
    // SAFETY: the result is checked.
    is_password(uia().and_then(|u| unsafe { u.GetFocusedElement() }))
}

/// The focused field's text when UIA can read it (Value, else Text pattern); never a password.
fn focused_text() -> Option<String> {
    // SAFETY: reads on the focused element; every result is checked.
    unsafe {
        let e = uia().and_then(|u| u.GetFocusedElement()).ok()?;
        if e.CurrentIsPassword().ok()?.as_bool() {
            return None;
        }
        if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            && let Ok(v) = p.CurrentValue()
        {
            return Some(v.to_string());
        }
        let p = e
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .ok()?;
        Some(p.DocumentRange().ok()?.GetText(100_000).ok()?.to_string())
    }
}

/// The exe file name of an image path, lower-cased: the key for per-app settings.
fn image_name(image_path: &str) -> String {
    image_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(image_path)
        .to_lowercase()
}

fn password_window(h: HWND) -> bool {
    // SAFETY: a window of the target; the result is checked.
    is_password(uia().and_then(|u| unsafe { u.ElementFromHandle(h) }))
}

fn on_grid_cell() -> bool {
    // SAFETY: COM is initialized by `win::init`; every call is checked.
    unsafe {
        CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .and_then(|uia| uia.GetFocusedElement())
            .is_ok_and(|e| {
                e.CurrentControlType().is_ok_and(|t| t == UIA_DataItemControlTypeId)
                    && e.GetCurrentPattern(UIA_SelectionItemPatternId).is_ok()
            })
    }
}

impl WinInput {
    fn drive(&mut self, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<&'static str, String> {
        // SAFETY: GetAsyncKeyState only reads key state.
        keys::modifier_guard(
            &|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0,
            &keys::held_vks(&self.held),
        )?;
        let mut cursor = POINT::default();
        // SAFETY: plain reads; results are checked before use.
        let (cursor, front) = unsafe {
            let _ = GetCursorPos(&mut cursor);
            ((cursor.x as f64, cursor.y as f64), GetForegroundWindow())
        };
        let mut open_edit = self.open_edit;
        let events = keys::close_edit(events, &mut open_edit, front.0 as isize);
        let (exclude, ours) = (&self.exclude, &self.ours);
        let at = |x, y| reach(window_at(x, y), target, exclude, ours);
        // SAFETY: plain query.
        let in_front = || reach(unsafe { GetForegroundWindow() }, target, exclude, ours);
        let gate = keys::Gate {
            at: &at,
            in_front: &in_front,
            private: target.is_some(),
            front: &self.front,
        };
        let since = self.line.0;
        let still_ours = || {
            if super::monitor::counts().0 == since {
                Ok(())
            } else {
                Err(INTERRUPTED.to_string())
            }
        };
        gate.check(&events, cursor)?;
        let clicked = keys::click_point(&events, cursor).map(|(x, y)| at(x, y).app);
        let into_cell = matches!(events.last(), Some(PlannedEvent::Unicode { text }) if !text.ends_with(['\n', '\t']))
            && on_grid_cell();
        let (screen, layout) = screen_and_layout();
        // SAFETY: plain query.
        let front_image = probe::image_path(app_of(unsafe { GetForegroundWindow() })).unwrap_or_default();
        let indents = keys::INDENTING
            .iter()
            .any(|app| winlist::exe_matches(&front_image, app));
        let typed = if indents {
            keys::own_indent(&events)
        } else {
            events.to_vec()
        };
        let meant = keys::meant_text(&typed);
        let app = image_name(&front_image);
        let before = meant.as_ref().and_then(|_| focused_text());
        let mut rung = match (&meant, &before) {
            (Some(_), Some(_)) => self.paces.get(&app).copied().unwrap_or(0),
            _ => keys::UNREADABLE_PACE,
        };
        let mut check = |batch: &[PlannedEvent]| {
            let mut at = POINT::default();
            // SAFETY: valid out pointer.
            unsafe {
                let _ = GetCursorPos(&mut at);
            }
            still_ours()?;
            keys::not_into_password(batch, &on_password_field)?;
            gate.check(batch, (at.x as f64, at.y as f64))
        };
        let (held, mut retries) = (&mut self.held, 0);
        let mut run = |events: &[PlannedEvent], pace: u64| {
            keys::drive(
                &keys::paced_at(events, pace),
                screen,
                &layout_fn(layout),
                held,
                &mut send,
                &mut |ms| std::thread::sleep(Duration::from_millis(ms)),
                &mut check,
            )
        };
        loop {
            run(&typed, keys::PACES[rung])?;
            // A fast burst can still be in the app's queue after the last key.
            std::thread::sleep(if rung == 0 { SETTLE * 4 } else { SETTLE });
            let Some(meant) = &meant else { break };
            let Some(shown) = focused_text() else { break };
            let new = before.as_deref().and_then(|b| keys::added(b, &shown));
            let Err(why) = keys::landed(meant, new.as_deref().unwrap_or(&shown)) else {
                break;
            };
            // Undo only what we typed; if the field changed any other way, fail as before.
            let (Some(new), Some(slow)) = (new, keys::slower(rung)) else {
                return Err(why);
            };
            if retries >= keys::RETRIES {
                return Err(why);
            }
            retries += 1;
            rung = slow;
            self.paces.insert(app.clone(), rung);
            run(&keys::undo_events(&new), keys::PACES[keys::UNREADABLE_PACE])?;
            std::thread::sleep(SETTLE);
        }
        if into_cell {
            // SAFETY: plain query.
            open_edit = Some(unsafe { GetForegroundWindow() }.0 as isize);
        }
        self.open_edit = open_edit;
        self.front.sent(&events, clicked, Instant::now());
        Ok("hid-events")
    }
}

impl Input for WinInput {
    fn name(&self) -> &'static str {
        "win32"
    }

    fn bring_to_front(&mut self, target: TargetBinding) -> Result<(), String> {
        super::open::bring_to_front(target)?;
        self.front.raised(target.pid);
        Ok(())
    }

    fn open(&mut self, name: &str) -> Result<Option<u32>, String> {
        let since = super::monitor::counts().1;
        // SAFETY: plain query.
        let before = app_of(unsafe { GetForegroundWindow() });
        super::open::open(name)?;
        let seen = super::open::wait_in_front(name, before, &app_of, &|| super::monitor::counts().1 != since);
        let seen = match seen {
            Some(app) => Some(app),
            None => super::open::raise_opened(name).inspect_err(|_| self.front.arm(Instant::now()))?,
        };
        match seen {
            Some(app) => self.front.raised(app),
            None => self.front.arm(Instant::now()),
        }
        Ok(seen)
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        self.bound = target;
        match mode {
            Mode::Background => {
                let since = self.line.1;
                let stopped = || super::monitor::counts().1 != since;
                background(
                    &keys::paced(events),
                    target.ok_or("no_target_app")?,
                    &self.exclude,
                    &stopped,
                )
            }
            Mode::Drive => self.drive(events, target),
            Mode::DryRun | Mode::Guide => Err("bad_command: nothing is posted in this mode".into()),
        }
    }

    fn start_line(&mut self, moves_quiet_until: Option<Instant>) {
        super::monitor::quiet_moves_until(moves_quiet_until);
        self.line = super::monitor::counts();
    }

    fn note_frame(&mut self, seq: u32) {
        let mut shown = probe::windows();
        shown.retain(|(h, w)| {
            // SAFETY: a plain style read.
            let style = unsafe { GetWindowLongW(probe::hwnd(*h), GWL_EXSTYLE) };
            w.on_screen && style as u32 & WS_EX_TRANSPARENT.0 == 0
        });
        self.frames.push_back((seq, shown));
        if self.frames.len() > KEEP_FRAMES {
            self.frames.pop_front();
        }
        // SAFETY: plain query.
        let app = app_of(unsafe { GetForegroundWindow() });
        self.front.frame(seq, app, Instant::now());
    }

    fn check_front(&mut self, seq: u32) -> Result<(), String> {
        // SAFETY: plain query.
        let app = app_of(unsafe { GetForegroundWindow() });
        self.front.unchanged(seq, app, Instant::now())
    }

    fn locate(&mut self, seq: u32, x: f64, y: f64) -> Result<(f64, f64), String> {
        let (_, shown) = self.frames.iter().rev().find(|(s, _)| *s == seq).ok_or(keys::STALE)?;
        keys::follow((x, y), shown, self.bound, &probe::windows())
    }

    fn held(&self) -> Vec<String> {
        self.held.names()
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::release_records)
    }

    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::let_go_records)
    }
}

type Records = fn(&Held, keys::VirtualScreen, &dyn Fn(char) -> Option<i16>) -> Vec<keys::Record>;

impl WinInput {
    fn release_with(&mut self, records_for: Records) -> Result<Vec<String>, String> {
        if self.held.is_empty() {
            return Ok(Vec::new());
        }
        let names = self.held.names();
        let (screen, layout) = screen_and_layout();
        let records = records_for(&self.held, screen, &layout_fn(layout));
        self.held.clear();
        if send(&records) < records.len() {
            return Err(format!("input: Windows blocked releasing {}", names.join(", ")));
        }
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_cannot_be_read_counts_as_excluded() {
        let names = ["keepass".to_string()];
        assert!(capture::is_excluded(u32::MAX, &names));
        assert!(!capture::is_excluded(u32::MAX, &[]));
    }

    #[test]
    fn background_posts_nothing_to_an_excluded_app() {
        let pid = std::process::id();
        let target = TargetBinding {
            pid,
            start_time: probe::start_time(pid).unwrap(),
        };
        let me = std::env::current_exe().unwrap().display().to_string();
        let events = [PlannedEvent::KeyDown { key: "a".into() }];
        let err = background(&events, target, &[me], &|| false).unwrap_err();
        assert!(err.contains("excluded list"), "{err}");
    }

    #[test]
    fn this_process_and_what_started_it_are_ours() {
        let apps = own_apps();
        assert!(apps.contains(&std::process::id()));
        let parent = super::super::ax::parents()[&std::process::id()];
        assert!(apps.contains(&parent), "cargo started this test: {apps:?}");
    }
}
