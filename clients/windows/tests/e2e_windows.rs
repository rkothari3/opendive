#![cfg(windows)]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use opendive_client_core::backend::{Accessibility, AxAction, Backends, Capture, Frame, NEEDS_INPUT};
use opendive_client_core::privacy::{self, AxNode, CapturePlan, CaptureScope, TargetBinding, WindowInfo};
use opendive_client_core::protocol::{AxElement, BrainEvent, DisplayInfo, Mode};
use opendive_client_core::safety::{Decision, InputArbiter};
use opendive_client_core::transport::WsTransport;
use opendive_client_core::{Client, ClientConfig};
use opendive_windows::CLIENT_NAME;
use opendive_windows::frame::Bgra;
use opendive_windows::win::{self, jpeg::Jpeg};

const SECRET: &str = "fixture-secret-7f3a";

fn enabled() -> bool {
    if std::env::var("OPENDIVE_WINDOWS_E2E").as_deref() != Ok("1") {
        eprintln!("skipped: set OPENDIVE_WINDOWS_E2E=1 on a Windows desktop you can give to the test");
        return false;
    }
    true
}

fn input_enabled() -> bool {
    if std::env::var("OPENDIVE_E2E_INPUT").as_deref() != Ok("1") {
        eprintln!("skipped: set OPENDIVE_E2E_INPUT=1 to let the test take the focus and send input");
        return false;
    }
    enabled()
}

fn foreground_pid() -> u32 {
    // SAFETY: reads which window has the focus.
    win::probe::pid_of(unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() })
}

fn assert_focused(fx: &Fixture) {
    assert_eq!(
        foreground_pid(),
        fx.pid,
        "the fixture does not have the focus: nothing sent"
    );
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn lines(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn brain(script: &PathBuf) -> Option<(Proc, String)> {
    let Ok(python) = std::env::var("OPENDIVE_PYTHON") else {
        eprintln!("skipped: set OPENDIVE_PYTHON to a Python with the brain installed");
        return None;
    };
    let root = repo();
    let data = root.join(".scratch").join("fake-brain-windows");
    std::fs::create_dir_all(&data).unwrap();
    let mut child = Command::new(python)
        .arg(root.join("clients").join("scripts").join("fake_brain.py"))
        .args(["--provider", "fake:scripted", "--data-dir"])
        .arg(&data)
        .current_dir(&root)
        .env("OPENDIVE_FAKE_SCRIPT_FILE", script)
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("GEMINI_API_KEY")
        .env_remove("OPENROUTER_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start the fake brain");
    let rx = lines(&mut child);
    let line = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("fake brain printed no port");
    let port = line
        .trim()
        .strip_prefix("PORT ")
        .unwrap_or_else(|| panic!("fake brain said {line:?}"))
        .to_string();
    Some((Proc(child), format!("ws://127.0.0.1:{port}/v1/session")))
}

struct Fixture {
    _proc: Proc,
    pid: u32,
    out: Receiver<String>,
}

fn fixture(flags: &[&str]) -> Fixture {
    let mut child = Command::new(env!("CARGO_BIN_EXE_opendive-fixture"))
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the fixture");
    let out = lines(&mut child);
    let ready = out.recv_timeout(Duration::from_secs(10)).expect("fixture not ready");
    let pid = ready
        .strip_prefix("ready pid=")
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("{ready:?}"));
    Fixture {
        _proc: Proc(child),
        pid,
        out,
    }
}

fn bind(fx: &Fixture) -> TargetBinding {
    TargetBinding {
        pid: fx.pid,
        start_time: win::probe::start_time(fx.pid).expect("the fixture is running"),
    }
}

fn region_of(b: &Backends, target: TargetBinding) -> ([f64; 4], [u32; 2]) {
    let scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "opendive-fixture".into(),
    };
    let bounds = b.capture.display_bounds(1).unwrap();
    let region = privacy::plan_capture(&scope, bounds, &b.capture.windows())
        .expect("the fixture has a window")
        .region;
    (region, [region[2] as u32, region[3] as u32])
}

