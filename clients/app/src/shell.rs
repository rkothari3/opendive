use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use opendive_client_core::host::{self, ConnectionState, TaskVerb, UiCommand, UiEvent};
use opendive_client_core::protocol::Mode;
use opendive_client_core::safety::set_takeover_px;
use opendive_windows::win;
use serde::Serialize;
use serde_json::{Value, json};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, RunEvent, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::brain::{self, BrainState, Supervisor};
use crate::handsfree::{HandsFree, Out};
use crate::history::{Entry, History};
use crate::icon::{self, Activity};
use crate::overlay::{self, Overlays};
use crate::settings::{self, Prefs, Settings};
use crate::voice::{self, Heard, Voice};
use crate::{accounts, audio, checkup, creds, demo, geometry, library, session, sys, updates};

const EARLY_BYTES: usize = 15 * 2 * opendive_voice::RATE as usize;
const BAR_WIDTH: f64 = 440.0;
const IN_BACKGROUND: &str = "--background";
const PAGES: [&str; 12] = [
    "setup",
    "history",
    "routines",
    "memory",
    "accounts",
    "general",
    "voice",
    "models",
    "safety",
    "shortcuts",
    "privacy",
    "about",
];

struct App {
    demo: bool,
    settings_path: PathBuf,
    log_dir: PathBuf,
    settings: Mutex<Settings>,
    history: Mutex<History>,
    session: Mutex<Option<Sender<UiCommand>>>,
    brain: Mutex<Option<Supervisor>>,
    port: u16,
    own_brain: String,
    brain_up: AtomicBool,
    running: Mutex<Option<brain::Launch>>,
    excluded: Arc<Mutex<String>>,
    voice: Option<Voice>,
    live: AtomicBool,
    early: Mutex<Option<Vec<Vec<u8>>>>,
    hands_free: Mutex<Option<HandsFree>>,
    activity: Mutex<Activity>,
    front: Mutex<Option<sys::Front>>,
    scope: Mutex<Option<String>>,
    sees: Mutex<Option<MenuItem<tauri::Wry>>>,
    shortcuts: Mutex<Option<(Shortcut, Shortcut)>>,
    shortcut_problem: Mutex<Option<String>>,
    update: Mutex<Option<Value>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Serialize, Clone, Debug)]
struct Refusal {
    code: &'static str,
    message: String,
}

fn refuse(code: &'static str, message: &str) -> Refusal {
    Refusal {
        code,
        message: message.into(),
    }
}

impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Self { code: "app", message }
    }
}

fn planner(prefs: &Prefs) -> Option<String> {
    if prefs.brain_url.is_empty() {
        prefs.provider_spec(&creds::source)
    } else {
        Some("your own brain".into())
    }
}

pub fn prefs(app: &AppHandle) -> Prefs {
    lock(&app.state::<App>().settings).prefs.clone()
}

fn snapshot(app: &AppHandle) -> Value {
    let state = app.state::<App>();
    let s = lock(&state.settings).clone();
    let recipients = s.prefs.recipients(&creds::source);
    let mut shown = s.clone();
    shown.mode = s.effective_mode();
    json!({
        "settings": shown,
        "keys": creds::KEYS.map(|k| (k, creds::source(k))).into_iter().collect::<std::collections::BTreeMap<_, _>>(),
        "planner": planner(&s.prefs),
        "restartNeeded": s.prefs.brain_url != state.own_brain,
        "unaccepted": s.unaccepted(&recipients),
        "covered": s.covered(&recipients),
        "recipients": recipients,
        "defaultKeys": { "talkKey": Prefs::default().talk_key, "boxKey": Prefs::default().box_key },
        "talkOpensLive": s.prefs.talk_opens_live(&creds::source),
        "autostart": app.autolaunch().is_enabled().unwrap_or(false),
        "shortcutProblem": *lock(&state.shortcut_problem),
        "version": env!("CARGO_PKG_VERSION"),
        "update": *lock(&state.update),
        "demo": state.demo,
    })
}

fn change(app: &AppHandle, edit: impl FnOnce(&mut Settings)) -> Result<Value, String> {
    let state = app.state::<App>();
    {
        let mut s = lock(&state.settings);
        let mut next = s.clone();
        edit(&mut next);
        settings::save(&state.settings_path, &next)?;
        voice::choose(&next.prefs);
        set_takeover_px(next.prefs.takeover_px());
        *s = next;
    }
    run_brain(app);
    let now = snapshot(app);
    let _ = app.emit("snapshot", &now);
    Ok(now)
}

