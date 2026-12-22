use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

use crate::cli::{self, Slot};
use crate::voice;

static DOWNLOAD: Slot = Slot::new();
const MODELS: [&str; 4] = ["parakeet:v3", "canary:180m-flash", "whisper:small", "whisper:turbo"];

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModels {
    available: bool,
    installed: Vec<String>,
}

fn parse(status: &str) -> SpeechModels {
    SpeechModels {
        available: !status.lines().any(|l| matches!(l, "unavailable" | "needs-runtime")),
        installed: status
            .lines()
            .filter_map(|l| l.strip_suffix(" ready"))
            .map(str::to_string)
            .collect(),
    }
}

fn known(model: &str) -> Result<(), String> {
    if MODELS.contains(&model) {
        Ok(())
    } else {
        Err("Pick a speech model from the list.".into())
    }
}

#[tauri::command(async)]
pub fn get_audio() -> Value {
    let named = |list: Vec<opendive_voice::Device>| -> Vec<Value> {
        list.into_iter().map(|d| json!({"id": d.id, "name": d.name})).collect()
    };
    json!({
        "microphones": named(opendive_voice::input_devices()),
        "voices": named(opendive_voice::voices()),
    })
}

#[tauri::command(async)]
pub fn test_voice(voice: String, rate: f64) -> Result<(), String> {
    let voice = (!voice.is_empty()).then_some(voice);
    let player = opendive_voice::Player::start(None)?;
    voice::read_aloud("This is how OpenDive sounds.", voice.as_deref(), rate, &mut |pcm| {
        player.push(&pcm);
        true
    })?;
    while !player.lost() && !player.pending().is_zero() {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[tauri::command(async)]
pub fn get_speech_models() -> Result<SpeechModels, String> {
    let said = cli::run(&["speech-model", "status"], Duration::from_secs(45))?;
    if said.ok {
        Ok(parse(&said.out))
    } else {
        Err(said.problem())
    }
}

#[tauri::command(async)]
pub fn install_speech_model(app: AppHandle, model: String) -> Result<bool, String> {
    known(&model)?;
    let args = ["speech-model", "install", &model];
    let done = DOWNLOAD.run(&args, Duration::from_secs(3 * 3600), |line| {
        if let Some(progress) = line.strip_prefix("progress ").and_then(|p| p.parse::<f64>().ok()) {
            let _ = app.emit("speechModel", json!({"model": model, "progress": progress}));
        }
    })?;
    match done {
        Some(said) if said.ok => Ok(true),
        Some(said) => Err(said.problem()),
        None => {
            remove_speech_model(model)?;
            Ok(false)
        }
    }
}

#[tauri::command]
pub fn cancel_speech_model() {
    DOWNLOAD.cancel();
}

#[tauri::command(async)]
pub fn remove_speech_model(model: String) -> Result<(), String> {
    known(&model)?;
    let said = cli::run(&["speech-model", "remove", &model], Duration::from_secs(60))?;
    if said.ok { Ok(()) } else { Err(said.problem()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_lines_say_what_is_here() {
        let got = parse("parakeet:v3 ready\nwhisper:small missing\n");
        assert_eq!((got.available, got.installed), (true, vec!["parakeet:v3".to_string()]));
        assert!(!parse("needs-runtime\nparakeet:v3 missing\n").available);
        assert!(!parse("unavailable\n").available);
        assert!(known("--help").is_err());
    }
}
