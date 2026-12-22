#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use opendive_client_core::backend::Input;
use opendive_client_core::lines;
use opendive_client_core::plan::{self, Mapping};
use opendive_client_core::privacy::TargetBinding;
use opendive_client_core::protocol::Mode;
use opendive_windows::win::{self, input::WinInput, probe};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetDlgItem, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};
use windows::core::w;

const NAME: i32 = 1;
const BUTTON: i32 = 3;

fn desktop() -> Option<MutexGuard<'static, ()>> {
    static TURN: Mutex<()> = Mutex::new(());
    if std::env::var("OPENDIVE_E2E_INPUT").as_deref() != Ok("1") {
        eprintln!("skipped: set OPENDIVE_E2E_INPUT=1 on a Windows desktop you can give to the test");
        return None;
    }
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    win::init().unwrap();
    Some(turn)
}

struct Fixture {
    child: Child,
    out: Receiver<String>,
    hwnd: HWND,
    target: TargetBinding,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Fixture {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_opendive-fixture"))
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the fixture");
        let (tx, out) = channel();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let ready = out.recv_timeout(Duration::from_secs(10)).expect("fixture ready");
        assert!(ready.starts_with("ready "), "{ready}");
        let pid = child.id();
        let target = TargetBinding {
            pid,
            start_time: probe::start_time(pid).expect("fixture start time"),
        };
        let mut hwnd = HWND::default();
        loop {
            // SAFETY: plain window enumeration by class name.
            hwnd = unsafe { FindWindowExW(None, Some(hwnd), w!("OpenDiveFixture"), None) }.expect("fixture window");
            if pid_of(hwnd) == pid {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        Self {
            child,
            out,
            hwnd,
            target,
        }
    }

    fn focus(&self) {
        let _ = win::open::bring_to_front(self.target);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.in_front() {
            assert!(
                Instant::now() < deadline,
                "Windows kept the fixture out of the front; nothing sent. Run from a focused terminal."
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn in_front(&self) -> bool {
        // SAFETY: a plain query.
        pid_of(unsafe { GetForegroundWindow() }) == self.target.pid
    }

    fn rect(&self, control: i32) -> RECT {
        let mut r = RECT::default();
        // SAFETY: a control of the fixture's own window.
        unsafe {
            let h = GetDlgItem(Some(self.hwnd), control).expect("fixture control");
            GetWindowRect(h, &mut r).expect("control rect");
        }
        r
    }

    fn center(&self, control: i32) -> (i32, i32) {
        let r = self.rect(control);
        ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
    }

    fn resize_or_move(&self, x: i32, y: i32, size: Option<(i32, i32)>) {
        let (w, h) = size.unwrap_or_default();
        let keep = if size.is_some() { SWP_NOMOVE } else { SWP_NOSIZE };
        // SAFETY: the fixture's own window, never activated by this.
        unsafe {
            SetWindowPos(self.hwnd, None, x, y, w, h, keep | SWP_NOZORDER | SWP_NOACTIVATE).expect("move fixture");
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    fn pressed(&self) -> String {
        self.out.recv_timeout(Duration::from_secs(5)).expect("button press")
    }
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: valid out pointer.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

fn post(
    input: &mut WinInput,
    front: &Fixture,
    line: &str,
    mode: Mode,
    target: Option<TargetBinding>,
) -> Result<&'static str, String> {
    let map = Mapping {
        region: [0.0, 0.0, 8000.0, 8000.0],
        frame: [8000, 8000],
    };
    let events = plan::plan(&lines::parse(line).unwrap(), &map).unwrap();
    assert!(front.in_front(), "another app is in front; nothing sent");
    let out = input.post(&events, mode, target);
    std::thread::sleep(Duration::from_millis(150));
    out
}

fn drive(input: &mut WinInput, fx: &Fixture, line: &str) {
    post(input, fx, line, Mode::Drive, Some(fx.target)).unwrap_or_else(|e| panic!("{line}: {e}"));
}

fn click(fx: &Fixture, control: i32) -> String {
    let (x, y) = fx.center(control);
    format!("click {x} {y}")
}

#[test]
fn clicks_and_long_unicode_text_arrive_whole() {
    let Some(_turn) = desktop() else { return };
    let fx = Fixture::start();
    fx.focus();
    let mut input = WinInput::default();
    let text = format!("é😀 {} end", "abcdefghij".repeat(8));
    drive(&mut input, &fx, &click(&fx, NAME));
    drive(&mut input, &fx, &format!("type \"{text}\""));
    drive(&mut input, &fx, &click(&fx, BUTTON));
    assert_eq!(fx.pressed(), format!("pressed name={text}"));
}

#[test]
fn a_drag_selects_the_text_it_passes_over() {
    let Some(_turn) = desktop() else { return };
    let fx = Fixture::start();
    fx.focus();
    let mut input = WinInput::default();
    drive(&mut input, &fx, &click(&fx, NAME));
    drive(&mut input, &fx, "type \"abc\"");
    let r = fx.rect(NAME);
    let y = (r.top + r.bottom) / 2;
    drive(
        &mut input,
        &fx,
        &format!("drag {} {y} {} {y}", r.left + 2, r.right - 10),
    );
    drive(&mut input, &fx, "type \"x\"");
    drive(&mut input, &fx, &click(&fx, BUTTON));
    assert_eq!(fx.pressed(), "pressed name=x", "the drag selected abc");
}

#[test]
fn a_moved_window_is_followed_and_a_resized_one_refused() {
    let Some(_turn) = desktop() else { return };
    let fx = Fixture::start();
    fx.focus();
    let mut input = WinInput::default();
    let (x, y) = fx.center(BUTTON);
    input.note_frame(1);
    fx.resize_or_move(180, 170, None);
    let (nx, ny) = input.locate(1, x as f64, y as f64).unwrap();
    assert_eq!((nx as i32, ny as i32), fx.center(BUTTON));
    drive(&mut input, &fx, &format!("click {} {}", nx as i32, ny as i32));
    assert_eq!(fx.pressed(), "pressed name=");
    fx.resize_or_move(0, 0, Some((500, 260)));
    let err = input.locate(1, x as f64, y as f64).unwrap_err();
    assert!(err.starts_with("stale_target"), "{err}");
}

#[test]
fn keys_are_refused_when_another_app_came_to_the_front() {
    let Some(_turn) = desktop() else { return };
    let a = Fixture::start();
    let b = Fixture::start();
    let mut input = WinInput::default();
    a.focus();
    input.note_frame(1);
    b.focus();
    let err = post(&mut input, &b, "type \"leak\"", Mode::Drive, None).unwrap_err();
    assert!(err.contains("came to the front"), "{err}");
    input.note_frame(2);
    post(&mut input, &b, &click(&b, BUTTON), Mode::Drive, None).unwrap();
    assert_eq!(b.pressed(), "pressed name=", "nothing was typed");
}

#[test]
fn a_covered_app_is_refused_in_drive_and_reached_in_background() {
    let Some(_turn) = desktop() else { return };
    let under = Fixture::start();
    let over = Fixture::start();
    over.focus();
    let mut input = WinInput::default();
    drive(&mut input, &over, &click(&over, NAME));
    let target = Some(under.target);
    let button = click(&under, BUTTON);
    let err = post(&mut input, &over, &button, Mode::Drive, target).unwrap_err();
    assert!(err.starts_with("off_target_window"), "{err}");
    for line in [click(&under, NAME), "type \"posted\"".into(), button] {
        let via = post(&mut input, &over, &line, Mode::Background, target).unwrap();
        assert_eq!(via, "pid-events-unverified", "{line}");
    }
    assert_eq!(under.pressed(), "pressed name=posted");
    assert!(over.out.try_recv().is_err(), "the cover got nothing");
}

#[test]
fn a_covered_app_brought_forward_by_the_agent_takes_input() {
    let Some(_turn) = desktop() else { return };
    let under = Fixture::start();
    let over = Fixture::start();
    over.focus();
    let mut input = WinInput::default();
    input.note_frame(1);
    input.bring_to_front(under.target).unwrap();
    assert!(under.in_front());
    input.check_front(1).expect("raising it was the agent's own act");
    drive(&mut input, &under, &click(&under, NAME));
    drive(&mut input, &under, "type \"raised\"");
    drive(&mut input, &under, &click(&under, BUTTON));
    assert_eq!(under.pressed(), "pressed name=raised");
    assert!(over.out.try_recv().is_err(), "the cover got nothing");
}