fn run_brain(app: &AppHandle) {
    let state = app.state::<App>();
    if state.demo {
        return;
    }
    let s = lock(&state.settings).clone();
    if s.prefs.brain_url != state.own_brain {
        return;
    }
    if !state.own_brain.is_empty() {
        if s.covered(&s.prefs.recipients(&creds::source)) {
            state.brain_up.store(true, Ordering::SeqCst);
            connect(app);
        }
        return;
    }
    let Some(spec) = s.prefs.provider_spec(&creds::source) else {
        return;
    };
    if !s.covered(&s.prefs.recipients(&creds::source)) {
        return;
    }
    let mut running = lock(&state.running);
    let wanted = brain::launch(&spec, state.port, s.prefs.brain_env());
    if running.as_ref() == Some(&wanted) {
        return;
    }
    if let Some(brain) = &*lock(&state.brain) {
        state.brain_up.store(false, Ordering::SeqCst);
        brain.run(wanted.clone());
        *running = Some(wanted);
    }
}

fn deliver(app: &AppHandle, event: &UiEvent) {
    let state = app.state::<App>();
    let prefs = lock(&state.settings).prefs.clone();
    if let Some(voice) = &state.voice {
        match event {
            UiEvent::AgentAudio(pcm) if pcm.is_empty() => voice.quiet(),
            UiEvent::AgentAudio(pcm) => voice.play(pcm.clone()),
            UiEvent::Say { text } if prefs.speak && !state.live.load(Ordering::SeqCst) => voice.say(text.clone()),
            UiEvent::Live { on, .. } => voice.live(*on),
            UiEvent::Stopped { .. } => voice.stop(),
            _ => {}
        }
    }
    match event {
        UiEvent::AgentAudio(_) => return,
        UiEvent::Live { on, .. } => state.live.store(*on, Ordering::SeqCst),
        UiEvent::Stopped { .. } => {
            state.live.store(false, Ordering::SeqCst);
            *lock(&state.hands_free) = None;
        }
        UiEvent::Connection { state: now, .. }
            if *now != ConnectionState::Ready && state.live.load(Ordering::SeqCst) =>
        {
            let (on, provider) = (false, None);
            deliver(app, &UiEvent::Live { on, provider });
        }
        _ => {}
    }
    match event {
        UiEvent::Live { on: true, .. } => opened(app),
        UiEvent::Live { .. } | UiEvent::Stopped { .. } | UiEvent::Error { .. } => not_opened(app),
        UiEvent::Connection { state: now, .. } if *now != ConnectionState::Ready => not_opened(app),
        _ => {}
    }
    let keep = prefs.keep_history;
    let wrote = lock(&state.history).see(event, keep);
    let _ = app.emit("opendive", event);
    overlay::send(app, event);
    if wrote {
        let _ = app.emit("history", ());
    }
}

fn forward(app: AppHandle, events: Receiver<UiEvent>) {
    std::thread::spawn(move || {
        while let Ok(mut event) = events.recv() {
            if let UiEvent::Connection { state, detail } = &mut event
                && *state == ConnectionState::Lost
                && !app.state::<App>().brain_up.load(Ordering::SeqCst)
            {
                (*state, *detail) = (ConnectionState::Connecting, None);
            }
            deliver(&app, &event);
        }
        *lock(&app.state::<App>().session) = None;
    });
}

fn connect(app: &AppHandle) {
    let state = app.state::<App>();
    let mut session = lock(&state.session);
    if session.is_some() {
        return;
    }
    let config = session::config(state.port, &lock(&state.settings));
    let (commands, events) = host::spawn_session(config, session::backends(state.excluded.clone()));
    for command in library::commands(app) {
        let _ = commands.send(command);
    }
    *session = Some(commands);
    forward(app.clone(), events);
}

fn brain_changed(app: &AppHandle, state: BrainState) {
    let up = state == BrainState::Ready;
    app.state::<App>().brain_up.store(up, Ordering::SeqCst);
    let (state, detail) = match state {
        BrainState::Starting | BrainState::Restarting => (ConnectionState::Connecting, None),
        BrainState::Ready => return connect(app),
        BrainState::Failed(why) => (ConnectionState::Lost, Some(why)),
    };
    deliver(app, &UiEvent::Connection { state, detail });
}

