use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use opendive_client_core::fakes::{self, FakeHandles};
use opendive_client_core::host::{StepState, UiEvent};
use opendive_client_core::media::{self, MediaKind};
use opendive_client_core::privacy::{AxNode, CaptureScope, TargetBinding};
use opendive_client_core::protocol::brain::AxFocus;
use opendive_client_core::protocol::*;
use opendive_client_core::safety::{ConfirmPolicy, Decision, UserEvent, UserEventKind};
use opendive_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use opendive_client_core::{Client, ClientConfig};
use serde_json::{Value, json};

const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};
const T: Duration = Duration::from_millis(200);

struct Brain(MemTransport);

impl Brain {
    fn say(&mut self, kind: &str, data: Value) {
        let env = json!({"type": kind, "id": "evt_b", "session": "s_1", "ts": 1.0, "data": data});
        self.0.send_text(env.to_string()).unwrap();
    }
    fn next(&mut self) -> (String, Value) {
        match self.0.recv(T).unwrap().expect("client sent nothing") {
            Incoming::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                (v["type"].as_str().unwrap().to_string(), v["data"].clone())
            }
            Incoming::Binary(b) => {
                let (kind, ts, seq, _) = media::decode(&b).unwrap();
                ("media".into(), json!({"kind": kind as u8, "ts": ts, "seq": seq}))
            }
            Incoming::Closed => panic!("closed"),
        }
    }
    fn expect(&mut self, kind: &str) -> Value {
        let (k, d) = self.next();
        assert_eq!(k, kind, "{d}");
        d
    }
    fn idle(&mut self) -> bool {
        self.0.recv(Duration::from_millis(20)).unwrap().is_none()
    }
}

fn session(mode: Mode, private: bool) -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let (backends, handles) = fakes::backends(private.then_some(APP));
    let mut cfg = ClientConfig::new("opendive-test/0.1");
    cfg.mode = mode;
    if private {
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: APP,
            name: "FixtureApp".into(),
        };
    }
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "opendive/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    let create = brain.expect("session.create");
    assert_eq!(create["mode"], json!(mode.as_str()));
    (c, brain, handles)
}

fn command(brain: &mut Brain, c: &mut Client<MemTransport>, cmds: Value) -> Vec<Value> {
    brain.say("computer.commands", json!({ "cmds": cmds }));
    c.pump(T).unwrap();
    brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone()
}

fn button(title: &str, rect: [i64; 4], enabled: bool) -> AxNode {
    AxNode {
        role: "button".into(),
        title: Some(title.into()),
        enabled,
        owner: Some(APP),
        rect,
        ..Default::default()
    }
}

#[test]
fn frames_say_they_were_captured_after_the_inputs_before_them() {
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let first = brain.expect("media.frame.meta")["captured"].as_f64().unwrap();
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c1", "line": "click 640 360", "frame_seq": 1, "mode": "dry-run"}]),
    );
    let at = r[0]["at"].as_f64().unwrap();
    assert!(first <= at);
    std::thread::sleep(Duration::from_millis(2));
    assert!(c.capture_once().unwrap());
    let ts = brain.expect("media")["ts"].as_f64().unwrap();
    let captured = brain.expect("media.frame.meta")["captured"].as_f64().unwrap();
    assert!(at < captured && captured <= ts, "{at} < {captured} <= {ts}");
}

#[test]
fn commands_inherit_the_batch_frame_unless_they_name_their_own() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    assert_eq!(brain.expect("media")["seq"], 1);
    brain.expect(ev::FRAME_META);
    let mut send = |batch| {
        brain.say(ev::COMMANDS, batch);
        c.pump(T).unwrap();
        brain.expect(ev::COMMAND_RESULTS)["results"].take()
    };

    let results = send(json!({"frame_seq": 1, "cmds": [
        {"cmd_id": "batch", "line": "click 10 20"},
        {"cmd_id": "legacy", "line": "click 10 20", "seq": 99},
        {"cmd_id": "own", "line": "click 10 20", "frame_seq": 0, "seq": 1}
    ]}));
    assert_eq!(results[0]["ok"], true, "{results}");
    assert_eq!(results[0]["observed"]["planned"][0], "mouse_move 10.5 20.5");
    assert_eq!(results[1]["ok"], true);
    assert_eq!(results[2]["error"], "no_frame_mapping");

    let results = send(json!({"frame_seq": 99, "cmds": [
        {"cmd_id": "override", "line": "click 10 20", "frame_seq": 1},
        {"cmd_id": "unavailable", "line": "click 10 20", "seq": 1}
    ]}));
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["error"], "no_frame_mapping");

    let results = send(json!({"cmds": [
        {"cmd_id": "legacy", "line": "click 10 20", "seq": 1},
        {"cmd_id": "missing", "line": "click 10 20"}
    ]}));
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["error"], "no_frame_mapping");
    assert!(h.posted.borrow().is_empty());
}

#[test]
fn full_screen_dry_run_plans_and_posts_nothing() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    assert_eq!(brain.expect("media")["seq"], json!(1));
    let meta = brain.expect("media.frame.meta");
    assert_eq!((meta["width"].clone(), meta.get("region")), (json!(1280), None));
    assert!(brain.idle(), "no element table without a bound target");
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "click 640 360", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c2", "line": "type \"hello\"", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c3", "line": "say \"hi\"", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c4", "line": "click 640 360", "frame_seq": 99, "mode": "dry-run"},
            {"cmd_id": "c5", "line": "click 640 360", "frame_seq": 1, "mode": "drive"},
            {"cmd_id": "c6", "line": "press #1", "frame_seq": 1, "mode": "dry-run", "element": {"table": "t1", "n": 1}},
        ]),
    );
    assert_eq!(r[0]["observed"]["via"], json!("dry-run"));
    assert_eq!(
        r[0]["observed"]["planned"],
        json!(["mouse_move 640.5 360.5", "mouse_down left", "mouse_up left"])
    );
    assert_eq!(r[1]["observed"]["planned"], json!(["unicode 5 chars"]));
    assert_eq!(r[2]["observed"]["via"], json!("noop"));
    assert_eq!(r[3]["error"], json!("no_frame_mapping"));
    assert!(r[4]["error"].as_str().unwrap().starts_with("bad_command: mode drive"));
    assert_eq!(r[5]["error"], json!("no_target_app"));
    assert!(h.posted.borrow().is_empty(), "dry-run never posts");
    assert!(h.ax_reads.borrow().is_empty(), "no app is read without a target");
}

