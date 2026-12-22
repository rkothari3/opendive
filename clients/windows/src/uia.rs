use std::collections::HashMap;

use opendive_client_core::backend::{AxAction, NEEDS_INPUT};
use opendive_client_core::privacy::{AxNode, TargetBinding};
use opendive_client_core::protocol::AxElement;

pub mod control {
    pub const BUTTON: i32 = 50000;
    pub const CHECK_BOX: i32 = 50002;
    pub const COMBO_BOX: i32 = 50003;
    pub const EDIT: i32 = 50004;
    pub const HYPERLINK: i32 = 50005;
    pub const IMAGE: i32 = 50006;
    pub const LIST_ITEM: i32 = 50007;
    pub const MENU_ITEM: i32 = 50011;
    pub const RADIO_BUTTON: i32 = 50013;
    pub const SLIDER: i32 = 50015;
    pub const SPINNER: i32 = 50016;
    pub const TAB_ITEM: i32 = 50019;
    pub const TEXT: i32 = 50020;
    pub const TREE_ITEM: i32 = 50024;
    pub const DATA_ITEM: i32 = 50029;
    pub const DOCUMENT: i32 = 50030;
    pub const SPLIT_BUTTON: i32 = 50031;
    pub const WINDOW: i32 = 50032;
}

pub fn role(control_type: i32) -> &'static str {
    use control::*;
    match control_type {
        BUTTON | SPLIT_BUTTON => "button",
        EDIT => "field",
        DOCUMENT => "document",
        HYPERLINK => "link",
        TAB_ITEM => "tab",
        MENU_ITEM => "menuitem",
        DATA_ITEM => "cell",
        LIST_ITEM | TREE_ITEM => "row",
        CHECK_BOX => "checkbox",
        RADIO_BUTTON => "radio",
        COMBO_BOX => "combobox",
        SLIDER | SPINNER => "slider",
        TEXT => "text",
        IMAGE => "image",
        WINDOW => "window",
        _ => "group",
    }
}

pub mod property {
    pub const BOUNDING_RECTANGLE: i32 = 30001;
    pub const PROCESS_ID: i32 = 30002;
    pub const CONTROL_TYPE: i32 = 30003;
    pub const NAME: i32 = 30005;
    pub const IS_ENABLED: i32 = 30010;
    pub const AUTOMATION_ID: i32 = 30011;
    pub const HELP_TEXT: i32 = 30013;
    pub const IS_PASSWORD: i32 = 30019;
    pub const IS_OFFSCREEN: i32 = 30022;

    pub const CACHED: [i32; 9] = [
        BOUNDING_RECTANGLE,
        PROCESS_ID,
        CONTROL_TYPE,
        NAME,
        IS_ENABLED,
        AUTOMATION_ID,
        HELP_TEXT,
        IS_PASSWORD,
        IS_OFFSCREEN,
    ];
}

pub const MAX_VALUE_CHARS: usize = 200;

pub fn reads_value(control_type: i32, is_password: bool, under_password: bool) -> bool {
    !is_password && !under_password && matches!(control_type, control::EDIT | control::COMBO_BOX | control::DATA_ITEM)
}

pub fn clip_value(v: &str) -> String {
    v.chars().take(MAX_VALUE_CHARS).collect()
}

pub fn is_leaf(control_type: i32) -> bool {
    use control::*;
    matches!(
        control_type,
        BUTTON | CHECK_BOX | RADIO_BUTTON | EDIT | TEXT | IMAGE | HYPERLINK
    )
}

pub const GRID_MARGIN: i32 = 3;

pub fn keep_cells(cells: &[(Option<(i32, i32)>, bool)]) -> Vec<bool> {
    let start = cells
        .iter()
        .filter_map(|(at, _)| *at)
        .fold((i32::MAX, i32::MAX), |(r, c), (a, b)| (r.min(a), c.min(b)));
    let (rows, cols) = cells
        .iter()
        .filter(|(_, filled)| *filled)
        .filter_map(|(at, _)| *at)
        .fold(start, |(r, c), (a, b)| (r.max(a), c.max(b)));
    cells
        .iter()
        .map(|(at, filled)| match at {
            Some((r, c)) if !filled => *r <= rows + GRID_MARGIN && *c <= cols + GRID_MARGIN,
            _ => true,
        })
        .collect()
}

