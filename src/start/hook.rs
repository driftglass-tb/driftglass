//! Notices taps of the Windows key, and keeps Windows' own Start menu from opening
//! because of them.

use crate::bar::NO_KEY;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// While this is off, the key does what Windows does with it.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Marks the keys that we press ourselves.
const OURS: usize = 0x5461_736B;

thread_local! {
    /// The Windows key is down, and nothing else was pressed since.
    static ALONE: Cell<bool> = const { Cell::new(false) };
}

/// Every key press waits for this, so it has a thread that does nothing else.
pub fn start() {
    std::thread::spawn(|| unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let Ok(_hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0) else { return };
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
    });
}

unsafe extern "system" fn on_key(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let is_down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if key.dwExtraInfo != OURS && was_tap(VIRTUAL_KEY(key.vkCode as u16), is_down) {
            super::toggle();
            return LRESULT(1); // `let_go` already did this one
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Follows the keys. True if this one was the end of a tap that is for us.
fn was_tap(key: VIRTUAL_KEY, is_down: bool) -> bool {
    if key != VK_LWIN && key != VK_RWIN {
        // Bringing out the docks by holding the key also ends up here, see `NO_KEY`.
        if is_down {
            ALONE.set(false);
        }
        return false;
    }
    if is_down {
        // It repeats while it's held. This isn't counted as down yet the first time.
        if unsafe { GetAsyncKeyState(key.0 as i32) } >= 0 {
            ALONE.set(true);
        }
        return false;
    }
    if !ALONE.replace(false) || !ENABLED.load(Ordering::Relaxed) {
        return false;
    }
    let_go(key);
    true
}

/// Lets go of the Windows key, after another key so that Windows doesn't see a tap.
fn let_go(win: VIRTUAL_KEY) {
    let input = |key, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: key, dwFlags: flags, dwExtraInfo: OURS, ..Default::default() },
        },
    };
    let inputs = [
        input(NO_KEY, KEYBD_EVENT_FLAGS(0)),
        input(NO_KEY, KEYEVENTF_KEYUP),
        input(win, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY),
    ];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}
