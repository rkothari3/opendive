use std::io::Write;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use opendive_client_core::host::{ConnectionState, StepState, UiEvent};

const KEEP: usize = 500;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Step {
    pub text: String,
    pub ok: bool,
    pub detail: Option<String>,
    pub seconds: Option<f64>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub at: u64,
    pub title: String,
    pub state: String,
    pub result: Option<String>,
    pub steps: Vec<Step>,
    pub seconds: f64,
    pub waited: f64,
    pub cost_usd: Option<f64>,
    pub routine: Option<Value>,
}

struct Open {
    entry: Entry,
    began: Instant,
    asked: Option<Instant>,
    task: Option<serde_json::Value>,
}

pub struct History {
    path: PathBuf,
    open: Option<Open>,
}

fn over(state: &str) -> bool {
    matches!(state, "done" | "stopped" | "failed")
}

impl History {
    pub fn new(path: PathBuf) -> Self {
        let h = Self { path, open: None };
        h.trim();
        if h.path.exists() {
            let _ = crate::private::protect(&h.path);
        }
        h
    }

    pub fn begin(&mut self, title: &str) {
        if self.open.is_some() {
            return;
        }
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        self.open = Some(Open {
            entry: Entry {
                at,
                title: title.into(),
                ..Entry::default()
            },
            began: Instant::now(),
            asked: None,
            task: None,
        });
    }

    pub fn see(&mut self, event: &UiEvent, keep: bool) -> bool {
        if let UiEvent::Task { id, title, state, .. } = event {
            let other = self
                .open
                .as_ref()
                .is_some_and(|o| o.task.as_ref().is_some_and(|t| t != id));
            if state == "queued" || (other && over(state)) {
                return false;
            }
            if !over(state) {
                self.begin(title);
                if let Some(open) = &mut self.open {
                    open.task = Some(id.clone());
                }
            }
        }
        let Some(open) = &mut self.open else {
            return false;
        };
        let e = &mut open.entry;
        match event {
            UiEvent::Step {
                text,
                state: state @ (StepState::Done | StepState::Failed),
                detail,
                seconds,
                ..
            } => e.steps.push(Step {
                text: text.clone(),
                ok: *state == StepState::Done,
                detail: detail.clone(),
                seconds: *seconds,
            }),
            UiEvent::Confirm { .. } => open.asked = Some(Instant::now()),
            UiEvent::ConfirmClosed { .. } => {
                if let Some(asked) = open.asked.take() {
                    e.waited += asked.elapsed().as_secs_f64();
                }
            }
            UiEvent::Usage { cost_usd: Some(c), .. } => *e.cost_usd.get_or_insert(0.0) += c,
            UiEvent::Task {
                state, result, routine, ..
            } => {
                e.routine.clone_from(routine);
                if result.is_some() {
                    e.result.clone_from(result);
                }
                if over(state) {
                    e.state.clone_from(state);
                }
            }
            UiEvent::Stopped { .. } => e.state = "stopped".into(),
            UiEvent::Connection { state, .. } if *state != ConnectionState::Ready => e.state = "failed".into(),
            UiEvent::Error { message, .. } => {
                e.result = Some(message.clone());
                e.state = "failed".into();
            }
            _ => {}
        }
        if e.state.is_empty() {
            return false;
        }
        e.seconds = open.began.elapsed().as_secs_f64();
        let entry = self.open.take().map(|o| o.entry);
        keep && entry.is_some_and(|e| self.append(&e).is_ok())
    }

    fn append(&self, entry: &Entry) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
        let _ = crate::private::protect(&self.path);
        file.write_all(&line)
    }

    pub fn list(&self) -> Vec<Entry> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        text.lines()
            .rev()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    pub fn clear(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("The history could not be cleared: {e}")),
            _ => Ok(()),
        }
    }

    fn trim(&self) {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() > KEEP {
            let kept = lines[lines.len() - KEEP..].join("\n") + "\n";
            let temp = self.path.with_extension("tmp");
            if std::fs::write(&temp, kept).is_ok() {
                let _ = std::fs::rename(&temp, &self.path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn event(v: Value) -> UiEvent {
        serde_json::from_value(v).unwrap()
    }

    fn store(name: &str) -> (History, PathBuf) {
        let dir = format!("opendive-app-hist-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        (History::new(dir.join("history.jsonl")), dir)
    }

    #[test]
    fn a_finished_request_is_written_with_its_steps_and_cost() {
        let (mut h, dir) = store("done");
        h.begin("Rename the file");
        for state in ["started", "done"] {
            let step = json!({"type": "step", "id": "1", "text": "Click Rename", "state": state, "seconds": 0.4});
            assert!(!h.see(&event(step), true));
        }
        for _ in 0..2 {
            h.see(
                &event(
                    json!({"type": "usage", "taskId": 1, "provider": "p", "model": "m", "inputTokens": 1,
                "cachedTokens": 0, "outputTokens": 1, "costUsd": 0.01, "sessionCostUsd": 0.01}),
                ),
                true,
            );
        }
        let done = event(json!({"type": "task", "id": 1, "title": "t", "state": "done", "result": "Renamed."}));
        assert!(h.see(&done, true));
        assert!(!h.see(&done, true), "a late event opens nothing");
        let list = h.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "Rename the file");
        assert_eq!(list[0].steps.len(), 1);
        assert_eq!(list[0].result.as_deref(), Some("Renamed."));
        assert!((list[0].cost_usd.unwrap() - 0.02).abs() < 1e-9);
        h.clear().unwrap();
        assert!(h.list().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_is_written_when_history_is_off() {
        let (mut h, dir) = store("off");
        h.begin("Secret");
        let stopped = event(json!({"type": "stopped", "reason": "user"}));
        assert!(!h.see(&stopped, false));
        assert!(h.list().is_empty() && !dir.exists());
    }

    #[test]
    fn a_waiting_task_is_not_the_one_at_work() {
        let (mut h, dir) = store("waiting");
        let task =
            |id: u32, state: &str| event(json!({"type": "task", "id": id, "title": format!("T{id}"), "state": state}));
        h.see(&task(2, "queued"), true);
        assert!(h.open.is_none(), "waiting is not working");
        h.see(&task(1, "active"), true);
        assert!(!h.see(&task(2, "done"), true), "removing it ends nothing");
        assert!(h.see(&task(1, "done"), true));
        assert_eq!(h.list().iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["T1"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_lost_brain_ends_the_open_request() {
        let (mut h, dir) = store("lost");
        h.begin("Rename the file");
        assert!(!h.see(&event(json!({"type": "connection", "state": "ready"})), true));
        assert!(h.see(&event(json!({"type": "connection", "state": "connecting"})), true));
        h.begin("Next request");
        assert_eq!(h.open.as_ref().map(|o| o.entry.title.as_str()), Some("Next request"));
        assert_eq!(h.list()[0].state, "failed");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_lines_are_trimmed_at_start() {
        let (h, dir) = store("trim");
        std::fs::create_dir_all(&dir).unwrap();
        let line = serde_json::to_string(&Entry::default()).unwrap() + "\n";
        std::fs::write(&h.path, line.repeat(KEEP + 20)).unwrap();
        assert_eq!(History::new(h.path.clone()).list().len(), KEEP);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