fn may_start(app: &AppHandle) -> Result<(), Refusal> {
    let state = app.state::<App>();
    if state.demo {
        return Ok(());
    }
    let s = lock(&state.settings).clone();
    if s.prefs.brain_url != state.own_brain {
        return Err(refuse(
            "restart",
            "Quit OpenDive and start it again to use the brain you chose.",
        ));
    }
    if planner(&s.prefs).is_none() {
        return Err(refuse("model", "Add a key or pick a local model first."));
    }
    if !s.covered(&s.prefs.recipients(&creds::source)) {
        return Err(refuse("sharing", "Check what OpenDive shares before it starts."));
    }
    Ok(())
}

fn starts_work(command: &UiCommand) -> bool {
    matches!(
        command,
        UiCommand::SendText { .. }
            | UiCommand::LiveStart { .. }
            | UiCommand::TaskAction {
                action: TaskVerb::Activate,
                ..
            }
    )
}

fn submit(app: &AppHandle, command: UiCommand) -> Result<(), Refusal> {
    let state = app.state::<App>();
    match &command {
        c if starts_work(c) => may_start(app)?,
        UiCommand::SetMode { mode } => {
            let mode = *mode;
            if mode == Mode::Drive && !lock(&state.settings).drive_consent {
                return Err(refuse("drive", "Drive mode needs your permission first."));
            }
            change(app, |s| s.mode = mode)?;
        }
        UiCommand::DriveConsent { granted } => {
            let granted = *granted;
            change(app, |s| {
                s.drive_consent = granted;
                if !granted && s.mode == Mode::Drive {
                    s.mode = Mode::Background;
                }
            })?;
        }
        UiCommand::SetScope { app } => lock(&state.scope).clone_from(app),
        _ => {}
    }
    let connected = lock(&state.session).is_some();
    if let UiCommand::SendText { text } = &command
        && connected
    {
        lock(&state.history).begin(text);
    }
    if starts_work(&command) && connected {
        give_focus_back(app);
    }
    if let Some(voice) = &state.voice {
        match command {
            UiCommand::Stop => voice.stop(),
            ref c if starts_work(c) => voice.wake(),
            UiCommand::LiveStop => voice.live(false),
            _ => {}
        }
    }
    let mode = lock(&state.settings).mode;
    let sent = match &*lock(&state.session) {
        Some(session) => {
            let sent = session.send(command.clone()).is_ok();
            if let UiCommand::DriveConsent { granted: false } = command {
                let _ = session.send(UiCommand::SetMode { mode });
            }
            sent
        }
        None => false,
    };
    match command {
        UiCommand::SetMode { .. } | UiCommand::DriveConsent { .. } => Ok(()),
        _ if sent => Ok(()),
        _ => Err(refuse("offline", "OpenDive is still starting. Try again in a moment.")),
    }
}

#[tauri::command]
fn send(app: AppHandle, command: UiCommand) -> Result<(), Refusal> {
    submit(&app, command)
}

#[tauri::command]
fn get_snapshot(app: AppHandle) -> Value {
    snapshot(&app)
}

#[tauri::command]
fn save_prefs(app: AppHandle, prefs: Prefs) -> Result<Value, String> {
    prefs.check()?;
    let state = app.state::<App>();
    let (drew, saw, asked) = {
        let s = lock(&state.settings);
        (s.prefs.drawing, s.prefs.drawings_seen(), s.prefs.confirm_risky)
    };
    let saved = change(&app, |s| s.prefs = prefs)?;
    let prefs = lock(&state.settings).prefs.clone();
    if let Some(voice) = &state.voice {
        voice.headphones(prefs.headphones);
    }
    let excluded = prefs.excluded.join(",");
    let before = std::mem::replace(&mut *lock(&state.excluded), excluded.clone());
    if before != excluded
        && let Some(session) = &*lock(&state.session)
        && !state.demo
    {
        let _ = session.send(UiCommand::Reconnect);
    }
    if (drew != prefs.drawing || saw != prefs.drawings_seen())
        && let Some(session) = &*lock(&state.session)
        && !state.demo
    {
        let _ = session.send(UiCommand::SetDrawing {
            on: prefs.drawing,
            seen: prefs.drawings_seen(),
        });
    }
    if saw != prefs.drawings_seen() {
        let app = app.clone();
        std::thread::spawn(move || {
            if let Err(e) = overlay::build(&app) {
                eprintln!("opendive: overlays: {e}");
            }
        });
    }
    if asked != prefs.confirm_risky
        && let Some(session) = &*lock(&state.session)
        && !state.demo
    {
        let _ = session.send(UiCommand::SetConfirmations {
            on: prefs.confirm_risky,
        });
    }
    register_shortcuts(&app);
    let now = snapshot(&app);
    let _ = app.emit("snapshot", &now);
    if saved["shortcutProblem"] != now["shortcutProblem"] {
        return Ok(now);
    }
    Ok(saved)
}

