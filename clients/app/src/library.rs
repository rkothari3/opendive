use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use opendive_client_core::host::UiCommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use crate::cli;
use crate::settings::write_json;

const MEMORY: usize = 2000;
const ROUTINES: usize = 32;
const NAME: usize = 80;
const REQUEST: usize = 512;
const TARGET: usize = 256;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Plan {
    pub request: String,
    pub target: String,
    pub steps: Vec<Value>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Routine {
    pub name: String,
    pub on: bool,
    pub plan: Plan,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Library {
    pub memory_on: bool,
    pub memory: String,
    pub routines: Vec<Routine>,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            memory_on: true,
            memory: String::new(),
            routines: Vec::new(),
        }
    }
}

static FILE: Mutex<()> = Mutex::new(());

fn path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let demo = std::env::var_os("OPENDIVE_DEMO").is_some_and(|v| v == "1");
    Ok(if demo { dir.join("demo") } else { dir }.join("library.json"))
}

fn load(path: &Path) -> Result<Library, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Library::default()),
        Err(e) => return Err(format!("Your routines and memory could not be read: {e}")),
    };
    serde_json::from_str(&text).map_err(|_| format!("OpenDive cannot read {}. Fix or move that file.", path.display()))
}

fn change(path: &Path, edit: impl FnOnce(&mut Library) -> Result<(), String>) -> Result<Library, String> {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut library = load(path)?;
    edit(&mut library)?;
    write_json(path, &library).map_err(|e| format!("That could not be saved: {e}"))?;
    Ok(library)
}

fn line(text: &str, limit: usize, what: &str) -> Result<String, String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return Err(format!("{what} is empty."));
    }
    if text.chars().count() > limit {
        return Err(format!("{what} is too long. Keep it under {limit} characters."));
    }
    Ok(text)
}

fn same(a: &str, b: &str) -> bool {
    let key = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    key(a) == key(b)
}

impl Library {
    fn put(&mut self, before: Option<&str>, mut routine: Routine) -> Result<(), String> {
        routine.name = line(&routine.name, NAME, "The name")?;
        routine.plan.request = line(&routine.plan.request, REQUEST, "The request")?;
        routine.plan.target = line(&routine.plan.target, TARGET, "The app")?;
        let at = before.and_then(|b| self.routines.iter().position(|r| same(&r.name, b)));
        let taken = |(i, r): (usize, &Routine)| Some(i) != at && same(&r.name, &routine.name);
        if self.routines.iter().enumerate().any(taken) {
            return Err("Another routine has that name.".into());
        }
        let recorded = before.is_none() && !routine.plan.steps.is_empty();
        let kept = at.is_some_and(|i| {
            let old = &self.routines[i].plan;
            old.request == routine.plan.request && old.target == routine.plan.target && old.steps == routine.plan.steps
        });
        if !kept && !recorded {
            routine.plan.steps = vec![json!({"action": "plan"})];
        }
        match at {
            Some(i) => self.routines[i] = routine,
            None if self.routines.len() >= ROUTINES => {
                return Err(format!("You can keep {ROUTINES} routines. Delete one first."));
            }
            None => self.routines.push(routine),
        }
        Ok(())
    }

    fn remember(&mut self, on: bool, text: &str) -> Result<(), String> {
        if text.chars().count() > MEMORY {
            return Err(format!("Keep the memory under {MEMORY} characters."));
        }
        (self.memory_on, self.memory) = (on, text.trim().into());
        Ok(())
    }

    pub fn commands(&self) -> [UiCommand; 2] {
        let on = self.routines.iter().filter(|r| r.on);
        let routines = on.map(|r| json!({"name": r.name, "plan": r.plan})).collect();
        let text = if self.memory_on {
            self.memory.clone()
        } else {
            String::new()
        };
        [UiCommand::SetMemory { text }, UiCommand::SetRoutines { routines }]
    }
}

pub fn commands(app: &AppHandle) -> Vec<UiCommand> {
    let library = path(app).and_then(|p| load(&p));
    library.map(|l| l.commands().to_vec()).unwrap_or_default()
}

