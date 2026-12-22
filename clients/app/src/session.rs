use std::sync::{Arc, Mutex};

use opendive_client_core::backend::Backends;
use opendive_client_core::host::{HostBackends, HostConfig};
use opendive_client_core::session::ClientConfig;
use opendive_windows::win::{self, ax, capture, input, monitor, probe};

use crate::settings::Settings;

pub fn config(port: u16, s: &Settings) -> HostConfig {
    let mut client = ClientConfig::new(concat!("opendive-windows/", env!("CARGO_PKG_VERSION")));
    client.drive_consent = s.drive_consent;
    client.mode = s.effective_mode();
    client.confirmations = s.prefs.confirm_risky;
    client.capabilities.push("routines".into());
    if s.prefs.drawing {
        client.capabilities.push("draw".into());
    }
    if s.prefs.drawings_seen() {
        client.capabilities.push("draw.visible".into());
    }
    HostConfig {
        brain_url: if s.prefs.brain_url.is_empty() {
            format!("ws://127.0.0.1:{port}/v1/session")
        } else {
            s.prefs.brain_url.clone()
        },
        client,
    }
}

pub fn backends(excluded: Arc<Mutex<String>>) -> impl FnMut(Option<&str>) -> Result<HostBackends, String> + Send {
    let mut ready = false;
    move |app| {
        if !ready {
            win::init()?;
            ready = true;
        }
        let target = app.map(win::find_target).transpose()?;
        let mut screen = capture::WinCapture::new(target)?;
        let mut hands = input::WinInput::default();
        let names = excluded.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let names = [names, capture::excluded_apps().join(",")].join(",");
        screen.exclude(&names);
        hands.exclude(&names);
        let keys_and_mouse = monitor::Monitor::start()?;
        Ok(HostBackends {
            backends: Backends {
                capture: Box::new(screen),
                ax: Box::new(ax::WinAx::new()?),
                input: Box::new(hands),
                probe: Box::new(probe::WinProbe),
            },
            target,
            user_events: Box::new(move || keys_and_mouse.drain()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendive_client_core::protocol::Mode;

    #[test]
    fn drive_needs_consent_even_when_it_was_saved() {
        let mut s = Settings {
            mode: Mode::Drive,
            ..Default::default()
        };
        assert_eq!(config(1, &s).client.mode, Mode::Background);
        s.drive_consent = true;
        let c = config(1, &s);
        assert_eq!((c.client.mode, c.client.drive_consent), (Mode::Drive, true));
        assert_eq!(c.client.platform.as_deref(), Some("windows"));
    }

    #[test]
    fn the_model_is_told_it_sees_its_drawings_only_when_it_does() {
        let mut s = Settings::default();
        let seen = |s: &Settings| config(1, s).client.capabilities.iter().any(|c| c == "draw.visible");
        assert!(!seen(&s));
        s.prefs.draw_visible = true;
        assert!(seen(&s));
        s.prefs.drawing = false;
        assert!(!seen(&s));
    }

    #[test]
    fn risky_actions_are_asked_about_unless_turned_off() {
        let mut s = Settings::default();
        assert!(config(1, &s).client.confirmations);
        s.prefs.confirm_risky = false;
        assert!(!config(1, &s).client.confirmations);
    }
}