fn elements(b: &mut Backends, target: TargetBinding) -> Vec<AxElement> {
    let (region, frame) = region_of(b, target);
    let start = Instant::now();
    let tree = b.ax.tree(target, region, frame).unwrap();
    let took = start.elapsed();
    let (table, _) = privacy::element_table(&tree, target, frame);
    eprintln!("walk: {} elements in {took:?}", table.len());
    assert!(!format!("{table:?}").contains(SECRET));
    table
}

fn named(table: &[AxElement], role: &str, title: &str) -> AxElement {
    table
        .iter()
        .find(|e| e.role == role && e.title.as_deref() == Some(title))
        .unwrap_or_else(|| panic!("no {role} {title:?} in {table:?}"))
        .clone()
}

#[test]
fn a_password_box_is_black_in_frames() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let fx = fixture(&[]);
    let target = bind(&fx);
    let mut b = win::backends(Some(target)).unwrap();
    let (region, _) = region_of(&b, target);
    let button = named(&elements(&mut b, target), "button", "Press me");
    let at = |dy: f64| {
        [
            region[0] + button.x as f64 + 4.0,
            region[1] + button.y as f64 + dy,
            120.0,
            16.0,
        ]
    };
    let mut shot = |region| {
        let plan = CapturePlan {
            region,
            keep: Some(vec![region]),
            windows: None,
        };
        b.capture.grab(1, &plan).unwrap().jpeg
    };
    let black = Jpeg::new().unwrap().encode(&Bgra::black(120, 16)).unwrap();
    assert_eq!(shot(at(-54.0)), black, "the password box is visible");
    assert_ne!(shot(at(4.0)), black, "only the password box is black");
}

#[test]
fn writes_are_read_back_and_look_alike_rows_are_told_apart() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let fx = fixture(&["--extra"]);
    let target = bind(&fx);
    let mut b = win::backends(Some(target)).unwrap();
    let table = elements(&mut b, target);
    let insert = AxAction::Insert("abc".into());

    let name = named(&table, "field", "Name");
    assert_eq!(b.ax.act(target, &name, &insert), Ok("ax-value"));
    assert_eq!(b.ax.read_value(target, &name).as_deref(), Some("abc"));

    let stuck = named(&table, "field", "Stuck");
    assert_eq!(b.ax.act(target, &stuck, &insert), Err(NEEDS_INPUT.to_string()));
    let combo = named(&table, "combobox", "Colour");
    assert_eq!(b.ax.act(target, &combo, &insert), Err(NEEDS_INPUT.to_string()));

    let ignores = named(&table, "checkbox", "Ignores clicks");
    let err = b.ax.act(target, &ignores, &AxAction::Press).unwrap_err();
    assert!(err.starts_with("not_applied"), "{err}");
    let remember = named(&table, "checkbox", "Remember me");
    assert_eq!(b.ax.act(target, &remember, &AxAction::Press), Ok("ax-press"));

    let row = named(&table, "row", "Delete");
    let scroll = named(&table, "button", "Scroll");
    assert_eq!(b.ax.act(target, &scroll, &AxAction::Press), Ok("ax-press"));
    std::thread::sleep(Duration::from_millis(300));
    let now = named(&elements(&mut b, target), "row", "Delete");
    assert_eq!((now.x, now.y), (row.x, row.y), "a row in the same spot");
    assert_ne!(now.id, row.id, "but not the same row");
    assert_eq!(
        b.ax.act(target, &row, &AxAction::Press),
        Err("stale_target".to_string())
    );
    if std::env::var("OPENDIVE_E2E_INPUT").is_err() {
        assert_ne!(foreground_pid(), fx.pid, "none of this took the focus");
    }
}

#[test]
fn a_modal_dialog_hides_the_window_behind_it() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let fx = fixture(&["--modal"]);
    let target = bind(&fx);
    let mut b = win::backends(Some(target)).unwrap();
    let table = elements(&mut b, target);
    named(&table, "button", "Yes");
    assert!(
        table
            .iter()
            .all(|e| e.role != "field" && e.title.as_deref() != Some("Press me")),
        "{table:?}"
    );
    assert_ne!(foreground_pid(), fx.pid, "the dialog did not take the focus");
}

struct RecordingAx {
    inner: Box<dyn Accessibility>,
    trees: Rc<RefCell<Vec<Vec<AxNode>>>>,
    reads: Rc<RefCell<Vec<TargetBinding>>>,
}

