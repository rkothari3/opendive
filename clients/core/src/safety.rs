use std::sync::atomic::{AtomicU32, Ordering};

use crate::protocol::Mode;

pub const EVENT_TAG: i64 = 0x05C7_D1FE;

#[derive(Debug, Clone, Default)]
pub struct KillSwitch {
    window_s: f64,
    last_escape: Option<f64>,
    reason: Option<String>,
}

impl KillSwitch {
    pub fn new() -> Self {
        KillSwitch {
            window_s: 1.0,
            last_escape: None,
            reason: None,
        }
    }
    pub fn stopped(&self) -> bool {
        self.reason.is_some()
    }
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    pub fn on_escape(&mut self, t: f64) -> bool {
        if let Some(last) = self.last_escape
            && t - last >= 0.0
            && t - last <= self.window_s
        {
            self.trigger("Esc pressed twice");
            self.last_escape = None;
            return true;
        }
        self.last_escape = Some(t);
        false
    }
    pub fn trigger(&mut self, why: &str) {
        if self.reason.is_none() {
            self.reason = Some(why.to_string());
        }
    }
    pub fn reset(&mut self) {
        self.reason = None;
        self.last_escape = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserEventKind {
    KeyDown { escape: bool },
    KeyUp,
    MouseDown,
    MouseUp,
    MouseMove { x: i32, y: i32 },
    Scroll,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UserEvent {
    pub kind: UserEventKind,
    pub tag: i64,
    pub t: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Ignore,
    Interrupt,
    KillAll,
}

pub const TAKEOVER_PX: u32 = 8;
static TAKEOVER: AtomicU32 = AtomicU32::new(TAKEOVER_PX);

pub fn set_takeover_px(px: u32) {
    TAKEOVER.store(px, Ordering::Relaxed);
}
fn taken_over(from: (i32, i32), to: (i32, i32), px: u32) -> bool {
    f64::hypot((to.0 - from.0) as f64, (to.1 - from.1) as f64) >= f64::from(px)
}

const MOVE_GAP_S: f64 = 0.25;

#[derive(Debug, Clone, Default)]
pub struct InputArbiter {
    pub kill: KillSwitch,
    pointer: Option<(i32, i32)>,
    movement: Option<((i32, i32), f64)>,
}

impl InputArbiter {
    pub fn new() -> Self {
        InputArbiter {
            kill: KillSwitch::new(),
            ..Default::default()
        }
    }
    pub fn pointer(&self) -> Option<(i32, i32)> {
        self.pointer
    }
    pub fn observe(&mut self, e: UserEvent, agent_busy: bool) -> Decision {
        let from = self.pointer;
        if let UserEventKind::MouseMove { x, y } = e.kind {
            self.pointer = Some((x, y));
        }
        if e.tag == EVENT_TAG {
            self.movement = None;
            return Decision::Ignore;
        }
        if let UserEventKind::KeyDown { escape: true } = e.kind {
            if self.kill.on_escape(e.t) {
                return Decision::KillAll;
            }
            return if agent_busy {
                Decision::Interrupt
            } else {
                Decision::Ignore
            };
        }
        if !agent_busy {
            self.movement = None;
            return Decision::Ignore;
        }
        match e.kind {
            UserEventKind::KeyDown { .. } | UserEventKind::MouseDown | UserEventKind::Scroll => Decision::Interrupt,
            UserEventKind::MouseMove { x, y } => {
                let start = match self.movement {
                    Some((start, t)) if e.t - t <= MOVE_GAP_S => start,
                    _ => from.unwrap_or((x, y)),
                };
                self.movement = Some((start, e.t));
                if taken_over(start, (x, y), TAKEOVER.load(Ordering::Relaxed)) {
                    Decision::Interrupt
                } else {
                    Decision::Ignore
                }
            }
            UserEventKind::KeyUp | UserEventKind::MouseUp => Decision::Ignore,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfirmPolicy {
    #[default]
    Deny,
    Approve,
    Ask,
}

pub fn check_mode(session_mode: Mode, cmd_mode: Option<Mode>, drive_consent: bool, bound: bool) -> Result<(), String> {
    if let Some(m) = cmd_mode
        && m != session_mode
    {
        return Err(format!(
            "bad_command: mode {} in a {} session",
            m.as_str(),
            session_mode.as_str()
        ));
    }
    match session_mode {
        Mode::DryRun => Ok(()),
        Mode::Guide => Err("bad_command: guide mode never acts".into()),
        Mode::Background if !bound => Err("no_target_app".into()),
        Mode::Background => Ok(()),
        Mode::Drive if !drive_consent => Err("bad_command: drive needs consent".into()),
        Mode::Drive => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(escape: bool, t: f64) -> UserEvent {
        UserEvent {
            kind: UserEventKind::KeyDown { escape },
            tag: 0,
            t,
        }
    }

    #[test]
    fn escape_twice_within_a_second_kills() {
        let mut a = InputArbiter::new();
        assert_eq!(a.observe(key(true, 0.0), false), Decision::Ignore);
        assert_eq!(a.observe(key(true, 1.5), false), Decision::Ignore);
        assert_eq!(a.observe(key(true, 2.2), true), Decision::KillAll);
        assert!(a.kill.stopped());
    }

    #[test]
    fn how_far_the_mouse_moves_is_the_users_choice() {
        assert!(taken_over((0, 0), (0, 8), TAKEOVER_PX));
        assert!(!taken_over((0, 0), (30, 30), 48) && taken_over((0, 0), (40, 40), 48));
    }

    #[test]
    fn agent_input_is_ignored_and_user_input_interrupts() {
        let mut a = InputArbiter::new();
        let ours = UserEvent {
            kind: UserEventKind::MouseDown,
            tag: EVENT_TAG,
            t: 0.0,
        };
        assert_eq!(a.observe(ours, true), Decision::Ignore);
        assert_eq!(
            a.observe(
                UserEvent {
                    kind: UserEventKind::MouseDown,
                    tag: 0,
                    t: 0.1
                },
                true
            ),
            Decision::Interrupt
        );
        assert_eq!(a.observe(key(false, 0.2), false), Decision::Ignore);
    }

    #[test]
    fn the_mouse_takes_over_after_eight_pixels() {
        let mv = |x, tag, t| UserEvent {
            kind: UserEventKind::MouseMove { x, y: 0 },
            tag,
            t,
        };
        let mut a = InputArbiter::new();
        for i in 0..50 {
            assert_eq!(a.observe(mv(100 + i % 3, 0, i as f64 * 0.01), true), Decision::Ignore);
        }
        for i in 0..20 {
            assert_eq!(a.observe(mv(100 + i, 0, 10.0 + i as f64), true), Decision::Ignore);
        }
        assert_eq!(a.observe(mv(123, 0, 40.0), true), Decision::Ignore);
        assert_eq!(a.observe(mv(127, 0, 40.1), true), Decision::Interrupt);
        assert_eq!(a.observe(mv(900, EVENT_TAG, 41.0), true), Decision::Ignore);
        assert_eq!(a.observe(mv(903, 0, 41.1), true), Decision::Ignore);
        assert_eq!(a.observe(mv(700, 0, 41.2), true), Decision::Interrupt);
        assert_eq!(a.pointer(), Some((700, 0)));
    }

    #[test]
    fn modes_gate_commands() {
        assert!(check_mode(Mode::DryRun, Some(Mode::DryRun), false, false).is_ok());
        assert!(check_mode(Mode::DryRun, Some(Mode::Drive), true, true).is_err());
        assert_eq!(
            check_mode(Mode::Background, None, false, false),
            Err("no_target_app".into())
        );
        assert!(check_mode(Mode::Drive, None, false, true).is_err());
        assert!(check_mode(Mode::Drive, None, true, false).is_ok());
        assert!(
            check_mode(Mode::Guide, None, true, true).is_err(),
            "guide never acts, even bound and consented"
        );
        assert!(check_mode(Mode::Guide, Some(Mode::Guide), true, true).is_err());
        assert_eq!(ConfirmPolicy::default(), ConfirmPolicy::Deny);
    }
}
