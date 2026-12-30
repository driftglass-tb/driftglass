//! Draws the bar with Direct2D and DirectWrite.

use crate::bar::Task;
use crate::canvas::*;
use crate::layout::{Item, Kind, Layout, Rect};
use crate::preview::{self, Preview};
use crate::surface::Surface;
use crate::tray_panel::TrayPanel;
use crate::weather::Weather;
use crate::widgets::Widgets;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::core::{Result, w};

// Colours as (grey level, opacity); see `grey`.
const BACKGROUND: D2D1_COLOR_F = grey(0.11, 1.0);
// Opaque, because the two parts overlap; `bar` makes the whole window see-through.
const HINT_BACKGROUND: D2D1_COLOR_F = grey(0.08, 1.0);
const HINT_BORDER: D2D1_COLOR_F = grey(0.38, 1.0);
/// Windows' own colour for a close button.
const CLOSE: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.77, g: 0.17, b: 0.11, a: 1.0 };
const DIM: D2D1_COLOR_F = grey(1.0, 0.6);
const HOVER: D2D1_COLOR_F = grey(1.0, 0.08);
const ACTIVE: D2D1_COLOR_F = grey(1.0, 0.14);

const METER_TRACK: D2D1_COLOR_F = grey(1.0, 0.18);
const WARNING: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 0.45, b: 0.35, a: 1.0 };
/// Behind the button of an app that wants attention, and on what's left of the dock.
const ATTENTION: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.93, g: 0.22, b: 0.2, a: 0.5 };
const ATTENTION_LINE: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 0.38, b: 0.35, a: 1.0 };
/// Meters turn to the warning colour from here.
const BUSY: f32 = 0.9;

const BAR_ICON_SIZE: f32 = 24.0;
const DOCK_ICON_SIZE: f32 = 32.0;
pub const DOCK_RADIUS: f32 = 14.0;
const LABEL_HEIGHT: f32 = 28.0;
/// Below this width a task shows only its icon.
const MIN_TITLE_WIDTH: f32 = 72.0;

pub struct View<'a> {
    pub layout: &'a Layout,
    pub active: HWND,
    pub hover: Option<Item>,
    /// This one is being dragged, so it goes on top of the others.
    pub dragged: Option<Item>,
    pub time: &'a str,
    pub date: &'a str,
    pub widgets: &'a Widgets,
    pub accent: D2D1_COLOR_F,
    /// For text on top of it.
    pub on_accent: D2D1_COLOR_F,
    /// A preview is showing, so the hovered window's name is there already.
    pub previewing: bool,
    /// How dark to make the frosted glass behind the dock, if there is any.
    pub glass: Option<u32>,
}

pub struct Renderer {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    title: IDWriteTextFormat,
    clock: IDWriteTextFormat,
    centered: IDWriteTextFormat,
    symbol: IDWriteTextFormat,
    small_symbol: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    centered_title: IDWriteTextFormat,
    emoji: IDWriteTextFormat,
    target: Option<Target>,
}

