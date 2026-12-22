use std::path::Path;

use opendive_client_core::protocol::Mode;
use opendive_client_core::safety::TAKEOVER_PX;
use opendive_client_core::transport::loopback_addr;
use serde::{Deserialize, Serialize};
use tauri_plugin_global_shortcut::{Modifiers, Shortcut};

use crate::creds::{self, Source};
use crate::voice;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    pub buddy: bool,
    pub buddy_speed: String,
    pub follow_cursor: bool,
    pub careful: bool,
    pub drawing: bool,
    pub draw_visible: bool,
    pub confirm_risky: bool,
    pub talk_key: String,
    pub box_key: String,
    pub provider: String,
    pub model: String,
    pub server_url: String,
    pub brain_url: String,
    pub live: bool,
    pub speak: bool,
    pub speech: String,
    pub language: String,
    pub microphone: String,
    pub voice: String,
    pub voice_rate: f64,
    pub headphones: bool,
    pub hands_free: bool,
    pub keep_history: bool,
    pub check_updates: bool,
    pub budget_usd: Option<f64>,
    pub excluded: Vec<String>,
    pub caution: String,
    pub confirm_s: u32,
    pub pointer: String,
    pub pause_ms: u32,
}

const PASSWORD_MANAGERS: [&str; 6] = ["1Password", "Bitwarden", "KeePass", "KeePassXC", "LastPass", "Dashlane"];
const PAUSE_MS: u32 = 300;
const CONFIRM_S: u32 = 60;

