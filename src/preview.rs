//! Live pictures of an app's windows, shown above its button while the mouse is there.
//!
//! There's frosted glass at the bottom, then a card with the titles that we draw, and
//! on top a window for each picture, which Windows draws.

use crate::glass::{Glass, GlassMaker};
use crate::layout::Rect;
use crate::peek;
use crate::surface::Surface;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

// In DIPs.
const LARGEST: (f32, f32) = (300.0, 180.0);
const NARROWEST: f32 = 170.0;
/// Narrower than that when there are many. Beyond that, the last ones are left out.
const NARROWEST_OF_MANY: f32 = 110.0;
const PADDING: f32 = 10.0;
pub const HEADER: f32 = 36.0;
/// For windows without a picture: just their icon.
const NO_PICTURE_HEIGHT: f32 = 84.0;
/// Between the preview and the dock.
const GAP: f32 = 8.0;
pub const RADIUS: f32 = 12.0;

pub struct Preview {
    /// The card, with the titles and the close buttons.
    card: HWND,
    pub surface: Option<Surface>,
    pub glass: Option<Glass>,
    /// As many as were ever needed at once.
    pictures: Vec<Picture>,
    /// The app it's for, while it's visible.
    app: Option<String>,
    pub cells: Vec<Cell>,
    /// There were too many windows to show them all.
    left_some_out: bool,
    /// In DIPs.
    pub size: (f32, f32),
    /// The window that's shown at full size.
    peeking: Option<HWND>,
    /// In pixels.
    pub area: RECT,
    pub hover: Option<usize>,
    pub over_close: bool,
}

struct Picture {
    hwnd: HWND,
    thumbnail: Option<isize>,
}

/// The part of the card for one window.
pub struct Cell {
    pub window: HWND,
    pub area: Rect,
    /// Width and height, if Windows has one.
    picture: Option<(f32, f32)>,
}

impl Cell {
    pub fn has_picture(&self) -> bool {
        self.picture.is_some()
    }
    pub fn close_button(&self) -> Rect {
        Rect::new(self.area.right - 32.0, self.area.top + 6.0, 26.0, 26.0)
    }
}