impl Renderer {
    pub fn new() -> Result<Self> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |font, size, align| text_format(&write, font, size, align);
            let title = format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let centered_title = format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_CENTER)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            for format in [&title, &centered_title] {
                format.SetTrimming(&trimming, &write.CreateEllipsisTrimmingSign(format)?)?;
            }
            Ok(Self {
                factory: create_factory()?,
                title,
                centered_title,
                clock: format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                centered: format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                badge: format(w!("Segoe UI Semibold"), 10.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                small_symbol: format(w!("Segoe Fluent Icons"), 10.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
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
            for task in tasks.iter_mut() {
                (task.bitmap, task.status.badge_bitmap) = (None, None);
            }
            self.try_draw(surface, dpi, tasks, view)?;
        }
        Ok(surface.as_ref().expect("drawn above"))
    }

    /// Draws the panel with the tray icons.
    pub fn draw_tray(&mut self, panel: &mut TrayPanel, dpi: f32, glass: Option<u32>) -> Result<()> {
        let pixels = |dips: f32| (dips * dpi / 96.0).round().max(1.0) as i32;
        let (wide, high) = panel.size();
        let (width, height) = (pixels(wide), pixels(high));
        if !matches!(&panel.surface, Some(s) if s.width == width && s.height == height) {
            panel.surface = Some(Surface::new(width, height)?);
        }
        if self.target.is_none() {
            self.target = Some(Target::new(&self.factory)?);
        }
        let cells: Vec<Rect> = (0..panel.icons.len()).map(|index| panel.cell(index)).collect();
        let (footer, hover) = (panel.footer(), panel.hover);
        let TrayPanel { surface: Some(surface), icons, .. } = panel else { unreachable!() };
        let Some(target) = &self.target else { unreachable!("created above") };
        target.paint(surface, dpi, |target| {
            let whole = rect(0.0, 0.0, wide, high);
            target.fill(whole, DOCK_RADIUS, &glass.map_or(SOLID_TINT, glass_tint));
            target.outline(whole, DOCK_RADIUS, &EDGE_LINE);
            for (index, (icon, cell)) in icons.iter_mut().zip(&cells).enumerate() {
                if hover == Some(index) {
                    target.fill(inset(d2d(*cell), 2.0), 8.0, &HOVER);
                }
                let (x, y) = (cell.center_x(), cell.center_y());
                let area = rect(x - 10.0, y - 10.0, x + 10.0, y + 10.0);
                draw_image(target, &icon.image, &mut icon.bitmap, area);
            }
            // Many names have more than one line, such as a volume under the device.
            let name = hover.and_then(|index| icons.get(index)).map_or("", |icon| &icon.icon.tip);
            let name = name.lines().next().unwrap_or_default();
            let text = if icons.is_empty() { "No tray icons" } else { name };
            target.text(text, &self.centered_title, d2d(footer));
        })
    }

    /// Draws the card of a preview. The pictures on it aren't ours to draw.
    pub fn draw_preview(
        &mut self,
        preview: &mut Preview,
        dpi: f32,
        task: &mut Task,
        glass: Option<u32>,
    ) -> Result<()> {
        let pixels = |dips: f32| (dips * dpi / 96.0).round().max(1.0) as i32;
        let (wide, high) = preview.size;
        let (width, height) = (pixels(wide), pixels(high));
        if !matches!(&preview.surface, Some(s) if s.width == width && s.height == height) {
            preview.surface = Some(Surface::new(width, height)?);
        }
        if self.target.is_none() {
            self.target = Some(Target::new(&self.factory)?);
        }
        let (Some(surface), Some(target)) = (&preview.surface, &self.target) else {
            unreachable!("both created above");
        };
        target.paint(surface, dpi, |target| {
            let whole = rect(0.0, 0.0, wide, high);
            target.fill(whole, preview::RADIUS, &glass.map_or(SOLID_TINT, glass_tint));
            target.outline(whole, preview::RADIUS, &EDGE_LINE);

            for (index, cell) in preview.cells.iter().enumerate() {
                let is_hovered = preview.hover == Some(index);
                if is_hovered && preview.cells.len() > 1 {
                    target.fill(inset(d2d(cell.area), 4.0), preview::RADIUS - 4.0, &HOVER);
                }
                let (left, middle) = (cell.area.left, preview::HEADER / 2.0 + 1.0);
                draw_icon(target, task, rect(left + 12.0, middle - 8.0, left + 28.0, middle + 8.0));
                let close = cell.close_button();
                let title = task.windows.iter().find(|window| window.hwnd == cell.window);
                let title = title.map_or("", |window| &window.title);
                let area = rect(left + 36.0, 0.0, close.left - 4.0, 2.0 * middle);
                target.text(title, &self.title, area);
                if is_hovered && preview.over_close {
                    target.fill(d2d(close), 6.0, &CLOSE);
                }
                target.text("\u{E8BB}", &self.small_symbol, d2d(close));
                if !cell.has_picture() {
                    let (x, y) = (cell.area.center_x(), (preview::HEADER + high) / 2.0 - 6.0);
                    draw_icon(target, task, rect(x - 24.0, y - 24.0, x + 24.0, y + 24.0));
                }
            }
        })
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
            self.target = Some(Target::new(&self.factory)?);
        }
        let (Some(surface), Some(target)) = (&*surface, &self.target) else {
            unreachable!("both created above");
        };

        target.paint(surface, dpi, |target| {
            let panel = d2d(layout.panel);
            match layout.kind {
                Kind::Bar => target.fill(panel, 0.0, &BACKGROUND),
                Kind::Dock => {
                    let color = view.glass.map_or(SOLID_TINT, glass_tint);
                    target.fill(panel, DOCK_RADIUS, &color);
                    target.outline(panel, DOCK_RADIUS, &EDGE_LINE);
                }
                Kind::Hint { bump } => {
                    let bump = bump.map(d2d);
                    // Only the main one has a bump, and the apps.
                    let attention = bump.is_some() && tasks.iter().any(|task| task.status.attention);
                    let border = if attention { &ATTENTION_LINE } else { &HINT_BORDER };
                    // Both borders first, so that the insides join into one shape.
                    target.fill(panel, 4.0, border);
                    if let Some(bump) = bump {
                        target.fill(bump, 9.0, border);
                    }
                    target.fill(inset(panel, 1.0), 3.0, &HINT_BACKGROUND);
                    if let Some(bump) = bump {
                        target.fill(inset(bump, 1.0), 8.0, &HINT_BACKGROUND);
                        target.text(view.time, &self.centered, bump);
                    }
                }
            }
            let (above, below): (Vec<_>, Vec<_>) =
                layout.items.iter().partition(|(item, _)| view.dragged == Some(*item));
            for (item, mut rect) in below.into_iter().chain(above) {
                if let Item::Task(i) = item {
                    rect.left += tasks[i].offset;
                    rect.right += tasks[i].offset;
                }
                self.draw_item(target, item, rect, tasks, view);
                let has_preview = view.previewing && matches!(item, Item::Task(_));
                if layout.kind == Kind::Dock && view.hover == Some(item) && !has_preview && view.dragged.is_none() {
                    self.draw_label(target, item, rect, tasks, view);
                }
            }
        })
    }

    fn draw_item(&self, target: &Target, item: Item, cell: Rect, tasks: &mut [Task], view: &View) {
        let (center, middle) = (cell.center_x(), cell.center_y());
        let button = rect(cell.left + 2.0, cell.top + 4.0, cell.right - 2.0, cell.bottom - 4.0);
        let is_active = matches!(item, Item::Task(i) if tasks[i].has(view.active));
        let radius = if view.layout.kind == Kind::Dock { 10.0 } else { 4.0 };
        if view.dragged == Some(item) {
            target.fill(button, radius, &BACKGROUND); // hides the ones it passes over
        }
        if matches!(item, Item::Task(i) if tasks[i].status.attention) {
            target.fill(button, radius, &ATTENTION);
        } else if is_active {
            target.fill(button, radius, &ACTIVE);
        }
        if view.hover == Some(item) {
            target.fill(button, radius, &HOVER);
        }

        match item {
            Item::Start => {
                for x in [center - 9.0, center + 0.5] {
                    for y in [middle - 9.0, middle + 0.5] {
                        target.fill(rect(x, y, x + 8.5, y + 8.5), 1.0, &view.accent);
                    }
                }
            }
            Item::Tray => target.text("\u{E70E}", &self.small_symbol, button),
            Item::QuickSettings => target.text("\u{E713}", &self.symbol, button),
            Item::Clock => {
                let right = cell.right - 10.0;
                target.text(view.time, &self.clock, rect(cell.left, middle - 17.0, right, middle));
                target.text(view.date, &self.clock, rect(cell.left, middle, right, middle + 17.0));
            }
            Item::Widgets => target.text("\u{ECA5}", &self.symbol, button),
            Item::Cpu => self.draw_meter(target, "CPU", view.widgets.cpu, cell, &view.accent),
            Item::Memory => self.draw_meter(target, "RAM", view.widgets.memory, cell, &view.accent),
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
                draw_icon(target, task, icon);
                self.draw_badge(target, task, icon, view);
                if show_title {
                    let area = rect(icon.right + 8.0, button.top, cell.right - 10.0, button.bottom);
                    target.text(task.title(), &self.title, area);
                }
                let status = match task.status.attention {
                    true => &ATTENTION_LINE,
                    false if is_active => &view.accent,
                    false => &DIM,
                };
                match task.windows.len() {
                    1 => {
                        let dot = rect(center - 1.5, button.bottom - 3.0, center + 1.5, button.bottom);
                        target.fill(dot, 1.5, status);
                    }
                    2 => {
                        let line = rect(center - 5.0, button.bottom - 3.0, center + 5.0, button.bottom);
                        target.fill(line, 1.5, status);
                    }
                    3.. => {
                        let dot = rect(center - 7.0, button.bottom - 3.0, center - 4.0, button.bottom);
                        let line = rect(center - 1.0, button.bottom - 3.0, center + 7.0, button.bottom);
                        target.fill(dot, 1.5, status);
                        target.fill(line, 1.5, status);
                    }
                    _ => {}
                }
            }
        }
    }

    /// The app's own small icon, or else a number, over the corner of its icon.
    fn draw_badge(&self, target: &Target, task: &mut Task, icon: D2D_RECT_F, view: &View) {
        // Sticks out a bit, to hide less of the icon.
        const OVER: f32 = 4.0;
        let size = (icon.right - icon.left) / 2.0;
        let (right, bottom) = (icon.right + OVER, icon.bottom + OVER / 2.0);
        let status = &mut task.status;
        if status.badge.is_some() {
            let area = rect(right - size, bottom - size, right, bottom);
            return draw_image(target, &status.badge, &mut status.badge_bitmap, area);
        }
        let Some(number) = &status.number else { return };
        let (width, height) = match number.chars().count() {
            0 => (8.0, 8.0),
            1 => (14.0, 14.0),
            count => (8.0 + 6.0 * count as f32, 14.0),
        };
        let area = rect(right - width, bottom - height, right, bottom);
        target.fill(area, height / 2.0, &view.accent);
        target.colored_text(number, &self.badge, area, &view.on_accent);
    }

    fn draw_meter(
        &self,
        target: &Target,
        name: &str,
        value: f32,
        cell: Rect,
        accent: &D2D1_COLOR_F,
    ) {
        let (left, right) = (cell.left + 10.0, cell.right - 10.0);
        let middle = cell.center_y();
        let text = rect(left, middle - 16.0, right, middle + 2.0);
        target.text(name, &self.title, text);
        target.text(&format!("{:.0}%", value * 100.0), &self.clock, text);

        let (top, bottom) = (middle + 7.0, middle + 11.0);
        target.fill(rect(left, top, right, bottom), 2.0, &METER_TRACK);
        // Never narrower than its round ends.
        let filled = ((right - left) * value).max(4.0);
        let color = if value >= BUSY { &WARNING } else { accent };
        target.fill(rect(left, top, left + filled, bottom), 2.0, color);
    }

    /// The name of the hovered item, floating above the dock.
    fn draw_label(&self, target: &Target, item: Item, cell: Rect, tasks: &[Task], view: &View) {
        let layout = view.layout;
        let name = match item {
            Item::Start => "Start",
            Item::Tray => "Tray icons",
            Item::QuickSettings => "Quick settings",
            Item::Clock => "Notifications",
            Item::Cpu => "Open Task Manager",
            Item::Memory => &view.widgets.memory_text,
            Item::Weather if view.widgets.weather == Weather::NoLocation => "Open location settings",
            Item::Weather => "Weather forecast",
            Item::Widgets => "Widgets",
            Item::Task(i) => tasks[i].title(),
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
        target.fill(bubble, 8.0, &SOLID_TINT);
        target.outline(bubble, 8.0, &EDGE_LINE);
        // One extra pixel, so rounding never cuts off the last letter.
        let text = rect(left + PADDING, bubble.top, bubble.right - PADDING + 1.0, bubble.bottom);
        target.text(name, &self.title, text);
    }
}

fn draw_icon(target: &Target, task: &mut Task, area: D2D_RECT_F) {
    draw_image(target, &task.icon, &mut task.bitmap, area);
}

/// `bitmap` keeps the image in the form that's needed for drawing.
fn draw_image(
    target: &Target,
    image: &Option<IWICBitmapSource>,
    bitmap: &mut Option<ID2D1Bitmap>,
    area: D2D_RECT_F,
) {
    unsafe {
        if bitmap.is_none() {
            let Some(image) = image else { return };
            *bitmap = target.render.CreateBitmapFromWicBitmap(image, None).ok();
        }
        if let Some(bitmap) = bitmap {
            let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
            target.render.DrawBitmap(&*bitmap, Some(&area), 1.0, mode, None);
        }
    }
}

fn d2d(r: Rect) -> D2D_RECT_F {
    rect(r.left, r.top, r.right, r.bottom)
}
