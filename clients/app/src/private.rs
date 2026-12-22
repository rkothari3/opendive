use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR, Result};

pub fn protect(path: &Path) -> Result<()> {
    let inherit = if path.is_dir() { "OICI" } else { "" };
    let user = user_sid()?;
    let sddl = format!("D:P(A;{inherit};FA;;;{user})(A;{inherit};FA;;;SY)(A;{inherit};FA;;;BA)");
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: valid strings and out pointers; the descriptor is freed once.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl), SDDL_REVISION_1, &mut sd, None)?;
        let (mut present, mut defaulted) = Default::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let done = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted).and_then(|()| {
            SetNamedSecurityInfoW(
                &HSTRING::from(path.as_os_str()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(dacl),
                None,
            )
            .ok()
        });
        LocalFree(Some(HLOCAL(sd.0)));
        done
    }
}

fn user_sid() -> Result<String> {
    let mut token = HANDLE::default();
    let mut buf = [0u64; 32];
    let mut size = 0;
    // SAFETY: the buffer is aligned and as long as said; TOKEN_USER starts it.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &mut size,
        );
        let _ = CloseHandle(token);
        read?;
        let mut text = PWSTR::null();
        ConvertSidToStringSidW((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text)?;
        let sid = text.to_string().unwrap_or_default();
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(sid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_protected_folder_drops_every_other_account() {
        let dir = std::env::temp_dir().join(format!("opendive-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.jsonl"), "x").unwrap();
        let icacls = |args: &[&str], path: &Path| {
            let out = std::process::Command::new("icacls")
                .arg(path)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        icacls(&["/grant", "*S-1-1-0:(OI)(CI)R"], &dir);
        protect(&dir).unwrap();
        let folder = icacls(&[], &dir);
        assert!(!folder.contains("Everyone") && !folder.contains("(I)"), "{folder}");
        let file = icacls(&[], &dir.join("old.jsonl"));
        assert!(!file.contains("Everyone"), "what it already held too: {file}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