impl Default for Prefs {
    fn default() -> Self {
        Self {
            buddy: true,
            buddy_speed: String::new(),
            follow_cursor: true,
            careful: false,
            drawing: true,
            draw_visible: false,
            confirm_risky: true,
            talk_key: "Ctrl+Alt+Space".into(),
            box_key: "Ctrl+Shift+Space".into(),
            provider: String::new(),
            model: String::new(),
            server_url: String::new(),
            brain_url: String::new(),
            live: true,
            speak: true,
            speech: String::new(),
            language: String::new(),
            microphone: String::new(),
            voice: String::new(),
            voice_rate: 1.0,
            headphones: false,
            hands_free: false,
            keep_history: true,
            check_updates: true,
            budget_usd: None,
            excluded: PASSWORD_MANAGERS.map(str::to_string).to_vec(),
            caution: String::new(),
            confirm_s: CONFIRM_S,
            pointer: String::new(),
            pause_ms: PAUSE_MS,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    #[serde(flatten)]
    pub prefs: Prefs,
    pub mode: Mode,
    pub drive_consent: bool,
    pub accepted: Option<Vec<String>>,
    pub onboarded: bool,
}

pub struct Vendor {
    pub id: &'static str,
    company: Option<&'static str>,
    key: Option<&'static str>,
    default_model: &'static str,
}

const fn vendor(
    id: &'static str,
    company: Option<&'static str>,
    key: Option<&'static str>,
    default_model: &'static str,
) -> Vendor {
    Vendor {
        id,
        company,
        key,
        default_model,
    }
}

const VENDORS: [Vendor; 13] = [
    vendor("gemini", Some("Google"), Some("GEMINI_API_KEY"), "gemini-3.8-flash"),
    vendor("openai", Some("OpenAI"), Some("OPENAI_API_KEY"), "gpt-6.1-terra"),
    vendor(
        "anthropic",
        Some("Anthropic"),
        Some("ANTHROPIC_API_KEY"),
        "claude-sonnet-5-5",
    ),
    vendor(
        "openrouter",
        Some("OpenRouter"),
        Some("OPENROUTER_API_KEY"),
        "google/gemini-3.8-flash",
    ),
    vendor(
        "vercel",
        Some("Vercel"),
        Some("AI_GATEWAY_API_KEY"),
        "google/gemini-3.8-flash",
    ),
    vendor("deepseek", Some("DeepSeek"), Some("DEEPSEEK_API_KEY"), "deepseek-flash"),
    vendor("chatgpt-plan", Some("OpenAI"), Some(creds::CHATGPT), "gpt-6.1-sol"),
    vendor("chatgpt", Some("OpenAI"), None, ""),
    vendor("ollama", None, None, "qwen3-vl:8b"),
    vendor("lmstudio", None, None, "qwen3-vl:8b"),
    vendor("vllm", None, None, ""),
    vendor("openai-compatible", None, None, ""),
    vendor("fake", None, None, "demo"),
];

const SPEECH: [&str; 6] = [
    "gemini:gemini-3.5-transcribe",
    "openai:gpt-transcribe",
    "parakeet:v3",
    "canary:180m-flash",
    "whisper:small",
    "whisper:turbo",
];

fn server_host(url: &str) -> Result<String, String> {
    let bad = || "Type the whole address, like https://models.example.com/v1.".to_string();
    let parsed: tauri::Url = url.parse().map_err(|_| bad())?;
    let host = parsed.host_str().ok_or_else(bad)?.to_string();
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.query().is_some() {
        return Err("Leave names, passwords and keys out of the address. Save the key below.".into());
    }
    match parsed.scheme() {
        "https" => Ok(host),
        "http" if on_this_pc(&host) => Ok(host),
        "http" => Err("Use https:// for a server that is not on this PC.".into()),
        _ => Err(bad()),
    }
}

fn on_this_pc(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

type Keys<'a> = &'a dyn Fn(&str) -> Source;

impl Prefs {
    pub fn drawings_seen(&self) -> bool {
        self.drawing && self.draw_visible
    }

    pub fn check(&self) -> Result<(), String> {
        let talk = parse_shortcut(&self.talk_key)?;
        let open = parse_shortcut(&self.box_key)?;
        if talk == open {
            return Err("Talk and the command box need different shortcuts.".into());
        }
        if !self.provider.is_empty() && !VENDORS.iter().any(|v| v.id == self.provider) {
            return Err("Pick a provider from the list.".into());
        }
        if self.model.len() > 200 || self.model.chars().any(|c| !c.is_ascii_graphic()) {
            return Err("That model name has spaces or unusual characters.".into());
        }
        if !self.server_url.is_empty() {
            server_host(&self.server_url)?;
        }
        if !self.brain_url.is_empty() {
            loopback_addr(&self.brain_url)
                .map_err(|_| "Use an address on this PC, like ws://127.0.0.1:8765/v1/session.")?;
        }
        if !self.speech.is_empty() && !SPEECH.contains(&self.speech.as_str()) {
            return Err("Pick a speech model from the list.".into());
        }
        if self.language.len() > 8 || self.language.chars().any(|c| !c.is_ascii_alphabetic() && c != '-') {
            return Err("Pick a language from the list.".into());
        }
        if !(0.5..=3.0).contains(&self.voice_rate) {
            return Err("The speed has to be between 0.5 and 3.".into());
        }
        if self.budget_usd.is_some_and(|b| !b.is_finite() || b <= 0.0) {
            return Err("The limit has to be more than $0.".into());
        }
        if !matches!(self.buddy_speed.as_str(), "" | "slow" | "fast")
            || !matches!(self.pointer.as_str(), "" | "sensitive" | "steady")
            || !(5..=600).contains(&self.confirm_s)
            || !matches!(self.caution.as_str(), "" | "more" | "less")
            || !(100..=3000).contains(&self.pause_ms)
        {
            return Err("Pick one of the choices in the list.".into());
        }
        if self
            .excluded
            .iter()
            .any(|a| a.trim().is_empty() || a.contains([',', '\\', '/']))
        {
            return Err("Use the program name of the app, like Signal or KeePass.".into());
        }
        Ok(())
    }

    fn vendor(&self, key: Keys) -> Option<&'static Vendor> {
        let has = |v: &&Vendor| v.key.is_none_or(|k| key(k) != Source::Missing);
        if self.provider.is_empty() {
            VENDORS.iter().filter(|v| v.key.is_some()).find(has)
        } else {
            VENDORS.iter().find(|v| v.id == self.provider).filter(has)
        }
    }

    pub fn provider_spec(&self, key: Keys) -> Option<String> {
        let v = self.vendor(key)?;
        let model = if self.model.is_empty() || self.provider.is_empty() {
            v.default_model
        } else {
            &self.model
        };
        if model.is_empty() && v.id != "chatgpt" {
            return None;
        }
        Some(format!("{}:{model}", v.id))
    }

    pub fn takeover_px(&self) -> u32 {
        match self.pointer.as_str() {
            "sensitive" => 3,
            "steady" => 48,
            _ => TAKEOVER_PX,
        }
    }

    pub fn brain_env(&self) -> Vec<(&'static str, String)> {
        let budget = self.budget_usd.map(|usd| usd.to_string()).unwrap_or_default();
        [
            ("OPENDIVE_BUDGET_USD", budget),
            (
                "OPENDIVE_CAREFUL",
                if self.careful { "1".into() } else { String::new() },
            ),
            (
                "OPENDIVE_RISK_THRESHOLD",
                match self.caution.as_str() {
                    "more" => "0.4",
                    "less" => "0.8",
                    _ => "",
                }
                .into(),
            ),
            (
                "OPENDIVE_LIVE_SILENCE_MS",
                if self.pause_ms == PAUSE_MS {
                    String::new()
                } else {
                    self.pause_ms.to_string()
                },
            ),
            (
                "OPENDIVE_CONFIRM_COUNTDOWN_S",
                if self.confirm_s == CONFIRM_S {
                    String::new()
                } else {
                    self.confirm_s.to_string()
                },
            ),
            ("OPENDIVE_STT", self.speech.clone()),
            ("OPENDIVE_STT_LANGUAGE", self.language.clone()),
            ("OPENDIVE_OPENAI_COMPATIBLE_BASE_URL", self.server_url.clone()),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .collect()
    }

    fn quiet_vendor(&self, key: Keys) -> bool {
        let vendor = self.vendor(key).map_or("", |v| v.id);
        matches!(
            vendor,
            "ollama" | "lmstudio" | "vllm" | "chatgpt" | "chatgpt-plan" | "fake"
        )
    }

    pub fn talk_opens_live(&self, key: Keys) -> bool {
        let stays = if self.speech.is_empty() {
            self.quiet_vendor(key)
        } else {
            !self.speech.starts_with("gemini:") && !self.speech.starts_with("openai:")
        };
        self.live && !stays && key("GEMINI_API_KEY") != Source::Missing
    }

    pub fn recipients(&self, key: Keys) -> Vec<String> {
        if !self.brain_url.is_empty() {
            let mut out = vec!["whichever model your own brain uses".to_string()];
            if self.speak && self.voice.starts_with(voice::CLOUD) && key("OPENAI_API_KEY") != Source::Missing {
                out.push("OpenAI".into());
            }
            return out;
        }
        let mut out: Vec<String> = Vec::new();
        let mut add = |name: &str| {
            if !out.iter().any(|o| o == name) {
                out.push(name.into());
            }
        };
        if let Some(v) = self.vendor(key) {
            if let Some(company) = v.company {
                add(company);
            }
            if v.id == "openai-compatible"
                && let Ok(host) = server_host(&self.server_url)
                && !on_this_pc(&host)
            {
                add(&format!("your server at {host}"));
            }
            if matches!(v.id, "openrouter" | "vercel") {
                let spec = self.provider_spec(key).unwrap_or_default();
                let maker = spec.split([':', '/']).nth(1).unwrap_or_default();
                add(match maker {
                    "google" => "Google",
                    "openai" => "OpenAI",
                    "anthropic" => "Anthropic",
                    _ => "the maker of the model you chose",
                });
            }
        }
        let has = |k| key(k) != Source::Missing;
        let vendor = self.vendor(key).map_or("", |v| v.id);
        if matches!(vendor, "vercel" | "deepseek" | "openai-compatible") {
            for (k, company) in [
                ("GEMINI_API_KEY", "Google"),
                ("ANTHROPIC_API_KEY", "Anthropic"),
                ("OPENROUTER_API_KEY", "OpenRouter"),
            ] {
                if has(k) {
                    add(company);
                }
            }
        }
        let transcribes = self.speech.starts_with("gemini:") || (self.speech.is_empty() && !self.quiet_vendor(key));
        if has("GEMINI_API_KEY") && (self.live || transcribes) {
            add("Google");
        }
        if has("OPENAI_API_KEY") {
            add("OpenAI");
        }
        out
    }
}

impl Settings {
    pub fn effective_mode(&self) -> Mode {
        match self.mode {
            mode if self.prefs.brain_url.is_empty() && self.prefs.provider == "fake" => {
                if mode == Mode::Guide {
                    mode
                } else {
                    Mode::DryRun
                }
            }
            Mode::Drive if !self.drive_consent => Mode::Background,
            mode => mode,
        }
    }

    pub fn unaccepted(&self, recipients: &[String]) -> Vec<String> {
        let accepted = self.accepted.as_deref().unwrap_or_default();
        recipients.iter().filter(|r| !accepted.contains(r)).cloned().collect()
    }

    pub fn covered(&self, recipients: &[String]) -> bool {
        self.accepted.is_some() && self.unaccepted(recipients).is_empty()
    }
}

pub fn parse_shortcut(text: &str) -> Result<Shortcut, String> {
    let s: Shortcut = text
        .parse()
        .map_err(|_| format!("\"{text}\" is not a shortcut Windows can use."))?;
    let strong = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER;
    let key = s.key.to_string();
    let f_key = key.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
    if !f_key && !s.mods.intersects(strong) {
        return Err("Add Ctrl, Alt or the Windows key, so normal typing still works.".into());
    }
    Ok(s)
}

pub fn load(path: &Path) -> Settings {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Settings::default();
    };
    match serde_json::from_str::<Settings>(&text) {
        Ok(s) if s.prefs.check().is_ok() => s,
        _ => {
            let _ = std::fs::rename(path, path.with_extension("unreadable.json"));
            Settings::default()
        }
    }
}

pub fn write_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&temp, path)
}

