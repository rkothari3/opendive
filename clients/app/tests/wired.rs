use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use opendive_app::brain::{self, BrainState, Launch, Supervisor};
use opendive_app::history::History;
use opendive_app::session;
use opendive_app::settings::Settings;
use opendive_client_core::fakes;
use opendive_client_core::host::{self, ConnectionState, HostBackends, StepState, UiCommand, UiEvent};
use opendive_client_core::privacy::{AxNode, TargetBinding};
use opendive_client_core::protocol::Mode;

const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};

fn button(title: &str, x: i64, dialog: bool) -> AxNode {
    let node = AxNode {
        role: "button".into(),
        title: Some(title.into()),
        enabled: true,
        owner: Some(APP),
        rect: [x, 300, 80, 30],
        ..Default::default()
    };
    if !dialog {
        return node;
    }
    AxNode {
        role: "window".into(),
        title: Some("Confirm Save As report.txt already exists. Do you want to replace it?".into()),
        owner: Some(APP),
        enabled: true,
        dialog: true,
        rect: [x - 20, 280, 120, 80],
        children: vec![node],
        ..Default::default()
    }
}

fn until(events: &Receiver<UiEvent>, seen: &mut Vec<UiEvent>, want: impl Fn(&UiEvent) -> bool) -> UiEvent {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let event = events
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("it never came; seen: {seen:#?}"));
        seen.push(event.clone());
        if want(&event) {
            return event;
        }
    }
}

#[test]
fn a_request_runs_a_step_asks_before_replacing_and_reports_its_cost() {
    let Ok(python) = std::env::var("OPENDIVE_PYTHON") else {
        eprintln!("skipped: set OPENDIVE_PYTHON to a Python with the brain installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("opendive-wired-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("opendive.toml");
    std::fs::write(&config, "").unwrap();

    let port = brain::free_port().unwrap();
    let real = brain::launch("ollama:planned", port, vec![("OPENDIVE_BUDGET_USD", "1".into())]);
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/test/planned_brain.py");
    let mut args = vec![script.to_string()];
    args.extend(real.args);
    args.extend(["--config".into(), config.display().to_string()]);
    let mut env = real.env;
    env.extend([
        ("OPENDIVE_DECIDER", "fake".into()),
        ("OPENDIVE_STT", "fake:none".into()),
        ("OPENDIVE_DATA_DIR", dir.display().to_string()),
    ]);
    let (tx, states) = channel();
    let log = dir.join("brain.log");
    let mut supervisor = Supervisor::new(log.clone(), move |s| drop(tx.send(s)));
    supervisor.run(Launch {
        program: python.into(),
        args,
        env,
    });
    loop {
        match states.recv_timeout(Duration::from_secs(60)) {
            Ok(BrainState::Ready) => break,
            Ok(BrainState::Starting) => {}
            other => panic!("{other:?}: {}", std::fs::read_to_string(&log).unwrap_or_default()),
        }
    }

    let settings = Settings {
        mode: Mode::Drive,
        drive_consent: true,
        ..Default::default()
    };
    let (handles_tx, handles) = channel();
    let (commands, events) = host::spawn_session(session::config(port, &settings), move |_| {
        let (backends, h) = fakes::backends(None);
        *h.front.borrow_mut() = Some(APP);
        h.alive.borrow_mut().insert(APP.pid, APP.start_time);
        *h.tree.borrow_mut() = vec![button("Search", 600, false), button("Yes", 700, true)];
        let posted = h.posted.clone();
        let tx = handles_tx.clone();
        Ok(HostBackends {
            backends,
            target: None,
            user_events: Box::new(move || {
                let _ = tx.send(posted.borrow().len());
                vec![]
            }),
        })
    });
    let mut history = History::new(dir.join("history.jsonl"));
    let mut seen = Vec::new();
    until(&events, &mut seen, |e| {
        matches!(
            e,
            UiEvent::Connection {
                state: ConnectionState::Ready,
                ..
            }
        )
    });

    history.begin("delete the old report");
    let text = "delete the old report".into();
    commands.send(UiCommand::SendText { text }).unwrap();

    let confirm = until(&events, &mut seen, |e| matches!(e, UiEvent::Confirm { .. }));
    let UiEvent::Confirm { id, summary, .. } = confirm else {
        unreachable!()
    };
    assert!(summary.contains("740 315") || summary.contains("Yes"), "{summary}");
    let clicked =
        |e: &UiEvent| matches!(e, UiEvent::Step { text, state: StepState::Done, .. } if text.contains("Search"));
    assert!(seen.iter().any(clicked), "{seen:#?}");
    let before = handles.try_iter().last().unwrap_or_default();
    assert!(before > 0, "the first click reached the backend");

    commands.send(UiCommand::ReplyConfirm { id, approved: true }).unwrap();
    until(
        &events,
        &mut seen,
        |e| matches!(e, UiEvent::Task { state, .. } if state == "done"),
    );
    let after = handles.try_iter().last().unwrap_or_default();
    assert!(after > before, "the approved click reached the backend");

    let cost = seen.iter().rev().find_map(|e| match e {
        UiEvent::Usage { session_cost_usd, .. } => *session_cost_usd,
        _ => None,
    });
    assert!(cost.is_some_and(|c| c >= 0.002), "{cost:?}");

    for event in &seen {
        history.see(event, true);
    }
    let entry = &history.list()[0];
    assert_eq!(entry.title, "delete the old report");
    assert!(entry.cost_usd.is_some(), "{entry:?}");

    drop(commands);
    supervisor.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
