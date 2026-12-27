//! The panel with the tray icons, above the clock dock.

use crate::glass::{Glass, GlassMaker};
use crate::layout::Rect;
use crate::peek;
use crate::surface::Surface;
use crate::tray::TrayIcon;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

// In DIPs.
const CELL: f32 = 42.0;
const PADDING: f32 = 10.0;
/// For the name of the icon under the mouse.
const FOOTER: f32 = 30.0;
/// Between the panel and the dock.
const GAP: f32 = 8.0;

pub struct TrayPanel {
    pub hwnd: HWND,
    pub glass: Option<Glass>,
    pub surface: Option<Surface>,
    pub icons: Vec<PanelIcon>,
    pub hover: Option<usize>,
    pub open: bool,
    /// Which version of the list this shows.
    pub changes: u64,
    /// In pixels.
    pub area: RECT,
}

pub struct PanelIcon {
    pub icon: TrayIcon,
    pub image: Option<IWICBitmapSource>,
    pub bitmap: Option<ID2D1Bitmap>,
}

impl TrayPanel {
    pub fn new(maker: Option<&GlassMaker>, proc: WNDPROC) -> Result<Self> {
        let glass = maker.and_then(|maker| maker.make().ok());
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: proc,
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: w!("DriftglassTray"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                class.lpszClassName,
                w!("Tray"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                glass.as_ref().map(Glass::hwnd),
                None,
                Some(instance),
                None,
            )?;
            peek::exempt(hwnd);
            Ok(Self {
                hwnd,
                glass,
                surface: None,
                icons: Vec::new(),
                hover: None,
                open: false,
                changes: 0,
                area: RECT::default(),
            })
        }
    }

    fn columns(&self) -> usize {
        // A little wider than it's high.
        let ideal = (self.icons.len() as f32 * 1.4).sqrt().ceil() as usize;
        ideal.clamp(4, 9)
    }

    /// In DIPs.
    pub fn size(&self) -> (f32, f32) {
        let rows = self.icons.len().div_ceil(self.columns()).max(1);
        let width = self.columns() as f32 * CELL + 2.0 * PADDING;
        (width, rows as f32 * CELL + PADDING + FOOTER)
    }

    pub fn cell(&self, index: usize) -> Rect {
        let (column, row) = (index % self.columns(), index / self.columns());
        Rect::new(PADDING + column as f32 * CELL, PADDING + row as f32 * CELL, CELL, CELL)
    }

    pub fn footer(&self) -> Rect {
        let (width, height) = self.size();
        Rect::new(PADDING + 4.0, height - FOOTER, width - 2.0 * PADDING - 8.0, FOOTER - 4.0)
    }

    pub fn icon_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.icons.len()).find(|&index| self.cell(index).contains(x, y))
    }

    /// Works out where it goes: above `bottom` and ending at `right`, in pixels.
    pub fn place(&mut self, right: i32, bottom: i32, dpi: f32) {
        let pixels = |dips: f32| (dips * dpi / 96.0).round() as i32;
        let (width, height) = self.size();
        let bottom = bottom - pixels(GAP);
        self.area =
            RECT { left: right - pixels(width), top: bottom - pixels(height), right, bottom };
    }

    pub fn contains(&self, point: POINT) -> bool {
        let area = &self.area;
        self.open
            && (area.left..area.right).contains(&point.x)
            && (area.top..area.bottom).contains(&point.y)
    }

    pub fn reveal(&mut self) {
        self.open = true;
        if let Some(glass) = &self.glass {
            glass.set_visible(true);
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        }
    }

    pub fn hide(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.hover = None;
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        if let Some(glass) = &mut self.glass {
            glass.remove();
        }
        self.icons.clear();
    }
}
