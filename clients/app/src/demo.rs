use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use opendive_client_core::host::{UiCommand, UiEvent};

pub fn start(pace: f64) -> (Sender<UiCommand>, Receiver<UiEvent>) {
    let (commands, rx) = mpsc::channel();
    let (tx, events) = mpsc::channel();
    std::thread::spawn(move || Demo { rx, tx, pace }.run());
    (commands, events)
}

struct Demo {
    rx: Receiver<UiCommand>,
    tx: Sender<UiEvent>,
    pace: f64,
}

struct Halt;

impl Demo {
    fn run(self) {
        self.say(json!({"type": "connection", "state": "connecting"}));
        std::thread::sleep(Duration::from_secs_f64(0.6 * self.pace));
        self.say(json!({"type": "connection", "state": "ready"}));
        while let Ok(command) = self.rx.recv() {
            match command {
                UiCommand::SendText { text } => {
                    if self.task(&text).is_err() {
                        self.say(json!({"type": "task", "id": 1, "title": text, "state": "stopped"}));
                        self.say(json!({"type": "stopped", "reason": "You stopped it."}));
                    }
                }
                UiCommand::LiveStart { .. } => {
                    self.say(json!({"type": "live", "on": true, "provider": "demo"}));
                }
                UiCommand::LiveStop | UiCommand::Stop => {
                    self.say(json!({"type": "live", "on": false}));
                }
                UiCommand::AudioEnd => {
                    self.say(json!({"type": "transcript", "who": "you", "text": "Rename the newest screenshot", "final": true}));
                }
                _ => {}
            }
        }
    }

    fn say(&self, event: Value) {
        if let Ok(event) = serde_json::from_value(event) {
            let _ = self.tx.send(event);
        }
    }

    fn pause(&self, seconds: f64) -> Result<(), Halt> {
        let until = Instant::now() + Duration::from_secs_f64(seconds * self.pace);
        loop {
            match self.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(UiCommand::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Halt);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => return Ok(()),
                Ok(_) => {}
            }
        }
    }

    fn step(&self, id: &str, text: &str, rect: Value, seconds: f64, ok: bool) -> Result<(), Halt> {
        self.say(json!({"type": "step", "id": id, "text": text, "state": "started", "rect": rect}));
        self.pause(seconds)?;
        let (state, detail) = if ok {
            ("done", Value::Null)
        } else {
            ("failed", json!("The button did not react."))
        };
        self.say(
            json!({"type": "step", "id": id, "text": text, "state": state, "rect": rect,
            "detail": detail, "seconds": seconds}),
        );
        Ok(())
    }

    fn task(&self, text: &str) -> Result<(), Halt> {
        let task = |state: &str, result: Value| json!({"type": "task", "id": 1, "title": text, "state": state, "result": result});
        self.say(json!({"type": "label", "text": "Thinking"}));
        self.say(task("running", Value::Null));
        self.pause(1.5)?;
        if text.contains("error") {
            self.say(json!({"type": "error", "code": "timeout", "message": "The model took too long to answer."}));
            return Ok(());
        }
        if text.contains("show") {
            self.say(json!({"type": "ink", "op": "circle", "points": [[640, 420], [760, 470]]}));
            self.say(json!({"type": "ink", "op": "label", "points": [[780, 430]], "text": "Open this menu first"}));
            self.pause(4.0)?;
            self.say(json!({"type": "ink", "op": "clear", "points": []}));
            self.say(task("done", json!("The menu is at the top right.")));
            return Ok(());
        }
        self.step("1", "Open the Downloads folder", json!([420, 300, 180, 32]), 0.8, true)?;
        let ok = !text.contains("fail");
        self.step("2", "Select the newest screenshot", json!([420, 380, 320, 28]), 0.6, ok)?;
        self.say(
            json!({"type": "usage", "taskId": 1, "provider": "demo", "model": "demo", "inputTokens": 5200,
            "cachedTokens": 3900, "outputTokens": 140, "costUsd": 0.0021, "sessionCostUsd": 0.0021}),
        );
        let rect = json!([420, 380, 320, 28]);
        self.say(
            json!({"type": "confirm", "id": "c1", "summary": "Delete the old copy of invoice.png",
            "countdownS": 20, "rect": rect}),
        );
        let until = Instant::now() + Duration::from_secs_f64(20.0 * self.pace);
        let approved = loop {
            match self.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(UiCommand::ReplyConfirm { approved, .. }) => break approved,
                Ok(UiCommand::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.say(json!({"type": "confirmClosed", "id": "c1"}));
                    return Err(Halt);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break false,
                Ok(_) => {}
            }
        };
        self.say(json!({"type": "confirmClosed", "id": "c1"}));
        if approved {
            self.step("3", "Delete the old copy", rect, 0.5, true)?;
        }
        self.say(task(
            "done",
            json!(if approved {
                "The newest screenshot is now invoice.png, and the old copy is in the Recycle Bin."
            } else {
                "I left the old copy where it is."
            }),
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until(rx: &Receiver<UiEvent>, last: &str) -> Vec<String> {
        let mut seen = vec![];
        loop {
            let e = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let v = serde_json::to_value(e).unwrap();
            let kind = v["type"].as_str().unwrap().to_string();
            let ended = v["state"] == json!("done") && kind == "task";
            seen.push(kind.clone());
            if kind == last && (last != "task" || ended) {
                return seen;
            }
        }
    }

    #[test]
    fn the_script_reaches_every_kind_of_event() {
        let (tx, rx) = start(0.0);
        let say = |text: &str| tx.send(UiCommand::SendText { text: text.into() }).unwrap();
        say("rename it");
        let seen = until(&rx, "task");
        for kind in ["connection", "label", "step", "usage", "confirm", "confirmClosed"] {
            assert!(seen.iter().any(|s| s == kind), "{kind} in {seen:?}");
        }
        say("show me");
        assert!(until(&rx, "task").iter().any(|s| s == "ink"));
        say("error");
        until(&rx, "error");
    }

    #[test]
    fn stop_ends_a_running_task() {
        let (tx, rx) = start(0.05);
        tx.send(UiCommand::SendText { text: "x".into() }).unwrap();
        until(&rx, "confirm");
        tx.send(UiCommand::Stop).unwrap();
        until(&rx, "stopped");
    }
}
