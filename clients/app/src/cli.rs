use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::brain::{self, CREATE_NO_WINDOW};

const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, PartialEq)]
pub struct Output {
    pub ok: bool,
    pub out: String,
    pub err: String,
}

pub struct Slot {
    busy: AtomicBool,
    cancel: AtomicBool,
}

impl Slot {
    pub const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn run(&self, args: &[&str], limit: Duration, line: impl FnMut(&str)) -> Result<Option<Output>, String> {
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err("That is already running.".into());
        }
        self.cancel.store(false, Ordering::SeqCst);
        let done = follow(brain_command(args), limit, &self.cancel, line);
        self.busy.store(false, Ordering::SeqCst);
        done
    }
}

impl Default for Slot {
    fn default() -> Self {
        Self::new()
    }
}

pub fn run(args: &[&str], limit: Duration) -> Result<Output, String> {
    let never = AtomicBool::new(false);
    follow(brain_command(args), limit, &never, |_| {})?.ok_or_else(|| "It was cancelled.".into())
}

fn brain_command(args: &[&str]) -> Command {
    let (program, before) = brain::program();
    let mut command = Command::new(program);
    command.args(before).args(args);
    command
}

fn follow(
    mut command: Command,
    limit: Duration,
    cancel: &AtomicBool,
    mut line: impl FnMut(&str),
) -> Result<Option<Output>, String> {
    let mut child = command
        .env("PYTHONUTF8", "1")
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("OpenDive could not start its brain ({e})."))?;
    let (tx, lines) = mpsc::channel();
    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        std::thread::spawn(move || read(out, |l| tx.send((true, l)).is_ok()));
    }
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || read(err, |l| tx.send((false, l)).is_ok()));
    }
    let began = Instant::now();
    let (mut out, mut err) = (String::new(), String::new());
    loop {
        match lines.recv_timeout(POLL) {
            Ok((true, l)) => {
                line(&l);
                out.push_str(&l);
                out.push('\n');
            }
            Ok((false, l)) => {
                err.push_str(&l);
                err.push('\n');
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let status = child.wait().map_err(|e| e.to_string())?;
                let ok = status.success();
                return Ok(Some(Output { ok, out, err }));
            }
        }
        let cancelled = cancel.load(Ordering::SeqCst);
        if cancelled || began.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return if cancelled {
                Ok(None)
            } else {
                Err("OpenDive's brain took too long to answer. Try again.".into())
            };
        }
    }
}

fn read(from: impl Read, mut send: impl FnMut(String) -> bool) {
    let mut from = BufReader::new(from);
    let mut line = Vec::new();
    while matches!(from.read_until(b'\n', &mut line), Ok(n) if n > 0) {
        if !send(String::from_utf8_lossy(&line).trim_end().to_string()) {
            return;
        }
        line.clear();
    }
}

impl Output {
    pub fn problem(&self) -> String {
        let said = |text: &str| {
            text.lines()
                .rev()
                .find_map(|l| l.strip_prefix("error: ").or_else(|| l.strip_prefix("error ")))
                .map(str::to_string)
        };
        let Some(why) = said(&self.err).or_else(|| said(&self.out)) else {
            return "That did not work, and OpenDive's brain did not say why.".into();
        };
        why.replace("Run `opendive logout chatgpt`", "Sign out of ChatGPT")
            .replace("Run `opendive login chatgpt`", "Sign in to ChatGPT")
            .chars()
            .take(400)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(script: &str) -> Command {
        let mut c = Command::new("cmd");
        c.raw_arg(format!("/d /c \"{script}\""));
        c
    }
    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn output_arrives_by_line_and_the_exit_code_counts() {
        let never = AtomicBool::new(false);
        let mut seen = Vec::new();
        let got = follow(cmd("echo one& echo error two 1>&2& exit 3"), LONG, &never, |l| {
            seen.push(l.to_string());
        });
        let got = got.unwrap().unwrap();
        assert_eq!(
            (got.ok, got.out.as_str(), seen),
            (false, "one\n", vec!["one".to_string()])
        );
        assert_eq!(got.problem(), "two");
    }

    #[test]
    fn a_run_ends_when_cancelled_or_too_slow() {
        let wait = "ping -n 30 127.0.0.1 >nul";
        let began = Instant::now();
        assert_eq!(follow(cmd(wait), LONG, &AtomicBool::new(true), |_| {}), Ok(None));
        let slow = follow(cmd(wait), Duration::from_millis(300), &AtomicBool::new(false), |_| {});
        assert!(slow.is_err());
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_failure_is_told_in_the_apps_words() {
        let failed = |err: &str| Output {
            ok: false,
            out: String::new(),
            err: err.into(),
        };
        assert_eq!(
            failed("error: That is a different ChatGPT account. Run `opendive logout chatgpt` first.").problem(),
            "That is a different ChatGPT account. Sign out of ChatGPT first."
        );
        assert!(failed("Traceback").problem().contains("did not say why"));
    }
}
