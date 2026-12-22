use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::backend::{Accessibility, AxAction, Backends, Capture, Frame, Input, NEEDS_INPUT};
use crate::plan::{Held, PlannedEvent};
use crate::privacy::{AxNode, CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use crate::protocol::brain::AxFocus;
use crate::protocol::{AxElement, DisplayInfo, Mode};

pub const FIXTURE_JPEG: &[u8] = include_bytes!("../fixtures/frame.jpg");
pub const FIXTURE_SIZE: [u32; 2] = [1280, 800];

pub struct FakeCapture {
    pub display: DisplayInfo,
    pub windows: Vec<WindowInfo>,
    pub owner: Option<TargetBinding>,
    pub grabs: Rc<RefCell<u32>>,
    pub excluded: Rc<RefCell<Vec<u32>>>,
}

impl FakeCapture {
    pub fn new() -> Self {
        FakeCapture {
            display: DisplayInfo {
                id: 1,
                width_pt: 1280.0,
                height_pt: 800.0,
                scale: 1.0,
                origin: [0.0, 0.0],
            },
            windows: Vec::new(),
            owner: None,
            grabs: Rc::new(RefCell::new(0)),
            excluded: Rc::default(),
        }
    }
}

impl Default for FakeCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl Capture for FakeCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        vec![self.display.clone()]
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        (display == self.display.id).then_some([
            self.display.origin[0],
            self.display.origin[1],
            self.display.width_pt,
            self.display.height_pt,
        ])
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.windows.clone()
    }
    fn excluded(&self, pid: u32) -> bool {
        self.excluded.borrow().contains(&pid)
    }
    fn grab(&mut self, _display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        *self.grabs.borrow_mut() += 1;
        let owner = if plan.keep.is_some() { self.owner } else { None };
        Ok(Frame {
            jpeg: FIXTURE_JPEG.to_vec(),
            width: FIXTURE_SIZE[0],
            height: FIXTURE_SIZE[1],
            owner,
        })
    }
}

#[derive(Default)]
pub struct FakeAccessibility {
    pub tree: Rc<RefCell<Vec<AxNode>>>,
    pub acted: Rc<RefCell<Vec<(String, AxAction)>>>,
    pub reads: Rc<RefCell<Vec<TargetBinding>>>,
    pub front: Rc<RefCell<Option<TargetBinding>>>,
    pub focus: Rc<RefCell<Option<AxFocus>>>,
    pub needs_input: Rc<RefCell<bool>>,
    pub value: Rc<RefCell<Option<String>>>,
}

impl Accessibility for FakeAccessibility {
    fn tree(&mut self, target: TargetBinding, _region: [f64; 4], _frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.reads.borrow_mut().push(target);
        Ok(self.tree.borrow().clone())
    }
    fn act(&mut self, _target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        if *self.needs_input.borrow() {
            return Err(NEEDS_INPUT.into());
        }
        let name = element.title.clone().or(element.label.clone()).unwrap_or_default();
        self.acted.borrow_mut().push((name, action.clone()));
        Ok(match action {
            AxAction::Press => "ax-press",
            AxAction::Focus => "ax-focus",
            AxAction::Insert(_) => "ax-insert",
        })
    }
    fn foreground(&mut self) -> Option<TargetBinding> {
        *self.front.borrow()
    }
    fn focused(&mut self, _target: TargetBinding) -> Option<AxFocus> {
        self.focus.borrow().clone()
    }
    fn read_value(&mut self, _target: TargetBinding, _element: &AxElement) -> Option<String> {
        self.value.borrow().clone()
    }
}

#[derive(Default)]
pub struct FakeInput {
    pub posted: Rc<RefCell<Vec<(Mode, PlannedEvent)>>>,
    pub held: Rc<RefCell<Held>>,
    pub released: Rc<RefCell<Vec<Vec<String>>>>,
    pub fail_after: Rc<RefCell<Option<usize>>>,
    pub noted: Rc<RefCell<Vec<u32>>>,
    pub moved: Rc<RefCell<Option<(f64, f64)>>>,
    pub opened: Rc<RefCell<Vec<String>>>,
    pub raised: Rc<RefCell<Vec<TargetBinding>>>,
    pub covered: Rc<RefCell<bool>>,
    pub front: Rc<RefCell<Option<TargetBinding>>>,
}

