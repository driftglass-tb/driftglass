//! Hides and shows the built-in taskbar on every monitor.
//!
//! While it's hidden we also turn on its auto-hide setting, so that Windows
//! itself stops reserving space for it. The original setting is saved in the
//! registry, where it survives a crash.

use crate::settings;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetShellWindow, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, SW_HIDE, SW_SHOWNA, ShowWindowAsync,
};
use windows::core::{PCWSTR, w};

/// Turns on auto-hide, remembering what it was. Does nothing if it's already on.
pub fn free_space() {
    if is_auto_hide() {
        return;
    }
    if settings::original_auto_hide().is_none() {
        settings::set_original_auto_hide(Some(false));
    }
    set_auto_hide(true);
}

pub fn hide() {
    for hwnd in find() {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_HIDE);
            }
        }
    }
}

/// Shows the taskbars and puts their setting back. Showing comes first, because
/// changing the setting has to wait for Explorer.
pub fn show() {
    for hwnd in find() {
        let _ = unsafe { ShowWindowAsync(hwnd, SW_SHOWNA) };
    }
    if let Some(original) = settings::original_auto_hide() {
        set_auto_hide(original);
        settings::set_original_auto_hide(None);
    }
}

/// Height of the built-in taskbar on a monitor, whether or not it's hidden.
pub fn height_on(monitor: HMONITOR) -> Option<i32> {
    let on_monitor = |hwnd: &HWND| unsafe {
        MonitorFromWindow(*hwnd, MONITOR_DEFAULTTONEAREST) == monitor
    };
    let hwnd = find().into_iter().find(on_monitor)?;
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect.bottom - rect.top).filter(|&height| height > 0)
}

fn is_auto_hide() -> bool {
    let mut data = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) as u32 & ABS_AUTOHIDE != 0 }
}

fn set_auto_hide(on: bool) {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: find().first().copied().unwrap_or_default(),
        lParam: LPARAM(if on { ABS_AUTOHIDE as isize } else { 0 }),
        ..Default::default()
    };
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
}

/// The Windows taskbar on the main monitor.
pub fn main_window() -> Option<HWND> {
    find().into_iter().next()
}

/// Only Explorer's own: `tray` has a window that looks like one of them.
fn find() -> Vec<HWND> {
    let process_of = |hwnd| {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
        process
    };
    let explorer = process_of(unsafe { GetShellWindow() });
    let mut found = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut last = None;
        while let Ok(hwnd) = unsafe { FindWindowExW(None, last, class, PCWSTR::null()) } {
            if process_of(hwnd) == explorer {
                found.push(hwnd);
            }
            last = Some(hwnd);
        }
    }
    found
}
