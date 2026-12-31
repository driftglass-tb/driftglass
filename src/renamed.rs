//! Until version 0.1.0 this app was called TaskbarApp. This takes over what that left.

use crate::autostart;
use std::path::Path;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegRenameKey};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::{HSTRING, PCWSTR, w};

const OLD: &str = "TaskbarApp";
const NEW: &str = "Driftglass";

/// Whether the old version is running. If it isn't, it can't start while this process is.
pub fn is_old_running() -> bool {
    // The handle is kept until the process exits.
    unsafe { CreateMutexW(None, true, w!("Local\\TaskbarApp")).is_err() || GetLastError() == ERROR_ALREADY_EXISTS }
}

/// Moves the settings, widgets, pins and extensions. Does nothing if there are new ones.
/// Not while the old version is running.
pub fn take_over() {
    rename_key(w!("Software\\TaskbarApp"), NEW);
    if let Some(roaming) = std::env::var_os("APPDATA") {
        rename_folder(Path::new(&roaming));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        // Only what the web engine can make again. The pictures next to it belong to
        // notifications that Windows still has to show.
        let old = Path::new(&local).join(OLD);
        let _ = std::fs::remove_dir_all(old.join("WebView2"));
        let _ = std::fs::remove_dir(old); // if that was all
    }
    autostart::take_over();
}

/// Until version 0.8.1 the panels were web pages. Removes what the web engine kept for those,
/// which was never anything that someone made.
pub fn forget_web_engine() {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let _ = std::fs::remove_dir_all(Path::new(&local).join(NEW).join("WebView2"));
    }
}

/// Fails if there's nothing to rename, or already one with the new name. Both are fine.
fn rename_key(key: PCWSTR, name: &str) {
    let _ = unsafe { RegRenameKey(HKEY_CURRENT_USER, key, &HSTRING::from(name)) };
}

fn rename_folder(base: &Path) {
    let (old, new) = (base.join(OLD), base.join(NEW));
    if !new.exists() {
        let _ = std::fs::rename(old, new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::*;

    #[test]
    fn moves_files_but_never_over_new_ones() {
        let base = std::env::temp_dir().join(format!("driftglass-renamed-{}", std::process::id()));
        std::fs::create_dir_all(base.join(OLD)).unwrap();
        std::fs::write(base.join(OLD).join("start.txt"), "old").unwrap();
        rename_folder(&base);
        let read = || std::fs::read_to_string(base.join(NEW).join("start.txt")).unwrap();
        assert!(read() == "old" && !base.join(OLD).exists());
        std::fs::create_dir_all(base.join(OLD)).unwrap();
        rename_folder(&base);
        assert!(read() == "old" && base.join(OLD).exists());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn moves_settings_but_never_over_new_ones() {
        let root = format!("Software\\DriftglassTest{}", std::process::id());
        let key = |name: &str| HSTRING::from(format!("{root}\\{name}"));
        let write = |name: &str, value: u32| unsafe {
            let data = Some((&raw const value).cast());
            RegSetKeyValueW(HKEY_CURRENT_USER, &key(name), w!("Value"), REG_DWORD.0, data, 4).ok().unwrap();
        };
        let read = |name: &str| {
            let (mut value, mut size) = (0u32, 4u32);
            let data = Some((&raw mut value).cast());
            let kind = RRF_RT_REG_DWORD;
            unsafe { RegGetValueW(HKEY_CURRENT_USER, &key(name), w!("Value"), kind, None, data, Some(&mut size)) }
                .is_ok()
                .then_some(value)
        };
        write(OLD, 7);
        rename_key(PCWSTR(key(OLD).as_ptr()), NEW);
        assert_eq!((read(OLD), read(NEW)), (None, Some(7)));
        write(OLD, 8);
        rename_key(PCWSTR(key(OLD).as_ptr()), NEW);
        assert_eq!(read(NEW), Some(7));
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&root)) };
    }
}
