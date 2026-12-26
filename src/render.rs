//! Draws the bar with Direct2D and DirectWrite.

use crate::bar::Task;
use crate::layout::{Item, Kind, Layout, Rect};
use crate::surface::Surface;
use crate::weather::Weather;
use crate::widgets::Widgets;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{HSTRING, PCWSTR, Result, w};

// Colours as (grey level, opacity); see `grey`.
const BACKGROUND: D2D1_COLOR_F = grey(0.11, 1.0);
const DOCK_BACKGROUND: D2D1_COLOR_F = grey(0.11, 0.94);
const DOCK_BORDER: D2D1_COLOR_F = grey(1.0, 0.16);
// Opaque, because the two parts overlap; `bar` makes the whole window see-through.
const HINT_BACKGROUND: D2D1_COLOR_F = grey(0.08, 1.0);
const HINT_BORDER: D2D1_COLOR_F = grey(0.38, 1.0);
const TEXT: D2D1_COLOR_F = grey(1.0, 1.0);
const HOVER: D2D1_COLOR_F = grey(1.0, 0.08);
const ACTIVE: D2D1_COLOR_F = grey(1.0, 0.14);
const ACCENT: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.38, g: 0.80, b: 1.0, a: 1.0 };

const METER_TRACK: D2D1_COLOR_F = grey(1.0, 0.18);
const WARNING: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 0.45, b: 0.35, a: 1.0 };
/// Meters turn to the warning colour from here.
const BUSY: f32 = 0.9;

const BAR_ICON_SIZE: f32 = 24.0;
const DOCK_ICON_SIZE: f32 = 32.0;
const DOCK_RADIUS: f32 = 14.0;
const LABEL_HEIGHT: f32 = 28.0;
/// Below this width a task shows only its icon.
const MIN_TITLE_WIDTH: f32 = 72.0;

const fn grey(level: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: level, g: level, b: level, a }
}

pub struct View<'a> {
    pub layout: &'a Layout,
    pub active: HWND,
    pub hover: Option<Item>,
    pub time: &'a str,
    pub date: &'a str,
    pub widgets: &'a Widgets,
}

struct Target {
    render: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
}

pub struct Renderer {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    title: IDWriteTextFormat,
    clock: IDWriteTextFormat,
    centered: IDWriteTextFormat,
    symbol: IDWriteTextFormat,
    emoji: IDWriteTextFormat,
    target: Option<Target>,
}

impl Renderer {
    pub fn new() -> Result<Self> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |font: PCWSTR, size: f32, align| -> Result<IDWriteTextFormat> {
                let format = write.CreateTextFormat(
                    font,
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )?;
                format.SetTextAlignment(align)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Ok(format)
            };
            let title = format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            title.SetTrimming(&trimming, &write.CreateEllipsisTrimmingSign(&title)?)?;
            Ok(Self {
                factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                title,
                clock: format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                centered: format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                symbol: format(w!("Segoe Fluent Icons"), 16.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                emoji: format(w!("Segoe UI Emoji"), 20.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                target: None,
                write,
            })
        }
    }