#[tauri::command]
fn save_key(app: AppHandle, name: String, key: String) -> Result<Value, String> {
    creds::save(&name, &key)?;
    key_changed(&app)
}

#[tauri::command]
fn remove_key(app: AppHandle, name: String) -> Result<Value, String> {
    creds::remove(&name)?;
    key_changed(&app)
}

fn key_changed(app: &AppHandle) -> Result<Value, String> {
    *lock(&app.state::<App>().running) = None;
    change(app, |_| {})
}

#[tauri::command]
fn accept_sharing(app: AppHandle) -> Result<Value, String> {
    change(&app, |s| {
        let now = s.prefs.recipients(&creds::source);
        let accepted = s.accepted.get_or_insert_default();
        for name in now {
            if !accepted.contains(&name) {
                accepted.push(name);
            }
        }
    })
}

#[tauri::command]
fn finish_setup(app: AppHandle) -> Result<Value, String> {
    let saved = change(&app, |s| s.onboarded = true)?;
    open_bar(&app, true);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.close();
    }
    Ok(saved)
}

#[tauri::command]
fn set_autostart(app: AppHandle, on: bool) -> Result<Value, String> {
    let auto = app.autolaunch();
    let done = if on { auto.enable() } else { auto.disable() };
    done.map_err(|e| format!("Windows did not change the startup setting: {e}"))?;
    Ok(snapshot(&app))
}

#[tauri::command]
fn get_history(state: State<App>) -> Vec<Entry> {
    lock(&state.history).list()
}

#[tauri::command]
fn clear_history(state: State<App>) -> Result<(), String> {
    lock(&state.history).clear()
}

#[tauri::command]
fn record_shortcut(app: AppHandle, active: bool) {
    if active {
        let _ = app.global_shortcut().unregister_all();
    } else {
        register_shortcuts(&app);
    }
}

#[tauri::command]
fn set_activity(app: AppHandle, activity: Activity) {
    let state = app.state::<App>();
    let before = std::mem::replace(&mut *lock(&state.activity), activity);
    if before == activity {
        return;
    }
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_icon(Image::from_bytes(icon::png(activity)).ok());
        let _ = tray.set_tooltip(Some(format!("OpenDive: {}", activity.words())));
    }
    show_who_sees(&app);
    if before.busy()
        && matches!(activity, Activity::Done | Activity::Error)
        && let Some(bar) = app.get_webview_window("bar")
        && !bar.is_visible().unwrap_or(true)
    {
        overlay::show_window(&bar, false);
    }
    update_overlays(&app);
}

fn who_sees(streaming: bool, scope: Option<&str>, recipients: &[String]) -> String {
    if !streaming {
        return "Not sharing your screen".into();
    }
    let to = if recipients.is_empty() {
        "this PC only".into()
    } else {
        recipients.join(", ")
    };
    format!("{} → {to}", scope.unwrap_or("Screen"))
}

fn show_who_sees(app: &AppHandle) {
    let state = app.state::<App>();
    let working = matches!(
        *lock(&state.activity),
        Activity::Thinking | Activity::Acting | Activity::Confirm
    );
    let recipients = prefs(app).recipients(&creds::source);
    let line = who_sees(
        working || state.live.load(Ordering::SeqCst),
        lock(&state.scope).as_deref(),
        &recipients,
    );
    if let Some(item) = &*lock(&state.sees) {
        let _ = item.set_text(line);
    }
}

fn update_overlays(app: &AppHandle) {
    let bar = app
        .get_webview_window("bar")
        .is_some_and(|b| b.is_visible().unwrap_or(false));
    overlay::set_visible(app, bar || lock(&app.state::<App>().activity).busy());
}

#[tauri::command]
fn hide_bar(app: AppHandle) {
    if let Some(bar) = app.get_webview_window("bar") {
        overlay::hide_window(&bar);
    }
    update_overlays(&app);
}

#[tauri::command]
fn fit_bar(app: AppHandle, height: f64) {
    let Some(bar) = app.get_webview_window("bar") else {
        return;
    };
    let _ = bar.set_size(LogicalSize::new(BAR_WIDTH, height.clamp(60.0, 900.0)));
    let (Ok(Some(m)), Ok(at), Ok(size)) = (bar.current_monitor(), bar.outer_position(), bar.outer_size()) else {
        return;
    };
    let work = m.work_area();
    let bottom = work.position.y + work.size.height as i32;
    if at.y + size.height as i32 > bottom {
        let y = (bottom - size.height as i32).max(work.position.y);
        let _ = bar.set_position(PhysicalPosition::new(at.x, y));
    }
}

