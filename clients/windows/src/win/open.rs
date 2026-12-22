use std::time::{Duration, Instant};

use opendive_client_core::links;
use opendive_client_core::privacy::TargetBinding;
use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{MOUSEEVENTF_MOVE, mouse_event};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
    SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHGetKnownFolderPath, SIGDN, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetLastActivePopup, GetWindowTextW, GetWindowThreadProcessId, SW_SHOWNORMAL,
    SetForegroundWindow,
};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, w};

use super::probe;
use crate::keys::EXTRA_INFO;
use crate::winlist;

const NOT_FOUND: &str = "open_not_found";

pub fn open(name: &str) -> Result<(), String> {
    let name = name.trim();
    if let Some(why) = links::link_error(name) {
        return Err(why.into());
    }
    if links::is_link(name) {
        return shell_thread(name, execute);
    }
    if is_path(name) {
        return shell_thread(&local_target(name).ok_or(links::REFUSED)?, execute);
    }
    let app = strip_exe(name);
    if let Ok(running) = winlist::find_target(&probe::windows(), app, &probe::image_path) {
        return bring_to_front(running);
    }
    shell_thread(app, |app| {
        if let Some(folder) = known_folder(app) {
            return execute(&path_of(&folder)?);
        }
        let apps = installed().map_err(|e| format!("open: {e}"))?;
        let names: Vec<&str> = apps.iter().map(|(name, _)| name.as_str()).collect();
        let ids: Vec<&str> = apps.iter().map(|(_, id)| id.as_str()).collect();
        let found = pick(&names, app)
            .or_else(|e| by_program(&ids, app).ok_or(e))
            .or_else(|e| pick(&names, app_name(app).ok_or(&e)?).map_err(|_| e))?;
        execute(&format!(r"shell:AppsFolder\{}", apps[found].1))
    })
}

fn is_path(name: &str) -> bool {
    name.as_bytes().get(1) == Some(&b':') || name.contains('\\')
}

const DOCUMENTS: &[&str] = &[
    "docx", "xlsx", "pptx", "pdf", "txt", "md", "rtf", "csv", "png", "jpg", "jpeg", "gif", "bmp", "webp", "mp3", "wav",
    "mp4",
];

fn local_target(name: &str) -> Option<String> {
    let path = name.replace('/', "\\");
    let drive = path
        .get(..3)
        .filter(|d| d.as_bytes()[0].is_ascii_alphabetic() && d.ends_with(":\\"))?;
    // SAFETY: a read-only query on a NUL-terminated string.
    let kind = unsafe { GetDriveTypeW(&HSTRING::from(drive)) };
    let local = matches!(kind, 2 | 3 | 6);
    let plain = !path.contains(".{") && !path[3..].contains(':') && !path.contains("..");
    let file = std::path::Path::new(&path);
    let document = file.is_file()
        && file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| DOCUMENTS.contains(&e.to_lowercase().as_str()));
    (local && plain && (file.is_dir() || document)).then_some(path)
}