impl Input for FakeInput {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        assert!(
            !mode.posts_nothing(),
            "dry-run and guide must never reach an input backend"
        );
        let cut = self.fail_after.borrow_mut().take();
        for e in events.iter().take(cut.unwrap_or(usize::MAX)) {
            self.posted.borrow_mut().push((mode, e.clone()));
            self.held.borrow_mut().apply(e);
        }
        if cut.is_some_and(|n| n < events.len()) {
            self.release_all()?;
            return Err("input: blocked part way (fake)".into());
        }
        Ok(if mode == Mode::Background && target.is_some() {
            "pid-events"
        } else {
            "hid-events"
        })
    }
    fn note_frame(&mut self, seq: u32) {
        self.noted.borrow_mut().push(seq);
    }
    fn check_front(&mut self, _seq: u32) -> Result<(), String> {
        if *self.covered.borrow() {
            return Err("stale_target: another app came to the front".into());
        }
        Ok(())
    }
    fn locate(&mut self, _seq: u32, x: f64, y: f64) -> Result<(f64, f64), String> {
        let (dx, dy) = (*self.moved.borrow()).ok_or("stale_target")?;
        Ok((x + dx, y + dy))
    }
    fn bring_to_front(&mut self, target: TargetBinding) -> Result<(), String> {
        self.raised.borrow_mut().push(target);
        *self.front.borrow_mut() = Some(target);
        Ok(())
    }
    fn open(&mut self, name: &str) -> Result<Option<u32>, String> {
        self.opened.borrow_mut().push(name.into());
        Ok(None)
    }
    fn held(&self) -> Vec<String> {
        self.held.borrow().names()
    }
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        let ups = self.held.borrow().release_events();
        self.release_with(ups)
    }
    fn let_go(&mut self) -> Result<Vec<String>, String> {
        let ups = self.held.borrow().let_go_events();
        self.release_with(ups)
    }
}

impl FakeInput {
    fn release_with(&mut self, ups: Vec<PlannedEvent>) -> Result<Vec<String>, String> {
        let names = self.held.borrow().names();
        let mode = self.posted.borrow().last().map(|(m, _)| *m).unwrap_or(Mode::Drive);
        self.posted.borrow_mut().extend(ups.into_iter().map(|e| (mode, e)));
        self.held.borrow_mut().clear();
        self.released.borrow_mut().push(names.clone());
        Ok(names)
    }
}

#[derive(Default, Clone)]
pub struct FakeProbe {
    pub alive: Rc<RefCell<HashMap<u32, u64>>>,
}

impl ProcessProbe for FakeProbe {
    fn start_time(&self, pid: u32) -> Option<u64> {
        self.alive.borrow().get(&pid).copied()
    }
    fn name(&self, pid: u32) -> Option<String> {
        self.start_time(pid).map(|_| format!("app{pid}"))
    }
}

pub struct FakeHandles {
    pub grabs: Rc<RefCell<u32>>,
    pub tree: Rc<RefCell<Vec<AxNode>>>,
    pub acted: Rc<RefCell<Vec<(String, AxAction)>>>,
    pub ax_reads: Rc<RefCell<Vec<TargetBinding>>>,
    pub posted: Rc<RefCell<Vec<(Mode, PlannedEvent)>>>,
    pub held: Rc<RefCell<Held>>,
    pub released: Rc<RefCell<Vec<Vec<String>>>>,
    pub fail_after: Rc<RefCell<Option<usize>>>,
    pub alive: Rc<RefCell<HashMap<u32, u64>>>,
    pub excluded: Rc<RefCell<Vec<u32>>>,
    pub front: Rc<RefCell<Option<TargetBinding>>>,
    pub focus: Rc<RefCell<Option<AxFocus>>>,
    pub needs_input: Rc<RefCell<bool>>,
    pub value: Rc<RefCell<Option<String>>>,
    pub noted: Rc<RefCell<Vec<u32>>>,
    pub moved: Rc<RefCell<Option<(f64, f64)>>>,
    pub opened: Rc<RefCell<Vec<String>>>,
    pub raised: Rc<RefCell<Vec<TargetBinding>>>,
    pub covered: Rc<RefCell<bool>>,
}

pub fn backends(target: Option<TargetBinding>) -> (Backends, FakeHandles) {
    let mut capture = FakeCapture::new();
    let probe = FakeProbe::default();
    if let Some(t) = target {
        capture.owner = Some(t);
        capture.windows.push(WindowInfo {
            owner: t,
            rect: [100.0, 100.0, 800.0, 500.0],
            on_screen: true,
        });
        probe.alive.borrow_mut().insert(t.pid, t.start_time);
    }
    let ax = FakeAccessibility::default();
    let input = FakeInput {
        front: ax.front.clone(),
        moved: Rc::new(RefCell::new(Some((0.0, 0.0)))),
        ..Default::default()
    };
    let handles = FakeHandles {
        grabs: capture.grabs.clone(),
        tree: ax.tree.clone(),
        acted: ax.acted.clone(),
        ax_reads: ax.reads.clone(),
        posted: input.posted.clone(),
        held: input.held.clone(),
        released: input.released.clone(),
        fail_after: input.fail_after.clone(),
        alive: probe.alive.clone(),
        excluded: capture.excluded.clone(),
        focus: ax.focus.clone(),
        front: ax.front.clone(),
        needs_input: ax.needs_input.clone(),
        value: ax.value.clone(),
        noted: input.noted.clone(),
        moved: input.moved.clone(),
        opened: input.opened.clone(),
        raised: input.raised.clone(),
        covered: input.covered.clone(),
    };
    (
        Backends {
            capture: Box::new(capture),
            ax: Box::new(ax),
            input: Box::new(input),
            probe: Box::new(probe),
        },
        handles,
    )
}