pub fn is_dialog(modal: bool, class: &str) -> bool {
    modal || matches!(class, "#32770" | "ContentDialog" | "Popup")
}

pub fn modal_only(roots: Vec<UiaElement>) -> Vec<UiaElement> {
    fn find(e: &UiaElement, out: &mut Vec<UiaElement>) {
        let before = out.len();
        for c in &e.children {
            find(c, out);
        }
        if out.len() == before && e.modal && e.is_enabled {
            out.push(e.clone());
        }
    }
    let mut dialogs = Vec::new();
    for r in &roots {
        find(r, &mut dialogs);
    }
    if dialogs.is_empty() { roots } else { dialogs }
}

pub fn descends_from(mut pid: u32, ancestor: u32, parents: &HashMap<u32, u32>) -> bool {
    for _ in 0..8 {
        match parents.get(&pid) {
            Some(&p) if p == ancestor => return true,
            Some(&p) => pid = p,
            None => return false,
        }
    }
    false
}

pub fn applied(before: &str, wanted: &str, now: &str) -> bool {
    now == wanted || now != before
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Patterns {
    pub invoke: bool,
    pub toggle: bool,
    pub selection_item: bool,
    pub expand_collapse: bool,
    pub value: bool,
    pub default_action: bool,
}

#[derive(Debug, Clone, Default)]
pub struct UiaElement {
    pub handle: usize,
    pub patterns: Patterns,
    pub control_type: i32,
    pub name: String,
    pub automation_id: String,
    pub help_text: String,
    pub value: Option<String>,
    pub is_enabled: bool,
    pub is_password: bool,
    pub process_id: u32,
    pub rect: [i64; 4],
    pub runtime: u32,
    pub cell: Option<(i32, i32)>,
    pub modal: bool,
    pub dialog: bool,
    pub in_combo: bool,
    pub children: Vec<UiaElement>,
}

fn non_empty(s: &str) -> Option<String> {
    (!s.trim().is_empty()).then(|| s.to_string())
}

fn stable_id(e: &UiaElement) -> Option<String> {
    if let Some((r, c)) = e.cell {
        return Some(format!("r{r}c{c}"));
    }
    match (non_empty(&e.automation_id), e.runtime) {
        (id, 0) => id,
        (id, h) => Some(format!("{}#{h:08x}", id.unwrap_or_default())),
    }
}

pub fn to_ax(e: &UiaElement, start_time: &dyn Fn(u32) -> Option<u64>) -> AxNode {
    AxNode {
        role: role(e.control_type).to_string(),
        title: non_empty(&e.name),
        label: non_empty(&e.help_text),
        placeholder: None,
        id: stable_id(e),
        value: if e.is_password { None } else { e.value.clone() },
        enabled: e.is_enabled,
        secure: e.is_password,
        dialog: e.dialog,
        owner: start_time(e.process_id).map(|start_time| TargetBinding {
            pid: e.process_id,
            start_time,
        }),
        rect: e.rect,
        children: if e.is_password {
            Vec::new()
        } else {
            e.children.iter().map(|c| to_ax(c, start_time)).collect()
        },
    }
}

pub fn password_rects(e: &UiaElement, out: &mut Vec<[f64; 4]>) {
    if e.is_password {
        out.push(e.rect.map(|v| v as f64));
    }
    for c in &e.children {
        password_rects(c, out);
    }
}

pub fn frame_rect(screen: [f64; 4], region: [f64; 4], frame: [u32; 2]) -> [i64; 4] {
    let sx = frame[0] as f64 / region[2];
    let sy = frame[1] as f64 / region[3];
    [
        ((screen[0] - region[0]) * sx).round() as i64,
        ((screen[1] - region[1]) * sy).round() as i64,
        (screen[2] * sx).round() as i64,
        (screen[3] * sy).round() as i64,
    ]
}

pub fn locate<'a>(
    roots: &'a [UiaElement],
    el: &AxElement,
    start_time: &dyn Fn(u32) -> Option<u64>,
    target: TargetBinding,
) -> Option<&'a UiaElement> {
    fn walk<'a>(
        e: &'a UiaElement,
        el: &AxElement,
        start_time: &dyn Fn(u32) -> Option<u64>,
        target: TargetBinding,
    ) -> Option<&'a UiaElement> {
        if e.is_password || start_time(e.process_id) != Some(target.start_time) || e.process_id != target.pid {
            return None;
        }
        let n = to_ax(
            &UiaElement {
                children: Vec::new(),
                ..e.clone()
            },
            start_time,
        );
        let close = |a: i64, b: i64| (a - b).abs() <= 1;
        if n.role == el.role
            && (n.title.as_ref(), n.label.as_ref(), n.id.as_ref())
                == (el.title.as_ref(), el.label.as_ref(), el.id.as_ref())
            && close(n.rect[0], el.x)
            && close(n.rect[1], el.y)
            && close(n.rect[2], el.w)
            && close(n.rect[3], el.h)
        {
            return Some(e);
        }
        e.children.iter().find_map(|c| walk(c, el, start_time, target))
    }
    roots.iter().find_map(|r| walk(r, el, start_time, target))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiaAct {
    Invoke,
    Toggle,
    Select,
    Expand,
    DefaultAction,
    Focus,
    /// Focus a list row and select it, without opening it (a file in Explorer).
    FocusSelect,
    SetValue(String),
}

