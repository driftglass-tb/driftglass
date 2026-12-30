//! Finds and controls the windows that belong on a taskbar.

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONULL, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

/// Taskbar-worthy windows with their titles, frontmost first.
pub fn list() -> Vec<(HWND, String)> {
    unsafe extern "system" fn collect(hwnd: HWND, out: LPARAM) -> BOOL {
        let out = unsafe { &mut *(out.0 as *mut Vec<(HWND, String)>) };
        if belongs_on_taskbar(hwnd) {
            let title = title(hwnd);
            if !title.is_empty() {
                out.push((hwnd, title));
            }
        }
        true.into()
    }
    let mut windows = Vec::new();
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut windows as isize)) };
    windows
}

pub fn title(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    let length = unsafe { GetWindowTextW(hwnd, &mut buffer) } as usize;
    String::from_utf16_lossy(&buffer[..length])
}

fn belongs_on_taskbar(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || hwnd == GetShellWindow() {
            return false;
        }
        let style = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
        if !style.contains(WS_EX_APPWINDOW) {
            let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid());
            if owned || style.contains(WS_EX_TOOLWINDOW) || style.contains(WS_EX_NOACTIVATE) {
                return false;
            }
        }
        // Cloaked: suspended Store apps and windows on other virtual desktops.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        cloaked == 0
    }
}

/// The listed window that has focus, counting its dialogs as itself.
pub fn active() -> HWND {
    unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) }
}

/// True when the frontmost window on the monitor covers all of it (games, video).
pub fn has_fullscreen(front_to_back: &[HWND], monitor: HMONITOR, bounds: &RECT) -> bool {
    let front = front_to_back.iter().find(|&&hwnd| unsafe {
        IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) == monitor
    });
    let Some(&hwnd) = front else { return false };
    // On monitors without the bar, ordinary maximized windows cover everything too.
    if is_maximized(hwnd) {
        return false;
    }
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.is_ok()
        && r.left <= bounds.left
        && r.top <= bounds.top
        && r.right >= bounds.right
        && r.bottom >= bounds.bottom
}

/// True when any window on the monitor is maximized, even behind others.
pub fn has_maximized(windows: &[HWND], monitor: HMONITOR) -> bool {
    windows.iter().any(|&hwnd| unsafe {
        IsWindowVisible(hwnd).as_bool()
            && IsZoomed(hwnd).as_bool()
            && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) == monitor
    })
}

/// Maximized in the ordinary sense. Apps drop their frame to go fullscreen.
pub fn is_maximized(hwnd: HWND) -> bool {
    unsafe {
        let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
        IsZoomed(hwnd).as_bool() && (style.contains(WS_CAPTION) || style.contains(WS_THICKFRAME))
    }
}

/// Focuses the window, or minimizes it if it's already focused.
pub fn toggle(hwnd: HWND) {
    unsafe {
        if !IsIconic(hwnd).as_bool() && active() == hwnd {
            let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            return;
        }
        activate(hwnd);
    }
}

/// Focuses the window, bringing it back first if it's minimized.
pub fn activate(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        // If a dialog is open, the dialog is what should get focus.
        let _ = SetForegroundWindow(GetLastActivePopup(hwnd));
    }
}

pub fn close(hwnd: HWND) {
    let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}