impl Accessibility for RecordingAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.reads.borrow_mut().push(target);
        let t = self.inner.tree(target, region, frame)?;
        self.trees.borrow_mut().push(t.clone());
        Ok(t)
    }
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        self.inner.act(target, element, action)
    }
}

type FrameRecord = (Option<TargetBinding>, u32, u32);

struct RecordingCapture {
    inner: Box<dyn Capture>,
    frames: Rc<RefCell<Vec<FrameRecord>>>,
}

impl Capture for RecordingCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        self.inner.displays()
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.inner.display_bounds(display)
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.inner.windows()
    }
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let f = self.inner.grab(display, plan)?;
        assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8], "a JPEG");
        self.frames.borrow_mut().push((f.owner, f.width, f.height));
        Ok(f)
    }
}

fn values(nodes: &[AxNode], out: &mut Vec<String>) {
    for n in nodes {
        out.extend(n.value.clone());
        out.extend(n.title.clone());
        out.extend(n.label.clone());
        values(&n.children, out);
    }
}

#[test]
fn private_background_session_types_and_presses_through_ui_automation() {
    if !enabled() {
        return;
    }
    let script = repo().join(".scratch").join("windows-e2e-script.txt");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, "done \"nothing yet\"\n").unwrap();
    let Some((_brain, url)) = brain(&script) else { return };
    win::init().unwrap();
    let fx = fixture(&[]);
    let target = bind(&fx);

    let mut b = win::backends(Some(target)).unwrap();
    let trees = Rc::new(RefCell::new(Vec::new()));
    let reads = Rc::new(RefCell::new(Vec::new()));
    let frames = Rc::new(RefCell::new(Vec::new()));
    b.ax = Box::new(RecordingAx {
        inner: b.ax,
        trees: trees.clone(),
        reads: reads.clone(),
    });
    b.capture = Box::new(RecordingCapture {
        inner: b.capture,
        frames: frames.clone(),
    });

    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "opendive-fixture".into(),
    };
    assert_eq!(cfg.platform.as_deref(), Some("windows"));
    let t = WsTransport::connect(&url, Duration::from_secs(5)).unwrap();
    let mut c = Client::new(cfg, t, b);
    c.start(Duration::from_secs(10)).unwrap();
    assert!(c.capture_once().unwrap(), "first Private-mode frame: {:?}", c.log);

    let (owner, w, h) = *frames.borrow().last().unwrap();
    assert_eq!(owner, Some(target), "Private-mode frames come from the target only");
    let tree = trees.borrow().last().unwrap().clone();
    let (table, _) = privacy::element_table(&tree, target, [w, h]);
    let field = table
        .iter()
        .find(|e| e.role == "field")
        .unwrap_or_else(|| panic!("no field in {table:?}"));
    let button = table
        .iter()
        .find(|e| e.title.as_deref() == Some("Press me"))
        .unwrap_or_else(|| panic!("no button in {table:?}"));
    assert_eq!(
        table.iter().filter(|e| e.role == "field").count(),
        1,
        "the password field is never listed: {table:?}"
    );
    std::fs::write(
        &script,
        format!(
            "type #{} \"hello from opendive\"\npress #{}\ndone \"typed and pressed\"\n",
            field.n.unwrap(),
            button.n.unwrap()
        ),
    )
    .unwrap();

    c.send_text("fill in the name and press the button").unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut last = Instant::now();
    loop {
        assert!(
            Instant::now() < deadline,
            "task did not finish: {:?} {:?}",
            c.results,
            c.log
        );
        if let Some(BrainEvent::TaskUpdated(t)) = c.pump(Duration::from_millis(100)).unwrap()
            && t.state == "done"
        {
            break;
        }
        if last.elapsed() > Duration::from_millis(500) {
            c.capture_once().unwrap();
            last = Instant::now();
        }
    }
    let via: Vec<String> = c
        .results
        .iter()
        .map(|r| r.observed.as_ref().map(|o| o["via"].to_string()).unwrap_or_default())
        .collect();
    assert!(c.results.iter().all(|r| r.ok), "{:?}", c.results);
    assert!(via.iter().any(|v| v.contains("ax-value")), "{via:?}");
    assert!(via.iter().any(|v| v.contains("ax-press")), "{via:?}");
    let pressed = fx
        .out
        .recv_timeout(Duration::from_secs(5))
        .expect("the fixture saw no press");
    assert_eq!(pressed, "pressed name=hello from opendive");

    let mut seen = Vec::new();
    for t in trees.borrow().iter() {
        values(t, &mut seen);
    }
    assert!(
        !seen.iter().any(|v| v.contains(SECRET)),
        "the password field was read: {seen:?}"
    );
    assert!(reads.borrow().iter().all(|r| *r == target));
    assert!(frames.borrow().iter().all(|(o, _, _)| *o == Some(target)));
    assert_ne!(foreground_pid(), fx.pid, "background mode never takes the focus");
}