#[tauri::command]
async fn open_page(app: AppHandle, page: String) -> Result<(), String> {
    // The box is always on top and would cover the window it just opened.
    hide_bar(app.clone());
    show_main(&app, &page, true)
}

#[tauri::command]
fn restart_brain(app: AppHandle) {
    *lock(&app.state::<App>().running) = None;
    run_brain(&app);
}

#[tauri::command]
fn open_logs(state: State<App>) -> Result<(), String> {
    std::fs::create_dir_all(&state.log_dir).map_err(|e| e.to_string())?;
    sys::open(state.log_dir.as_os_str())
}

#[tauri::command(async)]
fn check_update(app: AppHandle) -> Result<(), String> {
    let found = updates::check()?;
    *lock(&app.state::<App>().update) = Some(found);
    let _ = app.emit("snapshot", &snapshot(&app));
    Ok(())
}

fn later(update: &mut Option<Value>) {
    if let Some(found) = update.as_mut() {
        found["later"] = json!(true);
    }
}

#[tauri::command]
fn update_later(app: AppHandle) {
    later(&mut lock(&app.state::<App>().update));
    let _ = app.emit("snapshot", &snapshot(&app));
}

#[tauri::command]
fn open_key_page(name: String) -> Result<(), String> {
    sys::open(creds::page(&name)?.as_ref())
}

fn show_main(app: &AppHandle, page: &str, focus: bool) -> Result<(), String> {
    let page = if PAGES.contains(&page) { page } else { "general" };
    let window = match app.get_webview_window("main") {
        Some(w) => {
            let _ = app.emit_to("main", "page", page);
            w
        }
        None => WebviewWindowBuilder::new(app, "main", WebviewUrl::App(format!("main.html#{page}").into()))
            .title("OpenDive")
            .content_protected(!opendive_windows::shown_in_recordings())
            .inner_size(860.0, 620.0)
            .min_inner_size(640.0, 480.0)
            .center()
            .focused(false)
            .visible(false)
            .build()
            .map_err(|e| e.to_string())?,
    };
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    overlay::show_window(&window, false);
    if focus {
        take_focus(&window);
    }
    Ok(())
}

fn take_focus(w: &WebviewWindow) {
    if let Ok(h) = w.hwnd() {
        sys::bring_to_front(h);
    }
    let _ = AsRef::<tauri::Webview>::as_ref(w).set_focus();
}

fn give_focus_back(app: &AppHandle) {
    let in_users_app = || sys::front().is_some_and(|f| f.app.is_some());
    if in_users_app() {
        return;
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.minimize();
    }
    let bar = app.get_webview_window("bar");
    if let Some(bar) = &bar {
        overlay::hide_window(bar);
    }
    let before = lock(&app.state::<App>().front).as_ref().and_then(|f| f.app.clone());
    if !in_users_app()
        && let Some(name) = before
        && let Err(why) = win::find_target(&name).and_then(win::open::bring_to_front)
    {
        eprintln!("opendive: focus: {why}");
    }
    if let Some(bar) = &bar {
        overlay::show_window(bar, false);
    }
}

fn open_bar(app: &AppHandle, focus: bool) {
    let Some(bar) = app.get_webview_window("bar") else {
        return;
    };
    let state = app.state::<App>();
    let front = sys::front().filter(|f| f.app.is_some());
    if front.is_some() {
        *lock(&state.front) = front.clone();
    }
    if !bar.is_visible().unwrap_or(false) {
        place_bar(app, &bar, front.as_ref());
        let name = front.as_ref().and_then(|f| f.app.clone());
        let _ = app.emit("shell", json!({"type": "opened", "app": name}));
        overlay::show_window(&bar, false);
    }
    if focus {
        take_focus(&bar);
        let _ = app.emit("shell", json!({"type": "focus"}));
    }
    update_overlays(app);
}