#[test]
fn confirmations_are_denied_and_queries_never_read_other_apps() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert_eq!(c.cfg.confirm, ConfirmPolicy::Deny);
    brain.say(
        "confirm.request",
        json!({"confirm_id": "k1", "cmd_id": "c1", "summary": "press return (send)", "countdown_s": 60}),
    );
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("confirm.reply"),
        json!({"confirm_id": "k1", "approved": false})
    );
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("ax.result"),
        json!({"query_id": "q1", "app": null, "elements": []})
    );
    assert!(h.ax_reads.borrow().is_empty());
}

#[test]
fn private_background_session_acts_on_the_target_without_the_pointer() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    h.tree.borrow_mut().extend([
        button("Search", [600, 300, 80, 30], true),
        button("Later", [100, 100, 80, 30], false),
    ]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let meta = brain.expect("media.frame.meta");
    assert_eq!(meta["region"], json!([92.0, 92.0, 816.0, 516.0]));
    assert_eq!(meta["windows"], json!(1));
    let table = brain.expect("ax.elements");
    assert_eq!(table["table"], json!("t1"));
    assert_eq!(table["elements"][0]["title"], json!("Search"));
    assert_eq!(table["elements"][1]["enabled"], json!(false));
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    assert_eq!(brain.expect("ax.elements")["unchanged"], json!(true));

    let el = |n| json!({"table": "t1", "n": n});
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "press #1", "frame_seq": 2, "mode": "background", "element": el(1)},
            {"cmd_id": "c2", "line": "type #1 \"Jev\"", "frame_seq": 2, "mode": "background", "element": el(1)},
            {"cmd_id": "c3", "line": "press #2", "frame_seq": 2, "mode": "background", "element": el(2)},
            {"cmd_id": "c4", "line": "press #1", "frame_seq": 2, "mode": "background", "element": {"table": "t9", "n": 1}},
            {"cmd_id": "c5", "line": "click 10 10", "frame_seq": 2, "mode": "background"},
        ]),
    );
    assert_eq!(r[0]["observed"]["via"], json!("ax-press"));
    assert_eq!(r[1]["observed"]["via"], json!("ax-insert"));
    assert_eq!(r[2]["error"], json!("element_disabled"));
    assert_eq!(r[3]["error"], json!("stale_target"));
    assert_eq!(r[4]["observed"]["via"], json!("pid-events"));
    assert_eq!(h.acted.borrow().len(), 2);
    assert!(h.posted.borrow().iter().all(|(m, _)| *m == Mode::Background));

    h.tree.borrow_mut()[0].rect = [10, 10, 80, 30];
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c6", "line": "press #1", "frame_seq": 2, "mode": "background", "element": el(1)}]),
    );
    assert_eq!(r[0]["error"], json!("stale_target"));
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    let res = brain.expect("ax.result");
    assert_eq!(res["app"], json!("FixtureApp"));
    assert_eq!(res["elements"].as_array().unwrap().len(), 2);
    assert!(h.ax_reads.borrow().iter().all(|b| *b == APP));
}

#[test]
fn private_capture_stops_for_good_when_the_pid_is_reused() {
    let (mut c, mut brain, h) = session(Mode::DryRun, true);
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    h.alive.borrow_mut().insert(APP.pid, 999);
    assert!(!c.capture_once().unwrap());
    h.alive.borrow_mut().insert(APP.pid, APP.start_time);
    assert!(!c.capture_once().unwrap(), "latched");
    assert!(brain.idle(), "nothing sent after the guard tripped");
    assert_eq!(*h.grabs.borrow(), 2);
    assert!(c.log.iter().any(|l| l.contains("pid was reused")));
}

#[test]
fn escape_twice_nacks_and_stops_every_later_command() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    let esc = |t| UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    };
    assert_eq!(c.on_user_event(esc(1.0)).unwrap(), Decision::Ignore);
    assert_eq!(c.on_user_event(esc(1.4)).unwrap(), Decision::KillAll);
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "escape", "cmd_ids": [], "released": []})
    );
    assert!(c.stopped());
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c1", "line": "click 10 10", "frame_seq": 1, "mode": "background"}]),
    );
    assert_eq!(r[0]["ok"], json!(false));
    assert!(h.posted.borrow().is_empty());
    assert!(!c.capture_once().unwrap());
}

#[test]
fn guide_mode_refuses_every_acting_command_and_posts_nothing() {
    let (mut c, mut brain, h) = session(Mode::Guide, true);
    h.tree.borrow_mut().push(button("Search", [600, 300, 80, 30], true));
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    let el = json!({"table": "t1", "n": 1});
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "click 10 10", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c2", "line": "press return", "frame_seq": 1},
            {"cmd_id": "c3", "line": "type \"hi\"", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c4", "line": "press #1", "frame_seq": 1, "mode": "guide", "element": el},
            {"cmd_id": "c5", "line": "focus #1", "frame_seq": 1, "mode": "guide", "element": el},
            {"cmd_id": "c6", "line": "scroll 10 10 0 3", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c7", "line": "say \"It is the blue button\"", "frame_seq": 1, "mode": "guide"},
        ]),
    );
    for res in &r[..6] {
        assert_eq!(res["ok"], json!(false), "{res}");
        assert_eq!(res["error"], json!("bad_command: guide mode never acts"), "{res}");
    }
    assert_eq!(r[6]["observed"]["via"], json!("noop"), "say is not input");
    assert!(h.posted.borrow().is_empty(), "nothing posted in guide");
    assert!(h.acted.borrow().is_empty(), "no accessibility action in guide");
}

