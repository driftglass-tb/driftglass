//! Monitors, and reserving space on them for the full-width bar.

use crate::{taskbar, tray};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

/// Bar height at 100% scaling, for monitors without a Windows taskbar.
const DEFAULT_HEIGHT: i32 = 48;

#[derive(Clone, Copy, PartialEq)]
pub struct Monitor {
    pub handle: HMONITOR,
    pub bounds: RECT,
    pub dpi: u32,
}

impl Monitor {
    pub fn get(handle: HMONITOR) -> Option<Self> {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut dpi_y) = (96, 96);
        unsafe {
            if !GetMonitorInfoW(handle, &mut info).as_bool() {
                return None;
            }
            let _ = GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        }
        Some(Self { handle, bounds: info.rcMonitor, dpi })
    }

    pub fn to_dips(self, pixels: i32) -> f32 {
        pixels as f32 * 96.0 / self.dpi as f32
    }

    /// In DIPs.
    pub fn width(&self) -> f32 {
        self.to_dips(self.bounds.right - self.bounds.left)
    }

    /// Our bar's height: the same as the Windows taskbar it replaces.
    pub fn bar_height(&self) -> i32 {
        taskbar::height_on(self.handle).unwrap_or(DEFAULT_HEIGHT * self.dpi as i32 / 96)
    }

    fn bar_area(&self) -> RECT {
        RECT { top: self.bounds.bottom - self.bar_height(), ..self.bounds }
    }
}

/// Space reserved through Windows' "app bar" system, which also resizes
/// maximized windows to fit.
pub struct Reservation {
    hwnd: HWND,
    area: Option<RECT>,
}

impl Reservation {
    pub fn new(hwnd: HWND) -> Self {
        Self { hwnd, area: None }
    }

    /// Reserves space for the bar on this monitor only, or nowhere.
    pub fn set(&mut self, monitor: Option<&Monitor>) {
        let area = monitor.map(Monitor::bar_area);
        if area == self.area {
            return;
        }
        match area {
            Some(area) => {
                if self.area.is_none() {
                    self.send(ABM_NEW, RECT::default());
                }
                self.send(ABM_SETPOS, area);
            }
            None => self.send(ABM_REMOVE, RECT::default()),
        }
        self.area = area;
    }

    /// Explorer restarted and no longer knows about us.
    pub fn forget(&mut self) {
        self.area = None;
    }

    fn send(&self, message: u32, rc: RECT) {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APP, // notifications we don't need
            uEdge: ABE_BOTTOM,
            rc,
            ..Default::default()
        };
        tray::step_aside(|| unsafe { SHAppBarMessage(message, &mut data) });
    }
}