fn place_bar(app: &AppHandle, bar: &WebviewWindow, front: Option<&sys::Front>) {
    let monitor = sys::cursor()
        .and_then(|(x, y)| app.monitor_from_point(x.into(), y.into()).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let (Some(m), Ok(size)) = (monitor, bar.outer_size()) else {
        return;
    };
    let work = overlay::work_area(&m);
    // The bar's own height: fit_bar keeps it at its content, so no fixed reserve is needed.
    let size = (size.width as i32, size.height as i32);
    let target = front.map_or([work[0], work[1] + work[3], work[2], 0], |f| f.rect);
    let (x, y) = geometry::place_clear(target, work, size);
    let _ = bar.set_position(PhysicalPosition::new(x, y));
}

fn register_shortcuts(app: &AppHandle) {
    let state = app.state::<App>();
    let prefs = lock(&state.settings).prefs.clone();
    let shortcuts = app.global_shortcut();
    let _ = shortcuts.unregister_all();
    let mut problem = None;
    let mut take = |text: &str| {
        let s = settings::parse_shortcut(text).ok()?;
        if shortcuts.register(s).is_err() {
            problem = Some(format!("Another app already uses {text}. Pick a different shortcut."));
        }
        Some(s)
    };
    let (talk, open) = (take(&prefs.talk_key), take(&prefs.box_key));
    *lock(&state.shortcuts) = talk.zip(open);
    *lock(&state.shortcut_problem) = problem;
}

fn talk_key(app: &AppHandle, pressed: bool) -> Option<bool> {
    let state = app.state::<App>();
    let Some(voice) = &state.voice else {
        return Some(pressed);
    };
    let listening = lock(&state.hands_free).is_some();
    if listening && !state.live.load(Ordering::SeqCst) {
        if pressed {
            *lock(&state.hands_free) = None;
            voice.talk(false);
            return Some(false);
        }
        return None;
    }
    let prefs = lock(&state.settings).prefs.clone();
    let wants = pressed && prefs.hands_free && !prefs.talk_opens_live(&creds::source);
    if wants && !state.live.load(Ordering::SeqCst) && may_start(app).is_ok() {
        *lock(&state.hands_free) = Some(HandsFree::new());
        voice.talk(true);
        return Some(true);
    }
    hold_to_talk(app, voice, pressed);
    Some(pressed)
}

fn hold_to_talk(app: &AppHandle, voice: &Voice, pressed: bool) {
    let state = app.state::<App>();
    if state.live.load(Ordering::SeqCst) {
        if pressed {
            voice.quiet();
            let _ = submit(app, UiCommand::LiveInterrupt);
        }
        return;
    }
    if !pressed && lock(&state.early).is_some() {
        return;
    }
    let allowed = if pressed { may_start(app) } else { Ok(()) };
    let prefs = lock(&state.settings).prefs.clone();
    if pressed && allowed.is_ok() && prefs.talk_opens_live(&creds::source) {
        *lock(&state.early) = Some(Vec::new());
        voice.talk(true);
        let (provider, speak) = (None, prefs.speak);
        if let Err(why) = submit(app, UiCommand::LiveStart { provider, speak }) {
            not_opened(app);
            refused(app, &why);
        }
        return;
    }
    match allowed {
        Ok(()) => voice.talk(pressed),
        Err(why) => refused(app, &why),
    }
}

fn opened(app: &AppHandle) {
    let state = app.state::<App>();
    let mut early = lock(&state.early);
    let Some(said) = early.take() else {
        return;
    };
    if let Some(session) = &*lock(&state.session) {
        for pcm in said {
            let _ = session.send(UiCommand::Audio(pcm));
        }
    }
    if let Some(voice) = &state.voice {
        voice.talk(false);
    }
}

fn not_opened(app: &AppHandle) {
    let state = app.state::<App>();
    if lock(&state.early).take().is_some()
        && let Some(voice) = &state.voice
    {
        voice.stop();
    }
}

fn refused(app: &AppHandle, why: &Refusal) {
    let _ = app.emit(
        "shell",
        json!({"type": "refused", "code": why.code, "message": why.message}),
    );
}

fn heard(app: &AppHandle, what: Heard) {
    match what {
        Heard::Audio(pcm) => {
            let state = app.state::<App>();
            let mut early = lock(&state.early);
            match &mut *early {
                Some(said) if said.iter().map(Vec::len).sum::<usize>() < EARLY_BYTES => said.push(pcm),
                Some(_) => {
                    drop(early);
                    not_opened(app);
                    refused(app, &refuse("live", "The conversation did not start. Try again."));
                }
                None => {
                    drop(early);
                    let heard = match &mut *lock(&state.hands_free) {
                        Some(h) => h.hear(pcm),
                        None => Out {
                            audio: vec![pcm],
                            end: false,
                        },
                    };
                    if let Some(session) = &*lock(&state.session) {
                        for pcm in heard.audio {
                            let _ = session.send(UiCommand::Audio(pcm));
                        }
                    }
                    if heard.end
                        && let Err(why) = submit(app, UiCommand::AudioEnd)
                    {
                        refused(app, &why);
                    }
                }
            }
        }
        Heard::End => {
            if let Err(why) = submit(app, UiCommand::AudioEnd) {
                refused(app, &why);
            }
        }
        Heard::Speaking(on) => {
            let _ = app.emit("shell", json!({"type": "speaking", "on": on}));
        }
        Heard::TalkOver(on) => {
            let _ = app.emit("shell", json!({"type": "talkOver", "on": on}));
        }
        Heard::Problem(why) => refused(app, &refuse("microphone", &why)),
    }
}

fn on_shortcut(app: &AppHandle, shortcut: &Shortcut, pressed: bool) {
    let state = app.state::<App>();
    let Some((talk, open)) = *lock(&state.shortcuts) else {
        return;
    };
    if *shortcut == talk {
        if pressed {
            open_bar(app, false);
        }
        if let Some(on) = talk_key(app, pressed) {
            let _ = app.emit("shell", json!({"type": "talk", "on": on}));
        }
    } else if *shortcut == open && pressed {
        let bar = app.get_webview_window("bar");
        let in_front = bar.is_some_and(|b| b.is_focused().unwrap_or(false));
        if in_front {
            hide_bar(app.clone());
        } else {
            open_bar(app, true);
        }
    }
}

fn show_main_later(app: &AppHandle, page: &'static str, focus: bool) {
    let app = app.clone();
    std::thread::spawn(move || show_main(&app, page, focus));
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let line = || PredefinedMenuItem::separator(app);
    let sees = MenuItem::with_id(app, "sees", who_sees(false, None, &[]), false, None::<&str>)?;
    *lock(&app.state::<App>().sees) = Some(sees.clone());
    let menu = Menu::with_items(
        app,
        &[
            &sees,
            &line()?,
            &item("open", "Open the command box")?,
            &item("stop", "Stop what it is doing")?,
            &line()?,
            &item("history", "History")?,
            &item("settings", "Settings")?,
            &line()?,
            &item("quit", "Quit OpenDive")?,
        ],
    )?;
    let idle = Image::from_bytes(icon::png(Activity::Idle))?;
    TrayIconBuilder::with_id("main")
        .icon(idle)
        .tooltip("OpenDive: Ready")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => open_bar(app, true),
            "stop" => {
                let _ = submit(app, UiCommand::Stop);
            }
            "history" => show_main_later(app, "history", true),
            "settings" => show_main_later(app, "general", true),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                open_bar(tray.app_handle(), true);
            }
        })
        .build(app)?;
    Ok(())
}