#[test]
fn windows_private_session_announces_the_selected_display_before_the_first_frame() {
    use opendive_client_core::backend::{Capture, Frame};
    use opendive_client_core::privacy::{CapturePlan, WindowInfo};

    struct Screens(fakes::FakeCapture);

    impl Capture for Screens {
        fn displays(&self) -> Vec<DisplayInfo> {
            let screen = |id, origin| DisplayInfo {
                id,
                origin,
                ..self.0.display.clone()
            };
            vec![
                screen(1, [0.0, 0.0]),
                screen(3, [1280.0, 0.0]),
                screen(7, [-1280.0, -200.0]),
            ]
        }
        fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
            let id = if display == 1 { 3 } else { display };
            let d = self.displays().into_iter().find(|d| d.id == id)?;
            Some([d.origin[0], d.origin[1], d.width_pt, d.height_pt])
        }
        fn windows(&self) -> Vec<WindowInfo> {
            vec![WindowInfo {
                owner: APP,
                rect: [-1280.0, -200.0, 1280.0, 800.0],
                on_screen: true,
            }]
        }
        fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
            self.0.grab(display, plan)
        }
    }

    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "test"}));
    let (mut backends, h) = fakes::backends(Some(APP));
    backends.capture = Box::new(Screens(fakes::FakeCapture {
        owner: Some(APP),
        ..Default::default()
    }));
    let mut cfg = ClientConfig::new("opendive-windows/0.1");
    cfg.scope = CaptureScope::Private {
        display: 7,
        binding: APP,
        name: "FixtureApp".into(),
    };
    let mut c = Client::new(cfg, client_end, backends);
    c.start(T).unwrap();
    let create: SessionCreate = serde_json::from_value(brain.expect("session.create")).unwrap();
    assert_eq!(create.displays.iter().map(|d| d.id).collect::<Vec<_>>(), [7, 1, 3]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let meta = brain.expect("media.frame.meta");
    assert_eq!(meta["display"], 7);
    assert_eq!(meta["region"], json!([-1280.0, -200.0, 1280.0, 800.0]));
    brain.expect("ax.elements");
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "p", "line": "click 10 10", "frame_seq": 1, "mode": "dry-run"}]),
    );
    assert_eq!(r[0]["observed"]["planned"][0], "mouse_move -1269.5 -189.5");
    assert!(h.posted.borrow().is_empty());

    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "test"}));
    let (mut backends, _) = fakes::backends(None);
    backends.capture = Box::new(Screens(fakes::FakeCapture::default()));
    let mut c = Client::new(ClientConfig::new("opendive-windows/0.1"), client_end, backends);
    c.start(T).unwrap();
    c.capture_once().unwrap();
    let meta = &of(&sent(&mut brain), ev::FRAME_META)[0];
    assert_eq!(meta["display"], 3, "full screen names the display it shows");
}

#[test]
fn session_create_carries_the_platform() {
    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "opendive/0.2"}));
    let mut c = Client::new(
        ClientConfig::new("opendive-windows/0.1"),
        client_end,
        fakes::backends(None).0,
    );
    c.start(Duration::from_secs(1)).unwrap();
    assert_eq!(brain.expect("session.create")["platform"], json!("windows"));
    let (_, mut brain2) = {
        let (client_end, brain_end) = mem_pair();
        let mut b = Brain(brain_end);
        b.say("session.created", json!({"session": "s_2", "brain": "opendive/0.2"}));
        let mut c = Client::new(
            ClientConfig::new("opendive-test/0.1"),
            client_end,
            fakes::backends(None).0,
        );
        c.start(Duration::from_secs(1)).unwrap();
        (c, b)
    };
    assert_eq!(
        brain2.expect("session.create").get("platform"),
        None,
        "absent means macos"
    );
}

fn drive_session() -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let (backends, handles) = fakes::backends(None);
    let mut cfg = ClientConfig::new("opendive-test/0.1");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "opendive/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    brain.expect("session.create");
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    (c, brain, handles)
}

fn cmd(id: &str, line: &str) -> Value {
    json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "drive"})
}

fn monitor(polls: Vec<Vec<UserEvent>>) -> Box<dyn FnMut() -> Vec<UserEvent>> {
    let mut polls = polls.into_iter();
    Box::new(move || polls.next().unwrap_or_default())
}

const CLICK: UserEvent = UserEvent {
    kind: UserEventKind::MouseDown,
    tag: 0,
    t: 1.0,
};

fn esc(t: f64) -> UserEvent {
    UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    }
}

#[test]
fn escape_twice_releases_what_the_agent_holds() {
    let (mut c, mut brain, h) = drive_session();
    let r = command(
        &mut brain,
        &mut c,
        json!([cmd("c1", "hold control"), cmd("c2", "hold mouse")]),
    );
    assert!(r.iter().all(|r| r["ok"] == json!(true)), "{r:?}");
    assert_eq!(h.held.borrow().names(), ["control", "mouse_left"]);
    c.on_user_event(esc(1.0)).unwrap();
    let first = brain.expect("computer.input.nack");
    assert_eq!(first["scope"], json!("user-input"));
    assert_eq!(first["released"], json!(["control", "mouse_left"]));
    assert_eq!(c.on_user_event(esc(1.3)).unwrap(), Decision::KillAll);
    assert_eq!(brain.expect("computer.input.nack")["scope"], json!("escape"));
    assert!(h.held.borrow().is_empty());
    let posted = h.posted.borrow();
    let tail: Vec<String> = posted.iter().rev().take(2).map(|(_, e)| e.to_string()).collect();
    assert_eq!(
        tail,
        ["key_up control", "mouse_up left"],
        "button up, then the key, actually posted"
    );
}

#[test]
fn a_stop_mid_drag_lets_go_where_the_button_went_down() {
    let lines = ["move 10 72", "hold mouse", "move 640 360"];
    for stop in ["esc", "exit"] {
        let (mut c, mut brain, h) = drive_session();
        let batch: Vec<Value> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| cmd(&format!("c{i}"), l))
            .collect();
        let r = command(&mut brain, &mut c, json!(batch));
        assert!(r.iter().all(|r| r["ok"] == json!(true)), "{r:?}");
        let down = h.posted.borrow()[0].1.to_string();
        if stop == "esc" {
            c.on_user_event(esc(1.0)).unwrap();
        } else {
            drop(c);
        }
        let posted = h.posted.borrow();
        let tail: Vec<String> = posted.iter().rev().take(2).rev().map(|(_, e)| e.to_string()).collect();
        assert_eq!(tail, [down.as_str(), "mouse_up left"], "{stop}");
        assert!(h.held.borrow().is_empty());
    }
    let (mut c, mut brain, h) = drive_session();
    let mut batch: Vec<Value> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| cmd(&format!("c{i}"), l))
        .collect();
    batch.push(cmd("c9", "release all"));
    command(&mut brain, &mut c, json!(batch));
    let posted: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert_eq!(posted.len(), 4, "{posted:?}");
    assert_eq!(posted[3], "mouse_up left");
}

