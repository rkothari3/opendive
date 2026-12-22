use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::cli::{self, Slot};
use crate::sys;

const CHECK: Duration = Duration::from_secs(60);
const DOWNLOAD: Duration = Duration::from_secs(30 * 60);

static INSTALL: Slot = Slot::new();

fn answer(out: &str) -> Result<Value, String> {
    let said: Value = out
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str(l).ok())
        .ok_or("OpenDive could not check for a new version.")?;
    match said["error"].as_str() {
        Some(why) => Err(why.into()),
        None => Ok(said),
    }
}

fn found(said: &Value) -> Value {
    if said["status"] == "available" {
        return json!({ "version": said["version"], "notes": said["notes_url"] });
    }
    let why = match said["status"].as_str() {
        Some("up_to_date") => "You have the newest version.",
        _ => said["message"]
            .as_str()
            .unwrap_or("There is no new version for this PC."),
    };
    json!({ "message": why })
}

pub fn check() -> Result<Value, String> {
    let said = cli::run(
        &["update", "check", "--json", "--current", env!("CARGO_PKG_VERSION")],
        CHECK,
    )?;
    answer(&said.out).map(|v| found(&v))
}

fn installer(said: &Value, dir: &Path) -> Result<PathBuf, String> {
    let path = PathBuf::from(said["path"].as_str().unwrap_or_default());
    let exe = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if exe && path.parent() == Some(dir) {
        Ok(path)
    } else {
        Err("The download was not an installer, so it was not opened.".into())
    }
}

/// Hashes the installer and keeps it open with write and delete shut to others, so the
/// bytes checked are the bytes opened. The returned handle must live until `sys::open`.
fn verified_and_held(path: &Path, expected_sha256: &str) -> Result<File, String> {
    const FILE_SHARE_READ: u32 = 0x1; // Win32 share flags; no write or delete share
    let refused = || "The installer does not match its verified SHA-256, so it was not opened.".to_string();
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|_| refused())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(|_| refused())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got == expected_sha256.to_ascii_lowercase() {
        Ok(file)
    } else {
        Err(refused())
    }
}

#[tauri::command(async)]
pub fn install_update(app: AppHandle) -> Result<(), String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("updates");
    let to = dir.to_string_lossy();
    let args = [
        "update",
        "download",
        "--json",
        "--current",
        env!("CARGO_PKG_VERSION"),
        "--to",
        &to,
    ];
    let Some(said) = INSTALL.run(&args, DOWNLOAD, |_| {})? else {
        return Ok(());
    };
    let said = answer(&said.out)?;
    let path = installer(&said, &dir)?;
    let _held = verified_and_held(&path, said["asset"]["sha256"].as_str().unwrap_or_default())?;
    sys::open(path.as_os_str())?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brains_answer_becomes_a_version_or_a_sentence() {
        let new = r#"{"status":"available","version":"2.1.0","notes_url":"https://x"}"#;
        assert_eq!(
            found(&answer(&format!("note\n{new}\n")).unwrap()),
            json!({ "version": "2.1.0", "notes": "https://x" })
        );
        let same = answer(r#"{"status":"up_to_date"}"#).unwrap();
        assert_eq!(found(&same)["message"], "You have the newest version.");
        let none = answer(r#"{"status":"no_key","message":"No key."}"#).unwrap();
        assert_eq!(found(&none)["message"], "No key.");
        assert_eq!(
            answer(r#"{"status":"error","error":"Offline."}"#),
            Err("Offline.".into())
        );
        assert!(answer("Traceback").is_err());
    }

    #[test]
    fn only_a_downloaded_installer_is_opened() {
        let dir = Path::new(r"C:\u\updates");
        let at = |p: &str| installer(&json!({ "path": p }), dir);
        assert!(at(r"C:\u\updates\OpenDive-setup.exe").is_ok());
        assert!(at(r"C:\u\updates\OpenDive.msi").is_err());
        assert!(at(r"C:\other\OpenDive-setup.exe").is_err());
        assert!(installer(&json!({}), dir).is_err());
    }

    #[test]
    fn the_installer_is_opened_only_if_its_hash_still_matches() {
        let path = std::env::temp_dir().join(format!("opendive-sha-test-{}.exe", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verified_and_held(&path, abc).is_ok());
        assert!(verified_and_held(&path, &abc.to_uppercase()).is_ok());
        assert!(verified_and_held(&path, &"0".repeat(64)).is_err());
        assert!(verified_and_held(&path, "").is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
