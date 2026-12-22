use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use opendive_client_core::backend::{Accessibility, AxAction, NEEDS_INPUT};
use opendive_client_core::privacy::{AxNode, TargetBinding, dialog_line};
use opendive_client_core::protocol::AxElement;
use opendive_client_core::protocol::brain::AxFocus;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
    IUIAutomationElement, IUIAutomationExpandCollapsePattern, IUIAutomationGridItemPattern, IUIAutomationGridPattern,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, IUIAutomationSelectionItemPattern,
    IUIAutomationTextPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern, IUIAutomationWindowPattern,
    TreeScope_Children, TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
    UIA_ControlTypePropertyId, UIA_ExpandCollapsePatternId, UIA_GridItemPatternId, UIA_GridPatternId,
    UIA_HelpTextPropertyId, UIA_InvokePatternId, UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId, UIA_PROPERTY_ID,
    UIA_ProcessIdPropertyId, UIA_SelectionItemPatternId, UIA_TextPatternId, UIA_TogglePatternId, UIA_ValuePatternId,
    UIA_WindowPatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GA_ROOT, GWL_STYLE, GetAncestor, GetClassNameW, GetDlgCtrlID, GetForegroundWindow, GetParent,
    GetWindowLongPtrW, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COMMAND,
};
use windows::core::{BOOL, BSTR, Interface};

use super::probe;
use crate::uia::{self, Patterns, UiaAct, UiaElement, control, property};
use crate::winlist;

const _: () = {
    assert!(UIA_BoundingRectanglePropertyId.0 == property::BOUNDING_RECTANGLE);
    assert!(UIA_ProcessIdPropertyId.0 == property::PROCESS_ID);
    assert!(UIA_ControlTypePropertyId.0 == property::CONTROL_TYPE);
    assert!(UIA_NamePropertyId.0 == property::NAME);
    assert!(UIA_IsEnabledPropertyId.0 == property::IS_ENABLED);
    assert!(UIA_AutomationIdPropertyId.0 == property::AUTOMATION_ID);
    assert!(UIA_HelpTextPropertyId.0 == property::HELP_TEXT);
    assert!(UIA_IsPasswordPropertyId.0 == property::IS_PASSWORD);
    assert!(UIA_IsOffscreenPropertyId.0 == property::IS_OFFSCREEN);
};

const NOT_ANSWERING: &str = "uia: the app is not answering";
const MAX_NODES: usize = 3000;
const MAX_DEPTH: usize = 40;
const CALL_TIMEOUT: Duration = Duration::from_millis(1500);
const FIRST_PAUSE: Duration = Duration::from_secs(10);
const MAX_PAUSE: Duration = Duration::from_secs(120);
const WALK_BUDGET: Duration = Duration::from_millis(1500);
const SETTLE: Duration = Duration::from_millis(500);

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("uia: {what}: {e}")
}

pub struct WinAx {
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    control_view: IUIAutomationCondition,
    store: Vec<IUIAutomationElement>,
    last: Vec<UiaElement>,
    stalled: Option<(u32, Instant, Duration)>,
}

fn notify_clicked(live: &IUIAutomationElement) -> bool {
    const BS_TYPEMASK: i32 = 0xF;
    const BS_DEFPUSHBUTTON: i32 = 1;
    // SAFETY: plain calls on a live element's own window. Posted, because a
    // click may open a dialog that would hold a sent message.
    unsafe {
        let Ok(hwnd) = live.CurrentNativeWindowHandle() else {
            return false;
        };
        let mut class = [0u16; 16];
        let n = GetClassNameW(hwnd, &mut class) as usize;
        let kind = GetWindowLongPtrW(hwnd, GWL_STYLE) as i32 & BS_TYPEMASK;
        if !String::from_utf16_lossy(&class[..n]).eq_ignore_ascii_case("button") || kind > BS_DEFPUSHBUTTON {
            return false;
        }
        let Ok(parent) = GetParent(hwnd) else {
            return false;
        };
        let id = GetDlgCtrlID(hwnd);
        IsWindowEnabled(hwnd).as_bool()
            && IsWindowEnabled(parent).as_bool()
            && IsWindowEnabled(GetAncestor(hwnd, GA_ROOT)).as_bool()
            && (1..=0xFFFF).contains(&id)
            && PostMessageW(Some(parent), WM_COMMAND, WPARAM(id as usize), LPARAM(hwnd.0 as isize)).is_ok()
    }
}

