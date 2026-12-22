use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::backend::{AxAction, Backends, NEEDS_INPUT};
use crate::host::{self, ScreenRect, StepState, TakeoverBy, UiEvent};
use crate::lines::{self, Line};
use crate::links;
use crate::media::{self, MediaKind};
use crate::plan::{self, Mapping, PlannedEvent};
use crate::privacy::{self, AxNode, CaptureScope, FrameGuard, TargetBinding};
use crate::protocol::brain::{AxFocus, DrawBy, DrawEvent, DrawKind, InkShape};
use crate::protocol::*;
use crate::safety::{self, ConfirmPolicy, Decision, InputArbiter, UserEvent, UserEventKind};
use crate::transport::{Incoming, Transport};

mod confirm;
mod draw;

#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub client_name: String,
    pub mode: Mode,
    pub scope: CaptureScope,
    pub drive_consent: bool,
    pub confirm: ConfirmPolicy,
    pub confirmations: bool,
    pub platform: Option<String>,
    pub capabilities: Vec<String>,
}

fn offered(capabilities: &[String], one_app: bool) -> Vec<String> {
    let kept = |c: &&String| !(one_app && *c == "draw.visible");
    capabilities.iter().filter(kept).cloned().collect()
}

impl ClientConfig {
    pub fn new(client_name: &str) -> Self {
        ClientConfig {
            client_name: client_name.to_string(),
            mode: Mode::DryRun,
            scope: CaptureScope::FullScreen { display: 1 },
            drive_consent: false,
            confirm: ConfirmPolicy::Deny,
            confirmations: true,
            platform: platform_of(client_name).map(str::to_string),
            capabilities: CAPABILITIES.map(str::to_string).to_vec(),
        }
    }
}

pub type UserMonitor = Box<dyn FnMut() -> Vec<UserEvent>>;

const KEEP_FRAMES: usize = 120;
const DRAWING_SHOWS: Duration = Duration::from_secs(6);

type Area = [f64; 4];

struct Drawn {
    id: String,
    rect: Area,
    keep: bool,
    until: Option<Instant>,
}

const FOCUS_EVERY: Duration = Duration::from_millis(250);
const FOCUS_SETTLED: Duration = Duration::from_millis(1300);
const KEEP_TABLES: usize = 8;
const KEEP_MARKS: usize = 16;
const FRAMES_AFTER_RESULTS: [Duration; 2] = [Duration::ZERO, Duration::from_millis(250)];
const CONFIRM_GRACE: Duration = Duration::from_secs(1);
const USER_TYPING: Duration = Duration::from_secs(2);
const OWN_WINDOW: &str = "off_target_window: OpenDive does not act in its own windows";
const EXCLUDED: &str = "bad_command: the user excluded this app";

fn is_cell(e: &AxElement) -> bool {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let place = e.id.as_deref().and_then(|id| id.strip_prefix('r')?.split_once('c'));
    e.role == "cell" || place.is_some_and(|(row, col)| number(row) && number(col))
}

struct Table {
    name: String,
    target: TargetBinding,
    elements: Vec<AxElement>,
}

pub struct Client<T: Transport> {
    pub cfg: ClientConfig,
    t: T,
    b: Backends,
    started: Instant,
    ids: u64,
    pub session: Option<String>,
    seq: u32,
    frames: VecDeque<(u32, Mapping)>,
    guard: FrameGuard,
    tables: VecDeque<Table>,
    last_table: Option<(TargetBinding, Vec<AxElement>, [u32; 2])>,
    table_serial: u32,
    arbiter: InputArbiter,
    queue: VecDeque<WireCommand>,
    wake: Option<Instant>,
    finished: Vec<CommandResult>,
    stopped: bool,
    acting: bool,
    brain_busy: bool,
    halted: bool,
    confirms: Vec<(String, Instant)>,
    moves_ignored_until: Option<Instant>,
    front: Option<TargetBinding>,
    refocus: bool,
    typed: Option<Instant>,
    frames_due: Vec<Instant>,
    marks: VecDeque<(String, ScreenRect)>,
    sent_state: Option<(Vec<String>, Option<String>, Option<AxFocus>)>,
    ran: Option<(String, Instant, bool)>,
    focus: Option<AxFocus>,
    focus_read: Option<Instant>,
    live: bool,
    audio_seq: u32,
    drawn: Vec<Drawn>,
    draw_serial: u32,
    ui: Option<Sender<UiEvent>>,
    monitor: Option<UserMonitor>,
    stops_waiting: Arc<AtomicUsize>,
    pub log: Vec<String>,
    pub said: Vec<String>,
    pub labels: Vec<String>,
    pub results: Vec<CommandResult>,
}

