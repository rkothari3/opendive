use opendive_client_core::safety::{Decision, InputArbiter, UserEvent, UserEventKind};

pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_SYSKEYUP: u32 = 0x0105;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_MBUTTONDOWN: u32 = 0x0207;
pub const WM_MBUTTONUP: u32 = 0x0208;
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_XBUTTONDOWN: u32 = 0x020B;
pub const WM_XBUTTONUP: u32 = 0x020C;
pub const WM_MOUSEHWHEEL: u32 = 0x020E;
pub const VK_ESCAPE: u32 = 0x1B;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pumped {
    Message,
    Quit,
    Failed,
}

pub fn pumped(get_message: i32) -> Pumped {
    match get_message {
        0 => Pumped::Quit,
        -1 => Pumped::Failed,
        _ => Pumped::Message,
    }
}

pub fn takeover(arbiter: &mut InputArbiter, e: UserEvent, moves_quiet: bool) -> Decision {
    match arbiter.observe(e, true) {
        Decision::Interrupt if moves_quiet && matches!(e.kind, UserEventKind::MouseMove { .. }) => Decision::Ignore,
        d => d,
    }
}

pub fn hooks_lost(t: f64) -> [UserEvent; 2] {
    let esc = |t| UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    };
    [esc(t), esc(t + 0.01)]
}

pub fn keyboard(wparam: u32, vk: u32, extra: usize, t: f64) -> Option<UserEvent> {
    let kind = match wparam {
        WM_KEYDOWN | WM_SYSKEYDOWN => UserEventKind::KeyDown {
            escape: vk == VK_ESCAPE,
        },
        WM_KEYUP | WM_SYSKEYUP => UserEventKind::KeyUp,
        _ => return None,
    };
    Some(UserEvent {
        kind,
        tag: extra as i64,
        t,
    })
}

pub fn mouse(wparam: u32, (x, y): (i32, i32), extra: usize, t: f64) -> Option<UserEvent> {
    let kind = match wparam {
        WM_MOUSEMOVE => UserEventKind::MouseMove { x, y },
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => UserEventKind::MouseDown,
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => UserEventKind::MouseUp,
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => UserEventKind::Scroll,
        _ => return None,
    };
    Some(UserEvent {
        kind,
        tag: extra as i64,
        t,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::EXTRA_INFO;

    #[test]
    fn user_escape_twice_kills_and_agent_input_is_ignored() {
        let mut a = InputArbiter::new();
        let esc = |t| keyboard(WM_KEYDOWN, VK_ESCAPE, 0, t).unwrap();
        assert_eq!(a.observe(esc(0.0), true), Decision::Interrupt);
        assert_eq!(a.observe(esc(0.4), true), Decision::KillAll);
        let mut a = InputArbiter::new();
        let ours = |t| keyboard(WM_KEYDOWN, VK_ESCAPE, EXTRA_INFO, t).unwrap();
        assert_eq!(a.observe(ours(0.0), true), Decision::Ignore);
        assert_eq!(a.observe(ours(0.1), true), Decision::Ignore);
        assert!(!a.kill.stopped());
    }

    #[test]
    fn what_stops_a_line_being_sent() {
        let mut a = InputArbiter::new();
        let moved = |x, extra, t| mouse(WM_MOUSEMOVE, (x, 0), extra, t).unwrap();
        assert_eq!(takeover(&mut a, moved(0, EXTRA_INFO, 0.0), false), Decision::Ignore);
        assert_eq!(
            takeover(&mut a, moved(50, 0, 0.1), true),
            Decision::Ignore,
            "just confirmed"
        );
        assert_eq!(takeover(&mut a, moved(90, 0, 0.2), false), Decision::Interrupt);
        let key = keyboard(WM_KEYDOWN, 0x41, 0, 1.0).unwrap();
        assert_eq!(takeover(&mut a, key, true), Decision::Interrupt, "keys count at once");
        let esc = |t| keyboard(WM_KEYDOWN, VK_ESCAPE, 0, t).unwrap();
        takeover(&mut a, esc(2.0), false);
        assert_eq!(takeover(&mut a, esc(2.2), false), Decision::KillAll);
    }

    #[test]
    fn a_failed_message_loop_stops_instead_of_spinning() {
        assert_eq!(pumped(1), Pumped::Message);
        assert_eq!(pumped(0), Pumped::Quit);
        assert_eq!(pumped(-1), Pumped::Failed, "-1 is an error, not a message");
        let mut a = InputArbiter::new();
        let d: Vec<Decision> = hooks_lost(5.0).into_iter().map(|e| a.observe(e, false)).collect();
        assert_eq!(d.last(), Some(&Decision::KillAll), "losing the hooks stops the session");
    }

    #[test]
    fn user_clicks_take_over_and_unknown_messages_are_skipped() {
        let mut a = InputArbiter::new();
        assert_eq!(
            a.observe(mouse(WM_LBUTTONDOWN, (0, 0), 0, 1.0).unwrap(), true),
            Decision::Interrupt
        );
        assert_eq!(
            a.observe(mouse(WM_LBUTTONDOWN, (0, 0), EXTRA_INFO, 1.1).unwrap(), true),
            Decision::Ignore
        );
        assert_eq!(
            keyboard(WM_SYSKEYDOWN, 0x12, 0, 0.0).unwrap().kind,
            UserEventKind::KeyDown { escape: false }
        );
        assert_eq!(
            mouse(WM_MOUSEHWHEEL, (0, 0), 0, 0.0).unwrap().kind,
            UserEventKind::Scroll
        );
        assert_eq!(
            mouse(WM_MOUSEMOVE, (-5, 7), 0, 0.0).unwrap().kind,
            UserEventKind::MouseMove { x: -5, y: 7 }
        );
        assert!(mouse(0x0999, (0, 0), 0, 0.0).is_none());
        assert!(keyboard(0x0999, VK_ESCAPE, 0, 0.0).is_none());
    }
}
