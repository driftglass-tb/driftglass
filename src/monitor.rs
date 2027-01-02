//! Monitors, and reserving space on them for the full-width bar.

use crate::layout::{DOCK_GAP, DOCK_SPACE};
use crate::settings::{self, Style};
use crate::{taskbar, tray};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

/// Bar height at 100% scaling, for monitors without a Windows taskbar.
const DEFAULT_HEIGHT: i32 = 48;
/// The docks get smaller on screens whose shorter side is less than this, in DIPs.
const ROOMY: f32 = 900.0;
/// At this they're as high as the Windows taskbar.
const SMALLEST_DOCKS: f32 = 0.8;
/// How much bigger everything is in Touch mode, in percent.
const FOR_FINGERS: u32 = 125;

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

    /// The same monitor with a larger scaling in Touch mode.
    pub fn for_fingers(self, is_touch_mode: bool) -> Self {
        if is_touch_mode { Self { dpi: self.dpi * FOR_FINGERS / 100, ..self } } else { self }
    }

    /// The same monitor with the scaling that the docks have on it. Small screens, such as
    /// of a laptop at 150%, get smaller ones. `percent` is what was chosen on top of that.
    pub fn for_docks(self, percent: u32) -> Self {
        let RECT { left, top, right, bottom } = self.bounds;
        let shorter = self.to_dips((right - left).min(bottom - top));
        let fit = (shorter / ROOMY).clamp(SMALLEST_DOCKS, 1.0);
        let dpi = (self.dpi as f32 * fit * percent as f32 / 100.0).round() as u32;
        Self { dpi, ..self }
    }

    /// How far above the bottom of the screen something has to be to clear the docks, in pixels.
    pub fn above_docks(self) -> i32 {
        let docks = match settings::load_style() {
            Style::Dock => self.for_docks(settings::dock_size()).for_fingers(settings::touch_mode()),
            Style::Bar => self,
        };
        ((DOCK_SPACE + DOCK_GAP) * docks.dpi as f32 / 96.0).round() as i32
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dock_dpi(width: i32, height: i32, dpi: u32, percent: u32) -> u32 {
        let bounds = RECT { left: -width, top: 0, right: 0, bottom: height };
        Monitor { handle: HMONITOR::default(), bounds, dpi }.for_docks(percent).dpi
    }

    #[test]
    fn everything_is_bigger_for_fingers() {
        let monitor = Monitor { handle: HMONITOR::default(), bounds: RECT::default(), dpi: 96 };
        assert_eq!([false, true].map(|is_on| monitor.for_fingers(is_on).dpi), [96, 120]);
    }

    #[test]
    fn docks_are_smaller_on_small_screens() {
        assert_eq!(dock_dpi(3440, 1440, 96, 100), 96);
        assert_eq!(dock_dpi(1920, 1080, 96, 100), 96);
        assert_eq!(dock_dpi(3840, 2160, 192, 100), 192, "4K at 200% has as much room as 1080p");
        assert_eq!(dock_dpi(1920, 1080, 144, 100), 115, "a laptop at 150%");
        assert_eq!(dock_dpi(1080, 1920, 144, 100), 115, "turned on its side");
        assert_eq!(dock_dpi(1366, 768, 144, 100), 115, "but not without end");
        assert_eq!(dock_dpi(3440, 1440, 96, 125), 120);
    }
}