    /// Draws a window's contents, reusing its last surface if the size still fits.
    pub fn draw<'a>(
        &mut self,
        surface: &'a mut Option<Surface>,
        dpi: f32,
        tasks: &mut [Task],
        view: &View,
    ) -> Result<&'a Surface> {
        if self.try_draw(surface, dpi, tasks, view).is_err() {
            // Start again from nothing, including images tied to the old target.
            self.target = None;
            *surface = None;
            tasks.iter_mut().for_each(|task| task.bitmap = None);
            self.try_draw(surface, dpi, tasks, view)?;
        }
        Ok(surface.as_ref().expect("drawn above"))
    }

    fn try_draw(
        &mut self,
        surface: &mut Option<Surface>,
        dpi: f32,
        tasks: &mut [Task],
        view: &View,
    ) -> Result<()> {
        let layout = view.layout;
        let pixels = |dips: f32| (dips * dpi / 96.0).round().max(1.0) as i32;
        let (width, height) = (pixels(layout.width), pixels(layout.height));
        if !matches!(&surface, Some(s) if s.width == width && s.height == height) {
            *surface = None; // free the old one first
            *surface = Some(Surface::new(width, height)?);
        }
        if self.target.is_none() {
            self.target = Some(self.create_target()?);
        }
        let (Some(surface), Some(target)) = (&*surface, &self.target) else {
            unreachable!("both created above");
        };

        unsafe {
            let area = RECT { left: 0, top: 0, right: width, bottom: height };
            target.render.BindDC(surface.dc, &area)?;
            target.render.SetDpi(dpi, dpi);
            target.render.BeginDraw();
            target.render.Clear(Some(&grey(0.0, 0.0)));

            let panel = d2d(layout.panel);
            match layout.kind {
                Kind::Bar => target.fill(panel, 0.0, &BACKGROUND),
                Kind::Dock => {
                    target.fill(panel, DOCK_RADIUS, &DOCK_BACKGROUND);
                    target.outline(panel, DOCK_RADIUS, &DOCK_BORDER);
                }
                Kind::Hint { bump } => {
                    let bump = bump.map(d2d);
                    // Both borders first, so that the insides join into one shape.
                    target.fill(panel, 4.0, &HINT_BORDER);
                    if let Some(bump) = bump {
                        target.fill(bump, 9.0, &HINT_BORDER);
                    }
                    target.fill(inset(panel, 1.0), 3.0, &HINT_BACKGROUND);
                    if let Some(bump) = bump {
                        target.fill(inset(bump, 1.0), 8.0, &HINT_BACKGROUND);
                        target.text(view.time, &self.centered, bump);
                    }
                }
            }
            for &(item, rect) in &layout.items {
                self.draw_item(target, item, rect, tasks, view);
                if layout.kind == Kind::Dock && view.hover == Some(item) {
                    self.draw_label(target, item, rect, tasks, view);
                }
            }
            target.render.EndDraw(None, None)
        }
    }

    fn create_target(&self) -> Result<Target> {
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            // Drawing on the CPU avoids loading the GPU driver, which would
            // take far more memory than the rest of the app.
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            ..Default::default()
        };
        unsafe {
            let render = self.factory.CreateDCRenderTarget(&properties)?;
            // The default, ClearType, needs an opaque background.
            render.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = render.CreateSolidColorBrush(&TEXT, None)?;
            Ok(Target { render, brush })
        }
    }

    fn draw_item(&self, target: &Target, item: Item, cell: Rect, tasks: &mut [Task], view: &View) {
        let (center, middle) = (cell.center_x(), cell.center_y());
        let button = rect(cell.left + 2.0, cell.top + 4.0, cell.right - 2.0, cell.bottom - 4.0);
        let is_active = matches!(item, Item::Task(i) if tasks[i].hwnd == view.active);
        let radius = if view.layout.kind == Kind::Dock { 10.0 } else { 4.0 };
        if is_active {
            target.fill(button, radius, &ACTIVE);
        }
        if view.hover == Some(item) {
            target.fill(button, radius, &HOVER);
        }

        match item {
            Item::Start => {
                for x in [center - 9.0, center + 0.5] {
                    for y in [middle - 9.0, middle + 0.5] {
                        target.fill(rect(x, y, x + 8.5, y + 8.5), 1.0, &ACCENT);
                    }
                }
            }
            Item::QuickSettings => target.text("\u{E713}", &self.symbol, button),
            Item::Clock => {
                let right = cell.right - 10.0;
                target.text(view.time, &self.clock, rect(cell.left, middle - 17.0, right, middle));
                target.text(view.date, &self.clock, rect(cell.left, middle, right, middle + 17.0));
            }
            Item::Widgets => target.text("\u{ECA5}", &self.symbol, button),
            Item::Cpu => self.draw_meter(target, "CPU", view.widgets.cpu, cell),
            Item::Memory => self.draw_meter(target, "RAM", view.widgets.memory, cell),
            Item::Weather => {
                let (icon, top, bottom) = match &view.widgets.weather {
                    Weather::Now { temperature, icon, summary } => (*icon, &**temperature, *summary),
                    Weather::Loading => ("⛅", "Weather", "Loading"),
                    Weather::NoLocation => ("📍", "Weather", "Location off"),
                    Weather::Unavailable => ("⛅", "Weather", "Offline"),
                };
                let split = cell.left + 38.0;
                target.text(icon, &self.emoji, rect(cell.left + 6.0, cell.top, split, cell.bottom));
                let right = cell.right - 4.0;
                target.text(top, &self.title, rect(split + 2.0, middle - 17.0, right, middle));
                target.text(bottom, &self.title, rect(split + 2.0, middle, right, middle + 17.0));
            }
            Item::Task(i) => {
                let task = &mut tasks[i];
                let ideal = match view.layout.kind {
                    Kind::Dock => DOCK_ICON_SIZE,
                    _ => BAR_ICON_SIZE,
                };
                let size = ideal.min((cell.width() - 6.0).max(1.0));
                let show_title = cell.width() >= MIN_TITLE_WIDTH;
                let left = if show_title { cell.left + 10.0 } else { center - size / 2.0 };
                let top = middle - size / 2.0;
                let icon = rect(left, top, left + size, top + size);
                target.icon(task, icon);
                if show_title {
                    let area = rect(icon.right + 8.0, button.top, cell.right - 10.0, button.bottom);
                    target.text(&task.title, &self.title, area);
                }
                if is_active {
                    let half = 8f32.min(cell.width() / 4.0);
                    let bottom = button.bottom;
                    let line = rect(center - half, bottom - 3.0, center + half, bottom);
                    target.fill(line, 1.5, &ACCENT);
                }
            }
        }
    }

    fn draw_meter(&self, target: &Target, name: &str, value: f32, cell: Rect) {
        let (left, right) = (cell.left + 10.0, cell.right - 10.0);
        let middle = cell.center_y();
        let text = rect(left, middle - 16.0, right, middle + 2.0);
        target.text(name, &self.title, text);
        target.text(&format!("{:.0}%", value * 100.0), &self.clock, text);

        let (top, bottom) = (middle + 7.0, middle + 11.0);
        target.fill(rect(left, top, right, bottom), 2.0, &METER_TRACK);
        // Never narrower than its round ends.
        let filled = ((right - left) * value).max(4.0);
        let color = if value >= BUSY { &WARNING } else { &ACCENT };
        target.fill(rect(left, top, left + filled, bottom), 2.0, color);
    }

    /// The name of the hovered item, floating above the dock.
    fn draw_label(&self, target: &Target, item: Item, cell: Rect, tasks: &[Task], view: &View) {
        let layout = view.layout;
        let name = match item {
            Item::Start => "Start",
            Item::QuickSettings => "Quick settings",
            Item::Clock => "Notifications",
            Item::Cpu => "Open Task Manager",
            Item::Memory => &view.widgets.memory_text,
            Item::Weather if view.widgets.weather == Weather::NoLocation => "Open location settings",
            Item::Weather => "Weather forecast",
            Item::Widgets => "Widgets",
            Item::Task(i) => &tasks[i].title,
        };
        const PADDING: f32 = 12.0;
        let widest = layout.width - 2.0 * PADDING - 2.0;
        let wide: Vec<u16> = name.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let measured = unsafe {
            self.write
                .CreateTextLayout(&wide, &self.title, widest.min(320.0), LABEL_HEIGHT)
                .and_then(|text| text.GetMetrics(&mut metrics))
        };
        if measured.is_err() {
            return;
        }
        let width = metrics.width.ceil() + 2.0 * PADDING;
        // Centred on the item, but kept inside the window.
        let left = (cell.center_x() - width / 2.0).clamp(1.0, layout.width - width - 1.0);
        let bubble = rect(left, 1.0, left + width, 1.0 + LABEL_HEIGHT);
        target.fill(bubble, 8.0, &DOCK_BACKGROUND);
        target.outline(bubble, 8.0, &DOCK_BORDER);
        // One extra pixel, so rounding never cuts off the last letter.
        let text = rect(left + PADDING, bubble.top, bubble.right - PADDING + 1.0, bubble.bottom);
        target.text(name, &self.title, text);
    }
}

