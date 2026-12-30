//! Lets us see the Windows key over apps that run as administrator.
//!
//! While one of those has focus, Windows keeps the keys from our hook. Global shortcuts still
//! arrive, so one for the Windows key itself says that it went down. We then take the focus
//! until it's let go or another key is pressed, which makes the hook work as usual.

use std::cell::Cell;
use std::ffi::c_void;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Owned, w};

const KEYS: [VIRTUAL_KEY; 2] = [VK_LWIN, VK_RWIN];

thread_local! {
    /// Never visible. Has the focus while we borrow it.
    static HOLDER: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// Whose focus it is.
    static LENDER: Cell<Option<HWND>> = const { Cell::new(None) };
    static LISTENING: Cell<bool> = const { Cell::new(false) };
}

/// For the thread with the keyboard hook. It has to handle messages.
pub fn start() {
    let style = (WS_EX_TOOLWINDOW, WS_POPUP);
    let holder = unsafe {
        CreateWindowExW(style.0, w!("Static"), None, style.1, 0, 0, 0, 0, None, None, None, None)
    };
    let Ok(holder) = holder else { return };
    HOLDER.set(holder);
    let event = EVENT_SYSTEM_FOREGROUND;
    unsafe { SetWinEventHook(event, event, None, Some(on_focus), 0, 0, WINEVENT_OUTOFCONTEXT) };
    listen(is_above_us(unsafe { GetForegroundWindow() }));
}

unsafe extern "system" fn on_focus(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    let front = unsafe { GetForegroundWindow() };
    if front == HOLDER.get() {
        return;
    }
    LENDER.set(None); // went elsewhere, so there's nothing to give back
    listen(is_above_us(front));
}

/// Only while it's needed, because the app with focus doesn't get to see these presses.
fn listen(on: bool) {
    #[cfg(test)]
    let on = on || tests::ALWAYS_LISTEN.load(std::sync::atomic::Ordering::Relaxed);
    if LISTENING.replace(on) == on {
        return;
    }
    for key in KEYS {
        let id = key.0 as i32;
        unsafe {
            let _ = if on {
                RegisterHotKey(None, id, MOD_WIN | MOD_NOREPEAT, key.0 as u32)
            } else {
                UnregisterHotKey(None, id)
            };
        }
    }
}

/// The Windows key went down without the hook noticing. True if it will notice the rest.
pub fn borrow_focus(key: VIRTUAL_KEY) -> bool {
    #[cfg(test)]
    std::thread::sleep(std::time::Duration::from_millis(50)); // see the test
    let front = unsafe { GetForegroundWindow() };
    if LENDER.get().is_some() || !is_above_us(front) {
        return false;
    }
    LENDER.set(Some(front));
    let _ = unsafe { SetForegroundWindow(HOLDER.get()) };
    let is_held = unsafe { GetAsyncKeyState(key.0 as i32) } < 0;
    if unsafe { GetForegroundWindow() } != HOLDER.get() || !is_held {
        return_focus();
        return false;
    }
    true
}

/// Before anything acts on the key that ended it, like snapping the window with focus.
pub fn return_focus() {
    if let Some(lender) = LENDER.take()
        && unsafe { GetForegroundWindow() } == HOLDER.get()
    {
        let _ = unsafe { SetForegroundWindow(lender) };
    }
}

/// True if Windows keeps us from seeing the keys for this window.
fn is_above_us(hwnd: HWND) -> bool {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut id)) };
    if id == 0 {
        return false;
    }
    let theirs = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }
        .ok()
        .and_then(|process| {
            let level = level_of(process);
            let _ = unsafe { CloseHandle(process) };
            level
        });
    // The ones we can't even ask are services and the like.
    theirs.is_none_or(|theirs| level_of(unsafe { GetCurrentProcess() }) < Some(theirs))
}

/// How much Windows trusts this process: higher for administrators.
fn level_of(process: HANDLE) -> Option<u32> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let token = Owned::new(token);
        let mut buffer = [0u64; 16]; // aligned for the label, with its SID behind it
        let place = buffer.as_mut_ptr().cast::<c_void>();
        let size = size_of_val(&buffer) as u32;
        GetTokenInformation(*token, TokenIntegrityLevel, Some(place), size, &mut 0).ok()?;
        let sid = (*place.cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        Some(*GetSidSubAuthority(sid, last as u32))
    }
}

