use crate::plan::PlannedEvent;
use crate::privacy::{AxNode, CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use crate::protocol::brain::AxFocus;
use crate::protocol::{AxElement, DisplayInfo, Mode};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct Frame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub owner: Option<TargetBinding>,
}

pub trait Capture {
    fn displays(&self) -> Vec<DisplayInfo>;
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]>;
    fn windows(&self) -> Vec<WindowInfo>;
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String>;
    fn excluded(&self, _pid: u32) -> bool {
        false
    }
    /// Called while nothing is happening: let go of anything held open between grabs.
    fn idle(&mut self) {}
}

pub const NEEDS_INPUT: &str = "needs_input";

#[derive(Debug, Clone, PartialEq)]
pub enum AxAction {
    Press,
    Focus,
    Insert(String),
}

pub trait Accessibility {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String>;
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String>;
    fn foreground(&mut self) -> Option<TargetBinding> {
        None
    }
    fn focused(&mut self, _target: TargetBinding) -> Option<AxFocus> {
        None
    }
    fn read_value(&mut self, _target: TargetBinding, _element: &AxElement) -> Option<String> {
        None
    }
}

pub trait Input {
    fn name(&self) -> &'static str;
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String>;
    fn start_line(&mut self, _moves_quiet_until: Option<Instant>) {}
    fn note_frame(&mut self, _seq: u32) {}
    fn check_front(&mut self, _seq: u32) -> Result<(), String> {
        Ok(())
    }
    fn locate(&mut self, _seq: u32, x: f64, y: f64) -> Result<(f64, f64), String> {
        Ok((x, y))
    }
    fn bring_to_front(&mut self, _target: TargetBinding) -> Result<(), String> {
        Err("off_target_window".into())
    }
    fn open(&mut self, _name: &str) -> Result<Option<u32>, String> {
        Err("bad_command: this client cannot open apps or folders yet".into())
    }
    fn held(&self) -> Vec<String> {
        Vec::new()
    }
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_all()
    }
}

pub struct Backends {
    pub capture: Box<dyn Capture>,
    pub ax: Box<dyn Accessibility>,
    pub input: Box<dyn Input>,
    pub probe: Box<dyn ProcessProbe>,
}