#[test]
fn takeover_fires_while_a_batch_runs_and_the_rest_never_runs() {
    let (mut c, mut brain, h) = drive_session();
    c.set_user_monitor(monitor(vec![vec![], vec![CLICK]]));
    brain.say(
        "computer.commands",
        json!({"cmds": [cmd("c1", "hold shift"), cmd("c2", "press a"), cmd("c3", "press b")]}),
    );
    c.pump(T).unwrap();
    let nack = brain.expect("computer.input.nack");
    assert_eq!(
        nack,
        json!({"scope": "user-input", "cmd_ids": ["c2", "c3"], "released": ["shift"]})
    );
    let results = brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(results[0]["ok"], json!(true));
    for r in &results[1..] {
        assert_eq!(r["error"], json!("bad_command: interrupted by the user"));
    }
    let keys: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert_eq!(
        keys,
        ["key_down shift", "key_up shift"],
        "c2 and c3 never posted, shift let go"
    );
}

#[test]
fn escape_twice_mid_batch_stops_before_the_next_command_in_any_mode() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    c.set_user_monitor(monitor(vec![vec![], vec![esc(1.0), esc(1.2)]]));
    let bg = |id: &str, n: u32| json!({"cmd_id": id, "line": format!("click {n} {n}"), "frame_seq": 1, "mode": "background"});
    brain.say(
        "computer.commands",
        json!({"cmds": [bg("c1", 10), bg("c2", 20), bg("c3", 30)]}),
    );
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "escape", "cmd_ids": ["c2", "c3"], "released": []})
    );
    let results = brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(
        results.iter().map(|r| r["ok"].as_bool().unwrap()).collect::<Vec<_>>(),
        [true, false, false]
    );
    assert!(c.stopped());
    assert_eq!(h.posted.borrow().len(), 3, "only c1's move, down and up");
    let r = command(&mut brain, &mut c, json!([bg("c4", 40)]));
    assert_eq!(r[0]["error"], json!("bad_command: stopped by the user"));
    assert_eq!(h.posted.borrow().len(), 3);
}

#[test]
fn the_runner_loop_sees_takeover_while_the_agent_holds_a_key() {
    let (mut c, mut brain, h) = drive_session();
    command(&mut brain, &mut c, json!([cmd("c1", "hold control")]));
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    assert_eq!(c.poll_user().unwrap(), Decision::Interrupt);
    assert_eq!(brain.expect("computer.input.nack")["released"], json!(["control"]));
    assert!(h.held.borrow().is_empty());
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    assert_eq!(c.poll_user().unwrap(), Decision::Ignore);
}

#[test]
fn background_mode_never_takes_over_but_esc_twice_still_stops() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    c.set_user_monitor(monitor(vec![vec![], vec![CLICK], vec![CLICK]]));
    let bg = |id: &str, line: &str| json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "background"});
    let r = command(
        &mut brain,
        &mut c,
        json!([bg("c1", "click 10 10"), bg("c2", "click 20 20")]),
    );
    assert!(
        r.iter().all(|r| r["ok"] == json!(true)),
        "the user keeps working elsewhere: {r:?}"
    );
    assert_eq!(h.posted.borrow().len(), 6);
    c.set_user_monitor(monitor(vec![vec![esc(2.0), esc(2.2)]]));
    assert_eq!(c.poll_user().unwrap(), Decision::KillAll);
    assert!(c.stopped());
}

#[test]
fn a_failed_post_releases_and_so_do_release_all_and_exit() {
    let (mut c, mut brain, h) = drive_session();
    *h.fail_after.borrow_mut() = Some(1);
    let r = command(&mut brain, &mut c, json!([cmd("c1", "press control+c")]));
    assert_eq!(r[0]["ok"], json!(false));
    assert!(h.held.borrow().is_empty(), "control was let go");
    assert!(
        h.released.borrow().contains(&vec!["control".to_string()]),
        "{:?}",
        h.released.borrow()
    );
    assert_eq!(h.posted.borrow().last().unwrap().1.to_string(), "key_up control");
    command(&mut brain, &mut c, json!([cmd("c2", "hold shift")]));
    let r = command(&mut brain, &mut c, json!([cmd("c3", "release all")]));
    assert_eq!(r[0]["observed"]["released"], json!(["shift"]));
    command(&mut brain, &mut c, json!([cmd("c4", "hold option")]));
    drop(c);
    assert_eq!(h.released.borrow().last().unwrap(), &vec!["option".to_string()]);
    assert!(h.held.borrow().is_empty());
}

#[test]
fn open_is_planned_in_dry_run_and_never_leaves_the_target() {
    let open = |name: &str, mode: &str| json!([{"cmd_id": "c1", "line": format!("open \"{name}\""), "frame_seq": 1, "mode": mode}]);
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    let r = command(&mut brain, &mut c, open("Notepad", "dry-run"));
    assert_eq!(r[0]["observed"], json!({"via": "dry-run", "planned": ["open"]}));
    let (mut c, mut brain, h) = session(Mode::Background, true);
    let r = command(&mut brain, &mut c, open("Notepad", "background"));
    assert_eq!(r[0]["error"], json!("off_target_app"));
    let r = command(&mut brain, &mut c, open("fixtureapp.exe", "background"));
    assert_eq!(r[0]["observed"]["via"], json!("noop"), "the target runs already");
    assert!(h.posted.borrow().is_empty() && h.opened.borrow().is_empty());
}