fn setup(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let demo = std::env::var_os("OPENDIVE_DEMO").is_some_and(|v| v == "1");
    if opendive_windows::shown_in_recordings()
        && let Some(bar) = app.get_webview_window("bar")
    {
        let _ = bar.set_content_protected(false);
    }
    let own = |dir: PathBuf| if demo { dir.join("demo") } else { dir };
    let log_dir = own(app.path().app_log_dir()?);
    let settings_path = own(app.path().app_config_dir()?).join("settings.json");
    let history = own(app.path().app_local_data_dir()?).join("history.jsonl");
    let settings = settings::load(&settings_path);
    let own_brain = settings.prefs.brain_url.clone();
    let onboarded = settings.onboarded;
    let handle = app.clone();
    let excluded = Arc::new(Mutex::new(settings.prefs.excluded.join(",")));
    let headphones = settings.prefs.headphones;
    voice::choose(&settings.prefs);
    set_takeover_px(settings.prefs.takeover_px());
    let ears = app.clone();
    let voice = (!demo).then(|| Voice::start(voice::system(), Arc::new(move |what| heard(&ears, what))));
    if let Some(voice) = &voice {
        voice.headphones(headphones);
    }
    let brain = Supervisor::new(log_dir.join("brain.log"), move |s| brain_changed(&handle, s));
    app.manage(Overlays::default());
    app.manage(App {
        demo,
        settings_path,
        log_dir,
        settings: Mutex::new(settings),
        history: Mutex::new(History::new(history)),
        session: Mutex::new(None),
        brain: Mutex::new(Some(brain)),
        port: brain::free_port()?,
        own_brain,
        brain_up: AtomicBool::new(demo),
        running: Mutex::new(None),
        excluded,
        voice,
        live: AtomicBool::new(false),
        early: Mutex::new(None),
        hands_free: Mutex::new(None),
        activity: Mutex::new(Activity::Idle),
        front: Mutex::new(None),
        scope: Mutex::new(None),
        sees: Mutex::new(None),
        shortcuts: Mutex::new(None),
        shortcut_problem: Mutex::new(None),
        update: Mutex::new(None),
    });
    tray(app)?;
    register_shortcuts(app);
    if demo {
        let (commands, events) = demo::start(1.0);
        *lock(&app.state::<App>().session) = Some(commands);
        forward(app.clone(), events);
    }
    run_brain(app);
    let handle = app.clone();
    overlay::follow_cursor(app.clone(), move || lock(&handle.state::<App>().settings).prefs.buddy);
    let handle = app.clone();
    let quiet = std::env::args().any(|a| a == IN_BACKGROUND);
    std::thread::spawn(move || {
        if let Err(e) = overlay::build(&handle) {
            eprintln!("opendive: overlays: {e}");
        }
        if !onboarded && !quiet {
            let _ = show_main(&handle, "setup", false);
        }
    });
    if !demo {
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(60));
            loop {
                if lock(&handle.state::<App>().settings).prefs.check_updates {
                    let _ = check_update(handle.clone());
                }
                std::thread::sleep(std::time::Duration::from_secs(24 * 60 * 60));
            }
        });
    }
    Ok(())
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if app.try_state::<App>().is_none() {
                return;
            }
            let onboarded = lock(&app.state::<App>().settings).onboarded;
            if onboarded {
                open_bar(app, true);
            } else {
                show_main_later(app, "setup", true);
            }
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![IN_BACKGROUND]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    on_shortcut(app, shortcut, event.state() == ShortcutState::Pressed);
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            send,
            get_snapshot,
            save_prefs,
            save_key,
            remove_key,
            accept_sharing,
            finish_setup,
            set_autostart,
            get_history,
            clear_history,
            record_shortcut,
            set_activity,
            hide_bar,
            fit_bar,
            open_page,
            open_logs,
            open_key_page,
            restart_brain,
            accounts::get_accounts,
            accounts::sign_in,
            accounts::cancel_sign_in,
            accounts::sign_out,
            accounts::list_models,
            checkup::get_access,
            checkup::open_microphone_settings,
            checkup::check_key,
            checkup::run_doctor,
            check_update,
            update_later,
            updates::install_update,
            audio::get_audio,
            audio::test_voice,
            audio::get_speech_models,
            audio::install_speech_model,
            audio::cancel_speech_model,
            audio::remove_speech_model,
            library::get_library,
            library::save_routine,
            library::remove_routine,
            library::save_memory,
            library::get_notes,
            library::add_notes,
            library::replace_notes,
            library::remove_notes,
            library::clear_notes,
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() != "main"
            {
                api.prevent_close();
                if let Ok(h) = window.hwnd() {
                    sys::hide(h);
                }
            }
        })
        .setup(|app| setup(app.handle()))
        .build(tauri::generate_context!());
    match app {
        Ok(app) => app.run(|app, event| {
            if let RunEvent::Exit = event {
                let brain = lock(&app.state::<App>().brain).take();
                if let Some(mut brain) = brain {
                    brain.stop();
                }
            }
        }),
        Err(e) => {
            sys::show_error("OpenDive could not start", &e.to_string());
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_puts_the_new_version_away_until_it_is_found_again() {
        let found = json!({ "version": "2.1.0" });
        let mut update = Some(found.clone());
        later(&mut update);
        assert_eq!(update.as_ref().unwrap()["later"], true);
        update = Some(found);
        assert!(update.unwrap()["later"].is_null());
    }

    #[test]
    fn starting_a_waiting_task_is_starting_work() {
        let act = |action| UiCommand::TaskAction {
            task_id: json!(2),
            action,
        };
        assert!(starts_work(&act(TaskVerb::Activate)));
        assert!(!starts_work(&act(TaskVerb::Dismiss)) && !starts_work(&act(TaskVerb::Finish)));
        assert!(starts_work(&UiCommand::SendText { text: "hi".into() }));
    }

    #[test]
    fn the_tray_names_who_sees_the_screen() {
        let to = ["Google".to_string(), "OpenAI".into()];
        assert_eq!(who_sees(false, None, &to), "Not sharing your screen");
        assert_eq!(who_sees(true, None, &to), "Screen → Google, OpenAI");
        assert_eq!(who_sees(true, Some("Notepad"), &[]), "Notepad → this PC only");
    }
}