impl<T: Transport> Client<T> {
    pub fn new(cfg: ClientConfig, t: T, b: Backends) -> Self {
        let guard = FrameGuard::new(&cfg.scope);
        Client {
            cfg,
            t,
            b,
            started: Instant::now(),
            ids: 0,
            session: None,
            seq: 0,
            frames: VecDeque::new(),
            guard,
            tables: VecDeque::new(),
            last_table: None,
            table_serial: 0,
            arbiter: InputArbiter::new(),
            queue: VecDeque::new(),
            wake: None,
            finished: Vec::new(),
            stopped: false,
            acting: false,
            brain_busy: false,
            halted: false,
            confirms: Vec::new(),
            moves_ignored_until: None,
            front: None,
            refocus: false,
            typed: None,
            frames_due: Vec::new(),
            marks: VecDeque::new(),
            sent_state: None,
            ran: None,
            focus: None,
            focus_read: None,
            live: false,
            audio_seq: 0,
            drawn: Vec::new(),
            draw_serial: 0,
            ui: None,
            monitor: None,
            stops_waiting: Arc::default(),
            log: Vec::new(),
            said: Vec::new(),
            labels: Vec::new(),
            results: Vec::new(),
        }
    }

    pub fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn wants_frames(&self) -> bool {
        self.brain_busy || self.live
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }

    fn send(&mut self, kind: &str, data: &impl Serialize) -> Result<(), String> {
        self.ids += 1;
        let text = encode(kind, self.session.as_deref(), self.now(), self.ids, data);
        self.t.send_text(text)
    }

    pub fn send_event(&mut self, kind: &str, data: &impl Serialize) -> Result<(), String> {
        if !CLIENT_TO_BRAIN.contains(&kind) {
            return Err(format!("not a client event: {kind}"));
        }
        self.refocus |= kind == ev::ANSWER_INSERT;
        self.send(kind, data)
    }

    pub fn send_audio(&mut self, pcm: &[u8]) -> Result<(), String> {
        self.audio_seq = self.audio_seq.wrapping_add(1);
        let frame = media::encode(MediaKind::AudioIn, self.now(), self.audio_seq, pcm);
        self.t.send_binary(frame)
    }

    pub fn set_ui(&mut self, ui: Sender<UiEvent>) {
        self.ui = Some(ui);
    }

    fn tell(&self, event: UiEvent) {
        if let Some(ui) = &self.ui {
            let _ = ui.send(event);
        }
    }

    fn binding(&self) -> Option<TargetBinding> {
        self.cfg.scope.binding()
    }

    fn readable(&mut self) -> Option<TargetBinding> {
        let target = self.binding().or_else(|| self.b.ax.foreground())?;
        (target.pid != std::process::id() && !self.b.capture.excluded(target.pid)).then_some(target)
    }