#[test]
fn drive_opens_apps_folders_and_safe_links_and_shows_them_at_once() {
    let (mut c, mut brain, h) = drive_session();
    let before = *h.grabs.borrow();
    for (id, name) in [("o1", "Notepad"), ("o2", "https://example.com/a")] {
        brain.say(
            "computer.commands",
            json!({"cmds": [cmd(id, &format!("open \"{name}\""))]}),
        );
        c.pump(T).unwrap();
    }
    assert!(c.results.iter().all(|r| r.ok), "{:?}", c.results);
    assert_eq!(*h.opened.borrow(), ["Notepad", "https://example.com/a"]);
    assert_eq!(*h.grabs.borrow(), before + 2, "a new frame after each open");
    for name in ["file:///C:/x.exe", "javascript:alert(1)"] {
        brain.say(
            "computer.commands",
            json!({"cmds": [cmd("bad", &format!("open \"{name}\""))]}),
        );
        c.pump(T).unwrap();
        assert!(!c.results.last().unwrap().ok, "{name}");
    }
    assert_eq!(h.opened.borrow().len(), 2);
}

#[test]
fn text_is_not_typed_into_an_app_the_models_frame_did_not_show() {
    let (mut c, mut brain, h) = drive_session();
    *h.covered.borrow_mut() = true;
    brain.say("computer.commands", json!({"cmds": [cmd("t1", "type \"secret\"")]}));
    c.pump(T).unwrap();
    let r = c.results.last().unwrap();
    assert!(
        !r.ok && r.error.as_deref().is_some_and(|e| e.starts_with("stale_target")),
        "{r:?}"
    );
    assert!(h.posted.borrow().is_empty());
}

#[test]
fn a_covered_target_app_is_raised_once_unless_the_user_is_typing() {
    let click = json!({"cmds": [cmd("k", "click 10 10")]});
    for typing in [false, true] {
        let (mut c, mut brain, h) = session(Mode::Drive, true);
        c.cfg.drive_consent = true;
        assert!(c.capture_once().unwrap());
        while !brain.idle() {}
        *h.front.borrow_mut() = Some(OTHER);
        if typing {
            let key = UserEventKind::KeyDown { escape: false };
            c.on_user_event(UserEvent {
                kind: key,
                tag: 0,
                t: 1.0,
            })
            .unwrap();
        }
        brain.say("computer.commands", click.clone());
        c.pump(T).unwrap();
        let r = c.results.last().unwrap();
        assert_eq!(r.ok, !typing, "{r:?}");
        assert_eq!(h.raised.borrow().len(), usize::from(!typing));
        assert_eq!(h.posted.borrow().is_empty(), typing);
        if typing {
            assert!(
                r.error.as_deref().is_some_and(|e| e.contains("the user is typing")),
                "{r:?}"
            );
        }
    }
}

fn sent(brain: &mut Brain) -> Vec<(String, Value)> {
    let mut all = Vec::new();
    while let Some(m) = brain.0.recv(Duration::from_millis(20)).unwrap() {
        if let Incoming::Text(t) = m {
            let v: Value = serde_json::from_str(&t).unwrap();
            all.push((v["type"].as_str().unwrap().to_string(), v["data"].clone()));
        }
    }
    all
}

fn of(all: &[(String, Value)], kind: &str) -> Vec<Value> {
    all.iter().filter(|(k, _)| k == kind).map(|(_, d)| d.clone()).collect()
}

fn ask_session() -> (Client<MemTransport>, Brain, FakeHandles, Receiver<UiEvent>) {
    let (mut c, mut brain, h) = drive_session();
    *h.front.borrow_mut() = Some(APP);
    c.cfg.confirm = ConfirmPolicy::Ask;
    let (tx, rx) = channel();
    c.set_ui(tx);
    c.capture_once().unwrap();
    while !brain.idle() {}
    (c, brain, h, rx)
}

const OTHER: TargetBinding = TargetBinding { pid: 7, start_time: 7 };

fn confirm(id: &str, countdown_s: f64) -> Value {
    json!({"confirm_id": id, "cmd_id": "c1", "summary": "Send the email", "countdown_s": countdown_s})
}

#[test]
fn every_client_message_can_be_sent_and_the_voice_comes_back() {
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    let (tx, rx) = channel();
    c.set_ui(tx);
    for kind in CLIENT_TO_BRAIN {
        c.send_event(kind, &json!({})).unwrap();
        brain.expect(kind);
    }
    assert!(c.send_event(ev::LABEL_UPDATED, &json!({})).is_err(), "a brain event");
    c.send_audio(&[1, 0, 2, 0]).unwrap();
    assert_eq!(brain.expect("media")["kind"], json!(MediaKind::AudioIn as u8));
    let voice = media::encode(MediaKind::VoiceOut, 1.0, 1, &[3, 0]);
    brain.0.send_binary(voice).unwrap();
    c.pump(T).unwrap();
    assert_eq!(rx.try_recv().unwrap(), UiEvent::AgentAudio(vec![3, 0]));
}

#[test]
fn a_confirmation_waits_for_the_user_without_blocking() {
    let (mut c, mut brain, h, ui) = ask_session();
    brain.say("confirm.request", confirm("k1", 60.0));
    let asked = Instant::now();
    c.pump(T).unwrap();
    assert!(asked.elapsed() < Duration::from_secs(5));
    assert!(sent(&mut brain).is_empty(), "nothing is answered for the user");
    assert!(matches!(ui.try_recv().unwrap(), UiEvent::Confirm { id, .. } if id == "k1"));
    *h.front.borrow_mut() = Some(OTHER);
    command(&mut brain, &mut c, json!([cmd("c0", "say \"x\"")]));
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    c.reply_confirm("k1", true).unwrap();
    assert_eq!(ui.try_recv().unwrap(), UiEvent::ConfirmClosed { id: "k1".into() });
    let all = sent(&mut brain);
    assert_eq!(
        of(&all, "confirm.reply"),
        [json!({"confirm_id": "k1", "approved": true})]
    );
    assert!(of(&all, "computer.input.nack").is_empty(), "{all:?}");
    let grabs = *h.grabs.borrow();
    brain.say("computer.commands", json!({"cmds": [cmd("c1", "press enter")]}));
    c.pump(T).unwrap();
    assert!(c.results.last().unwrap().ok, "{:?}", c.results);
    assert_eq!(*h.raised.borrow(), [APP]);
    assert_eq!(*h.grabs.borrow(), grabs + 1);
    sent(&mut brain);
    c.reply_confirm("k1", false).unwrap();
    assert!(sent(&mut brain).is_empty());
}

