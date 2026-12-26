//! Timers started in the widgets panel. Each waits in its own tiny process, so
//! that the panel can be closed in the meantime.

use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MB_ICONINFORMATION, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
};
use windows::core::{HSTRING, w};

/// Longest single wait. Waking up now and then keeps the timer right after sleep.
const MAX_WAIT_MS: u64 = 5_000;

fn event_name(id: &str) -> HSTRING {
    HSTRING::from(format!("Local\\TaskbarAppTimer-{id}"))
}

fn is_valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

pub fn start(id: &str, ends_at_ms: u64) -> bool {
    is_valid(id)
        && std::env::current_exe()
            .and_then(|exe| Command::new(exe).args(["--timer", id, &ends_at_ms.to_string()]).spawn())
            .is_ok()
}

pub fn cancel(id: &str) {
    if !is_valid(id) {
        return;
    }
    unsafe {
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &event_name(id)) {
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
    }
}

/// The waiting process. Ends early, silently, if it's cancelled.
pub fn wait(id: &str, ends_at_ms: u64) {
    let Ok(cancelled) = (unsafe { CreateEventW(None, true, false, &event_name(id)) }) else { return };
    loop {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_millis() as u64);
        let left = ends_at_ms.saturating_sub(now);
        if left == 0 {
            break;
        }
        if unsafe { WaitForSingleObject(cancelled, left.min(MAX_WAIT_MS) as u32) } != WAIT_TIMEOUT {
            return;
        }
    }
    // This also plays the user's notification sound.
    let style = MB_ICONINFORMATION | MB_TOPMOST | MB_SETFOREGROUND;
    unsafe { MessageBoxW(None, w!("Your timer has finished."), w!("Timer"), style) };
}
