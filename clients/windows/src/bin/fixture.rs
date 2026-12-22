#[cfg(not(windows))]
fn main() {
    eprintln!("opendive-fixture is a Win32 app; it runs on Windows only");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = app::run() {
        eprintln!("fixture: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod app {
    use std::io::Write;
    use std::sync::atomic::{AtomicIsize, Ordering};

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        BN_CLICKED, BS_AUTOCHECKBOX, BS_CHECKBOX, BS_PUSHBUTTON, CBS_DROPDOWN, CallWindowProcW, CreateWindowExW,
        DefWindowProcW, DispatchMessageW, ES_AUTOHSCROLL, ES_PASSWORD, GWLP_WNDPROC, GetDlgItem, GetMessageW,
        GetWindowTextW, HMENU, IDC_ARROW, KillTimer, LB_ADDSTRING, LB_GETTOPINDEX, LB_SETTOPINDEX,
        LBS_NOINTEGRALHEIGHT, LoadCursorW, MSG, PostQuitMessage, RegisterClassW, SW_SHOW, SW_SHOWNOACTIVATE,
        SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
        WINDOW_STYLE, WM_COMMAND, WM_DESTROY, WM_SETTEXT, WM_TIMER, WNDCLASSW, WNDPROC, WS_BORDER, WS_CAPTION,
        WS_CHILD, WS_EX_DLGMODALFRAME, WS_POPUP, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
    };
    use windows::core::{PCWSTR, w};

    pub const NAME_ID: i32 = 1;
    pub const PASSWORD_ID: i32 = 2;
    pub const BUTTON_ID: i32 = 3;
    const STUCK_ID: i32 = 4;
    const COMBO_ID: i32 = 5;
    const LIST_ID: i32 = 6;
    const SCROLL_ID: i32 = 7;
    pub const SECRET: &str = "fixture-secret-7f3a";
    const LIFETIME_MS: u32 = 120_000;

    fn text(hwnd: HWND, id: i32) -> String {
        // SAFETY: a child of our own window; the buffer outlives the call.
        unsafe {
            let Ok(child) = GetDlgItem(Some(hwnd), id) else {
                return String::new();
            };
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(child, &mut buf);
            String::from_utf16_lossy(&buf[..n.max(0) as usize])
        }
    }

    static EDIT_PROC: AtomicIsize = AtomicIsize::new(0);

    extern "system" fn stuck(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        const EM_REPLACESEL: u32 = 0xC2;
        if msg == WM_SETTEXT || msg == EM_REPLACESEL {
            return LRESULT(1);
        }
        // SAFETY: the edit class's own procedure, saved when this one replaced it.
        unsafe {
            let edit: WNDPROC = std::mem::transmute::<isize, WNDPROC>(EDIT_PROC.load(Ordering::Relaxed));
            CallWindowProcW(edit, hwnd, msg, wparam, lparam)
        }
    }

    extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_COMMAND
                if (wparam.0 & 0xFFFF) as i32 == BUTTON_ID && ((wparam.0 >> 16) & 0xFFFF) as u32 == BN_CLICKED =>
            {
                println!("pressed name={}", text(hwnd, NAME_ID));
                let _ = std::io::stdout().flush();
                LRESULT(0)
            }
            WM_COMMAND if (wparam.0 & 0xFFFF) as i32 == SCROLL_ID => {
                // SAFETY: messages to our own list box.
                unsafe {
                    if let Ok(list) = GetDlgItem(Some(hwnd), LIST_ID) {
                        let top = SendMessageW(list, LB_GETTOPINDEX, None, None).0;
                        SendMessageW(list, LB_SETTOPINDEX, Some(WPARAM(top as usize + 1)), None);
                    }
                }
                LRESULT(0)
            }
            WM_TIMER => {
                // SAFETY: our own window and timer.
                unsafe {
                    let _ = KillTimer(Some(hwnd), 1);
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: default handling for everything else.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn child(
        parent: HWND,
        class: PCWSTR,
        title: PCWSTR,
        style: u32,
        id: i32,
        rect: [i32; 4],
    ) -> windows::core::Result<HWND> {
        // SAFETY: a child window of our own top-level window.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                title,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                Some(parent),
                Some(HMENU(id as isize as *mut _)),
                None,
                None,
            )
        }
    }

    fn extra(hwnd: HWND) -> windows::core::Result<()> {
        let tab = WS_TABSTOP.0;
        child(hwnd, w!("STATIC"), w!("Stuck"), 0, 102, [12, 156, 80, 20])?;
        let edit = (WS_BORDER | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32;
        let ignores = child(hwnd, w!("EDIT"), w!(""), edit, STUCK_ID, [100, 152, 300, 26])?;
        // SAFETY: subclasses our own edit box on the thread that runs it.
        unsafe {
            let old = SetWindowLongPtrW(ignores, GWLP_WNDPROC, stuck as *const () as isize);
            EDIT_PROC.store(old, Ordering::Relaxed);
        }
        let manual = tab | BS_CHECKBOX as u32;
        child(hwnd, w!("BUTTON"), w!("Ignores clicks"), manual, 8, [100, 190, 140, 24])?;
        let auto = tab | BS_AUTOCHECKBOX as u32;
        child(hwnd, w!("BUTTON"), w!("Remember me"), auto, 9, [250, 190, 140, 24])?;
        child(hwnd, w!("STATIC"), w!("Colour"), 0, 103, [12, 226, 80, 20])?;
        let combo = tab | CBS_DROPDOWN as u32;
        child(hwnd, w!("COMBOBOX"), w!(""), combo, COMBO_ID, [100, 222, 200, 120])?;
        let rows = (WS_BORDER | WS_VSCROLL | WS_TABSTOP).0 | LBS_NOINTEGRALHEIGHT as u32;
        let list = child(hwnd, w!("LISTBOX"), w!(""), rows, LIST_ID, [100, 262, 200, 52])?;
        for _ in 0..10 {
            // SAFETY: a static string added to our own list box.
            unsafe { SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(w!("Delete").as_ptr() as isize))) };
        }
        child(hwnd, w!("BUTTON"), w!("Scroll"), tab, SCROLL_ID, [310, 262, 90, 30])?;
        Ok(())
    }

    pub fn run() -> windows::core::Result<()> {
        let flags: Vec<String> = std::env::args().skip(1).collect();
        let flag = |name: &str| flags.iter().any(|f| f == name);
        // SAFETY: a plain Win32 window on this thread with its message loop.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = w!("OpenDiveFixture");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("OpenDive Fixture"),
                WS_POPUP | WS_BORDER,
                120,
                120,
                440,
                if flag("--extra") { 340 } else { 200 },
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            child(hwnd, w!("STATIC"), w!("Name"), 0, 100, [12, 16, 80, 20])?;
            child(
                hwnd,
                w!("EDIT"),
                w!(""),
                (WS_BORDER | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32,
                NAME_ID,
                [100, 12, 300, 26],
            )?;
            child(hwnd, w!("STATIC"), w!("Password"), 0, 101, [12, 56, 80, 20])?;
            let secret: Vec<u16> = SECRET.encode_utf16().chain(Some(0)).collect();
            child(
                hwnd,
                w!("EDIT"),
                PCWSTR(secret.as_ptr()),
                (WS_BORDER | WS_TABSTOP).0 | (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
                PASSWORD_ID,
                [100, 52, 300, 26],
            )?;
            child(
                hwnd,
                w!("BUTTON"),
                w!("Press me"),
                WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
                BUTTON_ID,
                [100, 110, 140, 34],
            )?;
            if flag("--extra") {
                extra(hwnd)?;
            }
            if flag("--activate") {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            if flag("--modal") {
                let dialog = CreateWindowExW(
                    WS_EX_DLGMODALFRAME,
                    class,
                    w!("Confirm"),
                    WS_POPUP | WS_CAPTION,
                    180,
                    160,
                    260,
                    120,
                    Some(hwnd),
                    None,
                    Some(instance.into()),
                    None,
                )?;
                child(dialog, w!("BUTTON"), w!("Yes"), WS_TABSTOP.0, 10, [80, 30, 90, 30])?;
                let _ = ShowWindow(dialog, SW_SHOWNOACTIVATE);
                let _ = EnableWindow(hwnd, false);
            }
            SetTimer(Some(hwnd), 1, LIFETIME_MS, None);
            println!("ready pid={}", std::process::id());
            let _ = std::io::stdout().flush();
            let mut msg = MSG::default();
            while opendive_windows::hooks::pumped(GetMessageW(&mut msg, None, 0, 0).0)
                == opendive_windows::hooks::Pumped::Message
            {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }
}
