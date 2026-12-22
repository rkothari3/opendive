pub mod ax;
pub mod capture;
pub mod input;
pub mod jpeg;
pub mod monitor;
pub mod open;
pub mod probe;

use opendive_client_core::backend::Backends;
use opendive_client_core::privacy::TargetBinding;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

use crate::winlist;

pub fn init() -> Result<(), String> {
    // SAFETY: process-wide settings, called before any window or COM object.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() {
            return Err(format!("COM: {}", windows::core::Error::from(hr)));
        }
    }
    Ok(())
}

pub fn find_target(name: &str) -> Result<TargetBinding, String> {
    let target = winlist::find_target(&probe::windows(), name, &probe::image_path)?;
    if probe::needs_admin(target.pid) {
        eprintln!(
            "{name} runs as administrator, so OpenDive can see it but can't control it. To control it, run OpenDive as administrator."
        );
    }
    Ok(target)
}

pub fn backends(target: Option<TargetBinding>) -> Result<Backends, String> {
    Ok(Backends {
        capture: Box::new(capture::WinCapture::new(target)?),
        ax: Box::new(ax::WinAx::new()?),
        input: Box::new(input::WinInput::default()),
        probe: Box::new(probe::WinProbe),
    })
}
