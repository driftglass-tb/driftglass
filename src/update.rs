//! Updates the app from its own settings.
//!
//! The newest release on GitHub has the `.exe`, with a checksum. A program that's running
//! can't be overwritten, but it can be renamed. So the old one steps aside, the new one
//! takes its name, and that one then closes the old one and starts.

use crate::panel::quote;
use crate::start::catalog::sha256;
use crate::{http, panel, settings};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::Data::Json::JsonObject;
use windows::Win32::Foundation::{CloseHandle, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use windows::core::{HSTRING, PCWSTR, w};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Tells a new version that it was started to replace the running one.
pub const REPLACE: &str = "--replace";

const LATEST: &str = "https://api.github.com/repos/driftglass-tb/driftglass/releases/latest";
/// Where the files of a release have to be.
const FILES: &str = "https://github.com/driftglass-tb/driftglass/releases/download/";
const FILE: &str = "driftglass.exe";
const LARGEST: usize = 50 << 20;

/// How long the old version gets to close.
const CLOSE_TIME_MS: u32 = 10_000;
const HELPERS_TIME: Duration = Duration::from_secs(3);

struct Release {
    version: String,
    url: String,
    sha256: String,
}

/// Gets something from GitHub.
fn fetch(url: &str) -> Result<Vec<u8>, String> {
    // For trying out an update before it's released: a folder with `latest.json` and the app.
    #[cfg(debug_assertions)]
    if let Some(folder) = std::env::var_os("DRIFTGLASS_UPDATE") {
        let file = if url == LATEST { "latest.json" } else { FILE };
        return std::fs::read(Path::new(&folder).join(file)).map_err(|error| error.to_string());
    }
    http::download(url, LARGEST).map_err(|error| format!("Could not get it from GitHub: {}", error.message()))
}

/// The newest version, as JSON: its number, and whether it's newer than this one.
pub fn check() -> Result<String, String> {
    let release = read(&fetch(LATEST)?)?;
    let is_newer = is_newer(&release.version, VERSION);
    Ok(format!("{{\"version\":{},\"newer\":{is_newer}}}", quote(&release.version)))
}

/// Puts the newest version in the place of this one and starts it. It then closes us.
pub fn install() -> Result<String, String> {
    let release = read(&fetch(LATEST)?)?;
    if !is_newer(&release.version, VERSION) {
        return Err("This is already the latest version.".into());
    }
    let bytes = fetch(&release.url)?;
    if !bytes.starts_with(b"MZ") || sha256(&bytes).map_err(|error| error.message())? != release.sha256 {
        return Err("The download was damaged, so nothing was changed. Try again.".into());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let old = swap(&exe, &bytes)
        .map_err(|error| format!("Could not replace {}: {error}", exe.display()))?;
    if let Err(error) = Command::new(&exe).arg(REPLACE).spawn() {
        // Security software may refuse it, for example.
        let _ = std::fs::remove_file(&exe).and_then(|()| std::fs::rename(old, &exe));
        return Err(format!("The new version didn't start, so nothing was changed: {error}"));
    }
    register(&exe, &release.version);
    Ok(release.version)
}

fn read(json: &[u8]) -> Result<Release, String> {
    let unknown = |_| "GitHub gave an answer that this version doesn't understand.".to_string();
    let json = JsonObject::Parse(&HSTRING::from(&*String::from_utf8_lossy(json))).map_err(unknown)?;
    let text = |object: &JsonObject, name: &str| {
        object.GetNamedString(&HSTRING::from(name)).map(|text| text.to_string())
    };
    let tag = text(&json, "tag_name").map_err(unknown)?;
    let assets = json.GetNamedArray(&HSTRING::from("assets")).map_err(unknown)?;
    let file = assets
        .into_iter()
        .filter_map(|asset| asset.GetObject().ok())
        .find(|asset| text(asset, "name").is_ok_and(|name| name == FILE));
    // They're added a moment after the release itself.
    let file = file.ok_or("The latest release isn't complete yet. Try again in a few minutes.")?;
    let (url, digest) = (text(&file, "browser_download_url"), text(&file, "digest"));
    let (url, digest) = (url.map_err(unknown)?, digest.map_err(unknown)?);
    match digest.strip_prefix("sha256:") {
        Some(sha256) if url.starts_with(FILES) => Ok(Release {
            version: tag.trim_start_matches('v').to_string(),
            url,
            sha256: sha256.to_lowercase(),
        }),
        _ => Err("The latest release can't be checked, so it can't be installed from here.".into()),
    }
}

/// False for anything that isn't an ordinary version such as 1.2.3.
fn is_newer(version: &str, than: &str) -> bool {
    let parts = |version: &str| -> Option<Vec<u32>> {
        let parts: Vec<u32> = version.split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
        (parts.len() == 3).then_some(parts)
    };
    matches!((parts(version), parts(than)), (Some(new), Some(old)) if new > old)
}

/// What the names of old versions next to `exe` start with.
fn old_prefix(exe: &Path) -> Option<String> {
    Some(format!("{}.old-", exe.file_stem()?.to_str()?))
}

/// Replaces `exe`, which may be running. Returns where the old one is now.
fn swap(exe: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let prefix = old_prefix(exe).ok_or(std::io::ErrorKind::InvalidInput)?;
    let new = exe.with_extension("new.exe");
    let old = exe.with_file_name(format!("{prefix}{VERSION}.exe"));
    // In full before anything is renamed.
    if let Err(error) = std::fs::write(&new, bytes) {
        let _ = std::fs::remove_file(&new);
        return Err(error);
    }
    let renamed = std::fs::rename(exe, &old).and_then(|()| {
        std::fs::rename(&new, exe).inspect_err(|_| {
            let _ = std::fs::rename(&old, exe);
        })
    });
    if renamed.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    renamed.map(|()| old)
}

/// Removes what earlier updates left. One that's still running, such as for a timer, stays
/// until the next time.
pub fn clean_up() {
    if let Ok(exe) = std::env::current_exe() {
        clean_up_after(&exe);
    }
}

fn clean_up_after(exe: &Path) {
    let (Some(folder), Some(prefix)) = (exe.parent(), old_prefix(exe)) else { return };
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name();
        if name.to_str().is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".exe")) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Closes the running version and waits until it's gone. False if it doesn't go.
pub fn close_running() -> bool {
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("DriftglassBar"), w!("Driftglass")) {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            // If it can't be opened, it has just ended.
            if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                // It then gives the Windows taskbar back, as with Exit.
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                let ended = WaitForSingleObject(process, CLOSE_TIME_MS) == WAIT_OBJECT_0;
                let _ = CloseHandle(process);
                if !ended {
                    return false;
                }
            }
        }
    }
    // Its settings window closes with it, and its watchdog also brings the taskbar back.
    let start = Instant::now();
    while panel::are_settings_open() && start.elapsed() < HELPERS_TIME {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(500));
    true
}