impl Target {
    fn fill(&self, rect: D2D_RECT_F, radius: f32, color: &D2D1_COLOR_F) {
        let shape = D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius };
        unsafe {
            self.brush.SetColor(color);
            self.render.FillRoundedRectangle(&shape, &self.brush);
        }
    }

    fn outline(&self, area: D2D_RECT_F, radius: f32, color: &D2D1_COLOR_F) {
        // Half a pixel in, so the one-pixel line lands inside the shape.
        let rect = inset(area, 0.5);
        let shape = D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius };
        unsafe {
            self.brush.SetColor(color);
            self.render.DrawRoundedRectangle(&shape, &self.brush, 1.0, None);
        }
    }

    fn text(&self, text: &str, format: &IDWriteTextFormat, area: D2D_RECT_F) {
        unsafe {
            self.brush.SetColor(&TEXT);
            self.render.DrawText(
                &HSTRING::from(text),
                format,
                &area,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn icon(&self, task: &mut Task, area: D2D_RECT_F) {
        unsafe {
            if task.bitmap.is_none() {
                let Some(image) = &task.icon else { return };
                task.bitmap = self.render.CreateBitmapFromWicBitmap(image, None).ok();
            }
            if let Some(bitmap) = &task.bitmap {
                let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
                self.render.DrawBitmap(bitmap, Some(&area), 1.0, mode, None);
            }
        }
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

fn d2d(r: Rect) -> D2D_RECT_F {
    rect(r.left, r.top, r.right, r.bottom)
}

fn inset(r: D2D_RECT_F, by: f32) -> D2D_RECT_F {
    rect(r.left + by, r.top + by, r.right - by, r.bottom - by)
}