    pub fn start(&mut self, timeout: Duration) -> Result<SessionCreated, String> {
        let mut modes = vec![Mode::DryRun];
        if self.cfg.mode != Mode::DryRun {
            modes.push(self.cfg.mode);
        }
        let target_app = match &self.cfg.scope {
            CaptureScope::Private { name, .. } => Some(name.clone()),
            CaptureScope::FullScreen { .. } => None,
        };
        let mut displays = self.b.capture.displays();
        if self.cfg.platform.as_deref() == Some("windows")
            && let CaptureScope::Private { display, .. } = self.cfg.scope
            && let Some(index) = displays.iter().position(|d| d.id == display)
        {
            displays[..=index].rotate_right(1);
        }
        let capabilities = offered(&self.cfg.capabilities, target_app.is_some());
        let create = SessionCreate {
            client: self.cfg.client_name.clone(),
            displays,
            modes,
            mode: self.cfg.mode,
            input_backend: if self.cfg.mode.posts_nothing() {
                "dry-run".into()
            } else {
                self.b.input.name().into()
            },
            target_app,
            capabilities,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
            confirmations: (!self.cfg.confirmations).then_some(false),
            platform: self.cfg.platform.clone(),
        };
        self.send(ev::SESSION_CREATE, &create)?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(BrainEvent::SessionCreated(c)) = self.pump(deadline - Instant::now())? {
                return Ok(c);
            }
        }
        Err("no session.created from the brain".into())
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.refocus = false;
        self.brain_busy = true;
        self.send(ev::INPUT_TEXT_APPEND, &json!({ "text": text }))
    }

    pub fn capture_once(&mut self) -> Result<bool, String> {
        if self.stopped || self.guard.tripped().is_some() {
            return Ok(false);
        }
        if let Err(e) = self.raise_target() {
            self.log.push(format!("the app did not come back to the front: {e}"));
        }
        let display = self.cfg.scope.display();
        let bounds = self.b.capture.display_bounds(display).ok_or("unknown display")?;
        let windows = self.b.capture.windows();
        let plan = match privacy::plan_capture(&self.cfg.scope, bounds, &windows) {
            Ok(p) => p,
            Err(why) => {
                self.log.push(format!("no frame: {why:?}"));
                return Ok(false);
            }
        };
        let captured = self.now();
        let frame = self.b.capture.grab(display, &plan)?;
        if !self.guard.allow(frame.owner, self.b.probe.as_ref()) {
            self.log
                .push(format!("capture stopped: {}", self.guard.tripped().unwrap_or("guard")));
            return Ok(false);
        }
        self.seq += 1;
        let seq = self.seq;
        self.b.input.note_frame(seq);
        let size = [frame.width, frame.height];
        self.t
            .send_binary(media::encode(MediaKind::ScreenFrame, self.now(), seq, &frame.jpeg))?;
        let private = plan.keep.is_some();
        let shown = self.b.capture.displays().into_iter().find(|d| {
            let [x, y] = d.origin;
            [x, y, d.width_pt, d.height_pt] == bounds
        });
        let meta = FrameMeta {
            seq,
            width: frame.width,
            height: frame.height,
            display: shown.map_or(display, |d| d.id),
            scale: frame.width as f64 / plan.region[2],
            changed_rect: None,
            region: private.then_some(plan.region),
            windows: plan.windows,
            captured: Some(captured),
        };
        self.send(ev::FRAME_META, &meta)?;
        self.frames.push_back((
            seq,
            Mapping {
                region: plan.region,
                frame: size,
            },
        ));
        while self.frames.len() > KEEP_FRAMES {
            self.frames.pop_front();
        }
        let target = self.readable();
        if target.is_some() && self.confirms.is_empty() && !self.refocus {
            self.front = target;
        }
        if self.cfg.capabilities.iter().any(|c| c == "ax.elements") {
            match target {
                Some(target) => self.send_table(target, seq, plan.region, size)?,
                None => self.send_no_table(seq, size)?,
            }
        }
        Ok(true)
    }

    pub fn frame_due(&mut self) -> bool {
        let now = Instant::now();
        let before = self.frames_due.len();
        self.frames_due.retain(|t| *t > now);
        self.frames_due.len() < before
    }

    fn send_no_table(&mut self, seq: u32, size: [u32; 2]) -> Result<(), String> {
        if self.last_table.take().is_none() {
            return Ok(());
        }
        self.table_serial += 1;
        self.send(
            ev::AX_ELEMENTS,
            &AxElements {
                table: format!("t{}", self.table_serial),
                frame_seq: seq,
                frame: size,
                elements: Some(Vec::new()),
                truncated: None,
                unchanged: None,
            },
        )
    }

    fn send_table(&mut self, target: TargetBinding, seq: u32, region: [f64; 4], size: [u32; 2]) -> Result<(), String> {
        let tree = match self.b.ax.tree(target, region, size) {
            Ok(tree) => tree,
            Err(e) => {
                self.log.push(format!("no elements: {e}"));
                return self.send_no_table(seq, size);
            }
        };
        let (elements, truncated) = privacy::element_table(&tree, target, size);
        if self.last_table.as_ref() == Some(&(target, elements.clone(), size))
            && let Some(last) = self.tables.back()
        {
            let table = last.name.clone();
            return self.send(
                ev::AX_ELEMENTS,
                &AxElements {
                    table,
                    frame_seq: seq,
                    frame: size,
                    elements: None,
                    truncated: None,
                    unchanged: Some(true),
                },
            );
        }
        self.table_serial += 1;
        let table = format!("t{}", self.table_serial);
        self.tables.push_back(Table {
            name: table.clone(),
            target,
            elements: elements.clone(),
        });
        while self.tables.len() > KEEP_TABLES {
            self.tables.pop_front();
        }
        self.last_table = Some((target, elements.clone(), size));
        self.send(
            ev::AX_ELEMENTS,
            &AxElements {
                table,
                frame_seq: seq,
                frame: size,
                elements: Some(elements),
                truncated: truncated.then_some(true),
                unchanged: None,
            },
        )
    }

    pub fn pump(&mut self, timeout: Duration) -> Result<Option<BrainEvent>, String> {
        self.expire_confirms()?;
        let now = Instant::now();
        self.erase(|d| d.until.is_some_and(|t| t <= now));
        let left = |t: Instant| t.saturating_duration_since(Instant::now());
        let next = self.wake.into_iter().chain(self.confirms.iter().map(|c| c.1));
        let next = next.chain(self.drawn.iter().filter_map(|d| d.until)).min();
        let timeout = next.map_or(timeout, |t| timeout.min(left(t)));
        let text = match self.t.recv(timeout)? {
            None => {
                self.b.capture.idle();
                return self.run_queue().map(|_| None);
            }
            Some(Incoming::Binary(b)) => {
                if let Ok((MediaKind::VoiceOut, _, _, pcm)) = media::decode(&b) {
                    self.tell(UiEvent::AgentAudio(pcm.to_vec()));
                }
                return Ok(None);
            }
            Some(Incoming::Closed) => return Err("brain closed the session".into()),
            Some(Incoming::Text(t)) => t,
        };
        let event = BrainEvent::parse(&text)?;
        self.handle(&event)?;
        Ok(Some(event))
    }

    fn handle(&mut self, event: &BrainEvent) -> Result<(), String> {
        if let Some(e) = host::ui_event(event) {
            self.tell(e);
        }
        match event {
            BrainEvent::SessionCreated(c) => self.session = Some(c.session.clone()),
            BrainEvent::Label(l) => {
                self.brain_busy = !matches!(l.label.as_str(), "Paused" | "Listening" | "Idle");
                if matches!(l.label.as_str(), "Paused" | "Listening") {
                    self.queue.clear();
                    self.wake = None;
                    self.acting = false;
                    self.halted = false;
                    self.refocus = false;
                    self.close_confirms();
                    self.release_input();
                }
                self.labels.push(l.label.clone());
            }
            BrainEvent::Say(s) => self.said.push(s.text.clone()),
            BrainEvent::InkDraw(d) if matches!(d.shape, InkShape::Clear) => self.erase(|_| true),
            BrainEvent::InkDraw(d) => {
                if let Some((_, m)) = self.frames.back() {
                    let shows = d.ttl_ms.map_or(DRAWING_SHOWS, Duration::from_millis);
                    self.show(host::ink(d, m), None, Some(Instant::now() + shows));
                }
            }
            BrainEvent::Error(e) => self.log.push(format!("brain error {}: {}", e.code, e.message)),
            BrainEvent::Commands(c) => {
                self.queue.extend(c.cmds.iter().cloned());
                self.run_queue()?;
            }
            BrainEvent::ConfirmRequest(r) if self.cfg.confirm == ConfirmPolicy::Ask && !self.stopped => {
                let countdown = Duration::try_from_secs_f64(r.countdown_s).unwrap_or_default();
                let ends = Instant::now() + countdown.min(Duration::from_secs(3600));
                self.confirms.push((r.confirm_id.clone(), ends));
                let mark = self.marks.iter().find(|(id, _)| Some(id) == r.cmd_id.as_ref());
                self.tell(UiEvent::Confirm {
                    id: r.confirm_id.clone(),
                    summary: r.summary.clone(),
                    countdown_s: r.countdown_s,
                    rect: mark.map(|(_, rect)| *rect),
                });
            }
            BrainEvent::ConfirmRequest(r) => {
                let approved = self.cfg.confirm == ConfirmPolicy::Approve && !self.stopped;
                self.log.push(format!("confirm {:?}: {}", approved, r.summary));
                self.send(
                    ev::CONFIRM_REPLY,
                    &ConfirmReply {
                        confirm_id: r.confirm_id.clone(),
                        approved,
                    },
                )?;
            }
            BrainEvent::AxQuery(q) => {
                let (elements, frame) = match (self.readable(), self.frames.back().map(|(_, m)| *m)) {
                    (Some(target), Some(m)) => {
                        let tree = self.b.ax.tree(target, m.region, m.frame).unwrap_or_else(|e| {
                            self.log.push(format!("no elements: {e}"));
                            Vec::new()
                        });
                        (privacy::element_table(&tree, target, m.frame).0, Some(m.frame))
                    }
                    _ => (Vec::new(), None),
                };
                let app = match &self.cfg.scope {
                    CaptureScope::Private { name, .. } => Some(name.clone()),
                    CaptureScope::FullScreen { .. } => None,
                };
                self.send(
                    ev::AX_RESULT,
                    &AxResult {
                        query_id: q.query_id.clone(),
                        app,
                        elements,
                        frame,
                    },
                )?;
            }
            BrainEvent::SafetyStarted(s) => {
                let mapping = self.frames.iter().find(|(f, _)| Some(*f) == s.frame_seq);
                if let (Some(p), Some((_, m))) = (&s.target, mapping) {
                    let rect = self.mark(m, p.x as i64, p.y as i64).0;
                    self.marks.push_back((s.cmd_id.clone(), rect));
                    if self.marks.len() > KEEP_MARKS {
                        self.marks.pop_front();
                    }
                }
            }
            BrainEvent::LiveState(l) => {
                self.live = l.on;
                if let Some(message) = l.error.clone() {
                    self.tell(UiEvent::Error {
                        code: "live".into(),
                        message,
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn mark(&self, m: &Mapping, x: i64, y: i64) -> (ScreenRect, Option<String>) {
        let listed = self.last_table.iter().flat_map(|(_, els, _)| els);
        let under = listed.filter(|e| (e.x..e.x + e.w).contains(&x) && (e.y..e.y + e.h).contains(&y));
        match under.min_by_key(|e| e.w * e.h) {
            Some(e) => (host::on_screen(m, [e.x, e.y, e.w, e.h]), host::name(e)),
            None => (host::on_screen(m, [x - 16, y - 16, 32, 32]), None),
        }
    }

    fn step(&self, c: &WireCommand) -> Option<(String, Option<ScreenRect>)> {
        let line = lines::parse(&c.line).ok().filter(Line::posts_input)?;
        let seq = c.frame_seq.or(c.seq);
        let mapping = self.frames.iter().find(|(s, _)| Some(*s) == seq).map(|(_, m)| m);
        let (rect, name) = match (&c.element, line.point(), mapping) {
            (Some(r), _, Some(m)) => {
                let table = self.tables.iter().find(|t| t.name == r.table);
                let el = table.and_then(|t| t.elements.iter().find(|e| e.n == Some(r.n)));
                (
                    el.map(|e| host::on_screen(m, [e.x, e.y, e.w, e.h])),
                    el.and_then(host::name),
                )
            }
            (None, Some((x, y)), Some(m)) => {
                let (rect, name) = self.mark(m, x, y);
                (Some(rect), name)
            }
            _ => (None, None),
        };
        Some((host::step_text(&line, name.as_deref()), rect))
    }

    fn run_queue(&mut self) -> Result<(), String> {
        while let Some(c) = self.queue.front().cloned() {
            if self.poll_user()? != Decision::Ignore || self.stops_waiting.load(Ordering::SeqCst) > 0 {
                break;
            }
            if let Ok(Line::Wait { ms }) = lines::parse(&c.line)
                && !self.stopped
            {
                let now = Instant::now();
                if now < *self.wake.get_or_insert(now + Duration::from_millis(ms)) {
                    break;
                }
                self.wake = None;
            }
            let step = self.step(&c);
            let began = Instant::now();
            let event = |state, detail, seconds| {
                step.clone().map(|(text, rect)| UiEvent::Step {
                    id: c.cmd_id.clone(),
                    text,
                    state,
                    rect,
                    detail,
                    seconds,
                })
            };
            event(StepState::Started, None, None)
                .into_iter()
                .for_each(|e| self.tell(e));
            let result = self.execute(&c);
            let state = if result.ok { StepState::Done } else { StepState::Failed };
            let seconds = Some(began.elapsed().as_secs_f64());
            event(state, result.error.clone(), seconds)
                .into_iter()
                .for_each(|e| self.tell(e));
            self.finished.push(result);
            self.queue.pop_front();
        }
        self.send_results()
    }

    fn send_results(&mut self) -> Result<(), String> {
        if self.finished.is_empty() {
            return Ok(());
        }
        let results = std::mem::take(&mut self.finished);
        self.results.extend(results.iter().cloned());
        self.frames_due = FRAMES_AFTER_RESULTS.map(|d| Instant::now() + d).to_vec();
        self.send(ev::COMMAND_RESULTS, &CommandResults { results })
    }

    fn execute(&mut self, c: &WireCommand) -> CommandResult {
        let outcome = self.run(c);
        self.ran = Some((c.cmd_id.clone(), Instant::now(), false));
        let at = self.now();
        match outcome {
            Ok(observed) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(observed),
            },
            Err(error) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some(error),
                observed: None,
            },
        }
    }

    fn run(&mut self, c: &WireCommand) -> Result<Value, String> {
        if self.stopped {
            return Err("bad_command: stopped by the user".into());
        }
        if self.halted {
            return Err("bad_command: interrupted by the user".into());
        }
        if let Some(line) = crate::draw::parse(&c.line) {
            self.draw(c, line.map_err(|e| format!("bad_command: {e}"))?)?;
            return Ok(json!({ "via": "overlay" }));
        }
        let line = lines::parse(&c.line).map_err(|e| format!("bad_command: {e}"))?;
        if !line.posts_input() {
            return Ok(json!({ "via": "noop" }));
        }
        let target = self.binding();
        safety::check_mode(self.cfg.mode, c.mode, self.cfg.drive_consent, target.is_some())?;
        self.acting = true;
        self.b.input.start_line(self.moves_ignored_until);
        if line.is_element() {
            return self.run_element(c, &line);
        }
        if matches!(&line, Line::Release { key } if key == "all") {
            if self.cfg.mode == Mode::DryRun {
                return Ok(json!({ "via": "dry-run", "planned": ["release all"] }));
            }
            let released = self.release(false);
            return Ok(json!({ "via": "hid-events", "released": released }));
        }
        if let Line::Open { target } = &line {
            return self.open(target);
        }
        let seq = c.frame_seq.or(c.seq).ok_or("no_frame_mapping")?;
        let mapping = self
            .frames
            .iter()
            .find(|(s, _)| *s == seq)
            .map(|(_, m)| *m)
            .ok_or("no_frame_mapping")?;
        let mut events = plan::plan(&line, &mapping)?;
        if self.cfg.mode == Mode::DryRun {
            let planned: Vec<String> = events.iter().map(ToString::to_string).collect();
            return Ok(json!({ "via": "dry-run", "planned": planned }));
        }
        self.refocus_target()?;
        if let Some(app) = target {
            self.uncover(app)?;
        }
        let keyed = matches!(line, Line::Type { .. } | Line::Press { .. } | Line::Hold { .. });
        if keyed && self.cfg.mode == Mode::Drive {
            self.b.input.check_front(seq)?;
        }
        self.relocate(&mut events, seq)?;
        let via = self.post(&events, target)?;
        Ok(json!({ "via": via }))
    }

    fn refocus_target(&mut self) -> Result<(), String> {
        if self.raise_target()? {
            self.capture_once()?;
        }
        Ok(())
    }

    fn uncover(&mut self, app: TargetBinding) -> Result<(), String> {
        if self.cfg.mode != Mode::Drive || self.b.ax.foreground() == Some(app) {
            return Ok(());
        }
        if self.poll_user()? != Decision::Ignore || self.stopped {
            return Err("bad_command: interrupted by the user".into());
        }
        if self.typed.is_some_and(|t| t.elapsed() < USER_TYPING) {
            return Err(
                "off_target_window: another app covers the target and the user is typing in it; \
                        wait a moment, then try again"
                    .into(),
            );
        }
        const STUCK: &str = "off_target_window: another app covers the target and Windows would not \
                             bring it forward; ask the user to switch to it";
        self.b.input.bring_to_front(app).map_err(|_| STUCK)?;
        if self.b.ax.foreground() != Some(app) {
            return Err(STUCK.into());
        }
        self.capture_once()?;
        Ok(())
    }

    fn raise_target(&mut self) -> Result<bool, String> {
        if !self.refocus || !self.confirms.is_empty() {
            return Ok(false);
        }
        let app = self.front.filter(|_| self.cfg.mode == Mode::Drive);
        let covered = app.filter(|app| self.b.ax.foreground() != Some(*app));
        if let Some(app) = covered {
            self.b.input.bring_to_front(app)?;
            if self.b.ax.foreground() != Some(app) {
                return Err("off_target_window".into());
            }
        }
        self.refocus = false;
        Ok(covered.is_some())
    }

    fn relocate(&mut self, events: &mut [PlannedEvent], seq: u32) -> Result<(), String> {
        let is_move = |e: &&PlannedEvent| matches!(e, PlannedEvent::MouseMove { .. });
        let points = events.iter().filter(is_move).count();
        let (mut i, mut shift) = (0, (0.0, 0.0));
        for e in events {
            if let PlannedEvent::MouseMove { x, y } = e {
                i += 1;
                if i == 1 || i == points {
                    let (nx, ny) = self.b.input.locate(seq, *x, *y)?;
                    shift = (nx - *x, ny - *y);
                }
                (*x, *y) = (*x + shift.0, *y + shift.1);
            }
        }
        Ok(())
    }

    fn check_excluded(&mut self, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<(), String> {
        let mut points = events
            .iter()
            .filter_map(|e| match e {
                PlannedEvent::MouseMove { x, y } => Some((*x, *y)),
                _ => None,
            })
            .peekable();
        let apps: Vec<TargetBinding> = if let Some(target) = target {
            vec![target]
        } else if points.peek().is_none() {
            self.b.ax.foreground().into_iter().collect()
        } else {
            let windows = self.b.capture.windows();
            let top = |(x, y): (f64, f64)| {
                let under = |w: &&privacy::WindowInfo| {
                    let [left, top, width, height] = w.rect;
                    w.on_screen
                        && w.owner.pid != std::process::id()
                        && (left..left + width).contains(&x)
                        && (top..top + height).contains(&y)
                };
                windows.iter().find(under).map(|w| w.owner)
            };
            points.filter_map(top).collect()
        };
        apps.iter().try_for_each(|t| self.check_app(t.pid))
    }

    fn check_app(&self, pid: u32) -> Result<(), String> {
        if pid == std::process::id() {
            return Err(OWN_WINDOW.into());
        }
        if self.b.capture.excluded(pid) {
            return Err(EXCLUDED.into());
        }
        Ok(())
    }

    fn post(&mut self, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<&'static str, String> {
        self.check_excluded(events, target)?;
        match self.b.input.post(events, self.cfg.mode, target) {
            Ok(via) => Ok(via),
            Err(e) => {
                let released = self.release_input();
                if !released.is_empty() {
                    self.log.push(format!("released after a failed post: {released:?}"));
                }
                Err(e)
            }
        }
    }

    pub fn release_input(&mut self) -> Vec<String> {
        self.release(true)
    }

    fn release(&mut self, back: bool) -> Vec<String> {
        if self.cfg.mode.posts_nothing() {
            return Vec::new();
        }
        let res = if back {
            self.b.input.let_go()
        } else {
            self.b.input.release_all()
        };
        match res {
            Ok(names) => names,
            Err(e) => {
                self.log.push(format!("release failed: {e}"));
                Vec::new()
            }
        }
    }

    pub fn set_user_monitor(&mut self, monitor: UserMonitor) {
        self.monitor = Some(monitor);
    }

    pub fn set_stops_waiting(&mut self, stops: Arc<AtomicUsize>) {
        self.stops_waiting = stops;
    }

    pub fn poll_user(&mut self) -> Result<Decision, String> {
        let events = match self.monitor.as_mut() {
            Some(m) => m(),
            None => return Ok(Decision::Ignore),
        };
        let mut strongest = Decision::Ignore;
        for e in events {
            match self.on_user_event(e)? {
                Decision::KillAll => strongest = Decision::KillAll,
                Decision::Interrupt if strongest == Decision::Ignore => strongest = Decision::Interrupt,
                _ => {}
            }
        }
        Ok(strongest)
    }

    fn open(&mut self, name: &str) -> Result<Value, String> {
        let app = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
        if let CaptureScope::Private { name: target, .. } = &self.cfg.scope
            && app(name) != app(target)
        {
            return Err("off_target_app".into());
        }
        if let Some(why) = links::link_error(name) {
            return Err(why.into());
        }
        if self.cfg.mode == Mode::DryRun {
            return Ok(json!({ "via": "dry-run", "planned": ["open"] }));
        }
        if self.cfg.mode == Mode::Background {
            return Ok(json!({ "via": "noop" }));
        }
        let seen = self.b.input.open(name.trim())?;
        self.refocus = false;
        self.capture_once()?;
        let front = seen.and_then(|pid| self.b.probe.name(pid));
        Ok(json!({ "via": "noop", "front": front }))
    }

    fn run_element(&mut self, c: &WireCommand, line: &Line) -> Result<Value, String> {
        if self.tables.is_empty() && self.binding().is_none() {
            return Err("no_target_app".into());
        }
        let r = c.element.as_ref().ok_or("bad_command: element line without a table")?;
        let n = match line {
            Line::PressElement { n } | Line::TypeElement { n, .. } | Line::FocusElement { n } => *n,
            _ => unreachable!(),
        };
        if n != r.n {
            return Err("bad_command: element id differs from the table reference".into());
        }
        let table = self.tables.iter().find(|t| t.name == r.table).ok_or("stale_target")?;
        self.check_app(table.target.pid)?;
        let (target, current) = self.reread(r)?;
        let m = self.frames.back().map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let action = match line {
            Line::PressElement { .. } => AxAction::Press,
            Line::FocusElement { .. } => AxAction::Focus,
            Line::TypeElement { text, .. } => AxAction::Insert(text.clone()),
            _ => unreachable!(),
        };
        if current.enabled == Some(false) && action != AxAction::Focus {
            return Err("element_disabled".into());
        }
        let read_back = json!({ "role": current.role, "title": current.title, "label": current.label });
        if self.cfg.mode == Mode::DryRun {
            let verb = match action {
                AxAction::Press => "press",
                AxAction::Focus => "focus",
                AxAction::Insert(_) => "insert",
            };
            return Ok(json!({ "via": "dry-run", "planned": [format!("ax {verb} #{n}")], "element": read_back }));
        }
        match self.b.ax.act(target, &current, &action) {
            Ok(via) => Ok(json!({ "via": via, "element": read_back })),
            Err(e) if e != NEEDS_INPUT => Err(e),
            Err(_) if self.cfg.mode != Mode::Drive => {
                Err("bad_command: this element takes only real mouse and keyboard input (drive mode)".into())
            }
            Err(_) => {
                let (via, verified) = self.act_by_input(target, &current, action, &m)?;
                Ok(json!({ "via": via, "element": read_back, "verified": verified }))
            }
        }
    }

    fn reread(&mut self, r: &ElementRef) -> Result<(TargetBinding, AxElement), String> {
        let table = self.tables.iter().find(|t| t.name == r.table).ok_or("stale_target")?;
        let target = table.target;
        let el = table
            .elements
            .iter()
            .find(|e| e.n == Some(r.n))
            .cloned()
            .ok_or("stale_target")?;
        let m = self.frames.back().map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let tree = self.b.ax.tree(target, m.region, m.frame)?;
        let (now, _) = privacy::element_table(&tree, target, m.frame);
        let same = |e: &AxElement| {
            e.role == el.role
                && (
                    e.title.as_ref(),
                    e.label.as_ref(),
                    e.placeholder.as_ref(),
                    e.id.as_ref(),
                ) == (
                    el.title.as_ref(),
                    el.label.as_ref(),
                    el.placeholder.as_ref(),
                    el.id.as_ref(),
                )
                && (e.x - el.x).abs() <= 1
                && (e.y - el.y).abs() <= 1
                && (e.w - el.w).abs() <= 1
                && (e.h - el.h).abs() <= 1
        };
        Ok((target, now.into_iter().find(same).ok_or("stale_target")?))
    }

    fn act_by_input(
        &mut self,
        target: TargetBinding,
        el: &AxElement,
        action: AxAction,
        m: &Mapping,
    ) -> Result<(&'static str, Option<bool>), String> {
        let click = Line::Click {
            x: el.x + el.w / 2,
            y: el.y + el.h / 2,
            button: lines::Button::Left,
            count: 1,
        };
        self.refocus_target()?;
        self.uncover(target)?;
        let via = self.post(&plan::plan(&click, m)?, Some(target))?;
        let AxAction::Insert(text) = action else {
            return Ok((via, None));
        };
        if matches!(el.role.as_str(), "field" | "combobox") && !is_cell(el) {
            let all = Line::Press {
                keys: vec!["control".into(), "a".into()],
            };
            self.post(&plan::plan(&all, m)?, Some(target))?;
        }
        let typed = Line::Type { text: text.clone() };
        let via = self.post(&plan::plan(&typed, m)?, Some(target))?;
        if text.contains(['\t', '\n']) {
            return Ok((via, None));
        }
        let want = text.to_lowercase();
        let mut seen = None;
        for _ in 0..6 {
            let value = self.b.ax.read_value(target, el);
            seen = value.map(|v| v.to_lowercase().contains(&want));
            if seen != Some(false) {
                return Ok((via, seen));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if is_cell(el) {
            return Ok((via, seen));
        }
        Err(
            "bad_command: typed, but the element does not show the text yet: look at the screen before typing it again"
                .into(),
        )
    }

    pub fn on_user_event(&mut self, e: UserEvent) -> Result<Decision, String> {
        let leaving_confirm = matches!(e.kind, UserEventKind::MouseMove { .. })
            && self.moves_ignored_until.is_some_and(|t| Instant::now() < t);
        let busy = self.cfg.mode == Mode::Drive
            && self.confirms.is_empty()
            && !leaving_confirm
            && (self.acting || !self.queue.is_empty() || !self.b.input.held().is_empty());
        if matches!(e.kind, UserEventKind::KeyDown { .. }) && e.tag != safety::EVENT_TAG {
            self.typed = Some(Instant::now());
        }
        if matches!(e.kind, UserEventKind::KeyDown { escape: true })
            && e.tag != safety::EVENT_TAG
            && !self.drawn.is_empty()
        {
            self.erase(|_| true);
            let cleared = DrawEvent {
                kind: DrawKind::Cleared,
                ids: None,
                by: Some(DrawBy::User),
            };
            self.send(ev::DRAW_EVENT, &cleared)?;
        }
        let d = self.arbiter.observe(e, busy);
        match d {
            Decision::Ignore => {}
            Decision::Interrupt => {
                let by = match e.kind {
                    UserEventKind::KeyDown { .. } | UserEventKind::KeyUp => TakeoverBy::Keyboard,
                    _ => TakeoverBy::Mouse,
                };
                self.tell(UiEvent::Takeover { by });
                self.interrupt(NackScope::UserInput)?;
            }
            Decision::KillAll => {
                self.stopped = true;
                self.tell(UiEvent::Stopped {
                    reason: "Esc pressed twice".into(),
                });
                self.interrupt(NackScope::Escape)?;
            }
        }
        Ok(d)
    }

    pub fn stop(&mut self) -> Result<(), String> {
        self.interrupt(NackScope::UserInput)?;
        if self.live {
            self.send(ev::LIVE_STOP, &json!({}))?;
        }
        self.tell(UiEvent::Stopped {
            reason: "You pressed Stop".into(),
        });
        Ok(())
    }

    fn interrupt(&mut self, scope: NackScope) -> Result<(), String> {
        self.erase(|_| true);
        self.acting = false;
        self.halted = self.brain_busy;
        self.refocus = false;
        self.close_confirms();
        let released = self.release_input();
        self.wake = None;
        let cmd_ids: Vec<String> = self.queue.drain(..).map(|c| c.cmd_id).collect();
        let at = self.now();
        self.finished.extend(cmd_ids.iter().map(|id| CommandResult {
            cmd_id: id.clone(),
            ok: false,
            at,
            error: Some("bad_command: interrupted by the user".into()),
            observed: None,
        }));
        let nack = InputNack {
            scope,
            cmd_ids,
            released,
        };
        self.send(ev::INPUT_NACK, &nack)?;
        self.send_results()
    }

    fn read_focus(&mut self, front: Option<TargetBinding>) {
        if self.cfg.mode.posts_nothing() || self.focus_read.is_some_and(|t| t.elapsed() < FOCUS_EVERY) {
            return;
        }
        self.focus_read = Some(Instant::now());
        let after_cmd = self.ran.as_ref().map(|(id, ..)| id.clone());
        let target = front.filter(|f| self.readable() == Some(*f));
        self.focus = target
            .and_then(|t| self.b.ax.focused(t))
            .map(|f| AxFocus { after_cmd, ..f });
    }

    fn front_name(&mut self, front: Option<TargetBinding>) -> Option<String> {
        let front = front.filter(|f| f.pid != std::process::id() && !self.b.capture.excluded(f.pid))?;
        self.b.probe.name(front.pid)
    }

    pub fn sync_state(&mut self) -> Result<(), String> {
        let held = self.b.input.held();
        let front = self.b.ax.foreground();
        let settled = matches!(&self.ran, Some((_, at, false)) if at.elapsed() >= FOCUS_SETTLED);
        if settled {
            self.focus_read = None;
        }
        self.read_focus(front);
        let name = self.front_name(front);
        let name = privacy::frontmost_for_wire(front, &self.cfg.scope, name);
        let state = (held.clone(), name, self.focus.clone());
        if self.sent_state.as_ref() == Some(&state) && !(settled && self.focus.is_some()) {
            return Ok(());
        }
        if settled && let Some((.., reported)) = &mut self.ran {
            *reported = true;
        }
        self.sent_state = Some(state);
        let (x, y) = self.arbiter.pointer().unwrap_or_default();
        let pointer = Point {
            x: x as f64,
            y: y as f64,
        };
        self.send_state(held, pointer, front)
    }

    pub fn send_state(
        &mut self,
        held: Vec<String>,
        pointer: Point,
        frontmost: Option<TargetBinding>,
    ) -> Result<(), String> {
        let name = self.front_name(frontmost);
        let state = ClientState {
            held,
            frontmost_app: privacy::frontmost_for_wire(frontmost, &self.cfg.scope, name),
            pointer,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
            ax_focus: self.focus.clone(),
        };
        self.send(ev::CLIENT_STATE, &state)
    }
}

impl<T: Transport> Drop for Client<T> {
    fn drop(&mut self) {
        let _ = self.release_input();
        self.close_confirms();
        if self.live {
            self.tell(UiEvent::Live {
                on: false,
                provider: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_app_capture_never_claims_the_drawings_are_in_it() {
        let caps = ["draw".to_string(), "draw.visible".to_string()];
        assert_eq!(offered(&caps, false), caps);
        assert_eq!(offered(&caps, true), ["draw"]);
    }
}