const EM_SETSEL: u32 = 0xB1;
const EM_REPLACESEL: u32 = 0xC2;

fn replace_edit_text(live: &IUIAutomationElement, text: &str) -> bool {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: messages to a live element's own window; Windows copies the text
    // across, and a hung app gives up after a second.
    unsafe {
        let Ok(hwnd) = live.CurrentNativeWindowHandle() else {
            return false;
        };
        let mut class = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..n]).to_lowercase();
        if class != "edit" && !class.starts_with("richedit") {
            return false;
        }
        let send =
            |msg, w, l| SendMessageTimeoutW(hwnd, msg, WPARAM(w), LPARAM(l), SMTO_ABORTIFHUNG, 1000, None).0 != 0;
        send(EM_SETSEL, 0, -1) && send(EM_REPLACESEL, 1, text.as_ptr() as isize)
    }
}

impl WinAx {
    pub fn new() -> Result<WinAx, String> {
        // SAFETY: COM is initialized (MTA) by win::init.
        unsafe {
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).map_err(err("CUIAutomation"))?;
            uia.SetAutoSetFocus(false).map_err(err("auto focus"))?;
            uia.SetConnectionTimeout(CALL_TIMEOUT.as_millis() as u32)
                .map_err(err("connection timeout"))?;
            uia.SetTransactionTimeout(CALL_TIMEOUT.as_millis() as u32)
                .map_err(err("transaction timeout"))?;
            let uia: IUIAutomation = uia.cast().map_err(err("CUIAutomation"))?;
            let cache = uia.CreateCacheRequest().map_err(err("cache request"))?;
            for id in property::CACHED {
                cache.AddProperty(UIA_PROPERTY_ID(id)).map_err(err("cache property"))?;
            }
            let control_view = uia.ControlViewCondition().map_err(err("control view"))?;
            cache.SetTreeFilter(&control_view).map_err(err("tree filter"))?;
            Ok(WinAx {
                uia,
                cache,
                control_view,
                store: Vec::new(),
                last: Vec::new(),
                stalled: None,
            })
        }
    }

    fn is_stalled(&self, pid: u32) -> bool {
        self.stalled
            .is_some_and(|(p, since, pause)| p == pid && since.elapsed() < pause)
    }

    fn note_stall(&mut self, pid: u32, start: Instant) -> bool {
        if start.elapsed() < CALL_TIMEOUT {
            return false;
        }
        let pause = match self.stalled {
            Some((p, since, pause)) if p == pid && since.elapsed() < pause * 2 => (pause * 2).min(MAX_PAUSE),
            _ => FIRST_PAUSE,
        };
        self.stalled = Some((pid, Instant::now(), pause));
        true
    }

    fn read(e: &IUIAutomationElement, hosted: &HashSet<u32>, target_pid: u32) -> UiaElement {
        // SAFETY: cached reads and pattern queries on an element from this thread's UIA client.
        unsafe {
            let control_type = e.CachedControlType().map(|c| c.0).unwrap_or(0);
            let is_password = e.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true);
            let r = e.CachedBoundingRectangle().unwrap_or_default();
            let pid = e.CachedProcessId().unwrap_or(0) as u32;
            let mut out = UiaElement {
                control_type,
                name: e.CachedName().map(|s| s.to_string()).unwrap_or_default(),
                automation_id: e.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default(),
                help_text: e.CachedHelpText().map(|s| s.to_string()).unwrap_or_default(),
                is_enabled: e.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
                is_password,
                process_id: if hosted.contains(&pid) { target_pid } else { pid },
                runtime: runtime_hash(e),
                rect: [
                    r.left as i64,
                    r.top as i64,
                    (r.right - r.left) as i64,
                    (r.bottom - r.top) as i64,
                ],
                ..Default::default()
            };
            if uia::reads_value(control_type, is_password, false)
                && let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                && let Ok(v) = p.CurrentValue()
            {
                out.value = Some(uia::clip_value(&v.to_string()));
            }
            if control_type == control::DATA_ITEM
                && let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationGridItemPattern>(UIA_GridItemPatternId)
                && let (Ok(row), Ok(col)) = (p.CurrentRow(), p.CurrentColumn())
            {
                out.cell = Some((row, col));
            }
            if control_type == control::WINDOW {
                out.modal = e
                    .GetCurrentPatternAs::<IUIAutomationWindowPattern>(UIA_WindowPatternId)
                    .and_then(|p| p.CurrentIsModal())
                    .is_ok_and(|b| b.as_bool());
                out.dialog = uia::is_dialog(out.modal, &e.CurrentClassName().unwrap_or_default().to_string());
            }
            out
        }
    }

    fn dialog_text(&self, dialog: &IUIAutomationElement, title: &str) -> Option<String> {
        // SAFETY: a query on a live element; failure means no text.
        let texts: Vec<String> = unsafe {
            self.uia
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(control::TEXT))
                .and_then(|text| dialog.FindAllBuildCache(TreeScope_Descendants, &text, &self.cache))
                .and_then(|found| {
                    (0..found.Length()?.min(20))
                        .map(|i| Ok(found.GetElement(i)?.CachedName()?.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        dialog_line(std::iter::once(title).chain(texts.iter().map(String::as_str)))
    }

    fn walk(
        &mut self,
        root: IUIAutomationElement,
        hosted: &HashSet<u32>,
        target_pid: u32,
        seen: &mut HashSet<u32>,
        deadline: Instant,
    ) -> UiaElement {
        let base = self.store.len();
        let start = Instant::now();
        let mut top = Self::read(&root, hosted, target_pid);
        let stuck = self.note_stall(target_pid, start);
        top.handle = base;
        seen.insert(top.runtime);
        self.store.push(root);
        let mut nodes = vec![(0, 0, top)];
        let mut i = 0;
        while !stuck && i < nodes.len() && self.store.len() < MAX_NODES && Instant::now() < deadline {
            let (_, depth, ref e) = nodes[i];
            let parent_type = e.control_type;
            let expand = !e.is_password && !uia::is_leaf(parent_type) && depth < MAX_DEPTH;
            // SAFETY: a child query on a live element; failure means no children.
            let children = expand
                .then(|| unsafe {
                    self.store[base + i]
                        .FindAllBuildCache(TreeScope_Children, &self.control_view, &self.cache)
                        .ok()
                })
                .flatten();
            let mut found = Vec::new();
            // SAFETY: indexes within the array just returned.
            unsafe {
                let n = children.as_ref().and_then(|c| c.Length().ok()).unwrap_or(0);
                for k in 0..n {
                    if self.store.len() + found.len() >= MAX_NODES || Instant::now() >= deadline {
                        break;
                    }
                    let Some(Ok(c)) = children.as_ref().map(|a| a.GetElement(k)) else {
                        continue;
                    };
                    if c.CachedIsOffscreen().is_ok_and(|b| b.as_bool()) {
                        continue;
                    }
                    let mut child = Self::read(&c, hosted, target_pid);
                    if child.runtime != 0 && !seen.insert(child.runtime) {
                        continue;
                    }
                    child.in_combo = parent_type == control::COMBO_BOX && child.control_type == control::EDIT;
                    found.push((c, child));
                }
            }
            let cells: Vec<_> = found
                .iter()
                .map(|(_, e)| (e.cell, e.value.as_ref().is_some_and(|v| !v.is_empty())))
                .collect();
            for ((live, mut child), keep) in found.into_iter().zip(uia::keep_cells(&cells)) {
                if keep {
                    child.handle = self.store.len();
                    self.store.push(live);
                    nodes.push((i, depth + 1, child));
                }
            }
            i += 1;
        }
        while nodes.len() > 1 {
            let (parent, _, mut e) = nodes.pop().expect("more than one node");
            e.children.reverse();
            nodes[parent].2.children.push(e);
        }
        let (_, _, mut top) = nodes.pop().expect("the root");
        top.children.reverse();
        top
    }

    fn live(&self, target: TargetBinding, element: &AxElement) -> Option<(UiaElement, IUIAutomationElement)> {
        let start = probe::memo_start_time();
        let found = uia::locate(&self.last, element, &start, target)?.clone();
        let live = self.store.get(found.handle)?.clone();
        Some((found, live))
    }

    fn patterns(e: &IUIAutomationElement) -> Patterns {
        // SAFETY: pattern queries on a live element; failures mean "not supported".
        unsafe {
            Patterns {
                invoke: e
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .is_ok(),
                toggle: e
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .is_ok(),
                selection_item: e
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .is_ok(),
                expand_collapse: e
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .is_ok(),
                value: e
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .is_ok(),
                default_action: e
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.CurrentDefaultAction())
                    .is_ok_and(|a| !a.is_empty()),
            }
        }
    }
}

fn runtime_hash(e: &IUIAutomationElement) -> u32 {
    // SAFETY: the array is ours to read and destroy; runtime ids are i32 arrays.
    unsafe {
        let Ok(array) = e.GetRuntimeId() else { return 0 };
        let mut hash = DefaultHasher::new();
        if let (Ok(lo), Ok(hi)) = (SafeArrayGetLBound(array, 1), SafeArrayGetUBound(array, 1)) {
            let mut data = std::ptr::null_mut();
            if hi >= lo && SafeArrayAccessData(array, &mut data).is_ok() {
                std::slice::from_raw_parts(data as *const i32, (hi - lo + 1) as usize).hash(&mut hash);
                let _ = SafeArrayUnaccessData(array);
            }
        }
        let _ = SafeArrayDestroy(array);
        hash.finish() as u32
    }
}

unsafe extern "system" fn child_pid(h: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the set `hosted` passes in, alive for the whole call.
    let pids = unsafe { &mut *(lparam.0 as *mut HashSet<u32>) };
    pids.insert(probe::pid_of(h));
    true.into()
}

fn hosted(windows: &[HWND], target: TargetBinding) -> HashSet<u32> {
    let mut pids = HashSet::new();
    for &h in windows {
        // SAFETY: the callback only runs during the call.
        let _ = unsafe { EnumChildWindows(Some(h), Some(child_pid), LPARAM(&raw mut pids as isize)) };
    }
    pids.remove(&target.pid);
    if !pids.is_empty() {
        let parents = parents();
        pids.retain(|&p| {
            uia::descends_from(p, target.pid, &parents) && probe::start_time(p).is_some_and(|t| t >= target.start_time)
        });
    }
    pids
}

pub(crate) fn parents() -> HashMap<u32, u32> {
    let mut out = HashMap::new();
    // SAFETY: a snapshot we close; the entry's size is set as the API asks.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more.is_ok() {
            out.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            more = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    out
}

fn settled(done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + SETTLE;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn current_value(e: &IUIAutomationElement) -> Option<String> {
    // SAFETY: ValuePattern on a live element; callers never pass a password field.
    unsafe {
        let p = e
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .ok()?;
        p.CurrentValue().ok().map(|v| v.to_string())
    }
}

fn toggle_state(e: &IUIAutomationElement) -> Option<i32> {
    // SAFETY: TogglePattern on a live element.
    unsafe {
        let p = e
            .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            .ok()?;
        p.CurrentToggleState().ok().map(|s| s.0)
    }
}

static PASSWORD_BOXES: Mutex<Vec<[f64; 4]>> = Mutex::new(Vec::new());

pub(super) fn password_boxes() -> Vec<[f64; 4]> {
    PASSWORD_BOXES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn map_rects(e: &mut UiaElement, region: [f64; 4], frame: [u32; 2]) {
    let r = e.rect;
    e.rect = uia::frame_rect([r[0] as f64, r[1] as f64, r[2] as f64, r[3] as f64], region, frame);
    for c in &mut e.children {
        map_rects(c, region, frame);
    }
}

impl Accessibility for WinAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.store.clear();
        self.last.clear();
        if probe::start_time(target.pid) != Some(target.start_time) {
            return Err("uia: the target app exited".into());
        }
        if self.is_stalled(target.pid) {
            return Err(NOT_ANSWERING.into());
        }
        let windows = probe::windows();
        let mut mine = Vec::new();
        let front_first = winlist::paint_order(&windows, target).into_iter().rev().collect();
        for (hwnd, _) in winlist::uncovered(front_first, &|h| probe::is_opaque(probe::hwnd(h))) {
            let (pid, root) = probe::owner_of(probe::hwnd(hwnd));
            if pid == target.pid {
                mine.push(probe::hwnd(root));
            }
        }
        // SAFETY: reads which window has the focus.
        let (pid, root) = probe::owner_of(unsafe { GetForegroundWindow() });
        if pid == target.pid && !mine.contains(&probe::hwnd(root)) {
            mine.push(probe::hwnd(root));
        }
        // SAFETY: a state read on a window handle.
        let enabled = |h: &HWND| unsafe { IsWindowEnabled(*h) }.as_bool();
        if mine.iter().any(enabled) {
            mine.retain(enabled);
        }
        let hosted = hosted(&mine, target);
        let mut seen = HashSet::new();
        let mut passwords = Vec::new();
        let deadline = Instant::now() + WALK_BUDGET;
        for h in mine {
            let start = Instant::now();
            // SAFETY: a window of the target, checked just above.
            let root = unsafe { self.uia.ElementFromHandleBuildCache(h, &self.cache) };
            if self.note_stall(target.pid, start) {
                return Err(NOT_ANSWERING.into());
            }
            let Ok(root) = root else {
                continue;
            };
            let id = runtime_hash(&root);
            if id != 0 && seen.contains(&id) {
                continue;
            }
            let mut e = self.walk(root, &hosted, target.pid, &mut seen, deadline);
            uia::password_rects(&e, &mut passwords);
            map_rects(&mut e, region, frame);
            self.last.push(e);
            if self.is_stalled(target.pid) {
                self.last.clear();
                return Err(NOT_ANSWERING.into());
            }
        }
        *PASSWORD_BOXES.lock().unwrap_or_else(|e| e.into_inner()) = passwords;
        self.last = uia::modal_only(std::mem::take(&mut self.last));
        let start = probe::memo_start_time();
        Ok(self.last.iter().map(|e| uia::to_ax(e, &start)).collect())
    }

    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        let (found, live) = self.live(target, element).ok_or("stale_target")?;
        let mut e = found;
        e.patterns = Self::patterns(&live);
        let current = if matches!(action, AxAction::Insert(_)) && !e.is_password {
            // SAFETY: ValuePattern on a live, non-password element of the target.
            unsafe {
                let p = live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok();
                if let Some(p) = &p
                    && p.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(true)
                {
                    return Err("bad_command: the field is read-only".into());
                }
                p.and_then(|p| p.CurrentValue().ok()).map(|v| v.to_string())
            }
        } else {
            None
        };
        let act = uia::plan_act(&e, action, current.as_deref())?;
        let was = toggle_state(&live);
        // SAFETY: pattern calls on a live element of the bound target.
        unsafe {
            match &act {
                UiaAct::Invoke if notify_clicked(&live) => Ok(()),
                UiaAct::Invoke => live
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .and_then(|p| p.Invoke()),
                UiaAct::Toggle => live
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .and_then(|p| p.Toggle()),
                UiaAct::Select => live
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .and_then(|p| p.Select()),
                UiaAct::Expand => live
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .and_then(|p| p.Expand()),
                UiaAct::DefaultAction => live
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.DoDefaultAction()),
                UiaAct::Focus => live.SetFocus(),
                UiaAct::FocusSelect => live.SetFocus().and_then(|()| {
                    live.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)?
                        .Select()
                }),
                UiaAct::SetValue(v) if replace_edit_text(&live, v) => Ok(()),
                UiaAct::SetValue(v) => live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.SetValue(&BSTR::from(v.as_str()))),
            }
        }
        .map_err(err("act"))?;
        match &act {
            UiaAct::SetValue(v) => {
                let before = current.as_deref().unwrap_or_default();
                if !settled(|| current_value(&live).is_some_and(|now| uia::applied(before, v, &now))) {
                    return Err(NEEDS_INPUT.into());
                }
            }
            UiaAct::Toggle if !settled(|| toggle_state(&live) != was) => {
                return Err("not_applied: the control did not change".into());
            }
            _ => {}
        }
        Ok(act.via())
    }

    fn foreground(&mut self) -> Option<TargetBinding> {
        // SAFETY: reads which window has the focus.
        let h = unsafe { GetForegroundWindow() };
        if h.is_invalid() {
            return None;
        }
        let (pid, _) = probe::owner_of(h);
        if pid == std::process::id() {
            return None;
        }
        probe::start_time(pid).map(|start_time| TargetBinding { pid, start_time })
    }

    fn focused(&mut self, target: TargetBinding) -> Option<AxFocus> {
        if self.is_stalled(target.pid) {
            return None;
        }
        // SAFETY: reads on elements from this thread's UIA client.
        unsafe {
            let start = Instant::now();
            let e = self.uia.GetFocusedElementBuildCache(&self.cache).ok();
            let own = HashSet::new();
            let it = e.as_ref().map(|e| Self::read(e, &own, target.pid));
            if self.note_stall(target.pid, start) {
                return None;
            }
            let (e, it) = (e?, it?);
            if it.process_id != target.pid {
                return None;
            }
            let name = |e: &UiaElement| {
                [&e.name, &e.help_text]
                    .into_iter()
                    .find(|n| !n.trim().is_empty())
                    .cloned()
            };
            let mut title = if it.is_password { Some(String::new()) } else { name(&it) };
            let mut context = None;
            let up = self.uia.ControlViewWalker().ok()?;
            let mut at = e;
            for _ in 0..MAX_DEPTH {
                let start = Instant::now();
                let parent = up.GetParentElementBuildCache(&at, &self.cache);
                if self.note_stall(target.pid, start) {
                    return None;
                }
                let Ok(parent) = parent else {
                    break;
                };
                let p = Self::read(&parent, &own, target.pid);
                if p.process_id != target.pid {
                    break;
                }
                title = title.or_else(|| name(&p));
                if p.dialog {
                    context = self.dialog_text(&parent, &p.name);
                    break;
                }
                at = parent;
            }
            Some(AxFocus {
                role: uia::role(it.control_type).to_string(),
                title: title.unwrap_or_default(),
                context,
                after_cmd: None,
            })
        }
    }

    fn read_value(&mut self, target: TargetBinding, element: &AxElement) -> Option<String> {
        let (found, mut live) = self.live(target, element)?;
        // SAFETY: pattern calls on live elements of the bound target.
        unsafe {
            if let Some((row, col)) = found.cell
                && let Ok(item) = live.GetCurrentPatternAs::<IUIAutomationGridItemPattern>(UIA_GridItemPatternId)
                && let Ok(grid) = item.CurrentContainingGrid()
                && let Ok(grid) = grid.GetCurrentPatternAs::<IUIAutomationGridPattern>(UIA_GridPatternId)
                && let Ok(cell) = grid.GetItem(row, col)
            {
                live = cell;
            }
            if found.is_password || !live.CurrentIsPassword().is_ok_and(|b| !b.as_bool()) {
                return None;
            }
            current_value(&live).or_else(|| {
                let text = live
                    .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                    .ok()?;
                text.DocumentRange().ok()?.GetText(100_000).ok().map(|t| t.to_string())
            })
        }
    }
}
