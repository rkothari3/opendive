#![cfg(windows)]

use std::sync::mpsc;
use std::time::{Duration, Instant};

use opendive_client_core::backend::Capture;
use opendive_client_core::privacy::{CapturePlan, TargetBinding};
use opendive_windows::frame::Bgra;
use opendive_windows::win::{self, capture::WinCapture, jpeg::Jpeg, probe};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetForegroundWindow, GetMessageW, MSG, SW_SHOWNOACTIVATE, SetWindowTextW,
    ShowWindow, WINDOW_STYLE, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_POPUP, WindowFromPoint,
};
use windows::core::{HSTRING, w};

const RECT: [i32; 4] = [140, 140, 960, 540];
const SS_NOTIFY: u32 = 0x100;

fn window() -> HWND {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: a system-class window on this thread, pumped below.
        unsafe {
            let h = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("start"),
                WS_POPUP | WINDOW_STYLE(SS_NOTIFY),
                RECT[0],
                RECT[1],
                RECT[2],
                RECT[3],
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            tx.send(h.0 as isize).unwrap();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
        }
    });
    probe::hwnd(rx.recv().unwrap())
}

fn set_text(h: HWND, text: &str) {
    // SAFETY: our own window, its thread is pumping.
    unsafe { SetWindowTextW(h, &HSTRING::from(text)) }.unwrap();
}

fn monitor(h: HWND, region: [f64; 4]) {
    let full = CapturePlan {
        region,
        keep: None,
        windows: None,
    };
    let mut screen = WinCapture::new(None).unwrap();
    let before = screen.grab(1, &full).unwrap().jpeg;
    set_text(h, "full screen");
    std::thread::sleep(Duration::from_secs(1));
    let t = Instant::now();
    let after = screen.grab(1, &full).unwrap();
    eprintln!("grab monitor changed: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    assert_ne!(after.jpeg, before, "stale monitor frame");
    let t = Instant::now();
    screen.grab(1, &full).unwrap();
    eprintln!("grab monitor unchanged: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);

    screen.exclude(std::env::current_exe().unwrap().to_str().unwrap());
    let black = Jpeg::new()
        .unwrap()
        .encode(&Bgra::black(after.width, after.height))
        .unwrap();
    assert_eq!(screen.grab(1, &full).unwrap().jpeg, black, "excluded app is visible");
}

#[test]
fn sees_the_new_text_and_takes_no_focus() {
    if std::env::var("OPENDIVE_WINDOWS_E2E").as_deref() != Ok("1") {
        eprintln!("skipped: set OPENDIVE_WINDOWS_E2E=1");
        return;
    }
    win::init().unwrap();
    let h = window();
    std::thread::sleep(Duration::from_millis(500));
    // SAFETY: a read-only query.
    assert_ne!(unsafe { GetForegroundWindow() }, h, "the fixture window took focus");

    let pid = std::process::id();
    let me = TargetBinding {
        pid,
        start_time: probe::start_time(pid).unwrap(),
    };
    let region = RECT.map(f64::from);
    let plan = CapturePlan {
        region,
        keep: Some(vec![region]),
        windows: Some(1),
    };
    let mut cap = WinCapture::new(Some(me)).unwrap();
    let grab = |cap: &mut WinCapture, label: &str| {
        let t = Instant::now();
        let f = cap.grab(1, &plan).unwrap();
        eprintln!("grab {label}: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        f.jpeg
    };
    grab(&mut cap, "first");
    let start = grab(&mut cap, "unchanged");
    assert_eq!(grab(&mut cap, "unchanged"), start);

    for text in ["one", "two", "three", "four", "final"] {
        set_text(h, text);
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(2));
    let seen = grab(&mut cap, "changed");
    assert_ne!(seen, start, "stale frame");
    let fresh = WinCapture::new(Some(me)).unwrap().grab(1, &plan).unwrap();
    assert_eq!(seen, fresh.jpeg, "not the newest text");

    let exe = std::env::current_exe().unwrap();
    let exe = exe.to_str().unwrap();
    assert!(!cap.excluded(pid));
    cap.exclude(exe);
    assert!(cap.excluded(pid));
    assert!(cap.grab(1, &plan).is_err(), "Private mode showed an excluded app");

    let middle = POINT {
        x: RECT[0] + RECT[2] / 2,
        y: RECT[1] + RECT[3] / 2,
    };
    // SAFETY: a read-only hit test.
    if unsafe { WindowFromPoint(middle) } == h {
        monitor(h, region);
    } else {
        eprintln!("SKIPPED monitor capture: another window covers the fixture");
    }

    let big = Bgra::black(1920, 1080);
    let jpeg = Jpeg::new().unwrap();
    let t = Instant::now();
    jpeg.encode(&big).unwrap();
    eprintln!("encode 1920x1080: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
}
