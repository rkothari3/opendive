use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use opendive_client_core::lines::Button;
use opendive_client_core::plan::{Held, PlannedEvent};
use opendive_client_core::privacy::{TargetBinding, WindowInfo};

pub const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
pub const KEYEVENTF_KEYUP: u32 = 0x0002;
pub const KEYEVENTF_UNICODE: u32 = 0x0004;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const MOUSEEVENTF_MOVE: u32 = 0x0001;
pub const MOUSEEVENTF_WHEEL: u32 = 0x0800;
pub const MOUSEEVENTF_HWHEEL: u32 = 0x1000;
pub const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
pub const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
pub const WHEEL_DELTA: i64 = 120;

pub const MODIFIER_VKS: [u16; 8] = [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C];

const NAMED: &[(&str, u16)] = &[
    ("delete", 0x08),
    ("backspace", 0x08),
    ("tab", 0x09),
    ("return", 0x0D),
    ("enter", 0x0D),
    ("capslock", 0x14),
    ("escape", 0x1B),
    ("esc", 0x1B),
    ("space", 0x20),
    ("pageup", 0x21),
    ("pagedown", 0x22),
    ("end", 0x23),
    ("home", 0x24),
    ("left", 0x25),
    ("up", 0x26),
    ("right", 0x27),
    ("down", 0x28),
    ("forwarddelete", 0x2E),
    ("help", 0x2F),
    ("cmd", 0x5B),
    ("win", 0x5B),
    ("rightcmd", 0x5C),
    ("shift", 0xA0),
    ("rightshift", 0xA1),
    ("control", 0xA2),
    ("ctrl", 0xA2),
    ("rightcontrol", 0xA3),
    ("option", 0xA4),
    ("alt", 0xA4),
    ("rightoption", 0xA5),
    ("mute", 0xAD),
    ("volumedown", 0xAE),
    ("volumeup", 0xAF),
];

const EXTENDED: &[&str] = &[
    "pageup",
    "pagedown",
    "end",
    "home",
    "left",
    "up",
    "right",
    "down",
    "forwarddelete",
    "cmd",
    "win",
    "rightcmd",
    "rightcontrol",
    "rightoption",
    "mute",
    "volumedown",
    "volumeup",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vk {
    Code(u16),
    NeedsLayout(char),
}

pub fn virtual_key(key: &str) -> Result<Vk, String> {
    let k = key.to_ascii_lowercase();
    if let Some((_, vk)) = NAMED.iter().find(|(n, _)| *n == k) {
        return Ok(Vk::Code(*vk));
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u16>().ok())
        && (1..=12).contains(&n)
    {
        return Ok(Vk::Code(0x70 + n - 1));
    }
    let mut chars = k.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Ok(Vk::Code(c.to_ascii_uppercase() as u16)),
        (Some(c), None) => Ok(Vk::NeedsLayout(c)),
        _ => Err(format!("unsupported Windows key: {key}")),
    }
}

pub const EXTENDED_VKS: [u16; 16] = [
    0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2E, 0x5B, 0x5C, 0xA3, 0xA5, 0xAD, 0xAE, 0xAF,
];

pub fn is_extended(key: &str) -> bool {
    EXTENDED.contains(&key.to_ascii_lowercase().as_str())
}

pub fn absolute(point: f64, origin: i32, size: i32) -> Result<i32, String> {
    let pixel = point.floor() as i64 - origin as i64;
    if !(0 < size && size <= 65536 && 0 <= pixel && pixel < size as i64) {
        return Err("pointer outside the addressable Windows desktop".into());
    }
    Ok((((pixel as f64 + 0.5) * 65536.0 / size as f64) - 0.5).ceil() as i32)
}

pub fn utf16_units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    Key(u16),
    Unit(u16),
}