fn answer(library: &Library) -> Value {
    json!({"library": library, "commands": library.commands()})
}

#[tauri::command(async)]
pub fn get_library(app: AppHandle) -> Result<Value, String> {
    Ok(answer(&load(&path(&app)?)?))
}

#[tauri::command(async)]
pub fn save_routine(app: AppHandle, before: Option<String>, routine: Routine) -> Result<Value, String> {
    let at = path(&app)?;
    let asked = |r: &Routine| (r.name.clone(), r.plan.request.clone(), r.plan.target.clone());
    let same_words = load(&at)?.routines.iter().any(|r| asked(r) == asked(&routine));
    if !same_words {
        let (name, request, target) = (
            line(&routine.name, NAME, "The name")?,
            line(&routine.plan.request, REQUEST, "The request")?,
            line(&routine.plan.target, TARGET, "The app")?,
        );
        let steps = match &routine.plan.steps {
            steps if before.is_none() && !steps.is_empty() => json!(steps),
            _ => json!([{"action": "plan"}]),
        };
        let said = cli::run(
            &["routine-check", "--", &name, &request, &target, &steps.to_string()],
            Duration::from_secs(30),
        )?;
        match said.err.trim() {
            _ if said.ok => {}
            "error: invalid routine" => {
                return Err("OpenDive does not save requests about accounts, email, numbers or passwords as routines. Ask for those in the command box.".into());
            }
            _ => return Err(said.problem()),
        }
    }
    let saved = change(&at, |l| l.put(before.as_deref(), routine))?;
    Ok(answer(&saved))
}

#[tauri::command(async)]
pub fn remove_routine(app: AppHandle, name: String) -> Result<Value, String> {
    let saved = change(&path(&app)?, |l| {
        l.routines.retain(|r| !same(&r.name, &name));
        Ok(())
    })?;
    Ok(answer(&saved))
}

#[tauri::command(async)]
pub fn save_memory(app: AppHandle, on: bool, text: String) -> Result<Value, String> {
    let saved = change(&path(&app)?, |l| l.remember(on, &text))?;
    Ok(answer(&saved))
}

fn notes(args: &[&str]) -> Result<Value, String> {
    let said = cli::run(&[&["notes", "--json"], args].concat(), Duration::from_secs(30))?;
    let found: Value = serde_json::from_str(&said.out).map_err(|_| said.problem())?;
    match found["error"].as_str() {
        Some(why) => Err(why.into()),
        None => Ok(found),
    }
}

#[tauri::command(async)]
pub fn get_notes() -> Result<Value, String> {
    notes(&["list"])
}

fn note_lines(lines: &[String]) -> Result<Vec<String>, String> {
    if lines.len() > 5 {
        return Err("Keep it to 5 notes for one app.".into());
    }
    let lines: Vec<String> = lines
        .iter()
        .map(|l| line(l, 200, "The note"))
        .collect::<Result<_, _>>()?;
    if lines.is_empty() {
        return Err("The note is empty.".into());
    }
    Ok(lines)
}

fn write_notes(name: &str, lines: &[String]) -> Result<Value, String> {
    let mut now = Err("The note is empty.".into());
    for text in lines {
        now = notes(&["add", "--", name, text]);
        if now.is_err() {
            break;
        }
    }
    now
}

#[tauri::command(async)]
pub fn add_notes(app_name: String, lines: Vec<String>) -> Result<Value, String> {
    write_notes(&line(&app_name, TARGET, "The app")?, &note_lines(&lines)?)
}

#[tauri::command(async)]
pub fn replace_notes(app_name: String, lines: Vec<String>) -> Result<Value, String> {
    let lines = note_lines(&lines)?;
    let before: Vec<String> = serde_json::from_value(get_notes()?["apps"][&app_name].take()).unwrap_or_default();
    notes(&["remove", "--", &app_name])?;
    write_notes(&app_name, &lines).inspect_err(|_| {
        let _ = notes(&["remove", "--", &app_name]);
        let _ = write_notes(&app_name, &before);
    })
}

