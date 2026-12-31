//! "Start at login", stored in the current user's Run registry key.

use crate::settings;
use std::path::Path;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, w};

const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("Driftglass");

/// From before this app was renamed.
const OLD_NAME: PCWSTR = w!("TaskbarApp");

/// Starts this one at login instead of the old one.
pub fn take_over() {
    if has(OLD_NAME) {
        if !is_enabled() {
            toggle();
        }
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, OLD_NAME) };
    }
}

pub fn is_enabled() -> bool {
    has(NAME)
}

fn has(name: PCWSTR) -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_SZ, None, None, None) }.is_ok()
}

/// Before this copy is removed. Another copy that starts at login keeps doing that.
pub fn turn_off_for_this_copy() {
    let command = settings::read_text(KEY, NAME);
    if let (Some(command), Ok(exe)) = (command, std::env::current_exe())
        && starts(&command, &exe)
    {
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME) };
    }
}

fn starts(command: &str, exe: &Path) -> bool {
    command.trim_matches('"').to_lowercase() == exe.to_string_lossy().to_lowercase()
}

pub fn toggle() {
    unsafe {
        if is_enabled() {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME);
        } else if let Ok(exe) = std::env::current_exe() {
            let command = HSTRING::from(format!("\"{}\"", exe.display()));
            let bytes = (command.len() + 1) * 2; // UTF-16, including the terminator
            let data = Some(command.as_ptr().cast());
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, KEY, NAME, REG_SZ.0, data, bytes as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_whether_a_command_starts_this_copy() {
        let exe = Path::new("C:\\apps\\driftglass\\current\\driftglass.exe");
        assert!(starts("\"C:\\Apps\\driftglass\\current\\driftglass.exe\"", exe));
        assert!(!starts("\"C:\\Programs\\Driftglass\\driftglass.exe\"", exe));
    }
}
