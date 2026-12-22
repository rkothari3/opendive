use std::time::Duration;

use serde_json::{Value, json};
use tauri::AppHandle;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::HSTRING;

use crate::settings::Prefs;
use crate::{cli, creds, shell, sys};

const MICROPHONE: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";

fn text_value(key: &str, name: &str) -> Option<String> {
    let mut text = [0u16; 64];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: `bytes` is the size of the buffer it goes with, and the call ends the text with a 0.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    read.is_ok()
        .then(|| String::from_utf16_lossy(&text).trim_end_matches('\0').into())
}

fn microphone_allowed() -> bool {
    [MICROPHONE.into(), format!(r"{MICROPHONE}\NonPackaged")]
        .iter()
        .all(|key| text_value(key, "Value").as_deref() != Some("Deny"))
}

#[tauri::command(async)]
pub fn get_access() -> Value {
    let microphone = if !microphone_allowed() {
        "blocked"
    } else if opendive_voice::input_devices().is_empty() {
        "none"
    } else {
        "ok"
    };
    json!({ "microphone": microphone })
}

#[tauri::command]
pub fn open_microphone_settings() -> Result<(), String> {
    sys::open("ms-settings:privacy-microphone".as_ref())
}

fn verdict(doctor: &str, spec: &str) -> Result<(), String> {
    let said = doctor
        .lines()
        .skip_while(|l| !l.starts_with("Ping "))
        .find_map(|l| l.trim_start().strip_prefix(spec))
        .map(str::trim)
        .ok_or("The check gave no answer. Try again.")?;
    match said.strip_prefix("FAIL ") {
        None => Ok(()),
        Some(why) => {
            let has = |words: &[&str]| words.iter().any(|w| why.to_lowercase().contains(w));
            Err(
                if has(&["401", "403", "invalid api key", "api key not valid", "unauthorized"]) {
                    "The provider does not accept this key.".into()
                } else if has(&["429", "quota", "billing", "credit"]) {
                    "The key works, but the provider says its limit or credit is used up.".into()
                } else if has(&["connect", "timeout", "getaddrinfo"]) {
                    "The provider could not be reached. Check your connection.".into()
                } else {
                    format!("The provider answered with an error: {why}")
                },
            )
        }
    }
}

#[tauri::command(async)]
pub fn check_key(app: AppHandle, provider: String) -> Result<(), String> {
    let chosen = shell::prefs(&app);
    let prefs = if chosen.provider == provider {
        chosen
    } else {
        Prefs {
            provider,
            ..Prefs::default()
        }
    };
    let spec = prefs.provider_spec(&creds::source).ok_or("Choose a model first.")?;
    let said = cli::run(&["doctor", "--ping", "--ping-spec", &spec], Duration::from_secs(60))?;
    verdict(&said.out, &spec)
}

#[tauri::command(async)]
pub fn run_doctor() -> Result<String, String> {
    let said = cli::run(&["doctor"], Duration::from_secs(60))?;
    if said.ok { Ok(said.out) } else { Err(said.problem()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ping_becomes_one_plain_sentence() {
        let doctor = |line: &str| {
            format!("Configured: provider=gemini:x\n\nPing (tiny requests):\n  gemini:x      {line}\nMore: y\n")
        };
        assert_eq!(verdict(&doctor("ok  first token 80 ms"), "gemini:x"), Ok(()));
        let refused = verdict(&doctor("FAIL AuthError: 401 no"), "gemini:x").unwrap_err();
        assert_eq!(refused, "The provider does not accept this key.");
        assert!(
            verdict(&doctor("FAIL X: 429 slow down"), "gemini:x")
                .unwrap_err()
                .contains("limit")
        );
        assert!(verdict("Configured: provider=gemini:x\n", "gemini:x").is_err());
    }
}
