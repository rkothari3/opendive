use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::cli::{self, Slot};

static SIGN_IN: Slot = Slot::new();

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Accounts {
    openrouter: bool,
    chatgpt: bool,
    codex: &'static str,
}

fn parse(doctor: &str) -> Option<Accounts> {
    let line = |start: &str| doctor.lines().find_map(|l| l.trim().strip_prefix(start));
    let signed = line("Sign-ins: ")?;
    let on = |name: &str| signed.split(", ").any(|s| s == format!("{name} signed in"));
    let codex = doctor
        .lines()
        .find_map(|l| l.split_once("(codex): ").map(|(_, state)| state));
    Some(Accounts {
        openrouter: on("openrouter"),
        chatgpt: on("chatgpt"),
        codex: match codex.unwrap_or_default() {
            s if s.starts_with("signed in") => "ready",
            "not signed in" => "signedOut",
            "not found" => "missing",
            _ => "unknown",
        },
    })
}

fn known(provider: &str) -> Result<(), String> {
    if matches!(provider, "openrouter" | "chatgpt") {
        Ok(())
    } else {
        Err("OpenDive cannot sign in there.".into())
    }
}

#[tauri::command(async)]
pub fn get_accounts() -> Result<Accounts, String> {
    let said = cli::run(&["doctor"], Duration::from_secs(45))?;
    parse(&said.out).ok_or_else(|| "OpenDive could not check your accounts.".into())
}

#[tauri::command(async)]
pub fn sign_in(provider: String) -> Result<bool, String> {
    known(&provider)?;
    match SIGN_IN.run(&["login", &provider], Duration::from_secs(400), |_| {})? {
        None => Ok(false),
        Some(said) if said.ok => Ok(true),
        Some(said) => Err(said.problem()),
    }
}

#[tauri::command]
pub fn cancel_sign_in() {
    SIGN_IN.cancel();
}

#[tauri::command(async)]
pub fn sign_out(provider: String) -> Result<String, String> {
    known(&provider)?;
    let said = cli::run(&["logout", &provider], Duration::from_secs(150))?;
    if said.ok {
        Ok(said.out.trim().into())
    } else {
        Err(said.problem())
    }
}

#[tauri::command(async)]
pub fn list_models(vendor: String) -> Result<Value, String> {
    if !matches!(vendor.as_str(), "openrouter" | "vercel") {
        return Err("OpenDive has no model list for that provider.".into());
    }
    let args = ["models", "--provider", &vendor, "--vision", "--tools", "--json"];
    let said = cli::run(&args, Duration::from_secs(45))?;
    if !said.ok {
        return Err(said.problem());
    }
    let mut found: Value = serde_json::from_str(&said.out).map_err(|_| "The model list could not be read.")?;
    Ok(found["models"].take())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_are_read_from_doctor() {
        let doctor = "Voice: x\nSign-ins: openrouter signed in, chatgpt signed out\nAgent CLIs:\n  ChatGPT (codex): signed in; use provider chatgpt: (no API key)\n  Claude (claude): not found\n";
        let found = parse(doctor).unwrap();
        assert_eq!(
            found,
            Accounts {
                openrouter: true,
                chatgpt: false,
                codex: "ready"
            }
        );
        let gone = doctor.replace("signed in; use provider chatgpt: (no API key)", "not found");
        assert_eq!(parse(&gone).unwrap().codex, "missing");
        assert_eq!(parse("Traceback"), None);
    }

    #[test]
    fn only_known_providers_reach_the_command_line() {
        assert!(sign_in("--help".into()).is_err());
        assert!(sign_out("gemini".into()).is_err());
    }
}