pub fn wait_in_front(name: &str, before: u32, app_of: &dyn Fn(HWND) -> u32, stopped: &dyn Fn() -> bool) -> Option<u32> {
    if links::is_link(name) {
        return None;
    }
    let want = strip_exe(name.trim()).trim_end_matches(['\\', '/']);
    let want = want.rsplit(['\\', '/']).next().unwrap_or(want);
    let want = want.rsplit_once('.').map_or(want, |(stem, _)| stem);
    let end = Instant::now() + Duration::from_secs(5);
    let mut other: Option<(u32, Instant)> = None;
    while Instant::now() < end && !stopped() {
        // SAFETY: plain queries; a window that closed meanwhile has no title.
        let (front, title) = unsafe {
            let front = GetForegroundWindow();
            let mut text = [0u16; 512];
            let n = GetWindowTextW(front, &mut text).max(0) as usize;
            (front, String::from_utf16_lossy(&text[..n]))
        };
        let app = app_of(front);
        let image = probe::image_path(app).unwrap_or_default();
        if app != 0 && !winlist::is_frame_host_image(&image) {
            if shows(&title, want) || winlist::exe_matches(&image, want) {
                return Some(app);
            }
            match other {
                Some((seen, since)) if seen == app && since.elapsed() > Duration::from_millis(1200) => return None,
                Some((seen, _)) if seen == app => {}
                _ => other = (app != before).then(|| (app, Instant::now())),
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

pub fn raise_opened(name: &str) -> Result<Option<u32>, String> {
    let name = name.trim();
    if links::is_link(name) || is_path(name) {
        return Ok(None);
    }
    let want = strip_exe(name);
    let found = probe::windows()
        .into_iter()
        .filter(|(_, w)| w.on_screen)
        .find(|(raw, w)| {
            let mut text = [0u16; 512];
            // SAFETY: plain query; a window that closed meanwhile has no title.
            let n = unsafe { GetWindowTextW(probe::hwnd(*raw), &mut text) }.max(0) as usize;
            let image = probe::image_path(w.owner.pid).unwrap_or_default();
            shows(&String::from_utf16_lossy(&text[..n]), want) || winlist::exe_matches(&image, want)
        });
    let (_, window) = found.ok_or("off_target_window: the app has not come up yet; look again before typing")?;
    bring_to_front(window.owner)?;
    Ok(Some(window.owner.pid))
}

fn shows(title: &str, wanted: &str) -> bool {
    let wanted = wanted.split_once(" (").map_or(wanted, |(name, _)| name);
    let (have, want) = (words(title), words(wanted));
    !want.is_empty() && want.iter().all(|w| have.contains(w))
}

fn strip_exe(name: &str) -> &str {
    match name.len().checked_sub(4).and_then(|i| name.split_at_checked(i)) {
        Some((app, end)) if end.eq_ignore_ascii_case(".exe") => app,
        _ => name,
    }
}

fn words(name: &str) -> Vec<String> {
    let words = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    words.map(str::to_lowercase).collect()
}

fn pick(names: &[&str], wanted: &str) -> Result<usize, String> {
    let want = words(wanted);
    if want.is_empty() {
        return Err(NOT_FOUND.into());
    }
    if let Some(i) = names.iter().position(|n| words(n) == want) {
        return Ok(i);
    }
    let fits = |n: &str| {
        let have = words(n);
        let fits = want.iter().all(|w| have.contains(w)) && !have.iter().any(|w| w.starts_with("uninstall"));
        fits.then_some(have.len())
    };
    let sizes: Vec<Option<usize>> = names.iter().map(|n| fits(n)).collect();
    let best = sizes.iter().flatten().min().ok_or(NOT_FOUND)?;
    let found: Vec<usize> = (0..names.len()).filter(|i| sizes[*i] == Some(*best)).collect();
    match found[..] {
        [one] => Ok(one),
        _ => {
            let several: Vec<&str> = found.iter().take(5).map(|i| names[*i]).collect();
            Err(format!("{NOT_FOUND}: use one of these names: {}", several.join(", ")))
        }
    }
}

fn known_folder(name: &str) -> Option<GUID> {
    Some(match name.to_lowercase().trim_end_matches(" folder") {
        "downloads" => FOLDERID_Downloads,
        "documents" | "my documents" => FOLDERID_Documents,
        "desktop" => FOLDERID_Desktop,
        "pictures" => FOLDERID_Pictures,
        "music" => FOLDERID_Music,
        "videos" => FOLDERID_Videos,
        _ => return None,
    })
}

fn shell_thread<T: Send + 'static>(
    name: &str,
    run: impl FnOnce(&str) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let name = name.to_string();
    let work = move || {
        // SAFETY: paired with CoUninitialize below; `run` drops its COM objects before it returns.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_err() {
            return Err(format!("open: COM: {}", windows::core::Error::from(hr)));
        }
        let result = run(&name);
        // SAFETY: as above.
        unsafe { CoUninitialize() };
        result
    };
    std::thread::spawn(work)
        .join()
        .unwrap_or_else(|_| Err("open: the shell call failed".into()))
}

fn execute(target: &str) -> Result<(), String> {
    let file = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` and the string it points to outlive the call.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("open: {e}"))
}

fn take(s: PWSTR) -> Result<String, String> {
    // SAFETY: a NUL-terminated string from CoTaskMemAlloc, freed once.
    unsafe {
        let text = s.to_string();
        CoTaskMemFree(Some(s.0 as *const _));
        text.map_err(|e| e.to_string())
    }
}

fn path_of(folder: &GUID) -> Result<String, String> {
    // SAFETY: a read-only query; the result is freed by `take`.
    let path = unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) };
    take(path.map_err(|e| format!("open: {e}"))?)
}

/// The Start menu name of a Windows app whose program name does not lead to it.
fn app_name(program: &str) -> Option<&'static str> {
    Some(match program.to_lowercase().as_str() {
        "mspaint" => "Paint",
        "calc" => "Calculator",
        "wt" => "Terminal",
        "msedge" => "Microsoft Edge",
        "winword" => "Word",
        "powerpnt" => "PowerPoint",
        _ => return None,
    })
}

fn by_program(ids: &[&str], wanted: &str) -> Option<usize> {
    let hits: Vec<usize> = (0..ids.len())
        .filter(|&i| {
            let file = ids[i].rsplit(['\\', '/']).next().unwrap_or("");
            file.len() > 4 && strip_exe(file).eq_ignore_ascii_case(wanted) && strip_exe(file) != file
        })
        .collect();
    match hits[..] {
        [one] => Some(one),
        _ => None,
    }
}

fn installed() -> Result<Vec<(String, String)>, String> {
    let text = |item: &IShellItem, kind: SIGDN| {
        // SAFETY: a read-only query; the result is freed by `take`.
        unsafe { item.GetDisplayName(kind) }
            .map_err(|e| e.to_string())
            .and_then(take)
    };
    let mut apps = Vec::new();
    // SAFETY: COM calls on objects that live in this function, in this thread's apartment.
    unsafe {
        let folder: IShellItem =
            SHCreateItemFromParsingName(w!("shell:AppsFolder"), None).map_err(|e| e.to_string())?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems).map_err(|e| e.to_string())?;
        loop {
            let mut next = [None];
            items.Next(&mut next, None).map_err(|e| e.to_string())?;
            let [Some(item)] = next else { break };
            if let (Ok(name), Ok(id)) = (
                text(&item, SIGDN_NORMALDISPLAY),
                text(&item, SIGDN_PARENTRELATIVEPARSING),
            ) {
                apps.push((name, id));
            }
        }
    }
    Ok(apps)
}

pub fn bring_to_front(target: TargetBinding) -> Result<(), String> {
    let windows = probe::windows();
    let top = windows.iter().find(|(_, w)| w.owner == target).ok_or("stale_target")?;
    // SAFETY: plain calls on a window handle; a stale one fails harmlessly.
    let window = unsafe { GetLastActivePopup(probe::hwnd(top.0)) };
    if in_front(window) {
        return Ok(());
    }
    // SAFETY: as above.
    unsafe {
        mouse_event(MOUSEEVENTF_MOVE, 0, 0, 0, EXTRA_INFO);
        let _ = SetForegroundWindow(window);
    }
    if came_to_front(window) {
        return Ok(());
    }
    // SAFETY: as above; the input queues are detached again before returning.
    unsafe {
        let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let attached = front != 0 && front != me && AttachThreadInput(me, front, true).as_bool();
        let _ = BringWindowToTop(window);
        let _ = SetForegroundWindow(window);
        if attached && !AttachThreadInput(me, front, false).as_bool() {
            let _ = AttachThreadInput(me, front, false);
        }
    }
    if came_to_front(window) {
        Ok(())
    } else {
        Err("off_target_window: Windows did not bring the app to the front".into())
    }
}

fn in_front(window: HWND) -> bool {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() == window }
}

fn came_to_front(window: HWND) -> bool {
    (0..10).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        in_front(window)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_find_one_app_and_never_an_uninstaller() {
        let names = [
            "Excel",
            "Google Chrome",
            "Chrome Remote Desktop",
            "Uninstall Zoom",
            "Visual Studio Code",
            "Visual Studio 2022",
        ];
        assert_eq!(pick(&names, "excel"), Ok(0));
        assert_eq!(pick(&names, "Chrome"), Ok(1));
        assert_eq!(pick(&names, "Uninstall Zoom"), Ok(3));
        assert_eq!(pick(&names, "Zoom"), Err(NOT_FOUND.into()));
        assert_eq!(pick(&names, "\\\\server\\share\\x.exe"), Err(NOT_FOUND.into()));
        assert_eq!(pick(&names, "../"), Err(NOT_FOUND.into()));
        let both = pick(&names, "visual studio").unwrap_err();
        assert!(both.contains("Code, Visual Studio 2022"), "{both}");
        assert_eq!((strip_exe("Notepad.EXE"), strip_exe("é.x")), ("Notepad", "é.x"));
    }

    #[test]
    fn an_app_is_also_found_by_its_program_file() {
        let ids = [
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\charmap.exe",
            "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
        ];
        assert_eq!(by_program(&ids, "charmap"), Some(0));
        assert_eq!(by_program(&ids, "CHARMAP"), Some(0));
        assert_eq!(by_program(&ids, "notepad"), None);
        assert_eq!(by_program(&ids, "char"), None);
        assert_eq!(app_name("MSPaint"), Some("Paint"));
        assert_eq!(app_name("paint"), None);
    }

    #[test]
    fn a_path_opens_only_a_local_folder_or_document() {
        let dir = std::env::temp_dir().join(format!("opendive-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, ok) in [
            ("a.docx", true),
            ("a.DOCM", false),
            ("a.bat", false),
            ("a.lnk", false),
            ("a", false),
        ] {
            let file = dir.join(name);
            std::fs::write(&file, "x").unwrap();
            assert_eq!(local_target(file.to_str().unwrap()).is_some(), ok, "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(local_target("C:/Windows").as_deref(), Some("C:\\Windows"));
        for bad in [
            "C:\\Windows\\notepad.exe",
            "\\\\server\\share",
            "C:\\no such folder",
            "C:\\x.{ED7BA470-8E54-465E-825C-99712043E01C}",
            "C:\\Windows\\..\\Windows",
        ] {
            assert_eq!(local_target(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_window_shows_an_app_when_its_title_has_every_word() {
        assert!(shows("Document1 - Word", "word"));
        assert!(shows("Downloads - File Explorer", "Downloads"));
        assert!(!shows("Password manager", "word"));
        assert!(!shows("Calculator", ""));
        assert!(shows("IDLE Shell 3.13.1", "IDLE (Python 3.13 64-bit)"));
    }

    #[test]
    fn a_link_or_folder_that_opened_behind_is_left_to_the_front_check() {
        assert_eq!(raise_opened("https://example.com"), Ok(None));
        assert_eq!(raise_opened(r"C:\Windows"), Ok(None));
    }

    #[test]
    fn links_are_checked_before_anything_is_opened() {
        assert_eq!(open("file:///C:/x.exe"), Err(links::REFUSED.into()));
        assert_eq!(open("C:\\Windows\\notepad.exe"), Err(links::REFUSED.into()));
    }

    #[test]
    fn the_start_menu_and_known_folders_can_be_read() {
        let apps = shell_thread("", |_| installed()).unwrap();
        assert!(!apps.is_empty());
        assert!(apps.iter().all(|(name, id)| !name.is_empty() && !id.is_empty()));
        let folder = known_folder("Downloads folder").unwrap();
        assert!(path_of(&folder).unwrap().contains(":\\"));
    }
}