#[test]
fn full_screen_capture_sends_the_primary_display() {
    if !enabled() {
        return;
    }
    eprintln!("capture e2e: backends");
    win::init().unwrap();
    let mut b = win::backends(None).unwrap();
    let bounds = b.capture.display_bounds(1).unwrap();
    eprintln!("capture e2e: display 1 is {bounds:?}, grabbing");
    let plan = privacy::plan_capture(&CaptureScope::FullScreen { display: 1 }, bounds, &[]).unwrap();
    let f = b.capture.grab(1, &plan).unwrap();
    eprintln!("capture e2e: frame {}x{}", f.width, f.height);
    assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8]);
    assert_eq!(f.owner, None);
    assert!(f.width as f64 <= bounds[2] && f.width <= 1920 && f.height > 0);
}

#[test]
fn the_hooks_see_the_users_escape_twice_and_ignore_the_agents() {
    if !input_enabled() {
        return;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
    };
    win::init().unwrap();
    let fx = fixture(&["--activate"]);
    let _ = win::open::bring_to_front(bind(&fx));
    let monitor = win::monitor::Monitor::start().unwrap();
    let esc = |extra: usize| {
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: extra,
                },
            },
        };
        let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
        assert_focused(&fx);
        // SAFETY: two initialized keyboard records.
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(50));
    };
    esc(opendive_windows::keys::EXTRA_INFO);
    esc(opendive_windows::keys::EXTRA_INFO);
    std::thread::sleep(Duration::from_millis(200));
    let mut a = InputArbiter::new();
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(!decisions.is_empty(), "the hooks saw nothing");
    assert!(decisions.iter().all(|d| *d == Decision::Ignore), "{decisions:?}");
    esc(0);
    esc(0);
    std::thread::sleep(Duration::from_millis(200));
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(decisions.contains(&Decision::KillAll), "{decisions:?}");
}

#[test]
fn drive_holds_are_tracked_released_and_kept_on_the_target() {
    if !input_enabled() {
        return;
    }
    use opendive_client_core::plan::PlannedEvent;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    win::init().unwrap();
    let fx = fixture(&["--activate"]);
    let _ = win::open::bring_to_front(bind(&fx));
    let target = bind(&fx);
    let mut b = win::backends(Some(target)).unwrap();
    // SAFETY: reads key state only.
    let lshift_down = || unsafe { GetAsyncKeyState(0xA0) } < 0;

    let hold = [PlannedEvent::KeyDown { key: "shift".into() }];
    assert_focused(&fx);
    assert_eq!(b.input.post(&hold, Mode::Drive, None).unwrap(), "hid-events");
    assert!(lshift_down());
    assert_eq!(b.input.held(), ["shift"]);
    assert!(
        b.input
            .post(&[PlannedEvent::Sleep { ms: 1 }], Mode::Drive, None)
            .is_ok(),
        "own hold is not the user's"
    );
    assert_eq!(b.input.release_all().unwrap(), ["shift"]);
    assert!(!lshift_down(), "shift is up again");
    assert!(b.input.held().is_empty());

    let away = [
        PlannedEvent::MouseMove { x: 5.0, y: 5.0 },
        PlannedEvent::MouseDown {
            button: opendive_client_core::lines::Button::Left,
        },
    ];
    assert!(
        b.input
            .post(&away, Mode::Drive, Some(target))
            .unwrap_err()
            .contains("off_target_window")
    );
    assert!(b.input.held().is_empty(), "nothing went down");
}
