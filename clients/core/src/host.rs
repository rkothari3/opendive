use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::backend::Backends;
use crate::lines::{Button, Line};
use crate::plan::Mapping;
use crate::privacy::{CaptureScope, TargetBinding};
use crate::protocol::brain::{InkDraw, InkShape, Speaker};
use crate::protocol::{AxElement, BrainEvent, Mode, ev};
use crate::runner::private_scope;
use crate::safety::ConfirmPolicy;
use crate::session::{Client, ClientConfig, UserMonitor};
use crate::transport::{Transport, WsTransport};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TaskVerb {
    Activate,
    Dismiss,
    Finish,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UiCommand {
    SendText {
        text: String,
    },
    SetMode {
        mode: Mode,
    },
    SetScope {
        app: Option<String>,
    },
    DriveConsent {
        granted: bool,
    },
    ReplyConfirm {
        id: String,
        approved: bool,
    },
    Stop,
    LiveStart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        speak: bool,
    },
    LiveStop,
    #[serde(skip)]
    LiveInterrupt,
    #[serde(skip)]
    Reconnect,
    SetDrawing {
        on: bool,
        #[serde(default)]
        seen: bool,
    },
    SetConfirmations {
        on: bool,
    },
    AudioEnd,
    TaskAction {
        task_id: Value,
        action: TaskVerb,
    },
    SetMemory {
        text: String,
    },
    SetRoutines {
        routines: Value,
    },
    InsertAnswer {
        text: String,
    },
    #[serde(skip)]
    Audio(Vec<u8>),
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionState {
    Connecting,
    Ready,
    Lost,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StepState {
    Started,
    Done,
    Failed,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Who {
    You,
    Agent,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TakeoverBy {
    Mouse,
    Keyboard,
}

pub type ScreenRect = [i32; 4];

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UiEvent {
    Connection {
        state: ConnectionState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Label {
        text: String,
    },
    Say {
        text: String,
    },
    Step {
        id: String,
        text: String,
        state: StepState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rect: Option<ScreenRect>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seconds: Option<f64>,
    },
    Confirm {
        id: String,
        summary: String,
        countdown_s: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rect: Option<ScreenRect>,
    },
    ConfirmClosed {
        id: String,
    },
    Task {
        id: Value,
        title: String,
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        routine: Option<Value>,
    },
    Live {
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
    },
    Transcript {
        who: Who,
        text: String,
        #[serde(rename = "final")]
        is_final: bool,
    },
    Ink {
        op: String,
        points: Vec<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<u32>,
    },
    Usage {
        task_id: Value,
        provider: String,
        model: String,
        input_tokens: Option<u64>,
        cached_tokens: Option<u64>,
        output_tokens: Option<u64>,
        cost_usd: Option<f64>,
        session_cost_usd: Option<f64>,
    },
    Takeover {
        by: TakeoverBy,
    },
    Stopped {
        reason: String,
    },
    Error {
        code: String,
        message: String,
    },
    #[serde(skip)]
    AgentAudio(Vec<u8>),
}

fn scale(m: &Mapping) -> (f64, f64) {
    (m.region[2] / m.frame[0] as f64, m.region[3] / m.frame[1] as f64)
}

pub(crate) fn on_screen(m: &Mapping, [x, y, w, h]: [i64; 4]) -> ScreenRect {
    let (sx, sy) = scale(m);
    [
        m.region[0] + x as f64 * sx,
        m.region[1] + y as f64 * sy,
        w as f64 * sx,
        h as f64 * sy,
    ]
    .map(|v| v.round() as i32)
}

pub(crate) fn name(e: &AxElement) -> Option<String> {
    let names = [&e.title, &e.label, &e.placeholder];
    names.into_iter().flatten().find(|n| !n.trim().is_empty()).cloned()
}

fn short(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(40) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line,
    }
}

fn key_name(key: &str) -> String {
    let key = match key {
        "control" => "ctrl",
        "return" => "enter",
        "option" => "alt",
        "delete" => "backspace",
        "forwarddelete" => "delete",
        "pageup" => "page up",
        "pagedown" => "page down",
        k => k,
    };
    let mut rest = key.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    first.chain(rest).map(|c| if c == '_' { ' ' } else { c }).collect()
}

pub(crate) fn step_text(line: &Line, name: Option<&str>) -> String {
    let on = |verb: &str| match name {
        Some(n) => format!("{verb} {}", short(n)),
        None => verb.to_string(),
    };
    match line {
        Line::Click {
            button: Button::Right, ..
        } => on("Right-click"),
        Line::Click { .. } | Line::PressElement { .. } => on("Click"),
        Line::Double { .. } => on("Double-click"),
        Line::Move { .. } => on("Point at"),
        Line::FocusElement { .. } => on("Go to"),
        Line::Drag { .. } => on("Drag"),
        Line::Scroll { .. } => "Scroll".into(),
        Line::Type { text } => format!("Type \"{}\"", short(text)),
        Line::TypeElement { text, .. } => {
            let place = name.map(|n| format!(" in {}", short(n))).unwrap_or_default();
            format!("Type \"{}\"{place}", short(text))
        }
        Line::Press { keys } => {
            let keys: Vec<String> = keys.iter().map(|k| key_name(k)).collect();
            format!("Press {}", keys.join("+"))
        }
        Line::Hold { key } => format!("Hold {}", key_name(key)),
        Line::Release { key } => format!("Let go of {}", key_name(key)),
        Line::Open { target } => format!("Open {}", short(target)),
        Line::Wait { .. } => "Wait".into(),
        Line::NoInput { verb } => verb.clone(),
    }
}

pub(crate) fn ink(d: &InkDraw, m: &Mapping) -> UiEvent {
    let (sx, sy) = scale(m);
    let n = |k: &str| d.params.get(k).and_then(Value::as_f64);
    let sum = |a: &str, b: &str| Some(n(a)? + n(b)?);
    let at = |x: Option<f64>, y: Option<f64>| Some([m.region[0] + x? * sx, m.region[1] + y? * sy]);
    let (op, points) = match d.shape {
        InkShape::Rect => ("rect", vec![at(n("x"), n("y")), at(sum("x", "w"), sum("y", "h"))]),
        InkShape::Circle => ("circle", {
            let less = |a: &str| Some(n(a)? - n("r")?);
            vec![at(less("x"), less("y")), at(sum("x", "r"), sum("y", "r"))]
        }),
        InkShape::Arrow => ("arrow", vec![at(n("x1"), n("y1")), at(n("x2"), n("y2"))]),
        InkShape::Line => ("line", vec![at(n("x1"), n("y1")), at(n("x2"), n("y2"))]),
        InkShape::Text => ("text", vec![at(n("x"), n("y"))]),
        InkShape::Clear => ("clear", vec![]),
    };
    UiEvent::Ink {
        op: op.into(),
        points: points.into_iter().flatten().collect(),
        text: d.params.get("text").and_then(Value::as_str).map(str::to_string),
        color: d.color.clone(),
        id: None,
        width: None,
        step: None,
    }
}

pub(crate) fn ui_event(e: &BrainEvent) -> Option<UiEvent> {
    Some(match e {
        BrainEvent::Label(l) => UiEvent::Label { text: l.label.clone() },
        BrainEvent::Say(s) => UiEvent::Say { text: s.text.clone() },
        BrainEvent::Error(e) => UiEvent::Error {
            code: e.code.clone(),
            message: e.message.clone(),
        },
        BrainEvent::TaskUpdated(t) => UiEvent::Task {
            id: t.task_id.clone(),
            title: t.title.clone(),
            state: t.state.clone(),
            result: None,
            routine: t.routine.clone(),
        },
        BrainEvent::LiveState(l) => UiEvent::Live {
            on: l.on,
            provider: l.provider.clone(),
        },
        BrainEvent::LiveTranscript(t) => UiEvent::Transcript {
            who: match t.role {
                Speaker::User => Who::You,
                Speaker::Agent => Who::Agent,
            },
            text: t.text.clone(),
            is_final: t.is_final == Some(true),
        },
        BrainEvent::LiveActivity(a) if a.interrupted == Some(true) => UiEvent::AgentAudio(Vec::new()),
        BrainEvent::Usage(u) => UiEvent::Usage {
            task_id: u.task_id.clone(),
            provider: u.provider.clone(),
            model: u.model.clone(),
            input_tokens: u.input_tokens,
            cached_tokens: u.cached_tokens,
            output_tokens: u.output_tokens,
            cost_usd: u.cost_usd,
            session_cost_usd: u.session_cost_usd,
        },
        _ => return None,
    })
}

pub struct HostConfig {
    pub brain_url: String,
    pub client: ClientConfig,
}

pub struct HostBackends {
    pub backends: Backends,
    pub target: Option<TargetBinding>,
    pub user_events: UserMonitor,
}

pub fn spawn_session(
    config: HostConfig,
    make_backends: impl FnMut(Option<&str>) -> Result<HostBackends, String> + Send + 'static,
) -> (Sender<UiCommand>, Receiver<UiEvent>) {
    let url = config.brain_url;
    let connect = move || WsTransport::connect(&url, Duration::from_secs(5));
    spawn(config.client, connect, make_backends)
}

fn spawn<T: Transport + 'static>(
    cfg: ClientConfig,
    connect: impl FnMut() -> Result<T, String> + Send + 'static,
    make_backends: impl FnMut(Option<&str>) -> Result<HostBackends, String> + Send + 'static,
) -> (Sender<UiCommand>, Receiver<UiEvent>) {
    let (commands, from_ui) = channel();
    let (to_host, rx) = channel();
    let (ui, events) = channel();
    let stops = Arc::new(AtomicUsize::new(0));
    let coming = stops.clone();
    std::thread::spawn(move || {
        for command in from_ui {
            if command == UiCommand::Stop {
                coming.fetch_add(1, Ordering::SeqCst);
            }
            if to_host.send(command).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let mut host = Host {
            cfg,
            app: None,
            memory: None,
            routines: None,
            connect,
            make_backends,
            ui,
            client: None,
            last_frame: Instant::now(),
            stops,
        };
        host.run(&rx);
    });
    (commands, events)
}

const RETRY: Duration = Duration::from_secs(1);
const FRAME_EVERY: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(10);

struct Host<T: Transport, C, M> {
    cfg: ClientConfig,
    app: Option<String>,
    memory: Option<String>,
    routines: Option<Value>,
    connect: C,
    make_backends: M,
    ui: Sender<UiEvent>,
    client: Option<Client<T>>,
    last_frame: Instant,
    stops: Arc<AtomicUsize>,
}

impl<T, C, M> Host<T, C, M>
where
    T: Transport,
    C: FnMut() -> Result<T, String>,
    M: FnMut(Option<&str>) -> Result<HostBackends, String>,
{
    fn tell(&self, event: UiEvent) {
        let _ = self.ui.send(event);
    }

    fn error(&self, code: &str, message: &str) {
        self.tell(UiEvent::Error {
            code: code.into(),
            message: message.into(),
        });
    }

    fn connection(&self, state: ConnectionState, detail: Option<String>) {
        self.tell(UiEvent::Connection { state, detail });
    }

    fn run(&mut self, commands: &Receiver<UiCommand>) {
        let mut lost: Option<String> = None;
        loop {
            if self.client.is_none() {
                if lost.is_none() {
                    self.connection(ConnectionState::Connecting, None);
                }
                match self.open_client() {
                    Ok(client) => {
                        self.client = Some(client);
                        lost = None;
                        self.connection(ConnectionState::Ready, None);
                    }
                    Err(e) => {
                        if lost.as_ref() != Some(&e) {
                            self.connection(ConnectionState::Lost, Some(e.clone()));
                        }
                        lost = Some(e);
                        if !self.wait_to_retry(commands) {
                            return;
                        }
                    }
                }
                continue;
            }
            let result = match commands.try_recv() {
                Ok(command) => self.apply(command).map(|_| ()),
                Err(TryRecvError::Empty) => self.turn(),
                Err(TryRecvError::Disconnected) => return,
            };
            if let Err(e) = result {
                self.client = None;
                self.connection(ConnectionState::Lost, Some(e.clone()));
                lost = Some(e);
            }
        }
    }

    fn open_client(&mut self) -> Result<Client<T>, String> {
        let made = (self.make_backends)(self.app.as_deref())?;
        let mut cfg = self.cfg.clone();
        cfg.confirm = ConfirmPolicy::Ask;
        cfg.scope = match &self.app {
            Some(name) => {
                let target = made.target.ok_or_else(|| format!("no window of {name:?}"))?;
                private_scope(&cfg, made.backends.capture.as_ref(), target, name)?
            }
            None => CaptureScope::FullScreen {
                display: self.cfg.scope.display(),
            },
        };
        let mut client = Client::new(cfg, (self.connect)()?, made.backends);
        client.set_user_monitor(made.user_events);
        client.set_stops_waiting(self.stops.clone());
        client.set_ui(self.ui.clone());
        client.start(Duration::from_secs(5))?;
        if let Some(text) = &self.memory {
            client.send_event(ev::MEMORY_SET, &json!({ "text": text }))?;
        }
        if let Some(routines) = &self.routines {
            client.send_event(ev::ROUTINES_SET, &json!({ "routines": routines }))?;
        }
        Ok(client)
    }

    fn wait_to_retry(&mut self, commands: &Receiver<UiCommand>) -> bool {
        let until = Instant::now() + RETRY;
        loop {
            match commands.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(command) => {
                    if self.apply(command) == Ok(true) {
                        return true;
                    }
                }
                Err(RecvTimeoutError::Timeout) => return true,
                Err(RecvTimeoutError::Disconnected) => return false,
            }
        }
    }

    fn turn(&mut self) -> Result<(), String> {
        let Some(c) = &mut self.client else { return Ok(()) };
        c.poll_user()?;
        if !c.stopped() {
            c.pump(POLL)?;
        }
        if c.stopped() {
            self.client = None;
            return Ok(());
        }
        let refresh = c.wants_frames() && self.last_frame.elapsed() >= FRAME_EVERY;
        if c.frame_due() || refresh {
            c.capture_once()?;
            self.last_frame = Instant::now();
        }
        c.sync_state()?;
        c.log.clear();
        c.said.clear();
        c.labels.clear();
        c.results.clear();
        Ok(())
    }

    fn reconnect(&mut self) -> Result<bool, String> {
        self.client = None;
        Ok(true)
    }

    fn apply(&mut self, command: UiCommand) -> Result<bool, String> {
        if command == UiCommand::Stop {
            self.stops.fetch_sub(1, Ordering::SeqCst);
        }
        match command {
            UiCommand::SetMode { mode } => {
                if mode == Mode::Drive && !self.cfg.drive_consent {
                    self.error("drive_consent", "Allow mouse and keyboard control first.");
                } else if mode != self.cfg.mode {
                    self.cfg.mode = mode;
                    return self.reconnect();
                }
                return Ok(false);
            }
            UiCommand::SetScope { app } => {
                let app = app.filter(|name| !name.trim().is_empty());
                if app != self.app {
                    self.app = app;
                    return self.reconnect();
                }
                return Ok(false);
            }
            UiCommand::Reconnect => return self.reconnect(),
            UiCommand::SetDrawing { on, seen } => {
                self.cfg.capabilities.retain(|c| c != "draw" && c != "draw.visible");
                if on {
                    self.cfg.capabilities.push("draw".into());
                }
                if on && seen {
                    self.cfg.capabilities.push("draw.visible".into());
                }
                return self.reconnect();
            }
            UiCommand::SetConfirmations { on } => {
                self.cfg.confirmations = on;
                return self.reconnect();
            }
            UiCommand::DriveConsent { granted } => {
                self.cfg.drive_consent = granted;
                if !granted && self.cfg.mode == Mode::Drive {
                    self.cfg.mode = Mode::DryRun;
                    return self.reconnect();
                }
                return Ok(false);
            }
            UiCommand::SetMemory { ref text } => self.memory = Some(text.clone()),
            UiCommand::SetRoutines { ref routines } => {
                if !self.cfg.capabilities.iter().any(|c| c == "routines") {
                    self.error("routines", "This app cannot run routines.");
                    return Ok(false);
                }
                self.routines = Some(routines.clone());
            }
            _ => {}
        }
        let Some(c) = &mut self.client else {
            if matches!(
                command,
                UiCommand::SendText { .. }
                    | UiCommand::LiveStart { .. }
                    | UiCommand::TaskAction { .. }
                    | UiCommand::InsertAnswer { .. }
            ) {
                self.error("not_connected", "OpenDive is not connected yet. Try again in a moment.");
            }
            return Ok(false);
        };
        match command {
            UiCommand::SendText { text } => {
                c.capture_once()?;
                self.last_frame = Instant::now();
                c.send_text(&text)?;
            }
            UiCommand::ReplyConfirm { id, approved } => c.reply_confirm(&id, approved)?,
            UiCommand::Stop => c.stop()?,
            UiCommand::LiveStart { provider, speak } => {
                c.capture_once()?;
                self.last_frame = Instant::now();
                c.send_event(ev::LIVE_START, &json!({ "provider": provider, "speak": speak }))?;
            }
            UiCommand::LiveStop => c.send_event(ev::LIVE_STOP, &json!({}))?,
            UiCommand::LiveInterrupt => c.send_event(ev::LIVE_INTERRUPT, &json!({}))?,
            UiCommand::AudioEnd => c.send_event(ev::INPUT_AUDIO_END, &json!({}))?,
            UiCommand::TaskAction { task_id, action } => {
                let kind = match action {
                    TaskVerb::Activate => ev::TASK_ACTIVATE,
                    TaskVerb::Dismiss => ev::TASK_DISMISS,
                    TaskVerb::Finish => ev::TASK_FINISH,
                };
                c.send_event(kind, &json!({ "task_id": task_id }))?;
            }
            UiCommand::SetMemory { text } => c.send_event(ev::MEMORY_SET, &json!({ "text": text }))?,
            UiCommand::SetRoutines { routines } => {
                c.send_event(ev::ROUTINES_SET, &json!({ "routines": routines }))?;
            }
            UiCommand::InsertAnswer { text } => c.send_event(ev::ANSWER_INSERT, &json!({ "text": text }))?,
            UiCommand::Audio(pcm) => c.send_audio(&pcm)?,
            UiCommand::SetMode { .. }
            | UiCommand::SetScope { .. }
            | UiCommand::DriveConsent { .. }
            | UiCommand::SetDrawing { .. }
            | UiCommand::SetConfirmations { .. }
            | UiCommand::Reconnect => {}
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn commands_read_the_contract_json() {
        let read = |v: Value| serde_json::from_value::<UiCommand>(v).unwrap();
        assert_eq!(
            read(json!({"type": "setMode", "mode": "dry-run"})),
            UiCommand::SetMode { mode: Mode::DryRun }
        );
        assert_eq!(
            read(json!({"type": "setScope", "app": null})),
            UiCommand::SetScope { app: None }
        );
        assert_eq!(
            read(json!({"type": "taskAction", "taskId": 3, "action": "dismiss"})),
            UiCommand::TaskAction {
                task_id: json!(3),
                action: TaskVerb::Dismiss
            }
        );
        assert_eq!(
            read(json!({"type": "liveStart", "speak": true})),
            UiCommand::LiveStart {
                provider: None,
                speak: true
            }
        );
        assert_eq!(read(json!({"type": "stop"})), UiCommand::Stop);
        assert!(serde_json::from_value::<UiCommand>(json!({"type": "audio"})).is_err());
    }

    #[test]
    fn events_write_the_contract_json() {
        let write = |e: UiEvent| serde_json::to_value(e).unwrap();
        assert_eq!(
            write(UiEvent::Confirm {
                id: "c1".into(),
                summary: "press enter (send)".into(),
                countdown_s: 60.0,
                rect: Some([1, 2, 3, 4])
            }),
            json!({"type": "confirm", "id": "c1", "summary": "press enter (send)", "countdownS": 60.0, "rect": [1, 2, 3, 4]})
        );
        assert_eq!(
            write(UiEvent::Usage {
                task_id: json!(1),
                provider: "gemini".into(),
                model: "m".into(),
                input_tokens: Some(10),
                cached_tokens: None,
                output_tokens: Some(2),
                cost_usd: None,
                session_cost_usd: Some(0.5)
            }),
            json!({"type": "usage", "taskId": 1, "provider": "gemini", "model": "m", "inputTokens": 10,
                "cachedTokens": null, "outputTokens": 2, "costUsd": null, "sessionCostUsd": 0.5})
        );
        assert_eq!(
            write(UiEvent::Transcript {
                who: Who::You,
                text: "hi".into(),
                is_final: true
            }),
            json!({"type": "transcript", "who": "you", "text": "hi", "final": true})
        );
        assert_eq!(
            write(UiEvent::ConfirmClosed { id: "c1".into() }),
            json!({"type": "confirmClosed", "id": "c1"})
        );
    }

    use crate::fakes;
    use crate::safety::{UserEvent, UserEventKind};
    use crate::transport::{Incoming, MemTransport, mem_pair};
    use std::sync::Mutex;

    const WAIT: Duration = Duration::from_secs(5);
    const APP: TargetBinding = TargetBinding {
        pid: 4242,
        start_time: 1,
    };

    struct Rig {
        commands: Sender<UiCommand>,
        events: Receiver<UiEvent>,
        brains: Receiver<MemTransport>,
        user: Sender<UserEvent>,
    }

    fn rig() -> Rig {
        let (brain_tx, brains) = channel();
        let (user, user_rx) = channel();
        let user_rx = std::sync::Arc::new(std::sync::Mutex::new(user_rx));
        let connect = move || {
            let (client, mut brain) = mem_pair();
            let created =
                r#"{"type":"session.created","id":"e","session":"s","ts":1.0,"data":{"session":"s","brain":"b"}}"#;
            brain.send_text(created.into())?;
            brain_tx.send(brain).map_err(|e| e.to_string())?;
            Ok(client)
        };
        let make = move |app: Option<&str>| {
            if app == Some("missing") {
                return Err("no window of \"missing\"".into());
            }
            let target = app.map(|_| APP);
            let user_rx = user_rx.clone();
            Ok(HostBackends {
                backends: fakes::backends(target).0,
                target,
                user_events: Box::new(move || user_rx.lock().unwrap().try_iter().collect()),
            })
        };
        let mut cfg = ClientConfig::new("opendive-test/0.1");
        cfg.capabilities.push("routines".into());
        let (commands, events) = spawn(cfg, connect, make);
        Rig {
            commands,
            events,
            brains,
            user,
        }
    }

    impl Rig {
        fn send(&self, command: UiCommand) {
            self.commands.send(command).unwrap();
        }
        fn until(&self, want: impl Fn(&UiEvent) -> bool) -> UiEvent {
            let end = Instant::now() + WAIT;
            loop {
                let e = self.events.recv_timeout(end - Instant::now()).expect("no such event");
                if want(&e) {
                    return e;
                }
            }
        }
        fn ready(&self) -> MemTransport {
            let ready = |e: &UiEvent| {
                matches!(
                    e,
                    UiEvent::Connection {
                        state: ConnectionState::Ready,
                        ..
                    }
                )
            };
            self.until(ready);
            self.brains.recv_timeout(WAIT).unwrap()
        }
    }

    fn next(brain: &mut MemTransport, kind: &str) -> Value {
        let end = Instant::now() + WAIT;
        while Instant::now() < end {
            if let Some(Incoming::Text(t)) = brain.recv(Duration::from_millis(50)).unwrap() {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == kind {
                    return v["data"].clone();
                }
            }
        }
        panic!("the client never sent {kind}");
    }

    fn say(brain: &mut MemTransport, kind: &str, data: Value) {
        let env = json!({"type": kind, "id": "e", "session": "s", "ts": 1.0, "data": data});
        brain.send_text(env.to_string()).unwrap();
    }

    #[test]
    fn ui_commands_reach_the_brain_and_its_events_the_ui() {
        let rig = rig();
        let mut brain = rig.ready();
        rig.send(UiCommand::SendText { text: "hello".into() });
        next(&mut brain, ev::FRAME_META);
        assert_eq!(next(&mut brain, ev::INPUT_TEXT_APPEND)["text"], "hello");
        rig.send(UiCommand::TaskAction {
            task_id: json!(3),
            action: TaskVerb::Finish,
        });
        assert_eq!(next(&mut brain, ev::TASK_FINISH), json!({"task_id": 3}));
        rig.send(UiCommand::LiveStart {
            provider: None,
            speak: true,
        });
        assert_eq!(next(&mut brain, ev::LIVE_START)["speak"], true);
        rig.send(UiCommand::AudioEnd);
        next(&mut brain, ev::INPUT_AUDIO_END);
        say(&mut brain, ev::SAY, json!({"text": "Hi"}));
        rig.until(|e| *e == UiEvent::Say { text: "Hi".into() });
        say(
            &mut brain,
            ev::CONFIRM_REQUEST,
            json!({"confirm_id": "k", "summary": "Send it", "countdown_s": 60}),
        );
        rig.until(|e| matches!(e, UiEvent::Confirm { id, .. } if id == "k"));
        rig.send(UiCommand::ReplyConfirm {
            id: "k".into(),
            approved: true,
        });
        assert_eq!(next(&mut brain, ev::CONFIRM_REPLY)["approved"], true);
    }

    #[test]
    fn drive_needs_consent_and_a_new_session() {
        let rig = rig();
        let mut brain = rig.ready();
        assert_eq!(next(&mut brain, ev::SESSION_CREATE)["mode"], "dry-run");
        rig.send(UiCommand::SetMode { mode: Mode::Drive });
        rig.until(|e| matches!(e, UiEvent::Error { code, .. } if code == "drive_consent"));
        assert!(rig.brains.try_recv().is_err(), "still the same session");
        rig.send(UiCommand::SetMemory {
            text: "I am Sam".into(),
        });
        rig.send(UiCommand::DriveConsent { granted: true });
        rig.send(UiCommand::SetMode { mode: Mode::Drive });
        let mut brain = rig.ready();
        let create = next(&mut brain, ev::SESSION_CREATE);
        assert_eq!(
            (&create["mode"], &create["drive_consent"]),
            (&json!("drive"), &json!(true))
        );
        assert_eq!(next(&mut brain, ev::MEMORY_SET)["text"], "I am Sam", "sent again");
        rig.send(UiCommand::DriveConsent { granted: false });
        assert_eq!(next(&mut rig.ready(), ev::SESSION_CREATE)["mode"], "dry-run");
    }

    #[test]
    fn a_lost_brain_and_esc_twice_both_get_a_new_session() {
        let rig = rig();
        drop(rig.ready());
        rig.until(|e| {
            matches!(
                e,
                UiEvent::Connection {
                    state: ConnectionState::Lost,
                    ..
                }
            )
        });
        let _brain = rig.ready();
        for t in [1.0, 1.2] {
            let kind = UserEventKind::KeyDown { escape: true };
            rig.user.send(UserEvent { kind, tag: 0, t }).unwrap();
        }
        rig.until(|e| matches!(e, UiEvent::Stopped { .. }));
        rig.ready();
    }

    #[test]
    fn a_scope_that_cannot_be_opened_is_reported_and_can_be_changed() {
        let rig = rig();
        let _brain = rig.ready();
        let scope = |app: &str| UiCommand::SetScope { app: Some(app.into()) };
        rig.send(scope("missing"));
        rig.until(|e| matches!(e, UiEvent::Connection { state: ConnectionState::Lost, detail: Some(d) } if d.contains("missing")));
        rig.send(UiCommand::SendText { text: "hi".into() });
        rig.until(|e| matches!(e, UiEvent::Error { code, .. } if code == "not_connected"));
        rig.send(scope("FixtureApp"));
        assert_eq!(next(&mut rig.ready(), ev::SESSION_CREATE)["target_app"], "FixtureApp");
    }

    #[test]
    fn the_thread_ends_with_its_command_sender() {
        let rig = rig();
        let _brain = rig.ready();
        drop(rig.commands);
        let end = Instant::now() + WAIT;
        while let Ok(_) | Err(RecvTimeoutError::Timeout) = rig.events.recv_timeout(Duration::from_millis(50)) {
            assert!(Instant::now() < end, "the session thread still runs");
        }
    }

    struct StopsMidLine(Arc<Mutex<Option<Sender<UiCommand>>>>);

    impl crate::backend::Input for StopsMidLine {
        fn name(&self) -> &'static str {
            "test"
        }
        fn post(
            &mut self,
            _: &[crate::plan::PlannedEvent],
            _: Mode,
            _: Option<TargetBinding>,
        ) -> Result<&'static str, String> {
            Ok("test")
        }
        fn start_line(&mut self, _: Option<Instant>) {
            if let Some(commands) = self.0.lock().unwrap().take() {
                commands.send(UiCommand::Stop).unwrap();
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        fn release_all(&mut self) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
        fn held(&self) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn stop_does_not_wait_for_the_queued_lines_to_run() {
        let (brain_tx, brains) = channel();
        let connect = move || {
            let (client, mut brain) = mem_pair();
            let created =
                r#"{"type":"session.created","id":"e","session":"s","ts":1.0,"data":{"session":"s","brain":"b"}}"#;
            brain.send_text(created.into())?;
            brain_tx.send(brain).map_err(|e| e.to_string())?;
            Ok(client)
        };
        let slot = Arc::new(Mutex::new(None));
        let stop = slot.clone();
        let make = move |_: Option<&str>| {
            let mut backends = fakes::backends(None).0;
            backends.input = Box::new(StopsMidLine(stop.clone()));
            Ok(HostBackends {
                backends,
                target: None,
                user_events: Box::new(Vec::new),
            })
        };
        let (commands, _events) = spawn(ClientConfig::new("opendive-test/0.1"), connect, make);
        *slot.lock().unwrap() = Some(commands.clone());
        let mut brain: MemTransport = brains.recv_timeout(WAIT).unwrap();
        next(&mut brain, ev::SESSION_CREATE);
        let cmd = |id: &str| json!({"cmd_id": id, "line": "click 1 1"});
        say(&mut brain, ev::COMMANDS, json!({"cmds": [cmd("c1"), cmd("c2")]}));
        assert_eq!(next(&mut brain, ev::INPUT_NACK)["cmd_ids"], json!(["c2"]));
    }
}