#[test]
fn an_unanswered_confirmation_is_denied() {
    let (mut c, mut brain, _, ui) = ask_session();
    brain.say("confirm.request", confirm("k1", 0.03));
    c.pump(T).unwrap();
    let start = Instant::now();
    c.pump(Duration::from_secs(5)).unwrap();
    c.pump(Duration::ZERO).unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(
        of(&sent(&mut brain), "confirm.reply"),
        [json!({"confirm_id": "k1", "approved": false})]
    );
    assert!(ui.try_iter().any(|e| e == UiEvent::ConfirmClosed { id: "k1".into() }));
    c.reply_confirm("k1", true).unwrap();
    assert!(sent(&mut brain).is_empty(), "too late to approve");
}

#[test]
fn full_screen_reads_the_app_in_front_but_never_us_or_an_excluded_app() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    h.tree.borrow_mut().push(button("Save", [10, 10, 80, 30], true));
    *h.front.borrow_mut() = Some(APP);
    c.capture_once().unwrap();
    let all = sent(&mut brain);
    assert_eq!(of(&all, "ax.elements")[0]["elements"][0]["title"], json!("Save"));
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    assert_eq!(brain.expect("ax.result")["elements"][0]["title"], json!("Save"));
    let us = TargetBinding {
        pid: std::process::id(),
        start_time: 1,
    };
    h.excluded.borrow_mut().push(OTHER.pid);
    h.ax_reads.borrow_mut().clear();
    *h.front.borrow_mut() = Some(OTHER);
    c.capture_once().unwrap();
    assert_eq!(of(&sent(&mut brain), "ax.elements")[0]["elements"], json!([]));
    *h.front.borrow_mut() = Some(us);
    c.capture_once().unwrap();
    brain.say("ax.query", json!({"query_id": "q2"}));
    c.pump(T).unwrap();
    assert_eq!(of(&sent(&mut brain), "ax.result")[0]["elements"], json!([]));
    assert!(h.ax_reads.borrow().is_empty());
}

#[test]
fn without_the_capability_no_element_table_is_sent() {
    let (client_end, brain_end) = mem_pair();
    let (backends, h) = fakes::backends(None);
    *h.front.borrow_mut() = Some(APP);
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "opendive/0.2"}));
    let mut cfg = ClientConfig::new("opendive-test/0.1");
    cfg.capabilities = vec!["live".into(), "routines".into()];
    let mut c = Client::new(cfg, client_end, backends);
    c.start(T).unwrap();
    assert_eq!(
        brain.expect("session.create")["capabilities"],
        json!(["live", "routines"])
    );
    c.capture_once().unwrap();
    assert!(of(&sent(&mut brain), "ax.elements").is_empty());
}

fn type_into(role: &str, id: &str, value: Option<&str>) -> (CommandResult, Vec<String>) {
    let (mut c, mut brain, h) = drive_session();
    let mut el = button("Name", [100, 100, 80, 30], true);
    el.role = role.into();
    el.id = Some(id.into());
    h.tree.borrow_mut().push(el);
    *h.front.borrow_mut() = Some(APP);
    *h.needs_input.borrow_mut() = true;
    *h.value.borrow_mut() = value.map(str::to_string);
    c.capture_once().unwrap();
    while !brain.idle() {}
    let line = json!({"cmd_id": "c1", "line": "type #1 \"hello\"", "frame_seq": 2, "mode": "drive", "element": {"table": "t1", "n": 1}});
    brain.say("computer.commands", json!({ "cmds": [line] }));
    c.pump(T).unwrap();
    let posted = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    (c.results[0].clone(), posted)
}

#[test]
fn an_element_that_needs_real_input_is_clicked_typed_into_and_read_back() {
    let (r, posted) = type_into("field", "name#1a", Some("Hello"));
    assert!(r.ok, "{r:?}");
    assert_eq!(r.observed.unwrap()["verified"], json!(true));
    let at = |s: &str| posted.iter().position(|p| p == s);
    assert!(posted[0].starts_with("mouse_move"), "{posted:?}");
    assert!(at("mouse_up left") < at("key_down a"), "{posted:?}");
    assert!(at("key_down a") < at("unicode 5 chars"), "{posted:?}");
    for (role, id) in [("cell", "r4c2"), ("field", "r4c2"), ("document", "body")] {
        let (r, posted) = type_into(role, id, Some("hello"));
        assert!(
            r.ok && !posted.contains(&"key_down a".to_string()),
            "{role}: {posted:?}"
        );
    }
    let (r, _) = type_into("field", "name", Some("old"));
    assert!(r.error.unwrap().contains("does not show the text"));
}

#[test]
fn points_follow_a_moved_window_and_fail_when_it_is_gone() {
    let (mut c, mut brain, h) = drive_session();
    assert_eq!(*h.noted.borrow(), [1]);
    *h.moved.borrow_mut() = Some((30.0, -5.0));
    command(&mut brain, &mut c, json!([cmd("c1", "click 100 100")]));
    assert_eq!(h.posted.borrow()[0].1.to_string(), "mouse_move 130.5 95.5");
    let n = h.posted.borrow().len();
    *h.moved.borrow_mut() = None;
    let r = command(&mut brain, &mut c, json!([cmd("c2", "click 100 100")]));
    assert_eq!(r[0]["error"], json!("stale_target"));
    assert_eq!(h.posted.borrow().len(), n);
}

#[test]
fn nothing_is_typed_into_an_excluded_app() {
    let (mut c, mut brain, h) = drive_session();
    *h.front.borrow_mut() = Some(OTHER);
    h.excluded.borrow_mut().push(OTHER.pid);
    let r = command(&mut brain, &mut c, json!([cmd("c1", "type \"secret\"")]));
    assert!(r[0]["error"].as_str().unwrap().contains("excluded"), "{r:?}");
    assert!(h.posted.borrow().is_empty());
}

