use serde::Serialize;
use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
    CredReadW, CredWriteW,
};
use windows::core::{HSTRING, PWSTR};

pub const KEYS: [&str; 7] = [
    "GEMINI_API_KEY",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "OPENROUTER_API_KEY",
    "AI_GATEWAY_API_KEY",
    "DEEPSEEK_API_KEY",
    "OPENAI_COMPATIBLE_API_KEY",
];

pub const CHATGPT: &str = "SIWC";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Environment,
    Saved,
    Missing,
}

pub fn page(name: &str) -> Result<&'static str, String> {
    Ok(match name {
        "GEMINI_API_KEY" => "https://aistudio.google.com/apikey",
        "OPENAI_API_KEY" => "https://platform.openai.com/api-keys",
        "ANTHROPIC_API_KEY" => "https://platform.claude.com/settings/keys",
        "OPENROUTER_API_KEY" => "https://openrouter.ai/settings/keys",
        "AI_GATEWAY_API_KEY" => "https://vercel.com/ai-gateway",
        "DEEPSEEK_API_KEY" => "https://platform.deepseek.com/api_keys",
        _ => return Err("OpenDive does not use that key.".into()),
    })
}

fn known(name: &str) -> Result<String, String> {
    if KEYS.contains(&name) {
        Ok(format!("OpenDive/{name}"))
    } else {
        Err("OpenDive does not use that key.".into())
    }
}

pub fn source(name: &str) -> Source {
    if name == CHATGPT {
        return if exists(&format!("OpenDive/{CHATGPT}")) {
            Source::Saved
        } else {
            Source::Missing
        };
    }
    if std::env::var_os(name).is_some_and(|v| !v.is_empty()) {
        Source::Environment
    } else if known(name).is_ok_and(|target| exists(&target)) {
        Source::Saved
    } else {
        Source::Missing
    }
}

pub(crate) fn key(name: &str) -> Option<String> {
    let set = std::env::var(name).ok().map(|v| v.trim().to_string());
    set.filter(|v| !v.is_empty()).or_else(|| read(&known(name).ok()?))
}

fn read(target: &str) -> Option<String> {
    let mut found = std::ptr::null_mut();
    unsafe { CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut found) }.ok()?;
    let c: &CREDENTIALW = unsafe { &*found };
    let blob = if c.CredentialBlob.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize) }
    };
    let units: Vec<u16> = blob.as_chunks::<2>().0.iter().map(|&b| u16::from_le_bytes(b)).collect();
    unsafe { CredFree(found.cast()) };
    String::from_utf16(&units).ok()
}

pub fn save(name: &str, key: &str) -> Result<(), String> {
    write(&known(name)?, key)
}

pub fn remove(name: &str) -> Result<(), String> {
    delete(&known(name)?)
}

fn write(target: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Paste a key first.".into());
    }
    if key.chars().any(|c| !c.is_ascii_graphic()) {
        return Err("That does not look like a key: it has spaces or unusual characters.".into());
    }
    if key.len() * 2 > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err("That is too long to be a key.".into());
    }
    let mut target: Vec<u16> = target.encode_utf16().chain([0]).collect();
    let mut blob: Vec<u8> = key.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    let wrote = unsafe { CredWriteW(&credential, 0) };
    blob.fill(0);
    wrote.map_err(|e| format!("Windows could not save the key: {}", e.message()))
}

fn exists(target: &str) -> bool {
    let mut found = std::ptr::null_mut();
    let read = unsafe { CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut found) };
    if !found.is_null() {
        unsafe { CredFree(found.cast()) };
    }
    read.is_ok()
}

fn delete(target: &str) -> Result<(), String> {
    match unsafe { CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, None) } {
        Err(e) if e.code() != ERROR_NOT_FOUND.to_hresult() => {
            Err(format!("Windows could not remove the key: {}", e.message()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_saved_found_and_removed() {
        let target = format!("OpenDive-test/{}", std::process::id());
        assert!(!exists(&target));
        write(&target, " not-a-real-key \n").unwrap();
        assert!(exists(&target));
        assert_eq!(read(&target).as_deref(), Some("not-a-real-key"));
        delete(&target).unwrap();
        assert!(!exists(&target));
        delete(&target).unwrap();
    }

    #[test]
    fn bad_input_never_reaches_the_store() {
        let target = format!("OpenDive-test/bad-{}", std::process::id());
        for bad in ["", "   ", "two words", "caf\u{e9}", &"x".repeat(1281)] {
            assert!(write(&target, bad).is_err());
        }
        assert!(!exists(&target));
        assert!(save("PATH", "x").is_err());
        assert!(page("PATH").is_err());
        assert!(
            KEYS.iter()
                .all(|&k| page(k).is_ok() || k == "OPENAI_COMPATIBLE_API_KEY")
        );
        assert!(remove("SOMETHING_ELSE").is_err());
    }
}
