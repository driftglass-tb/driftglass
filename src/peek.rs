//! Showing one window at full size with all others out of the way, as the Windows
//! taskbar does. Windows calls this "peek".
//!
//! There's no documented way to start it. This is the function that Windows itself
//! uses, found by its number. If it's ever gone, nothing happens.

use std::sync::OnceLock;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_EXCLUDED_FROM_PEEK, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{BOOL, HRESULT, PCSTR, w};

type ActivateLivePreview =
    unsafe extern "system" fn(on: u32, window: HWND, above: HWND, kind: u32, area: usize) -> HRESULT;
const NUMBER: usize = 113;
/// Started from a taskbar preview, rather than from Alt+Tab or the desktop button.
const FROM_PREVIEW: u32 = 3;

fn function() -> Option<ActivateLivePreview> {
    static FUNCTION: OnceLock<Option<ActivateLivePreview>> = OnceLock::new();
    *FUNCTION.get_or_init(|| unsafe {
        let library = LoadLibraryW(w!("dwmapi.dll")).ok()?;
        let found = GetProcAddress(library, PCSTR(NUMBER as *const u8))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, ActivateLivePreview>(found))
    })
}

/// Shows `window`, under `above`.
pub fn start(window: HWND, above: HWND) {
    if let Some(function) = function() {
        let _ = unsafe { function(1, window, above, FROM_PREVIEW, 0) };
    }
}

/// Puts everything back. Harmless if nothing was going on.
pub fn stop() {
    if let Some(function) = function() {
        let none = HWND::default();
        let _ = unsafe { function(0, none, none, FROM_PREVIEW, 0) };
    }
}

/// Keeps one of our own windows on screen meanwhile.
pub fn exempt(hwnd: HWND) {
    let on = BOOL(1);
    let value = (&raw const on).cast();
    let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_EXCLUDED_FROM_PEEK, value, 4) };
}