impl UiaAct {
    pub fn via(&self) -> &'static str {
        match self {
            UiaAct::Invoke | UiaAct::Toggle | UiaAct::Select | UiaAct::Expand | UiaAct::DefaultAction => "ax-press",
            UiaAct::Focus | UiaAct::FocusSelect => "ax-focus",
            UiaAct::SetValue(_) => "ax-value",
        }
    }
}

pub fn plan_act(e: &UiaElement, action: &AxAction, current: Option<&str>) -> Result<UiaAct, String> {
    if e.is_password {
        return Err("bad_command: secure text fields are never read or typed by element".into());
    }
    let p = e.patterns;
    let field = matches!(role(e.control_type), "field" | "combobox" | "document");
    Ok(match action {
        AxAction::Focus if p.selection_item && e.control_type == control::LIST_ITEM => UiaAct::FocusSelect,
        AxAction::Focus => UiaAct::Focus,
        AxAction::Press if p.toggle && e.control_type == control::CHECK_BOX => UiaAct::Toggle,
        AxAction::Press if p.invoke => UiaAct::Invoke,
        AxAction::Press if p.toggle => UiaAct::Toggle,
        AxAction::Press if p.selection_item => UiaAct::Select,
        AxAction::Press if p.expand_collapse => UiaAct::Expand,
        AxAction::Press if field => UiaAct::Focus,
        AxAction::Press if p.default_action => UiaAct::DefaultAction,
        AxAction::Press => return Err("bad_command: element has no press action".into()),
        AxAction::Insert(_) if e.in_combo || matches!(e.control_type, control::DATA_ITEM | control::COMBO_BOX) => {
            return Err(NEEDS_INPUT.into());
        }
        AxAction::Insert(text) if p.value => {
            let current = current.ok_or("bad_command: could not read the current field value")?;
            UiaAct::SetValue(format!("{current}{text}"))
        }
        AxAction::Insert(_) => return Err("bad_command: element takes no text".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendive_client_core::privacy::element_table;

    #[test]
    fn a_document_is_not_a_text_field() {
        assert_eq!(role(control::DOCUMENT), "document");
        assert_eq!(role(control::EDIT), "field");
    }

    #[test]
    fn maps_controls_and_never_lists_password_fields_or_other_processes() {
        let me = TargetBinding {
            pid: 10,
            start_time: 99,
        };
        let el = |control_type, name: &str, pid, rect| UiaElement {
            control_type,
            name: name.into(),
            is_enabled: true,
            process_id: pid,
            rect,
            ..Default::default()
        };
        let mut pw = el(control::EDIT, "Password", 10, [0, 40, 100, 20]);
        pw.is_password = true;
        pw.value = Some("hunter2".into());
        let mut window = el(control::WINDOW, "Sign in", 10, [0, 0, 400, 300]);
        window.children = vec![
            el(control::EDIT, "User", 10, [0, 10, 100, 20]),
            pw,
            el(control::BUTTON, "OK", 10, [0, 80, 50, 20]),
            el(control::BUTTON, "Injected", 11, [0, 120, 50, 20]),
        ];
        let start = |pid: u32| Some(if pid == 10 { 99 } else { 1 });
        let node = to_ax(&window, &start);
        assert_eq!(node.children[1].value, None);
        let (table, _) = element_table(&[node], me, [400, 300]);
        let names: Vec<_> = table
            .iter()
            .map(|e| (e.role.as_str(), e.title.clone().unwrap()))
            .collect();
        assert_eq!(names, vec![("field", "User".to_string()), ("button", "OK".to_string())]);
        assert_eq!(role(control::SPLIT_BUTTON), "button");
        assert_eq!(role(12345), "group");
    }

    #[test]
    fn rects_map_into_the_frame() {
        assert_eq!(
            frame_rect([300.0, 200.0, 100.0, 40.0], [100.0, 100.0, 2560.0, 1600.0], [1280, 800]),
            [100, 50, 50, 20]
        );
        assert_eq!(
            frame_rect([0.0, 0.0, 10.0, 10.0], [0.0, 0.0, 100.0, 100.0], [100, 100]),
            [0, 0, 10, 10]
        );
    }

    fn fixture() -> (UiaElement, TargetBinding) {
        let me = TargetBinding {
            pid: 10,
            start_time: 99,
        };
        let mut field = UiaElement {
            handle: 1,
            control_type: control::EDIT,
            name: "Name".into(),
            is_enabled: true,
            process_id: 10,
            rect: [10, 20, 200, 24],
            ..Default::default()
        };
        field.patterns.value = true;
        let mut button = UiaElement {
            handle: 2,
            control_type: control::BUTTON,
            name: "Press me".into(),
            is_enabled: true,
            process_id: 10,
            rect: [10, 100, 90, 30],
            ..Default::default()
        };
        button.patterns.invoke = true;
        let mut pw = UiaElement {
            handle: 3,
            control_type: control::EDIT,
            name: "Press me".into(),
            is_password: true,
            is_enabled: true,
            process_id: 10,
            rect: [10, 100, 90, 30],
            ..Default::default()
        };
        pw.patterns = Patterns {
            invoke: true,
            value: true,
            ..Default::default()
        };
        let window = UiaElement {
            handle: 0,
            control_type: control::WINDOW,
            name: "Fixture".into(),
            is_enabled: true,
            process_id: 10,
            rect: [0, 0, 400, 300],
            children: vec![pw, field, button],
            ..Default::default()
        };
        (window, me)
    }

    #[test]
    fn locate_finds_the_table_element_and_never_a_password_field() {
        let (window, me) = fixture();
        let start = |pid: u32| (pid == 10).then_some(99);
        let (table, _) = element_table(&[to_ax(&window, &start)], me, [400, 300]);
        let button = table.iter().find(|e| e.role == "button").unwrap();
        let mut passwords = Vec::new();
        password_rects(&window, &mut passwords);
        assert_eq!(passwords, [[10.0, 100.0, 90.0, 30.0]], "blacked out in frames");
        assert_eq!(
            locate(std::slice::from_ref(&window), button, &start, me)
                .unwrap()
                .handle,
            2
        );
        let mut moved = button.clone();
        moved.y += 5;
        assert!(locate(std::slice::from_ref(&window), &moved, &start, me).is_none());
        let reused = TargetBinding { pid: 10, start_time: 1 };
        assert!(
            locate(std::slice::from_ref(&window), button, &start, reused).is_none(),
            "pid reused"
        );
    }

    #[test]
    fn actions_pick_a_pattern_without_the_pointer() {
        let (window, _) = fixture();
        let [pw, field, button] = [&window.children[0], &window.children[1], &window.children[2]];
        assert_eq!(plan_act(button, &AxAction::Press, None).unwrap(), UiaAct::Invoke);
        assert_eq!(plan_act(button, &AxAction::Focus, None).unwrap().via(), "ax-focus");
        assert!(plan_act(button, &AxAction::Insert("x".into()), None).is_err());
        assert_eq!(plan_act(field, &AxAction::Press, None).unwrap(), UiaAct::Focus);
        let insert = AxAction::Insert("lo".into());
        let set = plan_act(field, &insert, Some("hel")).unwrap();
        assert_eq!((set.via(), set), ("ax-value", UiaAct::SetValue("hello".into())));
        let empty = plan_act(field, &insert, Some("")).unwrap();
        assert_eq!(empty, UiaAct::SetValue("lo".into()));
        assert!(plan_act(field, &insert, None).is_err());
        assert!(plan_act(pw, &AxAction::Insert("secret".into()), None).is_err());
        assert!(plan_act(pw, &AxAction::Press, None).is_err());
        let mut check = UiaElement {
            control_type: control::CHECK_BOX,
            ..Default::default()
        };
        check.patterns.toggle = true;
        assert_eq!(plan_act(&check, &AxAction::Press, None).unwrap(), UiaAct::Toggle);
        check.patterns.invoke = true;
        assert_eq!(plan_act(&check, &AxAction::Press, None).unwrap(), UiaAct::Toggle);
        let text = UiaElement {
            control_type: control::TEXT,
            ..Default::default()
        };
        assert!(plan_act(&text, &AxAction::Press, None).is_err());
    }

    #[test]
    fn focus_selects_a_file_row_and_press_opens_it() {
        let mut row = UiaElement {
            control_type: control::LIST_ITEM,
            ..Default::default()
        };
        row.patterns.invoke = true;
        row.patterns.selection_item = true;
        assert_eq!(plan_act(&row, &AxAction::Focus, None).unwrap(), UiaAct::FocusSelect);
        assert_eq!(plan_act(&row, &AxAction::Press, None).unwrap(), UiaAct::Invoke);
    }

    #[test]
    fn default_action_is_the_last_press_fallback_and_never_for_passwords() {
        let mut legacy = UiaElement {
            control_type: control::BUTTON,
            ..Default::default()
        };
        legacy.patterns.default_action = true;
        let act = plan_act(&legacy, &AxAction::Press, None).unwrap();
        assert_eq!((act.via(), act), ("ax-press", UiaAct::DefaultAction));
        legacy.patterns.invoke = true;
        assert_eq!(plan_act(&legacy, &AxAction::Press, None).unwrap(), UiaAct::Invoke);
        let mut field = UiaElement {
            control_type: control::EDIT,
            ..Default::default()
        };
        field.patterns.default_action = true;
        assert_eq!(plan_act(&field, &AxAction::Press, None).unwrap(), UiaAct::Focus);
        let mut pw = UiaElement {
            control_type: control::EDIT,
            is_password: true,
            ..Default::default()
        };
        pw.patterns.default_action = true;
        assert!(plan_act(&pw, &AxAction::Press, None).is_err());
        let mut other = UiaElement {
            control_type: control::BUTTON,
            ..Default::default()
        };
        other.patterns.default_action = true;
        assert!(plan_act(&other, &AxAction::Insert("x".into()), None).is_err());
    }

    #[test]
    fn cells_and_combo_boxes_must_be_typed_into() {
        let insert = AxAction::Insert("x".into());
        let mut cell = UiaElement {
            control_type: control::DATA_ITEM,
            ..Default::default()
        };
        cell.patterns.value = true;
        let mut combo = cell.clone();
        combo.control_type = control::COMBO_BOX;
        let mut inner = cell.clone();
        inner.control_type = control::EDIT;
        inner.in_combo = true;
        for e in [cell, combo, inner] {
            assert_eq!(plan_act(&e, &insert, Some("")).unwrap_err(), NEEDS_INPUT);
        }
        assert!(applied("", "a", "a") && applied("", "a", "A") && applied("a", "a", "a"));
        assert!(!applied("", "a", ""), "ignored write");
    }

    #[test]
    fn a_cell_keeps_its_id_and_a_look_alike_row_does_not() {
        let start = |_| Some(1);
        let mut row = UiaElement {
            control_type: control::LIST_ITEM,
            name: "Delete".into(),
            runtime: 1,
            ..Default::default()
        };
        let first = to_ax(&row, &start).id;
        row.runtime = 2;
        assert_ne!(to_ax(&row, &start).id, first);
        row.cell = Some((4, 2));
        assert_eq!(to_ax(&row, &start).id.as_deref(), Some("r4c2"));
    }

    #[test]
    fn an_empty_grid_keeps_data_and_margin_only() {
        let mut cells: Vec<_> = (0..100)
            .flat_map(|r| (0..26).map(move |c| (Some((r, c)), false)))
            .collect();
        let count = |cells: &[_]| keep_cells(cells).into_iter().filter(|k| *k).count();
        assert_eq!(count(&cells), (GRID_MARGIN as usize + 1).pow(2));
        cells[5 * 26 + 2].1 = true;
        assert_eq!(count(&cells), 9 * 6);
        assert_eq!(keep_cells(&[(None, false)]), [true]);
    }

    #[test]
    fn message_boxes_are_dialogs_and_app_windows_are_not() {
        assert!(is_dialog(false, "#32770") && is_dialog(true, "AnyApp"));
        assert!(!is_dialog(false, "Notepad"));
        let e = UiaElement {
            control_type: control::WINDOW,
            dialog: true,
            ..Default::default()
        };
        assert!(to_ax(&e, &|_| Some(1)).dialog);
    }

    #[test]
    fn a_modal_dialog_hides_what_is_behind_it() {
        let window = |name: &str, modal, children| UiaElement {
            control_type: control::WINDOW,
            name: name.into(),
            is_enabled: true,
            modal,
            children,
            ..Default::default()
        };
        let names = |v: Vec<UiaElement>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
        let dialog = window("Confirm", true, vec![]);
        let roots = vec![window("Main", false, vec![dialog])];
        assert_eq!(names(modal_only(roots)), ["Confirm"]);
        assert_eq!(names(modal_only(vec![window("Main", false, vec![])])), ["Main"]);
    }

    #[test]
    fn only_descendants_count_as_hosted() {
        let parents = HashMap::from([(30, 20), (20, 10), (40, 1)]);
        assert!(descends_from(30, 10, &parents));
        assert!(!descends_from(40, 10, &parents));
        assert!(!descends_from(10, 10, &parents));
    }

    #[test]
    fn values_are_read_for_plain_fields_only() {
        assert!(reads_value(control::EDIT, false, false));
        assert!(!reads_value(control::EDIT, true, false), "password field");
        assert!(!reads_value(control::EDIT, false, true), "under a password field");
        assert!(!reads_value(control::BUTTON, false, false));
        assert!(!reads_value(control::DOCUMENT, false, false), "documents can be huge");
        assert_eq!(clip_value(&"x".repeat(500)).len(), MAX_VALUE_CHARS);
        assert!(
            !property::CACHED.contains(&30045),
            "the value is never in the cache request"
        );
    }
}