/// Needs Task Manager open, running as administrator like it does by default, and focus on
/// another app. Moves the focus and presses keys: `cargo test keys_over_admin -- --ignored`.
#[cfg(test)]
mod tests {
    use super::super::{WINDOW, WM_TOGGLE, hook};
    use super::*;
    use crate::bar::NO_KEY;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    pub static ALWAYS_LISTEN: AtomicBool = AtomicBool::new(false);

    /// Handles messages for a while. True if the menu was asked to open.
    fn wait(time: u64) -> bool {
        let since = Instant::now();
        let mut toggled = false;
        while since.elapsed() < Duration::from_millis(time) {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                toggled |= message.message == WM_TOGGLE;
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        toggled
    }

    fn press(key: VIRTUAL_KEY, up: bool, mark: usize) {
        let mut flags = if KEYS.contains(&key) { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        unsafe { keybd_event(key.0 as u8, 0, flags, mark) };
    }

    #[test]
    #[ignore = "takes over the keyboard, and needs Task Manager"]
    fn keys_over_admin() {
        unsafe {
            let admin = FindWindowW(w!("TaskManagerWindow"), None).expect("open Task Manager");
            assert!(is_above_us(admin));
            let own = CreateWindowExW(
                WS_EX_TOOLWINDOW, w!("Static"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None,
            )
            .unwrap();
            assert!(!is_above_us(own));
            WINDOW.store(own.0 as isize, Ordering::Relaxed);
            hook::set_enabled(true);
            ALWAYS_LISTEN.store(true, Ordering::Relaxed);
            hook::start();
            wait(300);

            // We can't press keys over Task Manager either. So the key goes down over our own
            // window, marked so that the hook ignores it. Task Manager has the focus by the
            // time that the shortcut is handled.
            let press_over_admin = || {
                let _ = SetForegroundWindow(own);
                wait(100);
                assert!(GetForegroundWindow() == own, "start this with focus on a normal app");
                press(VK_LWIN, false, hook::OURS);
                wait(10);
                let _ = SetForegroundWindow(admin);
                wait(150);
                let front = GetForegroundWindow();
                front != admin && front != own
            };

            // A tap.
            let borrowed = press_over_admin();
            press(VK_LWIN, true, 0);
            let opened = wait(800);
            let front = GetForegroundWindow();
            assert!(borrowed && opened);
            assert!(front == admin, "the start menu of Windows opened");
            let _ = SetForegroundWindow(own); // to be able to ask
            assert!(GetAsyncKeyState(VK_LWIN.0 as i32) >= 0, "the key is stuck");

            // Held, repeating like on a keyboard.
            let hold = |time: u64| {
                for _ in 0..time / 33 {
                    press(VK_LWIN, false, 0);
                    std::thread::sleep(Duration::from_millis(33));
                }
            };
            let borrowed = press_over_admin();
            hold(300);
            press(NO_KEY, false, 0);
            press(NO_KEY, true, 0);
            hold(300);
            press(VK_LWIN, true, 0);
            let opened = wait(800);
            assert!(borrowed, "no focus while holding");
            assert!(!opened, "holding opened our menu");
            assert!(GetForegroundWindow() == admin, "the start menu of Windows opened");

            // The same over an ordinary app.
            let _ = SetForegroundWindow(own);
            wait(100);
            hold(300);
            press(NO_KEY, false, 0);
            press(NO_KEY, true, 0);
            hold(300);
            press(VK_LWIN, true, 0);
            assert!(!wait(800), "holding opened our menu");
            assert!(GetForegroundWindow() == own, "the start menu of Windows opened");

            // A shortcut, with a key that does nothing.
            let borrowed = press_over_admin();
            press(VK_F24, false, 0);
            let mut opened = wait(100);
            let returned = GetForegroundWindow() == admin;
            let _ = SetForegroundWindow(own);
            press(VK_F24, true, 0);
            press(VK_LWIN, true, 0);
            opened |= wait(800);
            assert!(borrowed, "no focus for the shortcut");
            assert!(returned, "the shortcut did not give the focus back");
            assert!(!opened, "the shortcut opened our menu");
            assert!(GetForegroundWindow() == own, "the start menu of Windows opened");
        }
    }
}