impl Preview {
    pub fn new(maker: Option<&GlassMaker>, proc: WNDPROC) -> Result<Self> {
        let glass = maker.and_then(|maker| maker.make().ok());
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: proc,
                hInstance: GetModuleHandleW(None)?.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: w!("TaskbarAppPreview"),
                ..Default::default()
            };
            RegisterClassW(&class);
        }
        let card = create_window(true, glass.as_ref().map(Glass::hwnd))?;
        Ok(Self {
            card,
            surface: None,
            glass,
            pictures: Vec::new(),
            app: None,
            cells: Vec::new(),
            left_some_out: false,
            size: (0.0, 0.0),
            peeking: None,
            area: RECT::default(),
            hover: None,
            over_close: false,
        })
    }

    pub fn app(&self) -> Option<&str> {
        self.app.as_deref()
    }
    pub fn card(&self) -> HWND {
        self.card
    }
    /// The window whose part of the card the mouse is on.
    pub fn hovered(&self) -> Option<HWND> {
        self.hover.and_then(|index| self.cells.get(index)).map(|cell| cell.window)
    }
    /// Whether it's still about exactly these windows.
    pub fn is_about(&self, mut windows: impl Iterator<Item = HWND>) -> bool {
        let same = self.cells.iter().all(|cell| windows.next() == Some(cell.window));
        same && windows.next().is_some() == self.left_some_out
    }

    pub fn contains(&self, point: POINT) -> bool {
        let area = &self.area;
        self.app.is_some()
            && (area.left..area.right).contains(&point.x)
            && (area.top..area.bottom).contains(&point.y)
    }

    /// Takes note of where the mouse is. True if that changes how it looks.
    pub fn mouse_at(&mut self, point: POINT, dpi: u32) -> bool {
        let dips = |pixels: i32| pixels as f32 * 96.0 / dpi as f32;
        let (x, y) = (dips(point.x - self.area.left), dips(point.y - self.area.top));
        let inside = self.contains(point);
        let hover = self.cells.iter().position(|cell| inside && cell.area.contains(x, y));
        let over_close = hover.is_some_and(|index| self.cells[index].close_button().contains(x, y));
        let changed = (self.hover, self.over_close) != (hover, over_close);
        (self.hover, self.over_close) = (hover, over_close);
        changed
    }

    /// Gets ready to show these windows, centred on `center` and ending above `bottom`,
    /// both in pixels. The card is then to be drawn, and `reveal` puts it on screen.
    pub fn aim_at(&mut self, app: &str, windows: &[HWND], center: i32, bottom: i32, screen: &RECT, dpi: u32) {
        self.drop_thumbnails();
        self.app = Some(app.to_string());
        (self.hover, self.over_close) = (None, false);
        let scale = dpi as f32 / 96.0;
        let pixels = |dips: f32| (dips * scale).round() as i32;

        let room = (screen.right - screen.left) as f32 / scale - 2.0 * GAP;
        let most = ((room / (NARROWEST_OF_MANY + 2.0 * PADDING)) as usize).max(1);
        self.left_some_out = windows.len() > most;
        let windows = &windows[..windows.len().min(most)];
        let widest = (room / windows.len().max(1) as f32 - 2.0 * PADDING).min(LARGEST.0);
        let narrowest = NARROWEST.min(widest);

        let mut left = 0.0;
        self.cells.clear();
        for (index, &window) in windows.iter().enumerate() {
            let picture = self.picture_size(index, window, widest);
            let width = picture.map_or(narrowest, |(width, _)| width.max(narrowest)) + 2.0 * PADDING;
            self.cells.push(Cell { window, area: Rect::new(left, 0.0, width, 0.0), picture });
            left += width;
        }
        let tallest = self.cells.iter().map(|c| c.picture.map_or(NO_PICTURE_HEIGHT, |(_, height)| height));
        let height = HEADER + tallest.fold(0.0, f32::max) + PADDING;
        self.cells.iter_mut().for_each(|cell| cell.area.bottom = height);
        self.size = (left, height);

        let (width, height) = (pixels(left), pixels(height));
        let margin = pixels(GAP);
        let furthest = (screen.right - margin - width).max(screen.left + margin);
        let left = (center - width / 2).clamp(screen.left + margin, furthest);
        let bottom = bottom - margin;
        self.area = RECT { left, top: bottom - height, right: left + width, bottom };

        for (cell, picture) in self.cells.iter().zip(&self.pictures) {
            let Some((width, height)) = cell.picture else { continue };
            // In the middle of its part of the card.
            let x = cell.area.center_x() - width / 2.0;
            let y = HEADER + (cell.area.bottom - HEADER - PADDING - height) / 2.0;
            let (x, y) = (self.area.left + pixels(x), self.area.top + pixels(y));
            picture.place(x, y, pixels(width), pixels(height));
        }
    }

    /// In DIPs, keeping the window's shape. `None` for a minimized window that
    /// Windows doesn't have a picture of.
    fn picture_size(&mut self, index: usize, window: HWND, widest: f32) -> Option<(f32, f32)> {
        if self.pictures.len() <= index {
            let hwnd = create_window(false, Some(self.card)).ok()?;
            self.pictures.push(Picture { hwnd, thumbnail: None });
        }
        let picture = self.pictures.get_mut(index)?;
        unsafe {
            let thumbnail = DwmRegisterThumbnail(picture.hwnd, window).ok()?;
            picture.thumbnail = Some(thumbnail);
            let size = DwmQueryThumbnailSourceSize(thumbnail).ok()?;
            let (width, height) = (size.cx as f32, size.cy as f32);
            // For minimized windows this can be just the title bar.
            if IsIconic(window).as_bool() && height < 60.0 || width < 1.0 || height < 1.0 {
                picture.drop_thumbnail();
                return None;
            }
            let fit = (widest / width).min(LARGEST.1 / height).min(1.0);
            Some(((width * fit).max(40.0), (height * fit).max(24.0)))
        }
    }

    /// Shows the windows, once the card has been drawn.
    pub fn reveal(&self) {
        unsafe {
            if let Some(glass) = &self.glass {
                glass.set_visible(true);
            }
            let _ = ShowWindow(self.card, SW_SHOWNOACTIVATE);
            for picture in &self.pictures {
                let is_used = picture.thumbnail.is_some();
                let _ = ShowWindow(picture.hwnd, if is_used { SW_SHOWNOACTIVATE } else { SW_HIDE });
                if is_used {
                    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                    let _ = SetWindowPos(picture.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                }
            }
        }
    }

    /// Shows one of the windows itself at full size, or stops that.
    pub fn peek(&mut self, window: Option<HWND>) {
        if window == self.peeking {
            return;
        }
        self.peeking = window;
        match window {
            Some(window) => peek::start(window, self.card),
            None => peek::stop(),
        }
    }
    pub fn is_peeking(&self) -> bool {
        self.peeking.is_some()
    }

    pub fn hide(&mut self) {
        self.peek(None);
        if self.app.take().is_none() {
            return;
        }
        self.drop_thumbnails();
        self.cells.clear();
        (self.hover, self.over_close) = (None, false);
        for picture in &self.pictures {
            let _ = unsafe { ShowWindow(picture.hwnd, SW_HIDE) };
        }
        let _ = unsafe { ShowWindow(self.card, SW_HIDE) };
        if let Some(glass) = &mut self.glass {
            glass.remove();
        }
    }

    fn drop_thumbnails(&mut self) {
        self.pictures.iter_mut().for_each(Picture::drop_thumbnail);
    }
}

impl Picture {
    fn place(&self, x: i32, y: i32, width: i32, height: i32) {
        let Some(thumbnail) = self.thumbnail else { return };
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: RECT { left: 0, top: 0, right: width, bottom: height },
            opacity: 255,
            fVisible: true.into(),
            ..Default::default()
        };
        unsafe {
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            let _ = SetWindowPos(self.hwnd, None, x, y, width, height, flags);
            let _ = DwmUpdateThumbnailProperties(thumbnail, &properties);
        }
    }

    fn drop_thumbnail(&mut self) {
        if let Some(thumbnail) = self.thumbnail.take() {
            let _ = unsafe { DwmUnregisterThumbnail(thumbnail) };
        }
    }
}

/// The card, or a window for a picture on it.
fn create_window(is_card: bool, owner: Option<HWND>) -> Result<HWND> {
    unsafe {
        let instance = Some(GetModuleHandleW(None)?.into());
        let title = if is_card { w!("Preview") } else { w!("Preview picture") };
        let extra = if is_card { WS_EX_LAYERED } else { WINDOW_EX_STYLE(0) };
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | extra;
        let class = w!("TaskbarAppPreview");
        let hwnd = CreateWindowExW(style, class, title, WS_POPUP, 0, 0, 0, 0, owner, None, instance, None)?;
        peek::exempt(hwnd);
        if !is_card {
            let corners = DWMWCP_ROUNDSMALL;
            let value = (&raw const corners).cast();
            let size = size_of_val(&corners) as u32;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, value, size);
        }
        Ok(hwnd)
    }
}