#[test]
fn takeover_lasts_from_the_first_command_to_the_end_of_the_task() {
    let (mut c, mut brain, _) = drive_session();
    let label = |brain: &mut Brain, c: &mut Client<MemTransport>, text: &str| {
        brain.say(ev::LABEL_UPDATED, json!({"label": text}));
        c.pump(T).unwrap();
    };
    label(&mut brain, &mut c, "Working");
    assert_eq!(c.on_user_event(CLICK).unwrap(), Decision::Ignore, "nothing done yet");
    command(&mut brain, &mut c, json!([cmd("c1", "press a")]));
    assert_eq!(c.on_user_event(CLICK).unwrap(), Decision::Interrupt);
    assert_eq!(brain.expect("computer.input.nack")["scope"], json!("user-input"));
    let r = command(&mut brain, &mut c, json!([cmd("c2", "press b")]));
    assert_eq!(r[0]["error"], json!("bad_command: interrupted by the user"));
    label(&mut brain, &mut c, "Paused");
    let r = command(&mut brain, &mut c, json!([cmd("c3", "press c")]));
    assert_eq!(r[0]["ok"], json!(true), "the next task may act");
    label(&mut brain, &mut c, "Listening");
    assert_eq!(c.on_user_event(CLICK).unwrap(), Decision::Ignore, "the task is over");
}

#[test]
fn stop_ends_the_task_without_ending_the_session() {
    let (mut c, mut brain, h, ui) = ask_session();
    command(&mut brain, &mut c, json!([cmd("c1", "hold shift")]));
    brain.say("live.state", json!({"on": true, "provider": "gemini"}));
    c.pump(T).unwrap();
    c.stop().unwrap();
    let all = sent(&mut brain);
    let nack = &of(&all, "computer.input.nack")[0];
    assert_eq!(
        (&nack["scope"], &nack["released"]),
        (&json!("user-input"), &json!(["shift"]))
    );
    assert_eq!(of(&all, "live.stop").len(), 1);
    assert!(h.held.borrow().is_empty());
    assert!(!c.stopped(), "not the Esc kill");
    assert!(ui.try_iter().any(|e| matches!(e, UiEvent::Stopped { .. })));
    let r = command(&mut brain, &mut c, json!([cmd("c2", "press a")]));
    assert_eq!(r[0]["ok"], json!(true));
}

#[test]
fn stop_before_the_first_label_refuses_what_is_already_on_the_way() {
    let (mut c, mut brain, _, _) = ask_session();
    c.send_text("tidy up").unwrap();
    brain.expect("input.text.append");
    c.stop().unwrap();
    brain.expect("computer.input.nack");
    let r = command(&mut brain, &mut c, json!([cmd("c1", "press a")]));
    assert_eq!(r[0]["ok"], json!(false), "{r:?}");
    brain.say("computer.label.updated", json!({"label": "Paused"}));
    c.pump(T).unwrap();
    let r = command(&mut brain, &mut c, json!([cmd("c2", "press a")]));
    assert_eq!(r[0]["ok"], json!(true), "{r:?}");
}

#[test]
fn a_frame_follows_results_and_client_state_follows_what_is_held() {
    let (mut c, mut brain, _) = drive_session();
    assert!(!c.frame_due());
    command(&mut brain, &mut c, json!([cmd("c1", "hold shift")]));
    assert!(c.frame_due(), "at once");
    assert!(!c.frame_due());
    std::thread::sleep(Duration::from_millis(260));
    assert!(c.frame_due(), "and when a slow app has reacted");
    c.sync_state().unwrap();
    c.sync_state().unwrap();
    let states = of(&sent(&mut brain), "client.state");
    assert_eq!(states.len(), 1, "only changes are sent");
    assert_eq!(states[0]["held"], json!(["shift"]));
}

#[test]
fn keys_never_reach_our_own_windows() {
    let (mut c, mut brain, h) = drive_session();
    *h.front.borrow_mut() = Some(TargetBinding {
        pid: std::process::id(),
        start_time: 1,
    });
    let r = command(&mut brain, &mut c, json!([cmd("c1", "press enter")]));
    let error = r[0]["error"].as_str().unwrap();
    assert!(error.starts_with("off_target_window"), "{error}");
}

#[test]
fn full_screen_drive_reports_the_app_in_front_and_the_focused_role() {
    let (mut c, mut brain, h) = drive_session();
    *h.front.borrow_mut() = Some(APP);
    h.alive.borrow_mut().insert(APP.pid, APP.start_time);
    *h.focus.borrow_mut() = Some(AxFocus {
        role: "cell".into(),
        title: "A1".into(),
        context: None,
        after_cmd: None,
    });
    command(&mut brain, &mut c, json!([cmd("c1", "press a")]));
    c.sync_state().unwrap();
    let states = of(&sent(&mut brain), "client.state");
    let name = format!("app{}", APP.pid);
    assert_eq!(states.last().unwrap()["frontmost_app"], json!(name));
    let focus = json!({"role": "cell", "title": "A1", "after_cmd": "c1"});
    assert_eq!(states.last().unwrap()["ax_focus"], focus);
    std::thread::sleep(Duration::from_millis(1350));
    c.sync_state().unwrap();
    c.sync_state().unwrap();
    let states = of(&sent(&mut brain), "client.state");
    assert_eq!(states.len(), 1);
    assert_eq!(states[0]["ax_focus"], focus);
    h.excluded.borrow_mut().push(APP.pid);
    std::thread::sleep(Duration::from_millis(260));
    c.sync_state().unwrap();
    let states = of(&sent(&mut brain), "client.state");
    assert_eq!(states[0]["frontmost_app"], Value::Null);
    assert!(states[0].get("ax_focus").is_none());
}

#[test]
fn the_ui_sees_each_step_start_and_end() {
    let (mut c, mut brain, h, ui) = ask_session();
    h.tree.borrow_mut().push(button("Save", [600, 300, 80, 30], true));
    c.capture_once().unwrap();
    brain.say(
        "computer.commands",
        json!({"cmds": [
        {"cmd_id": "c1", "line": "click 640 315", "frame_seq": 3, "mode": "drive"},
        {"cmd_id": "c2", "line": "say \"x\"", "frame_seq": 3, "mode": "drive"}]}),
    );
    c.pump(T).unwrap();
    let steps: Vec<_> = ui
        .try_iter()
        .filter_map(|e| match e {
            UiEvent::Step {
                id, text, state, rect, ..
            } => Some((id, text, state, rect)),
            _ => None,
        })
        .collect();
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert_eq!(
        steps[0],
        ("c1".into(), "Click Save".into(), StepState::Started, steps[1].3)
    );
    assert_eq!(steps[1].2, StepState::Done);
    assert!(steps[0].3.is_some());
}