/// Tells Windows' list of installed apps about the new version, if this copy is on it. Our own
/// installer and VlyGet each have their own entry.
fn register(exe: &Path, version: &str) {
    for name in ["Driftglass", "VlyGet.driftglass"] {
        register_in(&format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{name}"), exe, version);
    }
}

fn register_in(key: &str, exe: &Path, version: &str) {
    let key = HSTRING::from(key);
    let folder = settings::read_text(PCWSTR(key.as_ptr()), w!("InstallLocation"));
    if folder.is_some_and(|folder| exe.parent() == Some(Path::new(&folder))) {
        let version = HSTRING::from(version);
        let bytes = (version.len() + 1) * 2; // UTF-16, including the terminator
        let data = Some(version.as_ptr().cast());
        let _ = unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, &key, w!("DisplayVersion"), REG_SZ.0, data, bytes as u32)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_which_version_is_newer() {
        assert!(is_newer("0.10.0", "0.9.9") && is_newer("1.0.0", "0.9.9") && is_newer("0.2.1", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.2.0") && !is_newer("0.1.9", "0.2.0"));
        for odd in ["", "1", "2.0", "2.0.0-beta", "latest", "9.9.9.9"] {
            assert!(!is_newer(odd, "0.2.0"), "{odd}");
        }
        assert!(is_newer("999.0.0", VERSION), "our own version has to be an ordinary one");
    }

    #[test]
    fn only_accepts_releases_that_can_be_checked() {
        let release = |url: &str, digest: &str| {
            read(format!(
                r#"{{"tag_name":"v1.2.3","assets":[{{"name":"Driftglass-Setup.exe"}},
                   {{"name":"driftglass.exe","browser_download_url":"{url}","digest":{digest}}}]}}"#
            ).as_bytes())
        };
        let url = format!("{FILES}v1.2.3/driftglass.exe");
        let good = release(&url, r#""sha256:AB12""#).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!((good.version.as_str(), good.url, good.sha256.as_str()), ("1.2.3", url.clone(), "ab12"));
        assert!(release(&url, "null").is_err());
        assert!(release(&url, r#""md5:ab12""#).is_err());
        assert!(release("https://example.com/driftglass.exe", r#""sha256:ab12""#).is_err());
        assert!(read(br#"{"tag_name":"v1.2.3","assets":[]}"#).is_err_and(|error| error.contains("isn't complete")));
        assert!(read(b"<html>").is_err());
    }

    #[test]
    #[ignore] // needs the internet
    fn downloads_the_latest_release() {
        let release = read(&fetch(LATEST).unwrap()).unwrap_or_else(|error| panic!("{error}"));
        let bytes = fetch(&release.url).unwrap();
        assert!(bytes.starts_with(b"MZ"));
        assert_eq!(sha256(&bytes).unwrap(), release.sha256);
    }

    #[test]
    fn only_registers_the_copy_that_is_listed() {
        let key = format!("Software\\DriftglassTestUpdate{}", std::process::id());
        let write = |name, text: &str| unsafe {
            let text = HSTRING::from(text);
            let (data, bytes) = (Some(text.as_ptr().cast()), (text.len() as u32 + 1) * 2);
            RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(&key), name, REG_SZ.0, data, bytes).ok().unwrap();
        };
        let version = || settings::read_text(PCWSTR(HSTRING::from(&key).as_ptr()), w!("DisplayVersion"));
        write(w!("InstallLocation"), "C:\\apps\\driftglass\\current");
        write(w!("DisplayVersion"), "1.0.0");
        register_in(&key, Path::new("C:\\other\\driftglass.exe"), "1.1.0");
        assert_eq!(version().as_deref(), Some("1.0.0"));
        register_in(&key, Path::new("C:\\apps\\driftglass\\current\\driftglass.exe"), "1.1.0");
        assert_eq!(version().as_deref(), Some("1.1.0"));
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&key)) };
    }

    #[test]
    fn replaces_a_program_while_it_runs() {
        let folder = std::env::temp_dir().join(format!("driftglass-update-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("app.exe");
        let system = std::env::var("WINDIR").unwrap() + "\\System32\\PING.EXE";
        std::fs::copy(system, &exe).unwrap();
        let quiet = std::process::Stdio::null;
        let mut running = Command::new(&exe).args(["-n", "30", "127.0.0.1"]).stdout(quiet()).spawn().unwrap();
        assert!(std::fs::write(&exe, "new").is_err(), "it's running, so it can't be overwritten");

        let old = swap(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        clean_up_after(&exe);
        assert!(old.exists(), "still running");
        running.kill().unwrap();
        running.wait().unwrap();
        std::fs::write(folder.join("app.older.exe"), "someone else's").unwrap();
        clean_up_after(&exe);
        let mut left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|file| file.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["app.exe", "app.older.exe"]);
        let _ = std::fs::remove_dir_all(folder);
    }
}