pub fn save(path: &Path, settings: &Settings) -> Result<(), String> {
    write_json(path, settings).map_err(|e| format!("Your settings could not be saved: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(keys: &'static [&'static str]) -> impl Fn(&str) -> Source {
        move |k| {
            if keys.contains(&k) {
                Source::Saved
            } else {
                Source::Missing
            }
        }
    }

    #[test]
    fn an_openai_voice_names_openai_even_with_your_own_brain() {
        let prefs = Prefs {
            brain_url: "ws://127.0.0.1:8765/v1/session".into(),
            voice: "openai:alloy".into(),
            ..Prefs::default()
        };
        assert_eq!(prefs.recipients(&with(&[])).len(), 1);
        assert_eq!(prefs.recipients(&with(&["OPENAI_API_KEY"]))[1], "OpenAI");
    }

    #[test]
    fn settings_survive_a_round_trip_and_a_broken_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("opendive-app-set-{}", std::process::id()));
        let path = dir.join("settings.json");
        assert_eq!(load(&path), Settings::default());
        let s = Settings {
            mode: Mode::Background,
            accepted: Some(vec!["Google".into()]),
            ..Default::default()
        };
        save(&path, &s).unwrap();
        assert_eq!(load(&path), s);
        std::fs::write(&path, "{ nope").unwrap();
        assert_eq!(load(&path), Settings::default());
        let kept = std::fs::read_to_string(dir.join("settings.unreadable.json")).unwrap();
        assert_eq!(kept, "{ nope");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_provider_is_the_first_with_a_key_unless_chosen() {
        let auto = Prefs::default();
        assert_eq!(auto.provider_spec(&with(&[])), None);
        assert_eq!(
            auto.provider_spec(&with(&["ANTHROPIC_API_KEY", "OPENAI_API_KEY"])),
            Some("openai:gpt-6.1-terra".into())
        );
        let chosen = Prefs {
            provider: "ollama".into(),
            model: "mine:7b".into(),
            ..Prefs::default()
        };
        assert_eq!(chosen.provider_spec(&with(&[])), Some("ollama:mine:7b".into()));
        let no_key = Prefs {
            provider: "anthropic".into(),
            ..Prefs::default()
        };
        assert_eq!(no_key.provider_spec(&with(&["GEMINI_API_KEY"])), None);
    }

    #[test]
    fn everyone_who_receives_data_is_named() {
        let p = |provider: &str, live| Prefs {
            provider: provider.into(),
            live,
            ..Prefs::default()
        };
        assert!(p("ollama", true).recipients(&with(&[])).is_empty());
        assert_eq!(
            p("anthropic", true).recipients(&with(&["ANTHROPIC_API_KEY", "GEMINI_API_KEY"])),
            ["Anthropic", "Google"]
        );
        assert_eq!(
            p("openrouter", false).recipients(&with(&["OPENROUTER_API_KEY"])),
            ["OpenRouter", "Google"]
        );
        assert_eq!(
            p("gemini", false).recipients(&with(&["GEMINI_API_KEY", "OPENAI_API_KEY"])),
            ["Google", "OpenAI"]
        );
    }

    #[test]
    fn a_server_of_your_own_is_named_and_needs_https_away_from_this_pc() {
        let at = |url: &str| Prefs {
            provider: "openai-compatible".into(),
            model: "mine".into(),
            server_url: url.into(),
            live: false,
            ..Prefs::default()
        };
        let no_keys = with(&[]);
        assert!(at("http://localhost:8000/v1").recipients(&no_keys).is_empty());
        let away = at("https://models.example.com/v1");
        assert_eq!(away.check(), Ok(()));
        assert_eq!(away.recipients(&no_keys), ["your server at models.example.com"]);
        assert_eq!(
            away.recipients(&with(&["GEMINI_API_KEY"])),
            ["your server at models.example.com", "Google"]
        );
        for bad in [
            "http://models.example.com",
            "https://me:pw@example.com",
            "example.com",
            "file:///c:/x",
        ] {
            assert!(at(bad).check().is_err(), "{bad}");
        }
        let nameless = Prefs {
            model: String::new(),
            ..away
        };
        assert_eq!(nameless.provider_spec(&no_keys), None);
    }

    #[test]
    fn a_sign_in_counts_like_a_key_and_codex_only_when_chosen() {
        let auto = Prefs::default();
        assert_eq!(
            auto.provider_spec(&with(&[creds::CHATGPT])),
            Some("chatgpt-plan:gpt-6.1-sol".into())
        );
        let codex = Prefs {
            provider: "chatgpt".into(),
            ..Prefs::default()
        };
        assert_eq!(codex.provider_spec(&with(&[])), Some("chatgpt:".into()));
        assert_eq!(codex.recipients(&with(&[])), ["OpenAI"]);
    }

    #[test]
    fn hold_to_talk_is_a_conversation_only_with_a_gemini_key_and_cloud_speech() {
        let gemini = with(&["GEMINI_API_KEY"]);
        let p = |provider: &str, speech: &str, live| Prefs {
            provider: provider.into(),
            speech: speech.into(),
            live,
            ..Prefs::default()
        };
        assert!(p("", "", true).talk_opens_live(&gemini));
        assert!(!p("", "", true).talk_opens_live(&with(&["OPENAI_API_KEY"])));
        assert!(!p("", "", false).talk_opens_live(&gemini), "conversations are off");
        assert!(!p("", "parakeet:v3", true).talk_opens_live(&gemini));
        assert!(!p("ollama", "", true).talk_opens_live(&gemini));
        assert!(p("ollama", "openai:gpt-transcribe", true).talk_opens_live(&gemini));
    }

    #[test]
    fn password_managers_are_kept_out_until_the_user_takes_them_off() {
        assert!(Prefs::default().excluded.contains(&"KeePassXC".to_string()));
        assert_eq!(Prefs::default().check(), Ok(()));
        let older: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(older.excluded.len(), 6, "settings from before the list");
        let emptied: Prefs = serde_json::from_str(r#"{"excluded": []}"#).unwrap();
        assert!(emptied.excluded.is_empty());
    }

    #[test]
    fn the_brain_gets_only_what_was_chosen() {
        assert!(Prefs::default().brain_env().is_empty());
        let chosen = Prefs {
            speech: "parakeet:v3".into(),
            language: "es".into(),
            caution: "more".into(),
            pause_ms: 1000,
            ..Prefs::default()
        };
        assert_eq!(chosen.check(), Ok(()));
        assert_eq!(
            chosen.brain_env(),
            [
                ("OPENDIVE_RISK_THRESHOLD", "0.4".to_string()),
                ("OPENDIVE_LIVE_SILENCE_MS", "1000".to_string()),
                ("OPENDIVE_STT", "parakeet:v3".to_string()),
                ("OPENDIVE_STT_LANGUAGE", "es".to_string())
            ]
        );
        let odd = Prefs {
            speech: "--help".into(),
            ..Prefs::default()
        };
        assert!(odd.check().is_err());
    }

    #[test]
    fn the_demo_is_chosen_never_picked_and_never_acts() {
        let mut s = Settings {
            mode: Mode::Background,
            ..Default::default()
        };
        assert_eq!(s.prefs.provider_spec(&with(&[])), None);
        s.prefs.provider = "fake".into();
        assert_eq!(s.prefs.provider_spec(&with(&[])).unwrap(), "fake:demo");
        assert!(s.prefs.recipients(&with(&[])).is_empty());
        assert_eq!(s.effective_mode(), Mode::DryRun);
        s.mode = Mode::Guide;
        assert_eq!(s.effective_mode(), Mode::Guide);
    }

    #[test]
    fn only_careful_is_told_to_the_brain() {
        let mut prefs = Prefs::default();
        let careful = |p: &Prefs| p.brain_env().iter().any(|(name, _)| *name == "OPENDIVE_CAREFUL");
        assert!(!careful(&prefs));
        prefs.careful = true;
        assert!(careful(&prefs));
    }

    #[test]
    fn consent_must_cover_every_recipient() {
        let google = vec!["Google".to_string()];
        let mut s = Settings::default();
        assert!(!s.covered(&[]), "staying on this PC still needs a first yes");
        s.accepted = Some(google.clone());
        assert!(s.covered(&google) && s.covered(&[]));
        let both = vec!["Google".to_string(), "OpenAI".to_string()];
        assert_eq!(s.unaccepted(&both), ["OpenAI"]);
        assert!(!s.covered(&both));
    }

    #[test]
    fn shortcuts_must_parse_differ_and_leave_typing_alone() {
        assert!(Prefs::default().check().is_ok());
        assert!(parse_shortcut("F9").is_ok());
        for bad in ["", "Space", "Shift+A", "Ctrl+Nope"] {
            assert!(parse_shortcut(bad).is_err(), "{bad}");
        }
        let same = Prefs {
            talk_key: "Alt+Ctrl+Space".into(),
            box_key: "Ctrl+Alt+Space".into(),
            ..Prefs::default()
        };
        assert!(same.check().is_err());
    }
}