#[test]
fn an_event_this_client_does_not_know_is_ignored() {
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    brain.say("something.new", json!({"a": 1}));
    c.pump(T).unwrap();
    let r = command(&mut brain, &mut c, json!([{"cmd_id": "c1", "line": "say \"x\""}]));
    assert_eq!(r[0]["ok"], json!(true));
}

#[test]
fn client_state_never_names_another_app() {
    let (mut c, mut brain, _) = session(Mode::DryRun, true);
    let other = TargetBinding { pid: 7, start_time: 7 };
    c.send_state(vec![], Point { x: 1.0, y: 2.0 }, Some(other)).unwrap();
    assert_eq!(brain.expect("client.state")["frontmost_app"], Value::Null);
    c.send_state(vec![], Point { x: 1.0, y: 2.0 }, Some(APP)).unwrap();
    assert_eq!(brain.expect("client.state")["frontmost_app"], json!("FixtureApp"));
}

#[test]
fn a_wait_holds_back_later_commands_and_the_session_stays_responsive() {
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    let ids = |v: Value| -> Vec<Value> {
        let results = v["results"].as_array().unwrap();
        results.iter().map(|r| r["cmd_id"].clone()).collect()
    };
    let start = Instant::now();
    let line = |id: &str, line: &str| json!({"cmd_id": id, "line": line});
    brain.say(
        "computer.commands",
        json!({"cmds": [line("c1", "say \"a\""), line("c2", "wait 150"), line("c3", "say \"b\"")]}),
    );
    c.pump(T).unwrap();
    assert_eq!(ids(brain.expect("computer.command.results")), ["c1"]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    brain.expect("ax.result");
    brain.say("computer.commands", json!({"cmds": [line("c4", "say \"c\"")]}));
    c.pump(T).unwrap();
    assert!(brain.idle(), "c4 keeps its place in the queue");
    while c.results.len() < 4 {
        c.pump(Duration::from_secs(5)).unwrap();
    }
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(150) && took < Duration::from_secs(3),
        "{took:?}"
    );
    assert_eq!(ids(brain.expect("computer.command.results")), ["c2", "c3", "c4"]);
}

#[test]
fn stop_cuts_a_wait_short_and_drops_what_follows() {
    let batch = json!({"cmds": [cmd("c1", "hold shift"), cmd("c2", "wait 60"), cmd("c3", "press a")]});
    let (mut c, mut brain, h) = drive_session();
    brain.say("computer.commands", batch.clone());
    c.pump(T).unwrap();
    brain.expect("computer.command.results");
    assert_eq!(c.on_user_event(CLICK).unwrap(), Decision::Interrupt);
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "user-input", "cmd_ids": ["c2", "c3"], "released": ["shift"]})
    );
    let refused = brain.expect("computer.command.results")["results"].clone();
    assert_eq!(refused[1]["error"], json!("bad_command: interrupted by the user"));

    brain.say("computer.commands", batch);
    c.pump(T).unwrap();
    brain.expect("computer.command.results");
    brain.say("computer.label.updated", json!({"label": "Paused"}));
    std::thread::sleep(Duration::from_millis(80));
    c.pump(T).unwrap();
    c.pump(Duration::ZERO).unwrap();
    assert!(brain.idle());
    let posted: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    let once = ["key_down shift", "key_up shift"];
    assert_eq!(posted, [once, once].concat(), "never `press a`");
}

fn inked(ui: &Receiver<UiEvent>) -> Vec<Value> {
    ui.try_iter()
        .filter(|e| matches!(e, UiEvent::Ink { .. }))
        .map(|e| serde_json::to_value(e).unwrap())
        .collect()
}

#[test]
fn guide_mode_points_and_draws_and_one_esc_clears() {
    let (mut c, mut brain, h) = session(Mode::Guide, true);
    let (tx, ui) = channel();
    c.set_ui(tx);
    h.tree.borrow_mut().extend([
        button("Search", [600, 300, 80, 30], true),
        AxNode {
            secure: true,
            ..button("", [100, 100, 80, 30], true)
        },
    ]);
    assert!(c.capture_once().unwrap());
    for kind in ["media", "media.frame.meta", "ax.elements"] {
        brain.expect(kind);
    }
    let mut run = |c: &mut Client<MemTransport>, lines: &[&str]| {
        let cmds: Vec<Value> = lines
            .iter()
            .map(|l| json!({"cmd_id": "c1", "line": l, "frame_seq": 1, "mode": "guide", "element": {"table": "t1", "n": 1}}))
            .collect();
        command(&mut brain, c, json!(cmds))
    };
    let r = run(
        &mut c,
        &[
            "point 10 10 \"Start here\"",
            "box #1 \"Search\" @go keep",
            "pen 400 300 5 5",
        ],
    );
    assert!(r.iter().all(|r| r["observed"]["via"] == "overlay"), "{r:?}");
    let ink = inked(&ui);
    assert_eq!(
        (&ink[0]["op"], &ink[0]["text"]),
        (&json!("circle"), &json!("Start here"))
    );
    assert_eq!((&ink[1]["op"], &ink[1]["id"]), (&json!("box"), &json!("go")));
    assert_eq!(ink[2]["points"].as_array().unwrap().len(), 2);
    assert!(h.posted.borrow().is_empty() && h.acted.borrow().is_empty());

    let r = run(&mut c, &["line 90 110 200 110", "box 90 90 100 50", "box 1 2 3"]);
    assert_eq!(r[0]["error"], json!("draw_secure_field"));
    assert_eq!(r[1]["ok"], json!(true));
    assert!(r[2]["error"].as_str().unwrap().starts_with("bad_command"));
    let kept = run(&mut c, &["step 1 500 300 keep"; 8]);
    assert!(kept[7]["error"].as_str().unwrap().starts_with("draw_limit"), "{kept:?}");

    let erased = run(&mut c, &["erase @go"]);
    assert_eq!(erased[0]["ok"], json!(true));
    let ink = inked(&ui);
    assert_eq!(ink.last().unwrap()["op"], json!("erase"));

    let esc = UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t: 1.0,
    };
    c.on_user_event(esc).unwrap();
    assert_eq!(brain.expect("draw.event"), json!({"kind": "cleared", "by": "user"}));
    assert_eq!(inked(&ui).iter().filter(|e| e["op"] == "erase").count(), 10);
}