pub fn typed(text: &str) -> Vec<Typed> {
    let mut out = Vec::new();
    let mut buf = [0u16; 2];
    for ch in text.replace("\r\n", "\n").chars() {
        match ch {
            '\n' | '\r' => out.push(Typed::Key(VK_RETURN)),
            '\t' => out.push(Typed::Key(VK_TAB)),
            _ => out.extend(ch.encode_utf16(&mut buf).iter().map(|&u| Typed::Unit(u))),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    Mouse { dx: i32, dy: i32, data: i32, flags: u32 },
    Key { vk: u16, scan: u16, flags: u32 },
    Sleep { ms: u64 },
}

pub type VirtualScreen = [i32; 4];

fn buttons(b: Button) -> (u32, u32) {
    match b {
        Button::Left => (0x0002, 0x0004),
        Button::Right => (0x0008, 0x0010),
        Button::Middle => (0x0020, 0x0040),
    }
}

pub const EXTRA_INFO: usize = opendive_client_core::safety::EVENT_TAG as usize;

pub fn modifier_guard(is_down: &dyn Fn(u16) -> bool, agent_holds: &[u16]) -> Result<(), String> {
    if MODIFIER_VKS.iter().any(|vk| !agent_holds.contains(vk) && is_down(*vk)) {
        return Err("bad_command: release Shift, Ctrl, Alt and Win before OpenDive types".into());
    }
    Ok(())
}

pub fn held_vks(held: &Held) -> Vec<u16> {
    held.keys()
        .iter()
        .filter_map(|k| match virtual_key(k) {
            Ok(Vk::Code(vk)) => Some(vk),
            _ => None,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Reach {
    pub app: u32,
    pub admin: bool,
    pub ours: bool,
    pub excluded: bool,
    pub bound: bool,
}

impl Reach {
    pub fn allowed(&self) -> Result<(), String> {
        if self.ours {
            return Err("off_target_window: that window is OpenDive's own, or the app running it".into());
        }
        if self.admin {
            return Err("off_target_window: This app runs as administrator, so OpenDive can't click in it.".into());
        }
        if self.excluded {
            return Err("off_target_window: that app is on your excluded list".into());
        }
        Ok(())
    }
}

pub fn hosts(
    me: u32,
    parent: &dyn Fn(u32) -> Option<u32>,
    started: &dyn Fn(u32) -> Option<u64>,
    is_shell: &dyn Fn(u32) -> bool,
) -> Vec<u32> {
    let mut out = vec![me];
    let mut child = me;
    while let Some(p) = parent(child) {
        let real = matches!((started(p), started(child)), (Some(a), Some(b)) if a <= b);
        if !real || out.contains(&p) || is_shell(p) {
            break;
        }
        out.push(p);
        child = p;
    }
    out
}

pub struct Gate<'a> {
    pub at: &'a dyn Fn(f64, f64) -> Reach,
    pub in_front: &'a dyn Fn() -> Reach,
    pub private: bool,
    pub front: &'a Front,
}

impl Gate<'_> {
    pub fn check(&self, events: &[PlannedEvent], cursor: (f64, f64)) -> Result<(), String> {
        require_on_target(
            events,
            cursor,
            &|x, y| {
                let r = (self.at)(x, y);
                r.allowed()?;
                if self.private && !r.bound {
                    return Err("off_target_window".into());
                }
                Ok(())
            },
            &|| {
                let r = (self.in_front)();
                r.allowed()?;
                if self.private {
                    if !r.bound {
                        return Err("off_target_window: the target app is not in front".into());
                    }
                } else if !self.front.proven(r.app, Instant::now()) {
                    return Err("off_target_window: another app came to the front".into());
                }
                Ok(())
            },
        )
    }
}

pub fn require_on_target(
    events: &[PlannedEvent],
    cursor: (f64, f64),
    on_target: &dyn Fn(f64, f64) -> Result<(), String>,
    keys_on_target: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    let mut at = cursor;
    for e in events {
        match e {
            PlannedEvent::MouseMove { x, y } => {
                at = (*x, *y);
                on_target(*x, *y)?;
            }
            PlannedEvent::MouseDown { .. } | PlannedEvent::Scroll { .. } => on_target(at.0, at.1)?,
            PlannedEvent::KeyDown { .. } | PlannedEvent::Unicode { .. } => keys_on_target()?,
            _ => {}
        }
    }
    Ok(())
}

const PACE_MS: u64 = 30;
const TAB_MS: u64 = 30;

// Typing pace ladder, ms a char. Win11 25H2 Notepad (11.2609) with spell check on drops and
// repeats keys that arrive while it checks a finished word: 10 ms garbled ~5 of 7 runs, 30 ms was
// clean 6/6; with spell check off even a 0 ms burst was clean. Other apps take the fast pace, so
// start there, read the field back, and step down the ladder only for an app that garbles.
pub const PACES: [u64; 3] = [2, 30, 60];
/// Rung for a field we cannot read back (nothing to verify, so the safe one).
pub const UNREADABLE_PACE: usize = 1;
pub const RETRIES: usize = 2;

/// The next slower rung, if any.
pub fn slower(rung: usize) -> Option<usize> {
    (rung + 1 < PACES.len()).then_some(rung + 1)
}

fn plain(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// What typing added to a field, when it is safe to undo: the field now starts with what it
/// showed before (the caret was at the end or the field was empty). Otherwise None: the typing
/// replaced or went into the middle of text, and nothing may be deleted.
pub fn added(before: &str, after: &str) -> Option<String> {
    plain(after).strip_prefix(&plain(before)).map(str::to_string)
}

/// Backspace presses that remove exactly the characters `added` put in.
pub fn undo_events(added: &str) -> Vec<PlannedEvent> {
    (0..added.chars().count())
        .flat_map(|_| {
            [
                PlannedEvent::KeyDown {
                    key: "backspace".into(),
                },
                PlannedEvent::KeyUp {
                    key: "backspace".into(),
                },
            ]
        })
        .collect()
}

pub fn paced(events: &[PlannedEvent]) -> Vec<PlannedEvent> {
    paced_at(events, PACE_MS)
}

pub fn paced_at(events: &[PlannedEvent], pace_ms: u64) -> Vec<PlannedEvent> {
    let mut split = Vec::new();
    for e in events {
        match e {
            PlannedEvent::Unicode { text } => {
                // One char per batch: bursts garble in apps like Notepad (Markdown lists).
                split.extend(
                    text.replace("\r\n", "\n")
                        .chars()
                        .map(|c| PlannedEvent::Unicode { text: c.to_string() }),
                );
            }
            e => split.push(e.clone()),
        }
    }
    let sleeps = |e: &PlannedEvent| matches!(e, PlannedEvent::Sleep { .. });
    let mut out: Vec<PlannedEvent> = Vec::new();
    for e in split {
        if !sleeps(&e) && out.last().is_some_and(|last| !sleeps(last)) {
            let tabbed = matches!(out.last(), Some(PlannedEvent::Unicode { text }) if text.ends_with('\t'));
            out.push(PlannedEvent::Sleep {
                ms: if tabbed { TAB_MS } else { pace_ms },
            });
        }
        out.push(e);
    }
    out
}

/// Text the events type when they are only text and end inside a field (a trailing
/// Enter or Tab leaves it, so nothing can be read back). None: nothing to verify.
pub fn meant_text(events: &[PlannedEvent]) -> Option<String> {
    let mut all = String::new();
    for e in events {
        match e {
            PlannedEvent::Unicode { text } => all.push_str(&text.replace("\r\n", "\n")),
            _ => return None,
        }
    }
    (!all.trim().is_empty() && !all.ends_with(['\n', '\t']) && !all.contains('\t')).then_some(all)
}

/// The failure to report when the field's readable text lacks what was typed.
pub fn landed(meant: &str, shown: &str) -> Result<(), String> {
    let norm = |s: &str| s.replace("\r\n", "\n").replace('\r', "\n");
    if norm(shown).contains(&norm(meant)) {
        return Ok(());
    }
    let tail: String = shown
        .chars()
        .rev()
        .take(80)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Err(format!(
        "not_applied: typed text did not land: the field shows {tail:?}"
    ))
}

pub const INDENTING: &[&str] = &["Code", "Code - Insiders", "VSCodium", "Cursor", "Windsurf"];

const NEWLINE_MS: u64 = 250;

pub fn own_indent(events: &[PlannedEvent]) -> Vec<PlannedEvent> {
    let mut out = Vec::new();
    for e in events {
        let PlannedEvent::Unicode { text } = e else {
            out.push(e.clone());
            continue;
        };
        let text = text.replace("\r\n", "\n");
        for (i, line) in text.split_inclusive('\n').enumerate() {
            if i > 0 {
                let key = |k: &str| k.to_string();
                out.extend([
                    PlannedEvent::Sleep { ms: NEWLINE_MS },
                    PlannedEvent::KeyDown { key: key("shift") },
                    PlannedEvent::KeyDown { key: key("home") },
                    PlannedEvent::KeyUp { key: key("home") },
                    PlannedEvent::KeyUp { key: key("shift") },
                ]);
            }
            out.push(PlannedEvent::Unicode { text: line.into() });
        }
    }
    out
}

pub fn follow(
    (x, y): (f64, f64),
    shown: &[(isize, WindowInfo)],
    bound: Option<TargetBinding>,
    now: &[(isize, WindowInfo)],
) -> Result<(f64, f64), String> {
    let under = |w: &WindowInfo| {
        let [wx, wy, ww, wh] = w.rect;
        x >= wx && y >= wy && x < wx + ww && y < wy + wh
    };
    let Some((hwnd, was)) = shown
        .iter()
        .find(|(_, w)| under(w) && Some(w.owner) == bound)
        .or_else(|| shown.iter().find(|(_, w)| under(w)))
    else {
        return Ok((x, y));
    };
    now.iter()
        .find(|(h, w)| h == hwnd && w.owner == was.owner && w.on_screen && w.rect[2..] == was.rect[2..])
        .map(|(_, w)| (x + w.rect[0] - was.rect[0], y + w.rect[1] - was.rect[1]))
        .ok_or_else(|| STALE.into())
}

pub const STALE: &str = "stale_target: that window was resized or closed since the screenshot";

const FRONT_GRACE: Duration = Duration::from_millis(1500);

pub const KEEP_FRAMES: usize = 120;

#[derive(Default)]
pub struct Front {
    shown: RefCell<VecDeque<(u32, u32)>>,
    brought: Cell<Option<(u32, u32)>>,
    acted: Cell<u32>,
    app: Cell<Option<u32>>,
    clicked: Cell<Option<u32>>,
    armed: Cell<Option<Instant>>,
}

impl Front {
    pub fn seen(&self, app: u32) {
        self.app.set(Some(app));
        self.clicked.set(None);
        self.armed.set(None);
    }

    pub fn arm(&self, now: Instant) {
        self.armed.set(Some(now));
        self.acted.set(self.newest());
    }

    pub fn frame(&self, seq: u32, app: u32, now: Instant) {
        if self.app.get() != Some(app) && self.caused(app, now) {
            self.brought.set(Some((app, self.acted.get())));
        }
        let mut shown = self.shown.borrow_mut();
        shown.push_back((seq, app));
        if shown.len() > KEEP_FRAMES {
            shown.pop_front();
        }
        self.seen(app);
    }

    pub fn raised(&self, app: u32) {
        self.brought.set(Some((app, self.newest())));
        self.seen(app);
    }

    pub fn unchanged(&self, seq: u32, app: u32, now: Instant) -> Result<(), String> {
        let shown = self.shown.borrow();
        let then = shown.iter().rev().find(|f| f.0 == seq).ok_or(STALE)?.1;
        if then == app || self.brought.get().is_some_and(|(a, after)| a == app && after >= seq) {
            return Ok(());
        }
        if self.acted.get() >= seq && self.caused(app, now) {
            self.brought.set(Some((app, self.acted.get())));
            return Ok(());
        }
        Err("stale_target: another app came to the front since that screenshot; look again before typing".into())
    }

    fn newest(&self) -> u32 {
        self.shown.borrow().back().map_or(0, |f| f.0)
    }

    fn caused(&self, app: u32, now: Instant) -> bool {
        let armed = || self.armed.get().is_some_and(|t| now.duration_since(t) < FRONT_GRACE);
        self.clicked.get() == Some(app) || (app != 0 && armed())
    }

    pub fn proven(&self, app: u32, now: Instant) -> bool {
        let Some(known) = self.app.get() else { return true };
        let armed = self.armed.take().is_some_and(|t| now.duration_since(t) < FRONT_GRACE);
        if app == known {
            return true;
        }
        let new = self.clicked.get() == Some(app) || (armed && app != 0);
        if new {
            self.seen(app);
        }
        new
    }

    pub fn sent(&self, events: &[PlannedEvent], clicked: Option<u32>, now: Instant) {
        if clicked.is_some() {
            self.clicked.set(clicked);
            self.brought.set(clicked.map(|app| (app, self.newest())));
        }
        let opens = |e: &PlannedEvent| match e {
            PlannedEvent::MouseDown { .. } | PlannedEvent::KeyDown { .. } => true,
            PlannedEvent::Unicode { text } => text.ends_with('\n'),
            _ => false,
        };
        if events.iter().any(opens) {
            self.arm(now);
        }
    }
}

pub const PASSWORD: &str = "bad_command: that is a password field; the user has to type it";

pub fn not_into_password(events: &[PlannedEvent], on_password: &dyn Fn() -> bool) -> Result<(), String> {
    let keys = |e: &PlannedEvent| matches!(e, PlannedEvent::Unicode { .. } | PlannedEvent::KeyDown { .. });
    if events.iter().any(keys) && on_password() {
        return Err(PASSWORD.into());
    }
    Ok(())
}

pub fn click_point(events: &[PlannedEvent], cursor: (f64, f64)) -> Option<(f64, f64)> {
    let mut at = cursor;
    for e in events {
        match e {
            PlannedEvent::MouseMove { x, y } => at = (*x, *y),
            PlannedEvent::MouseDown { .. } => return Some(at),
            _ => {}
        }
    }
    None
}

fn ends_edit(e: &PlannedEvent) -> bool {
    const ENDERS: [&str; 9] = ["enter", "return", "tab", "escape", "esc", "up", "down", "left", "right"];
    match e {
        PlannedEvent::KeyDown { key } => ENDERS.iter().any(|k| key.eq_ignore_ascii_case(k)),
        PlannedEvent::Unicode { text } => text.ends_with(['\n', '\t']),
        _ => false,
    }
}

pub fn close_edit(events: &[PlannedEvent], open: &mut Option<isize>, front: isize) -> Vec<PlannedEvent> {
    let mut out = Vec::new();
    if *open == Some(front) && events.iter().any(|e| matches!(e, PlannedEvent::MouseDown { .. })) {
        *open = None;
        out.extend([
            PlannedEvent::KeyDown { key: "enter".into() },
            PlannedEvent::KeyUp { key: "enter".into() },
            PlannedEvent::Sleep { ms: 40 },
        ]);
    }
    if events.iter().any(ends_edit) {
        *open = None;
    }
    out.extend_from_slice(events);
    out
}

pub fn drive(
    events: &[PlannedEvent],
    screen: VirtualScreen,
    layout: &dyn Fn(char) -> Option<i16>,
    held: &mut Held,
    send: &mut dyn FnMut(&[Record]) -> usize,
    sleep: &mut dyn FnMut(u64),
    check: &mut dyn FnMut(&[PlannedEvent]) -> Result<(), String>,
) -> Result<(), String> {
    let chars = |events: &[PlannedEvent]| -> usize {
        events
            .iter()
            .map(|e| match e {
                PlannedEvent::Unicode { text } => text.chars().count(),
                _ => 0,
            })
            .sum()
    };
    let total = chars(events);
    let mut typed = 0;
    let stopped = |why: String, typed: usize| match (total, typed) {
        (0, _) => why,
        (_, 0) => format!("{why}; 0 of {total} characters were sent"),
        _ => format!("{why}; {typed} of {total} characters were sent, so do not type them again"),
    };
    let per_event: Vec<Vec<Record>> = events
        .iter()
        .map(|e| records_with(std::slice::from_ref(e), screen, layout))
        .collect::<Result<_, _>>()?;
    let mut i = 0;
    while i < events.len() {
        if let PlannedEvent::Sleep { ms } = events[i] {
            sleep(ms);
            i += 1;
            continue;
        }
        let end = (i..events.len())
            .find(|&k| matches!(events[k], PlannedEvent::Sleep { .. }))
            .unwrap_or(events.len());
        if let Err(why) = check(&events[i..end]) {
            let release = let_go_records(held, screen, layout);
            held.clear();
            if !release.is_empty() {
                send(&release);
            }
            return Err(stopped(why, typed));
        }
        let batch: Vec<Record> = per_event[i..end].iter().flatten().cloned().collect();
        let sent = if batch.is_empty() {
            0
        } else {
            send(&batch).min(batch.len())
        };
        let mut left = sent;
        let mut dangling = Vec::new();
        for k in i..end {
            let n = per_event[k].len();
            if left >= n {
                held.apply(&events[k]);
                left -= n;
            } else {
                dangling = ups_for(&per_event[k][..left]);
                break;
            }
        }
        if sent < batch.len() {
            let mut release = dangling;
            release.extend(release_records(held, screen, layout));
            held.clear();
            if !release.is_empty() {
                send(&release);
            }
            let why = "input: SendInput was blocked part way (UIPI or a secure desktop); held keys released";
            return Err(stopped(why.into(), typed));
        }
        typed += chars(&events[i..end]);
        i = end;
    }
    Ok(())
}

pub fn release_records(held: &Held, screen: VirtualScreen, layout: &dyn Fn(char) -> Option<i16>) -> Vec<Record> {
    records_each(&held.release_events(), screen, layout)
}

pub fn let_go_records(held: &Held, screen: VirtualScreen, layout: &dyn Fn(char) -> Option<i16>) -> Vec<Record> {
    records_each(&held.let_go_events(), screen, layout)
}

fn records_each(events: &[PlannedEvent], screen: VirtualScreen, layout: &dyn Fn(char) -> Option<i16>) -> Vec<Record> {
    events
        .iter()
        .filter_map(|e| records_with(std::slice::from_ref(e), screen, layout).ok())
        .flatten()
        .collect()
}

fn ups_for(prefix: &[Record]) -> Vec<Record> {
    let mut down: Vec<Record> = Vec::new();
    for r in prefix {
        match *r {
            Record::Key { vk, scan, flags } if flags & KEYEVENTF_KEYUP == 0 => {
                down.push(Record::Key { vk, scan, flags })
            }
            Record::Key { vk, scan, .. } => {
                down.retain(|d| !matches!(*d, Record::Key { vk: v, scan: s, .. } if v == vk && s == scan))
            }
            Record::Mouse { flags, .. } => {
                for (dn, up) in [(0x0002, 0x0004), (0x0008, 0x0010), (0x0020, 0x0040)] {
                    if flags & dn != 0 {
                        down.push(Record::Mouse {
                            dx: 0,
                            dy: 0,
                            data: 0,
                            flags: up,
                        });
                    }
                    if flags & up != 0 {
                        down.retain(|d| !matches!(*d, Record::Mouse { flags: f, .. } if f == up));
                    }
                }
            }
            Record::Sleep { .. } => {}
        }
    }
    down.into_iter()
        .rev()
        .map(|r| match r {
            Record::Key { vk, scan, flags } => Record::Key {
                vk,
                scan,
                flags: flags | KEYEVENTF_KEYUP,
            },
            other => other,
        })
        .collect()
}

pub fn layout_vk(c: char, scan: i16) -> Result<u16, String> {
    if scan == -1 {
        return Err(format!("key {c:?} is not on the target's keyboard layout"));
    }
    let [vk, shift] = (scan as u16).to_le_bytes();
    if shift & 0x07 != 0 {
        return Err(format!(
            "key {c:?} needs a modifier on the target's keyboard layout; use type \"{c}\""
        ));
    }
    Ok(vk as u16)
}

pub fn records(events: &[PlannedEvent], screen: VirtualScreen) -> Result<Vec<Record>, String> {
    records_with(events, screen, &|_| None)
}

pub fn records_with(
    events: &[PlannedEvent],
    screen: VirtualScreen,
    layout: &dyn Fn(char) -> Option<i16>,
) -> Result<Vec<Record>, String> {
    let mut out = Vec::new();
    for e in events {
        match e {
            PlannedEvent::MouseMove { x, y } => out.push(Record::Mouse {
                dx: absolute(*x, screen[0], screen[2])?,
                dy: absolute(*y, screen[1], screen[3])?,
                data: 0,
                flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            }),
            PlannedEvent::MouseDown { button } => out.push(Record::Mouse {
                dx: 0,
                dy: 0,
                data: 0,
                flags: buttons(*button).0,
            }),
            PlannedEvent::MouseUp { button } => out.push(Record::Mouse {
                dx: 0,
                dy: 0,
                data: 0,
                flags: buttons(*button).1,
            }),
            PlannedEvent::Scroll { dx, dy } => {
                let reach = dx
                    .checked_abs()
                    .zip(dy.checked_abs())
                    .and_then(|(a, b)| a.max(b).checked_mul(WHEEL_DELTA));
                if !matches!(reach, Some(r) if r <= 32767) {
                    return Err("scroll distance exceeds the Windows wheel range".into());
                }
                for (flags, lines) in [(MOUSEEVENTF_WHEEL, *dy), (MOUSEEVENTF_HWHEEL, -*dx)] {
                    if lines != 0 {
                        out.push(Record::Mouse {
                            dx: 0,
                            dy: 0,
                            data: (lines * WHEEL_DELTA) as i32,
                            flags,
                        });
                    }
                }
            }
            PlannedEvent::KeyDown { key } | PlannedEvent::KeyUp { key } => {
                let vk = match virtual_key(key)? {
                    Vk::Code(vk) => vk,
                    Vk::NeedsLayout(c) => match layout(c) {
                        Some(scan) => layout_vk(c, scan)?,
                        None => return Err(format!("key {c:?} needs the target's keyboard layout")),
                    },
                };
                let mut flags = if is_extended(key) { KEYEVENTF_EXTENDEDKEY } else { 0 };
                if matches!(e, PlannedEvent::KeyUp { .. }) {
                    flags |= KEYEVENTF_KEYUP;
                }
                out.push(Record::Key { vk, scan: 0, flags });
            }
            PlannedEvent::Unicode { text } => {
                for piece in typed(text) {
                    let (vk, scan, flags) = match piece {
                        Typed::Key(vk) => (vk, 0, 0),
                        Typed::Unit(unit) => (0, unit, KEYEVENTF_UNICODE),
                    };
                    out.push(Record::Key { vk, scan, flags });
                    out.push(Record::Key {
                        vk,
                        scan,
                        flags: flags | KEYEVENTF_KEYUP,
                    });
                }
            }
            PlannedEvent::Sleep { ms } => out.push(Record::Sleep { ms: *ms }),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_editor_that_indents_by_itself_gets_the_asked_indentation_only() {
        let text = |t: &str| PlannedEvent::Unicode { text: t.into() };
        let out = own_indent(&[text("a:\n    b\n")]);
        assert_eq!(out.first(), Some(&text("a:\n")));
        assert_eq!(out.last(), Some(&text("    b\n")));
        assert_eq!(
            out.len(),
            7,
            "a wait and shift+home between the two lines, none after the last"
        );
        assert_eq!(own_indent(&[text("one line")]), [text("one line")]);
    }

    #[test]
    fn named_letters_function_and_layout_keys() {
        assert_eq!(virtual_key("return").unwrap(), Vk::Code(0x0D));
        assert_eq!(virtual_key("cmd").unwrap(), Vk::Code(0x5B));
        assert_eq!(virtual_key("a").unwrap(), Vk::Code(0x41));
        assert_eq!(virtual_key("7").unwrap(), Vk::Code(0x37));
        assert_eq!(virtual_key("F12").unwrap(), Vk::Code(0x7B));
        assert_eq!(virtual_key(";").unwrap(), Vk::NeedsLayout(';'));
        assert!(virtual_key("f13").is_err());
        assert!(virtual_key("hyper").is_err());
        assert!(is_extended("left") && !is_extended("a"));
        for k in EXTENDED {
            let Vk::Code(vk) = virtual_key(k).unwrap() else {
                panic!("{k}")
            };
            assert!(EXTENDED_VKS.contains(&vk), "{k} {vk:#x}");
        }
    }

    #[test]
    fn absolute_mapping_hits_the_pixel_and_refuses_outside() {
        assert_eq!(absolute(0.0, 0, 1920).unwrap(), 17);
        assert_eq!(absolute(1919.9, 0, 1920).unwrap(), 65519);
        assert_eq!(absolute(-1920.0, -1920, 3840).unwrap(), 9);
        assert!(absolute(1920.0, 0, 1920).is_err());
        assert!(absolute(-1.0, 0, 1920).is_err());
        assert!(absolute(0.0, 0, 70000).is_err());
    }

    #[test]
    fn records_for_a_click_a_combo_text_and_scroll() {
        let screen = [0, 0, 1920, 1080];
        let ev = |e| vec![e];
        let r = records(&ev(PlannedEvent::MouseMove { x: 960.0, y: 540.0 }), screen).unwrap();
        assert_eq!(
            r,
            vec![Record::Mouse {
                dx: 32785,
                dy: 32798,
                data: 0,
                flags: 0xC001
            }]
        );
        let r = records(
            &[
                PlannedEvent::KeyDown { key: "control".into() },
                PlannedEvent::KeyUp { key: "right".into() },
            ],
            screen,
        )
        .unwrap();
        assert_eq!(
            r,
            vec![
                Record::Key {
                    vk: 0xA2,
                    scan: 0,
                    flags: 0
                },
                Record::Key {
                    vk: 0x27,
                    scan: 0,
                    flags: 3
                }
            ]
        );
        let r = records(&ev(PlannedEvent::Unicode { text: "é😀".into() }), screen).unwrap();
        assert_eq!(r.len(), 6, "one BMP unit plus a surrogate pair, down and up each");
        let r = records(&ev(PlannedEvent::Scroll { dx: 1, dy: -2 }), screen).unwrap();
        assert_eq!(
            r,
            vec![
                Record::Mouse {
                    dx: 0,
                    dy: 0,
                    data: -240,
                    flags: MOUSEEVENTF_WHEEL
                },
                Record::Mouse {
                    dx: 0,
                    dy: 0,
                    data: -120,
                    flags: MOUSEEVENTF_HWHEEL
                },
            ]
        );
        assert!(records(&ev(PlannedEvent::Scroll { dx: 0, dy: 300 }), screen).is_err());
        for (dx, dy) in [(i64::MAX, 0), (0, i64::MIN), (i64::MIN, i64::MIN), (i64::MAX / 100, 1)] {
            assert!(
                records(&ev(PlannedEvent::Scroll { dx, dy }), screen).is_err(),
                "{dx} {dy}"
            );
        }
        assert_eq!(
            records(&ev(PlannedEvent::Scroll { dx: 0, dy: 273 }), screen)
                .unwrap()
                .len(),
            1
        );
        assert!(records(&ev(PlannedEvent::KeyDown { key: ";".into() }), screen).is_err());
    }

    #[test]
    fn input_is_paced_and_text_goes_one_char_at_a_time() {
        let down = PlannedEvent::MouseDown { button: Button::Left };
        let up = PlannedEvent::MouseUp { button: Button::Left };
        let pause = PlannedEvent::Sleep { ms: PACE_MS };
        assert_eq!(paced(&[down.clone(), up.clone()]), [down.clone(), pause, up.clone()]);
        let waited = [down, PlannedEvent::Sleep { ms: 50 }, up];
        assert_eq!(paced(&waited), waited, "no second pause beside a planned one");
        let text = "ab\r\n😀c".to_string();
        let chunks: Vec<String> = paced(&[PlannedEvent::Unicode { text: text.clone() }])
            .into_iter()
            .filter_map(|e| match e {
                PlannedEvent::Unicode { text } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(chunks, ["a", "b", "\n", "😀", "c"], "one char per batch");
        assert_eq!(chunks.concat(), text.replace("\r\n", "\n"));
    }

    #[test]
    fn a_point_follows_a_moved_window_and_refuses_a_resized_one() {
        let app = |pid| TargetBinding { pid, start_time: 1 };
        let win = |h, pid, rect| {
            (
                h,
                WindowInfo {
                    owner: app(pid),
                    rect,
                    on_screen: true,
                },
            )
        };
        let shown = [
            win(1, 10, [0.0, 0.0, 100.0, 100.0]),
            win(2, 20, [0.0, 0.0, 500.0, 500.0]),
        ];
        let moved = [win(1, 10, [30.0, 40.0, 100.0, 100.0]), shown[1].clone()];
        assert_eq!(follow((5.0, 5.0), &shown, None, &moved).unwrap(), (35.0, 45.0));
        assert_eq!(
            follow((5.0, 5.0), &shown, Some(app(20)), &moved).unwrap(),
            (5.0, 5.0),
            "the bound app under a cover"
        );
        assert_eq!(follow((900.0, 5.0), &shown, None, &moved).unwrap(), (900.0, 5.0));
        let resized = [win(1, 10, [0.0, 0.0, 120.0, 100.0])];
        assert_eq!(follow((5.0, 5.0), &shown, None, &resized).unwrap_err(), STALE);
        assert_eq!(follow((5.0, 5.0), &shown, None, &[]).unwrap_err(), STALE);
    }

    #[test]
    fn keys_need_a_front_the_agent_has_seen() {
        let t = Instant::now();
        let front = Front::default();
        assert!(front.proven(7, t), "no frame yet");
        front.seen(7);
        assert!(front.proven(7, t) && !front.proven(8, t), "nothing of ours moved it");
        let win = [PlannedEvent::KeyDown { key: "win".into() }];
        front.sent(&win, None, t);
        assert!(front.proven(8, t), "Start came up");
        assert!(!front.proven(9, t), "only the first new app");
        assert!(front.proven(8, t), "and it stays");
        front.sent(&win, None, t);
        assert!(front.proven(8, t));
        assert!(
            !front.proven(9, t),
            "the first key used the grace: a popup mid-text gets nothing"
        );
        front.sent(&win, None, t);
        assert!(!front.proven(9, t + FRONT_GRACE));
        front.sent(&[PlannedEvent::Unicode { text: "a".into() }], None, t);
        assert!(!front.proven(9, t), "typing opens nothing");
        front.sent(
            &[PlannedEvent::Unicode {
                text: "notepad\n".into(),
            }],
            None,
            t,
        );
        assert!(!front.proven(0, t), "nothing in front");
        let click = [
            PlannedEvent::MouseMove { x: 4.0, y: 5.0 },
            PlannedEvent::MouseDown { button: Button::Left },
        ];
        assert_eq!(click_point(&click, (0.0, 0.0)), Some((4.0, 5.0)));
        front.sent(&click, Some(11), t);
        assert!(front.proven(11, t + FRONT_GRACE * 2));
    }

    #[test]
    fn a_click_after_typing_in_a_cell_sends_enter_first() {
        let click = [PlannedEvent::MouseDown { button: Button::Left }];
        let mut open = Some(5);
        assert_eq!(close_edit(&click, &mut open, 6), click, "another window");
        let out = close_edit(&click, &mut open, 5);
        assert_eq!(out[0], PlannedEvent::KeyDown { key: "enter".into() });
        assert_eq!((out.last(), open), (Some(&click[0]), None));
        open = Some(5);
        let tab = [PlannedEvent::KeyDown { key: "tab".into() }];
        assert_eq!(close_edit(&tab, &mut open, 5), tab);
        assert_eq!(open, None, "the key closed it");
    }

    #[test]
    fn layout_keys_resolve_without_extra_modifiers() {
        assert_eq!(layout_vk(';', 0x00BA).unwrap(), 0xBA);
        assert!(layout_vk(':', 0x01BA).is_err());
        assert!(layout_vk('@', 0x0632).is_err(), "AltGr (ctrl+alt) refused");
        assert!(layout_vk('§', -1).is_err());
        let screen = [0, 0, 1920, 1080];
        let us = |c: char| Some(if c == ';' { 0x00BA } else { 0x01BA });
        let r = records_with(&[PlannedEvent::KeyDown { key: ";".into() }], screen, &us).unwrap();
        assert_eq!(
            r,
            vec![Record::Key {
                vk: 0xBA,
                scan: 0,
                flags: 0
            }]
        );
        assert!(records_with(&[PlannedEvent::KeyDown { key: ":".into() }], screen, &us).is_err());
    }

    #[test]
    fn modifier_guard_refuses_while_the_user_holds_one() {
        assert!(modifier_guard(&|_| false, &[]).is_ok());
        assert!(modifier_guard(&|vk| vk == 0xA2, &[]).is_err(), "left ctrl held");
        assert!(modifier_guard(&|vk| vk == 0xA3, &[]).is_err(), "right ctrl held");
        assert!(modifier_guard(&|vk| vk == 0x5C, &[]).is_err(), "right win held");
        assert!(
            modifier_guard(&|vk| vk == 0x41, &[]).is_ok(),
            "a letter is not a modifier"
        );
        assert_eq!(EXTRA_INFO as i64, opendive_client_core::safety::EVENT_TAG);
    }

    #[test]
    fn keys_the_agent_holds_are_left_out_of_the_guard() {
        let mut held = Held::default();
        held.apply(&PlannedEvent::KeyDown { key: "control".into() });
        let agent = held_vks(&held);
        assert_eq!(agent, vec![0xA2]);
        let left_ctrl_down = |vk: u16| vk == 0xA2;
        assert!(
            modifier_guard(&left_ctrl_down, &agent).is_ok(),
            "the agent's own hold does not block it"
        );
        assert!(modifier_guard(&|vk| vk == 0xA2 || vk == 0xA3, &agent).is_err());
        assert!(modifier_guard(&|vk| vk == 0xA2 || vk == 0xA0, &agent).is_err());
    }

    const SCREEN: VirtualScreen = [0, 0, 1920, 1080];

    fn no_layout(_: char) -> Option<i16> {
        None
    }

    #[test]
    fn drive_tracks_holds_and_sleeps_between_batches() {
        let mut held = Held::default();
        let mut sent: Vec<Vec<Record>> = Vec::new();
        let mut slept = Vec::new();
        let events = [
            PlannedEvent::KeyDown { key: "control".into() },
            PlannedEvent::Sleep { ms: 5 },
            PlannedEvent::MouseMove { x: 10.0, y: 10.0 },
            PlannedEvent::MouseDown { button: Button::Left },
        ];
        drive(
            &events,
            SCREEN,
            &no_layout,
            &mut held,
            &mut |b| {
                sent.push(b.to_vec());
                b.len()
            },
            &mut |ms| slept.push(ms),
            &mut |_| Ok(()),
        )
        .unwrap();
        assert_eq!(sent.len(), 2, "split at the sleep");
        assert_eq!(slept, vec![5]);
        assert_eq!(held.names(), ["control", "mouse_left"]);
        let release = release_records(&held, SCREEN, &no_layout);
        assert_eq!(
            release,
            vec![
                Record::Mouse {
                    dx: 0,
                    dy: 0,
                    data: 0,
                    flags: 0x0004
                },
                Record::Key {
                    vk: 0xA2,
                    scan: 0,
                    flags: KEYEVENTF_KEYUP
                },
            ]
        );
    }

    #[test]
    fn a_cut_short_batch_releases_everything_held_and_the_half_typed_key() {
        let mut held = Held::default();
        held.apply(&PlannedEvent::KeyDown { key: "shift".into() });
        let events = [
            PlannedEvent::KeyDown { key: "control".into() },
            PlannedEvent::Unicode { text: "ab".into() },
        ];
        let mut sent: Vec<Vec<Record>> = Vec::new();
        let mut first = true;
        let r = drive(
            &events,
            SCREEN,
            &no_layout,
            &mut held,
            &mut |b| {
                sent.push(b.to_vec());
                if std::mem::take(&mut first) { 2 } else { b.len() }
            },
            &mut |_| {},
            &mut |_| Ok(()),
        );
        assert!(r.unwrap_err().contains("released"));
        assert!(held.is_empty());
        let release = &sent[1];
        assert_eq!(
            release,
            &vec![
                Record::Key {
                    vk: 0,
                    scan: 'a' as u16,
                    flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                },
                Record::Key {
                    vk: 0xA2,
                    scan: 0,
                    flags: KEYEVENTF_KEYUP
                },
                Record::Key {
                    vk: 0xA0,
                    scan: 0,
                    flags: KEYEVENTF_KEYUP
                },
            ],
            "the half-typed 'a', then ctrl and shift in reverse order"
        );
        let mut calls = 0;
        assert!(
            drive(
                &[PlannedEvent::KeyDown { key: "hyper".into() }],
                SCREEN,
                &no_layout,
                &mut held,
                &mut |_| {
                    calls += 1;
                    0
                },
                &mut |_| {},
                &mut |_| Ok(())
            )
            .is_err()
        );
        assert_eq!(calls, 0);
    }

    #[test]
    fn private_mode_drive_stays_on_the_target() {
        let on = |x: f64, _y: f64| {
            if x < 500.0 {
                Ok(())
            } else {
                Err("off_target_window".to_string())
            }
        };
        let front: &dyn Fn() -> Result<(), String> = &|| Ok(());
        let away: &dyn Fn() -> Result<(), String> = &|| Err("off_target_window".into());
        let click = |x| {
            [
                PlannedEvent::MouseMove { x, y: 10.0 },
                PlannedEvent::MouseDown { button: Button::Left },
                PlannedEvent::MouseUp { button: Button::Left },
            ]
        };
        assert!(require_on_target(&click(100.0), (900.0, 0.0), &on, front).is_ok());
        assert_eq!(
            require_on_target(&click(800.0), (100.0, 0.0), &on, front),
            Err("off_target_window".into())
        );
        assert!(
            require_on_target(
                &[PlannedEvent::MouseDown { button: Button::Left }],
                (900.0, 0.0),
                &on,
                front
            )
            .is_err()
        );
        assert!(require_on_target(&[PlannedEvent::Scroll { dx: 0, dy: 1 }], (100.0, 0.0), &on, front).is_ok());
        let drag = [
            PlannedEvent::MouseMove { x: 100.0, y: 10.0 },
            PlannedEvent::MouseDown { button: Button::Left },
            PlannedEvent::MouseMove { x: 700.0, y: 10.0 },
            PlannedEvent::MouseUp { button: Button::Left },
        ];
        assert!(require_on_target(&drag, (0.0, 0.0), &on, front).is_err());
        let typing = [PlannedEvent::Unicode { text: "hi".into() }];
        assert!(require_on_target(&typing, (0.0, 0.0), &on, away).is_err());
        assert!(
            require_on_target(
                &[
                    PlannedEvent::KeyUp { key: "control".into() },
                    PlannedEvent::MouseUp { button: Button::Left }
                ],
                (900.0, 0.0),
                &on,
                away
            )
            .is_ok()
        );
    }

    #[test]
    fn unicode_newlines_and_tabs_emit_virtual_keys() {
        let got = records(
            &[PlannedEvent::Unicode {
                text: "a\r\nb\tc".into(),
            }],
            [0, 0, 1920, 1080],
        )
        .unwrap();
        let key = |vk, flags| Record::Key { vk, scan: 0, flags };
        let unit = |c: u8, flags| Record::Key {
            vk: 0,
            scan: c as u16,
            flags: KEYEVENTF_UNICODE | flags,
        };
        assert_eq!(
            got,
            vec![
                unit(b'a', 0),
                unit(b'a', KEYEVENTF_KEYUP),
                key(VK_RETURN, 0),
                key(VK_RETURN, KEYEVENTF_KEYUP),
                unit(b'b', 0),
                unit(b'b', KEYEVENTF_KEYUP),
                key(VK_TAB, 0),
                key(VK_TAB, KEYEVENTF_KEYUP),
                unit(b'c', 0),
                unit(b'c', KEYEVENTF_KEYUP),
            ]
        );
    }

    #[test]
    fn a_password_field_gets_no_text_or_keys() {
        let text = [PlannedEvent::Unicode { text: "a".into() }];
        let key = [PlannedEvent::KeyDown { key: "enter".into() }];
        let click = [PlannedEvent::MouseDown { button: Button::Left }];
        assert_eq!(not_into_password(&text, &|| true).unwrap_err(), PASSWORD);
        assert!(not_into_password(&key, &|| true).is_err());
        assert!(not_into_password(&click, &|| true).is_ok(), "clicking away is fine");
        assert!(not_into_password(&text, &|| false).is_ok());
    }

    #[test]
    fn keys_go_only_to_the_app_the_models_frame_showed() {
        let t = Instant::now();
        let later = t + Duration::from_secs(10);
        let f = Front::default();
        f.frame(1, 7, t);
        assert!(f.unchanged(1, 7, t).is_ok());
        f.frame(2, 8, t);
        assert!(f.unchanged(1, 8, t).unwrap_err().starts_with("stale_target"));
        assert!(f.unchanged(2, 8, t).is_ok(), "frame 2 showed it");
        f.frame(3, 7, t);
        f.arm(t);
        f.frame(4, 9, t);
        assert!(f.unchanged(3, 9, later).is_ok());
        f.frame(5, 9, t);
        f.arm(t);
        assert!(f.unchanged(5, 10, t).is_ok());
        assert!(f.unchanged(5, 10, later).is_ok(), "and it stays allowed");
        f.frame(6, 1, t);
        f.raised(2);
        assert!(f.unchanged(6, 2, later).is_ok(), "brought to front");
        f.frame(7, 2, t);
        f.arm(t);
        assert!(f.unchanged(7, 3, t + FRONT_GRACE).is_err(), "too late to be ours");
        assert_eq!(f.unchanged(99, 2, t).unwrap_err(), STALE);
    }

    #[test]
    fn a_takeover_mid_drag_lets_go_of_the_button() {
        let drag = paced(&[
            PlannedEvent::MouseDown { button: Button::Left },
            PlannedEvent::MouseMove { x: 50.0, y: 50.0 },
            PlannedEvent::MouseUp { button: Button::Left },
        ]);
        let mut held = Held::default();
        let mut sent: Vec<Vec<Record>> = Vec::new();
        let mut batches = 0;
        drive(
            &drag,
            [0, 0, 100, 100],
            &|_| None,
            &mut held,
            &mut |r| {
                sent.push(r.to_vec());
                r.len()
            },
            &mut |_| {},
            &mut |_| {
                batches += 1;
                if batches > 1 { Err("interrupted".into()) } else { Ok(()) }
            },
        )
        .unwrap_err();
        assert_eq!(sent.len(), 2, "the press, then only the release");
        assert!(held.names().is_empty());
    }

    #[test]
    fn typing_stops_when_another_app_comes_to_the_front() {
        let front = std::cell::Cell::new(7);
        let mine = Front::default();
        let gate = Gate {
            at: &|_, _| Reach::default(),
            in_front: &|| Reach {
                app: front.get(),
                bound: front.get() == 7,
                ..Default::default()
            },
            private: true,
            front: &mine,
        };
        let text = "a".repeat(96);
        let events = paced(&[
            PlannedEvent::KeyDown { key: "shift".into() },
            PlannedEvent::Unicode { text: text.clone() },
        ]);
        let mut held = Held::default();
        let mut sent: Vec<Vec<Record>> = Vec::new();
        let err = drive(
            &events,
            [0, 0, 100, 100],
            &|_| None,
            &mut held,
            &mut |r| {
                sent.push(r.to_vec());
                if sent.len() == 2 {
                    front.set(8);
                }
                r.len()
            },
            &mut |_| {},
            &mut |batch| gate.check(batch, (0.0, 0.0)),
        )
        .unwrap_err();
        assert!(err.starts_with("off_target_window"), "{err}");
        assert!(err.contains("1 of 96 characters were sent"), "{err}");
        assert_eq!(sent.len(), 3, "shift, one chunk, then only the release");
        assert!(
            matches!(sent[2][..], [Record::Key { flags, .. }] if flags & KEYEVENTF_KEYUP != 0),
            "{:?}",
            sent[2]
        );
        assert!(held.is_empty());
    }

    #[test]
    fn an_administrator_window_is_named_as_the_reason() {
        let mine = Front::default();
        mine.seen(7);
        let admin = |_: f64, _: f64| Reach {
            admin: true,
            ..Default::default()
        };
        let gate = Gate {
            at: &admin,
            in_front: &|| admin(0.0, 0.0),
            private: false,
            front: &mine,
        };
        for events in [
            [PlannedEvent::MouseDown { button: Button::Left }],
            [PlannedEvent::KeyDown { key: "a".into() }],
        ] {
            let err = gate.check(&events, (0.0, 0.0)).unwrap_err();
            assert!(
                err.contains("This app runs as administrator, so OpenDive can't click in it."),
                "{err}"
            );
        }
    }

    #[test]
    fn an_excluded_app_gets_no_clicks_or_keys() {
        let mine = Front::default();
        let excluded = || Reach {
            excluded: true,
            bound: true,
            ..Default::default()
        };
        for private in [false, true] {
            let gate = Gate {
                at: &|_, _| excluded(),
                in_front: &excluded,
                private,
                front: &mine,
            };
            for events in [
                [PlannedEvent::MouseDown { button: Button::Left }],
                [PlannedEvent::Scroll { dx: 0, dy: 1 }],
                [PlannedEvent::Unicode { text: "a".into() }],
            ] {
                let err = gate.check(&events, (0.0, 0.0)).unwrap_err();
                assert!(err.contains("excluded list"), "{err}");
            }
            let up = [PlannedEvent::MouseUp { button: Button::Left }];
            assert!(gate.check(&up, (0.0, 0.0)).is_ok());
        }
    }

    #[test]
    fn the_host_apps_are_ours_and_get_no_input() {
        let parent = |p: u32| (p > 1).then(|| p - 1);
        let started = |p: u32| Some(u64::from(p));
        assert_eq!(hosts(4, &parent, &started, &|p| p == 1), [4, 3, 2]);
        let reused = |p: u32| Some(if p == 2 { 99 } else { u64::from(p) });
        assert_eq!(hosts(4, &parent, &reused, &|p| p == 1), [4, 3]);

        let mine = Front::default();
        let other = |_: f64, _: f64| Reach {
            app: 9,
            ..Default::default()
        };
        let us = || Reach {
            app: 4,
            ours: true,
            ..Default::default()
        };
        let gate = Gate {
            at: &other,
            in_front: &us,
            private: false,
            front: &mine,
        };
        let click = [PlannedEvent::MouseDown { button: Button::Left }];
        assert!(gate.check(&click, (0.0, 0.0)).is_ok());
        let typing = [PlannedEvent::Unicode { text: "rm -rf".into() }];
        let err = gate.check(&typing, (0.0, 0.0)).unwrap_err();
        assert!(err.contains("OpenDive's own"), "{err}");
        let on_us = Gate {
            at: &|_, _| us(),
            ..gate
        };
        assert!(on_us.check(&click, (0.0, 0.0)).is_err());
    }

    #[test]
    fn text_after_a_tab_is_checked_again_for_a_password_field() {
        let tabbed = Cell::new(false);
        let mut sent = Vec::new();
        let events = paced(&[PlannedEvent::Unicode {
            text: "bob\thunter2".into(),
        }]);
        let err = drive(
            &events,
            [0, 0, 100, 100],
            &|_| None,
            &mut Held::default(),
            &mut |records| {
                let tab = |r: &Record| matches!(r, Record::Key { vk: VK_TAB, .. });
                tabbed.set(tabbed.get() || records.iter().any(tab));
                sent.extend_from_slice(records);
                records.len()
            },
            &mut |_| {},
            &mut |batch| not_into_password(batch, &|| tabbed.get()),
        )
        .unwrap_err();
        assert!(err.starts_with(PASSWORD), "{err}");
        let h = |r: &Record| matches!(r, Record::Key { scan: 0x68, .. });
        assert!(!sent.iter().any(h), "nothing after the Tab went out: {sent:?}");
    }

    #[test]
    fn the_pace_ladder_steps_down_and_stops() {
        assert!(PACES.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(slower(0), Some(1));
        assert_eq!(slower(1), Some(2));
        assert_eq!(slower(PACES.len() - 1), None);
        assert_eq!(PACES[UNREADABLE_PACE], 30);
        assert_eq!(RETRIES, PACES.len() - 1, "every rung gets tried");
    }

    #[test]
    fn paced_at_uses_the_given_pause_but_keeps_the_tab_pause() {
        let t = |s: &str| PlannedEvent::Unicode { text: s.into() };
        let sleeps: Vec<u64> = paced_at(&[t("ab\tc")], 2)
            .into_iter()
            .filter_map(|e| match e {
                PlannedEvent::Sleep { ms } => Some(ms),
                _ => None,
            })
            .collect();
        assert_eq!(sleeps, [2, 2, TAB_MS]);
    }

    #[test]
    fn undo_only_when_the_field_still_starts_with_what_it_showed() {
        assert_eq!(added("abc", "abcxyz").as_deref(), Some("xyz"));
        assert_eq!(added("", "xyz").as_deref(), Some("xyz"));
        assert_eq!(added("abc", "abc").as_deref(), Some(""));
        assert_eq!(added("a\nb", "a\r\nbxy").as_deref(), Some("xy"), "line endings differ");
        assert_eq!(added("abc", "xabc"), None, "typed before the old text");
        assert_eq!(added("abc", "abxc"), None, "typed in the middle");
        assert_eq!(added("abc", "xyz"), None, "replaced a selection");
        assert_eq!(added("abc", "ab"), None);
    }

    #[test]
    fn undo_presses_backspace_once_per_added_character() {
        assert!(undo_events("").is_empty());
        let ev = undo_events("a😀\n");
        assert_eq!(ev.len(), 6, "down and up for each of 3 chars");
        assert!(matches!(&ev[0], PlannedEvent::KeyDown { key } if key == "backspace"));
        assert!(matches!(&ev[1], PlannedEvent::KeyUp { key } if key == "backspace"));
    }

    #[test]
    fn typed_text_is_checked_against_the_field() {
        let t = |s: &str| [PlannedEvent::Unicode { text: s.into() }];
        assert_eq!(meant_text(&t("a\r\nb")).as_deref(), Some("a\nb"));
        assert_eq!(meant_text(&t("a\n")), None, "Enter leaves the field");
        assert_eq!(meant_text(&[PlannedEvent::KeyDown { key: "a".into() }]), None);
        assert!(landed("a\nb", "xx a\r\nb").is_ok());
        let err = landed("hello", "gggggs").unwrap_err();
        assert!(err.contains("did not land") && err.contains("gggggs"), "{err}");
    }
}