#[tauri::command(async)]
pub fn remove_notes(app_name: String) -> Result<Value, String> {
    notes(&["remove", "--", &app_name])
}

#[tauri::command(async)]
pub fn clear_notes() -> Result<Value, String> {
    notes(&["clear"])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routine(name: &str, request: &str) -> Routine {
        Routine {
            name: name.into(),
            on: true,
            plan: Plan {
                request: request.into(),
                target: "Notepad".into(),
                steps: vec![],
            },
        }
    }

    #[test]
    fn a_routine_is_added_renamed_and_never_doubled() {
        let mut l = Library::default();
        l.put(None, routine("  Morning   list ", "Write a list")).unwrap();
        assert_eq!(l.routines[0].name, "Morning list");
        assert_eq!(l.routines[0].plan.steps, [json!({"action": "plan"})]);
        assert!(l.put(None, routine("morning LIST", "x")).is_err());
        l.put(Some("Morning list"), routine("Evening", "Write a list")).unwrap();
        assert_eq!(l.routines.len(), 1);
        assert!(l.put(None, routine(" ", "x")).is_err());
        for i in 1..ROUTINES {
            l.put(None, routine(&format!("r{i}"), "x")).unwrap();
        }
        assert!(l.put(None, routine("one more", "x")).is_err());
    }

    #[test]
    fn recorded_steps_stay_until_the_request_changes() {
        let mut l = Library::default();
        l.put(None, routine("a", "Press save")).unwrap();
        let steps = vec![json!({"action": "press", "role": "AXButton", "label": "Save"})];
        l.routines[0].plan.steps = steps.clone();
        let mut off = l.routines[0].clone();
        off.on = false;
        l.put(Some("a"), off.clone()).unwrap();
        assert_eq!((l.routines[0].on, &l.routines[0].plan.steps), (false, &steps));
        off.plan.request = "Press close".into();
        l.put(Some("a"), off).unwrap();
        assert_eq!(l.routines[0].plan.steps, [json!({"action": "plan"})]);

        let mut done = routine("from a finished task", "Press save");
        done.plan.steps = steps.clone();
        l.put(None, done).unwrap();
        assert_eq!(l.routines[1].plan.steps, steps);
    }

    #[test]
    fn what_is_off_is_cleared_in_the_session() {
        let mut l = Library::default();
        l.put(None, routine("a", "x")).unwrap();
        l.remember(true, " Sign as Sam ").unwrap();
        let sent = serde_json::to_value(l.commands()).unwrap();
        assert_eq!(sent[0], json!({"type": "setMemory", "text": "Sign as Sam"}));
        assert_eq!(sent[1]["routines"][0]["name"], "a");
        assert!(
            sent[1]["routines"][0].get("on").is_none(),
            "the brain refuses unknown fields"
        );
        l.routines[0].on = false;
        l.remember(false, "Sign as Sam").unwrap();
        let sent = serde_json::to_value(l.commands()).unwrap();
        assert_eq!((&sent[0]["text"], &sent[1]["routines"]), (&json!(""), &json!([])));
        assert!(l.remember(true, &"x".repeat(MEMORY + 1)).is_err());
    }

    #[test]
    fn notes_are_checked_before_the_old_ones_go() {
        let many = vec!["x".to_string(); 6];
        assert!(note_lines(&many).is_err() && note_lines(&[]).is_err());
        assert!(note_lines(&["x".repeat(201)]).is_err());
        assert_eq!(note_lines(&[" a  b ".into()]).unwrap(), ["a b"]);
    }

    #[test]
    fn a_library_that_cannot_be_read_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("opendive-library-{}", std::process::id()));
        let file = dir.join("library.json");
        change(&file, |l| l.remember(true, "a")).unwrap();
        assert_eq!(load(&file).unwrap().memory, "a");
        std::fs::write(&file, "{ nope").unwrap();
        assert!(change(&file, |l| l.remember(true, "b")).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ nope");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
