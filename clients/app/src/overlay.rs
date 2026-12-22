use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::geometry::{self, Monitor};
use crate::sys;
use opendive_client_core::host::{ConnectionState, ScreenRect, UiEvent};

const CONFIRM: (f64, f64) = (360.0, 112.0);

#[derive(Default)]
pub struct Overlays {
    built: Mutex<Vec<Monitor>>,
    visible: AtomicBool,
}

pub fn monitors(app: &AppHandle) -> Vec<Monitor> {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| Monitor {
            x: m.position().x,
            y: m.position().y,
            w: m.size().width as i32,
            h: m.size().height as i32,
            scale: m.scale_factor(),
        })
        .collect()
}

fn floating<'a>(app: &'a AppHandle, label: &str, page: &str) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
        .title("OpenDive")
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .focusable(false)
        .content_protected(!opendive_windows::shown_in_recordings())
        .visible(false)
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let state = app.state::<Overlays>();
    let mut built = state.built.lock().unwrap_or_else(|e| e.into_inner());
    let now = monitors(app);
    if app.get_webview_window("confirm").is_none() {
        floating(app, "confirm", "confirm.html")
            .inner_size(CONFIRM.0, CONFIRM.1)
            .build()?;
    }
    let rebuild = *built != now;
    if rebuild {
        for i in 0..built.len() {
            for kind in ["overlay", "ink"] {
                if let Some(w) = app.get_webview_window(&format!("{kind}-{i}")) {
                    w.destroy()?;
                }
            }
        }
        built.clear();
    }
    let seen = crate::shell::prefs(app).drawings_seen();
    for (i, m) in now.iter().enumerate() {
        for (kind, wanted, hidden_from_captures) in [("overlay", true, true), ("ink", seen, false)] {
            let label = format!("{kind}-{i}");
            let has = (!rebuild).then(|| app.get_webview_window(&label)).flatten();
            if let Some(w) = &has
                && !wanted
            {
                w.destroy()?;
            }
            if !wanted || has.is_some() {
                continue;
            }
            let w = floating(app, &label, "overlay.html")
                .content_protected(hidden_from_captures && !opendive_windows::shown_in_recordings())
                .build()?;
            for _ in 0..2 {
                w.set_position(PhysicalPosition::new(m.x, m.y))?;
                w.set_size(PhysicalSize::new(m.w as u32, m.h as u32))?;
            }
            w.set_ignore_cursor_events(true)?;
            if state.visible.load(Ordering::SeqCst) {
                show_window(&w, true);
            }
        }
    }
    *built = now;
    Ok(())
}

pub fn work_area(m: &tauri::Monitor) -> [i32; 4] {
    let area = m.work_area();
    [
        area.position.x,
        area.position.y,
        area.size.width as i32,
        area.size.height as i32,
    ]
}

pub fn show_window(w: &WebviewWindow, never_activate: bool) {
    if let Ok(h) = w.hwnd() {
        sys::show_inactive(h, never_activate);
    }
}

pub fn hide_window(w: &WebviewWindow) {
    if let Ok(h) = w.hwnd() {
        sys::hide(h);
    }
}

pub fn set_visible(app: &AppHandle, visible: bool) {
    let state = app.state::<Overlays>();
    if state.visible.swap(visible, Ordering::SeqCst) == visible {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        if visible {
            let _ = build(&app);
        } else {
            std::thread::sleep(Duration::from_millis(250));
        }
        let state = app.state::<Overlays>();
        let shown = state.visible.load(Ordering::SeqCst);
        for (label, w) in app.webview_windows() {
            if label.starts_with("overlay-") || label.starts_with("ink-") {
                if shown {
                    show_window(&w, true);
                } else {
                    hide_window(&w);
                }
            }
        }
    });
}

fn localize(event: &Value, m: &Monitor) -> Value {
    let mut out = event.clone();
    if let Ok(rect) = serde_json::from_value::<ScreenRect>(event["rect"].clone()) {
        out["rect"] = json!(geometry::to_overlay(rect, m));
    }
    if let Ok(points) = serde_json::from_value::<Vec<[f64; 2]>>(event["points"].clone()) {
        let local: Vec<_> = points.iter().map(|p| geometry::point_to_overlay(*p, m)).collect();
        out["points"] = json!(local);
    }
    out
}

