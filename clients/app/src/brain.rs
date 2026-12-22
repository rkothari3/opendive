use opendive_client_core::transport::{BRAIN_TOKEN_ENV, CLIENT_TOKEN_ENV, run_tokens};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const POLL: Duration = Duration::from_millis(100);
const GRACE: Duration = Duration::from_secs(3);
const HEALTHY: Duration = Duration::from_secs(60);
const MAX_FAILURES: u32 = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(&'static str, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BrainState {
    Starting,
    Ready,
    Restarting,
    Failed(String),
}

enum Order {
    Run(Launch),
    Stop,
}

pub struct Supervisor {
    orders: Sender<Order>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Supervisor {
    pub fn new(log: PathBuf, on_state: impl Fn(BrainState) + Send + 'static) -> Self {
        let (orders, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || supervise(&rx, &log, &on_state));
        Self {
            orders,
            thread: Some(thread),
        }
    }

    pub fn run(&self, launch: Launch) {
        let _ = self.orders.send(Order::Run(launch));
    }

    pub fn stop(&mut self) {
        let _ = self.orders.send(Order::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn backoff(failures: u32) -> Option<Duration> {
    (failures < MAX_FAILURES).then(|| Duration::from_millis(250 << failures))
}

fn supervise(orders: &Receiver<Order>, log: &Path, on_state: &dyn Fn(BrainState)) {
    let Ok(Order::Run(mut next)) = orders.recv() else {
        return;
    };
    let mut failures = 0;
    'launch: loop {
        on_state(BrainState::Starting);
        let began = Instant::now();
        let ready = Arc::new(AtomicBool::new(false));
        let mut told = false;
        let why = match spawn(&next, log, &ready) {
            Err(e) => {
                failures = MAX_FAILURES;
                format!("OpenDive could not start its brain ({e}).")
            }
            Ok(mut child) => loop {
                match orders.recv_timeout(POLL) {
                    Ok(Order::Run(l)) => {
                        end(&mut child);
                        (next, failures) = (l, 0);
                        continue 'launch;
                    }
                    Ok(Order::Stop) | Err(RecvTimeoutError::Disconnected) => {
                        return end(&mut child);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if !told && ready.load(Ordering::SeqCst) {
                    told = true;
                    on_state(BrainState::Ready);
                }
                if let Ok(Some(status)) = child.try_wait() {
                    let healthy = began.elapsed() > HEALTHY;
                    failures = if healthy { 1 } else { failures + 1 };
                    break format!("The brain keeps stopping ({status}).");
                }
            },
        };
        let order = match backoff(failures) {
            Some(wait) => {
                on_state(BrainState::Restarting);
                orders.recv_timeout(wait)
            }
            None => {
                on_state(BrainState::Failed(why));
                orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
            }
        };
        match order {
            Ok(Order::Run(l)) => (next, failures) = (l, 0),
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Order::Stop) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn spawn(launch: &Launch, log: &Path, ready: &Arc<AtomicBool>) -> std::io::Result<Child> {
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
        let _ = crate::private::protect(dir);
    }
    let _ = std::fs::rename(log, log.with_extension("old.log"));
    let file = Arc::new(Mutex::new(File::create(log)?));
    let mut child = Command::new(&launch.program)
        .args(&launch.args)
        .envs(launch.env.iter().map(|(k, v)| (k, v)))
        .env("OPENDIVE_EXIT_WITH_APP", "1")
        .env(CLIENT_TOKEN_ENV, &run_tokens().client)
        .env(BRAIN_TOKEN_ENV, &run_tokens().brain)
        .env("PYTHONUTF8", "1")
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    if let Some(out) = child.stdout.take() {
        copy_lines(out, file.clone(), Some(ready.clone()));
    }
    if let Some(err) = child.stderr.take() {
        copy_lines(err, file, None);
    }
    Ok(child)
}

fn copy_lines(from: impl Read + Send + 'static, to: Arc<Mutex<File>>, ready: Option<Arc<AtomicBool>>) {
    std::thread::spawn(move || {
        let mut lines = BufReader::new(from);
        let mut line = Vec::new();
        while matches!(lines.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            let _ = to.lock().unwrap_or_else(|e| e.into_inner()).write_all(&line);
            if let Some(ready) = &ready
                && line.starts_with(b"brain listening on ")
            {
                ready.store(true, Ordering::SeqCst);
            }
            line.clear();
        }
    });
}

fn end(child: &mut Child) {
    drop(child.stdin.take());
    let began = Instant::now();
    while began.elapsed() < GRACE {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

pub fn program() -> (PathBuf, &'static [&'static str]) {
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("brain").join("python.exe")))
        .filter(|p| p.is_file());
    match bundled {
        Some(python) => (python, &["-m", "opendive.cli"]),
        None => (
            std::env::var_os("OPENDIVE_BRAIN").map_or_else(|| "opendive".into(), PathBuf::from),
            &[],
        ),
    }
}

pub fn launch(provider: &str, port: u16, env: Vec<(&'static str, String)>) -> Launch {
    let (program, before) = program();
    let port = port.to_string();
    let serve = ["serve", "--host", "127.0.0.1", "--port", &port];
    let args = before
        .iter()
        .chain(&serve)
        .chain(&["--provider", provider])
        .map(|a| a.to_string())
        .collect();
    Launch { program, args, env }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(script: &str) -> Launch {
        Launch {
            program: "cmd".into(),
            args: vec!["/d".into(), "/c".into(), script.into()],
            env: vec![],
        }
    }

    const LISTENS: &str = "echo brain listening on ws://x&& more";

    fn start(name: &str, launch: Launch) -> (Supervisor, Receiver<BrainState>, PathBuf) {
        let dir = format!("opendive-app-brain-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        let (tx, rx) = mpsc::channel();
        let s = Supervisor::new(dir.join("brain.log"), move |state| {
            let _ = tx.send(state);
        });
        s.run(launch);
        (s, rx, dir)
    }

    fn next(rx: &Receiver<BrainState>) -> BrainState {
        rx.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    #[test]
    fn a_listening_brain_is_ready_logged_and_stopped_with_the_app() {
        let (mut s, rx, dir) = start("ready", cmd(LISTENS));
        assert_eq!(next(&rx), BrainState::Starting);
        assert_eq!(next(&rx), BrainState::Ready);
        let began = Instant::now();
        s.stop();
        assert!(began.elapsed() < GRACE, "closing stdin is enough");
        let log = std::fs::read_to_string(dir.join("brain.log")).unwrap();
        assert!(log.contains("brain listening on"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_dead_brain_is_restarted_and_a_new_launch_replaces_it() {
        let (mut s, rx, dir) = start("restart", cmd("exit 3"));
        assert_eq!(next(&rx), BrainState::Starting);
        assert_eq!(next(&rx), BrainState::Restarting);
        s.run(cmd(LISTENS));
        assert!((0..8).any(|_| next(&rx) == BrainState::Ready));
        s.stop();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_brain_that_cannot_start_fails_at_once() {
        let missing = Launch {
            program: "opendive-no-such-program".into(),
            args: vec![],
            env: vec![],
        };
        let (mut s, rx, dir) = start("missing", missing);
        assert_eq!(next(&rx), BrainState::Starting);
        assert!(matches!(next(&rx), BrainState::Failed(_)));
        s.stop();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restarts_slow_down_then_give_up() {
        let waits: Vec<_> = (1..=5).map(|n| backoff(n).map(|d| d.as_millis())).collect();
        assert_eq!(waits, [Some(500), Some(1000), Some(2000), Some(4000), None]);
    }
}