pub fn send(app: &AppHandle, event: &UiEvent) {
    let Ok(value) = serde_json::to_value(event) else {
        return;
    };
    let monitors = app
        .state::<Overlays>()
        .built
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    for (i, m) in monitors.iter().enumerate() {
        for kind in ["overlay", "ink"] {
            let _ = app.emit_to(format!("{kind}-{i}"), "overlay", localize(&value, m));
        }
    }
    match event {
        UiEvent::Confirm { rect, .. } => show_confirm(app, *rect),
        _ if ends_confirm(event) => hide_confirm(app),
        _ => {}
    }
}

fn ends_confirm(event: &UiEvent) -> bool {
    match event {
        UiEvent::ConfirmClosed { .. } | UiEvent::Stopped { .. } | UiEvent::Error { .. } => true,
        UiEvent::Connection { state, .. } => *state != ConnectionState::Ready,
        _ => false,
    }
}

fn show_confirm(app: &AppHandle, rect: Option<ScreenRect>) {
    let Some(w) = app.get_webview_window("confirm") else {
        return;
    };
    let at = rect.map(|[x, y, w, h]| (f64::from(x + w / 2), f64::from(y + h / 2)));
    let monitor = at
        .and_then(|(x, y)| app.monitor_from_point(x, y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    if let Some(m) = monitor {
        let work = work_area(&m);
        let px = |v: f64| (v * m.scale_factor()).round() as i32;
        let size = (px(CONFIRM.0), px(CONFIRM.1));
        let target = rect.unwrap_or([work[0], work[1] + work[3], work[2], 0]);
        let (x, y) = geometry::place_clear(target, work, size);
        let _ = w.set_position(PhysicalPosition::new(x, y));
        let _ = w.set_size(PhysicalSize::new(size.0 as u32, size.1 as u32));
    }
    show_window(&w, true);
}

pub fn hide_confirm(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("confirm") {
        hide_window(&w);
    }
}

pub fn follow_cursor(app: AppHandle, wanted: impl Fn() -> bool + Send + 'static) {
    std::thread::spawn(move || {
        let mut last = None;
        let mut on = None;
        loop {
            let state = app.state::<Overlays>();
            if !state.visible.load(Ordering::SeqCst) || !wanted() {
                last = None;
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            std::thread::sleep(Duration::from_millis(33));
            let at = sys::cursor();
            if at == last {
                continue;
            }
            last = at;
            let Some((x, y)) = at else { continue };
            let monitors = state.built.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let here = monitors
                .iter()
                .position(|m| (m.x..m.x + m.w).contains(&x) && (m.y..m.y + m.h).contains(&y));
            if on != here {
                if let Some(old) = on {
                    let _ = app.emit_to(format!("overlay-{old}"), "cursor", Value::Null);
                }
                on = here;
            }
            if let Some(i) = here {
                let at = geometry::point_to_overlay([f64::from(x), f64::from(y)], &monitors[i]);
                let _ = app.emit_to(format!("overlay-{i}"), "cursor", at);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_overlay_gets_its_own_coordinates() {
        let m = Monitor {
            x: 1920,
            y: 0,
            w: 2880,
            h: 1800,
            scale: 1.5,
        };
        let step = json!({"type": "step", "id": "1", "rect": [2070, 300, 60, 30]});
        assert_eq!(
            localize(&step, &m)["rect"],
            json!({"x": 100.0, "y": 200.0, "w": 40.0, "h": 20.0})
        );
        let elsewhere = json!({"type": "step", "id": "1", "rect": [10, 10, 60, 30]});
        assert_eq!(localize(&elsewhere, &m)["rect"], Value::Null);
        let ink = json!({"type": "ink", "points": [[2070.0, 300.0]]});
        assert_eq!(localize(&ink, &m)["points"], json!([[100.0, 200.0]]));
        let plain = json!({"type": "label", "text": "Thinking"});
        assert_eq!(localize(&plain, &m), plain);
    }

    #[test]
    fn a_question_nobody_can_answer_closes() {
        let link = |state| UiEvent::Connection { state, detail: None };
        assert!(ends_confirm(&link(ConnectionState::Lost)));
        assert!(ends_confirm(&link(ConnectionState::Connecting)));
        assert!(!ends_confirm(&link(ConnectionState::Ready)));
    }
}
