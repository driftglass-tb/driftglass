//! What the start menu shows and where, and drawing it.

use super::search::{Action, Entry, Icon, Power};
use super::sources::Picture;
use crate::canvas::*;
use crate::layout::Rect;
use crate::surface::Surface;
use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{Result, w};

// In DIPs.
pub const WIDTH: f32 = 600.0;
pub const HEIGHT: f32 = 512.0;
pub const RADIUS: f32 = 14.0;
const PADDING: f32 = 16.0;
const INSIDE: f32 = WIDTH - 2.0 * PADDING;
pub const SEARCH: Rect = Rect { left: PADDING, top: PADDING, right: WIDTH - PADDING, bottom: 58.0 };
/// Between the search box and the buttons at the bottom.
const TOP: f32 = 70.0;
const BOTTOM: f32 = 448.0;
const HEADING: f32 = 28.0;
const TILE: f32 = 84.0;
pub const COLUMNS: usize = 6;
pub const ROW: f32 = 42.0;
/// How many rows fit.
pub const ROWS: usize = 9;
const BUTTON: f32 = 36.0;
const BUTTONS: Rect = Rect { left: PADDING, top: 460.0, right: WIDTH - PADDING, bottom: 496.0 };

const FAINT: D2D1_COLOR_F = grey(1.0, 0.6);
const FIELD: D2D1_COLOR_F = grey(1.0, 0.07);
const CHOSEN: D2D1_COLOR_F = grey(1.0, 0.13);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    Tile,
    Row,
    Button,
}

pub struct Placed {
    pub entry: Entry,
    pub area: Rect,
    pub look: Look,
}

/// Everything on it except the search box.
#[derive(Default)]
pub struct Page {
    pub items: Vec<Placed>,
    headings: Vec<(&'static str, Rect)>,
    /// Instead of results.
    note: &'static str,
    /// Which part of a longer list this is, from 0 to 1.
    scroll: Option<(f32, f32)>,
}

impl Page {
    /// Before anything is typed.
    pub fn home(pins: Vec<Entry>, most_used: Vec<Entry>, recent: Vec<Entry>) -> Self {
        let mut page = Self::default();
        let mut y = TOP;
        let rows = |count: usize| count.div_ceil(COLUMNS);
        let pin_rows = rows(pins.len()).min(3);
        if pin_rows > 0 {
            y = page.tiles("Pinned", pins, pin_rows, y);
        }
        let used_rows = rows(most_used.len()).min(if pin_rows == 0 { 2 } else { 1 });
        if used_rows > 0 && pin_rows < 3 {
            y = page.tiles("Most used", most_used, used_rows, y);
        }
        let room = ((BOTTOM - y - HEADING) / ROW).max(0.0) as usize;
        if room > 0 && !recent.is_empty() {
            y = page.heading("Recent files", y);
            page.rows(recent.into_iter().take(room), y);
        }
        page.buttons();
        page
    }

    /// Results, or the apps from `first` on.
    pub fn list(entries: &[Entry], first: usize, note: &'static str) -> Self {
        let mut page = Self { note: if entries.is_empty() { note } else { "" }, ..Self::default() };
        page.rows(entries.iter().skip(first).take(ROWS).cloned(), TOP);
        if entries.len() > ROWS {
            let part = |count: usize| count as f32 / entries.len() as f32;
            page.scroll = Some((part(first), part(first + ROWS)));
        }
        page.buttons();
        page
    }

    fn heading(&mut self, text: &'static str, y: f32) -> f32 {
        self.headings.push((text, Rect::new(PADDING + 8.0, y, INSIDE - 8.0, HEADING)));
        y + HEADING
    }

    fn tiles(&mut self, heading: &'static str, entries: Vec<Entry>, rows: usize, y: f32) -> f32 {
        let y = self.heading(heading, y);
        let width = INSIDE / COLUMNS as f32;
        for (index, entry) in entries.into_iter().take(rows * COLUMNS).enumerate() {
            let (column, row) = ((index % COLUMNS) as f32, (index / COLUMNS) as f32);
            let area = Rect::new(PADDING + column * width, y + row * TILE, width, TILE);
            self.items.push(Placed { entry, area, look: Look::Tile });
        }
        y + rows as f32 * TILE
    }

    fn rows(&mut self, entries: impl Iterator<Item = Entry>, y: f32) {
        for (index, entry) in entries.enumerate() {
            let area = Rect::new(PADDING, y + index as f32 * ROW, INSIDE, ROW);
            self.items.push(Placed { entry, area, look: Look::Row });
        }
    }

    fn buttons(&mut self) {
        let entry = |title: &str, glyph, action| Entry {
            title: title.into(),
            detail: String::new(),
            action,
            icon: Icon::Glyph(glyph),
        };
        let mut add = |entry, left| {
            let area = Rect::new(left, BUTTONS.top, BUTTON, BUTTON);
            self.items.push(Placed { entry, area, look: Look::Button });
        };
        add(entry("All apps", '\u{E71D}', Action::AllApps), BUTTONS.left);
        add(entry("Settings", '\u{E713}', Action::Open("ms-settings:")), BUTTONS.left + BUTTON + 4.0);
        let powers = [
            ("Lock", '\u{E72E}', Power::Lock),
            ("Sleep", '\u{E708}', Power::Sleep),
            ("Restart", '\u{E72C}', Power::Restart),
            ("Shut down", '\u{E7E8}', Power::ShutDown),
        ];
        for (index, (title, glyph, power)) in powers.into_iter().enumerate() {
            let left = BUTTONS.right - (4 - index) as f32 * (BUTTON + 4.0) + 4.0;
            add(entry(title, glyph, Action::Power(power)), left);
        }
    }

    pub fn at(&self, x: f32, y: f32) -> Option<usize> {
        self.items.iter().position(|item| item.area.contains(x, y))
    }

    /// The item to go to with an arrow key. `None` if that's the end.
    pub fn next(&self, from: usize, direction: Direction) -> Option<usize> {
        let current = self.items.get(from)?.area;
        // How far along, and how far to the side.
        let distance = |area: &Rect| {
            let aside = |a: (f32, f32), b: (f32, f32)| (a.0.max(b.0) - a.1.min(b.1)).max(0.0);
            let across = aside((current.left, current.right), (area.left, area.right));
            let along = aside((current.top, current.bottom), (area.top, area.bottom));
            let off = (area.center_x() - current.center_x()).abs();
            match direction {
                Direction::Down => (area.top >= current.bottom - 1.0).then_some((along, across + off * 0.01)),
                Direction::Up => (area.bottom <= current.top + 1.0).then_some((along, across + off * 0.01)),
                Direction::Right => {
                    (area.left >= current.right - 1.0 && along <= 0.0 && area.top < current.bottom - 1.0
                        && area.bottom > current.top + 1.0)
                    .then_some((across, 0.0))
                }
                Direction::Left => {
                    (area.right <= current.left + 1.0 && along <= 0.0 && area.top < current.bottom - 1.0
                        && area.bottom > current.top + 1.0)
                    .then_some((across, 0.0))
                }
            }
        };
        let reachable = self.items.iter().enumerate();
        reachable
            .filter_map(|(index, item)| Some((distance(&item.area)?, index)))
            .min_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(_, index)| index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// What else is needed to draw it.
pub struct View<'a> {
    pub page: &'a Page,
    pub query: &'a str,
    /// In bytes.
    pub caret: usize,
    pub hint: &'a str,
    /// What it's limited to, if anything.
    pub scope: &'a str,
    /// Shown at the bottom while there's nothing else to say.
    pub tip: &'a str,
    pub chosen: Option<usize>,
    /// Asks this at the bottom.
    pub question: Option<&'a str>,
    pub accent: D2D1_COLOR_F,
    /// How dark, if there's glass.
    pub glass: Option<u32>,
}

/// `None` if there isn't one.
pub type Pictures = HashMap<String, Option<Picture>>;

pub struct Painter {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    typed: IDWriteTextFormat,
    name: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    tile: IDWriteTextFormat,
    heading: IDWriteTextFormat,
    symbol: IDWriteTextFormat,
    target: Option<Target>,
    bitmaps: HashMap<String, ID2D1Bitmap>,
}

impl Painter {
    pub fn new() -> Result<Self> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |font, size, align| text_format(&write, font, size, align);
            let painter = Self {
                factory: create_factory()?,
                typed: format(w!("Segoe UI"), 16.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                name: format(w!("Segoe UI"), 14.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                detail: format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                tile: format(w!("Segoe UI"), 12.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                heading: format(w!("Segoe UI Semibold"), 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                symbol: format(w!("Segoe Fluent Icons"), 16.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                target: None,
                bitmaps: HashMap::new(),
                write,
            };
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            for format in [&painter.name, &painter.detail, &painter.tile] {
                format.SetTrimming(&trimming, &painter.write.CreateEllipsisTrimmingSign(format)?)?;
            }
            Ok(painter)
        }
    }

    pub fn draw(
        &mut self,
        surface: &mut Option<Surface>,
        dpi: f32,
        view: &View,
        pictures: &Pictures,
    ) -> Result<()> {
        let result = self.try_draw(surface, dpi, view, pictures);
        if result.is_err() {
            // Start again from nothing, including the bitmaps tied to the old target.
            self.target = None;
            self.bitmaps.clear();
            *surface = None;
            return self.try_draw(surface, dpi, view, pictures);
        }
        result
    }

    /// Frees what's only needed while it's open.
    pub fn rest(&mut self) {
        self.bitmaps.clear();
        self.target = None;
    }

    fn try_draw(
        &mut self,
        surface: &mut Option<Surface>,
        dpi: f32,
        view: &View,
        pictures: &Pictures,
    ) -> Result<()> {
        let pixels = |dips: f32| (dips * dpi / 96.0).round() as i32;
        let (width, height) = (pixels(WIDTH), pixels(HEIGHT));
        if !matches!(surface, Some(s) if s.width == width && s.height == height) {
            *surface = Some(Surface::new(width, height)?);
        }
        if self.target.is_none() {
            self.target = Some(Target::new(&self.factory)?);
        }
        let Self { target: Some(target), bitmaps, .. } = self else { unreachable!("created above") };
        for item in &view.page.items {
            let Icon::Shell(name) = &item.entry.icon else { continue };
            if !bitmaps.contains_key(name)
                && let Some(Some(picture)) = pictures.get(name)
            {
                bitmaps.insert(name.clone(), upload(target, picture)?);
            }
        }
        let Some(surface) = surface else { unreachable!("created above") };
        let this = &*self;
        let Some(target) = &this.target else { unreachable!("created above") };
        target.paint(surface, dpi, |target| this.paint(target, view))
    }

    fn paint(&self, target: &Target, view: &View) {
        let whole = rect(0.0, 0.0, WIDTH, HEIGHT);
        target.fill(whole, RADIUS, &view.glass.map_or(SOLID_TINT, glass_tint));
        target.outline(whole, RADIUS, &EDGE_LINE);
        self.search_box(target, view);
        for (text, area) in &view.page.headings {
            target.colored_text(text, &self.heading, d2d(*area), &FAINT);
        }
        let note = rect(PADDING, TOP, WIDTH - PADDING, TOP + 60.0);
        target.colored_text(view.page.note, &self.tile, note, &FAINT);
        for (index, item) in view.page.items.iter().enumerate() {
            self.item(target, item, view.chosen == Some(index), view);
        }
        if let Some((from, to)) = view.page.scroll {
            let height = BOTTOM - TOP;
            let x = WIDTH - PADDING / 2.0;
            let bar = rect(x - 1.5, TOP + from * height, x + 1.5, TOP + to * height);
            target.fill(bar, 1.5, &grey(1.0, 0.3));
        }
        // Says what a button does while it's chosen.
        let button = view.chosen.and_then(|index| view.page.items.get(index));
        let button = button.filter(|item| item.look == Look::Button);
        let line = view.question.or(button.map(|item| item.entry.title.as_str())).unwrap_or(view.tip);
        let area = rect(100.0, BUTTONS.top, WIDTH - 184.0, BUTTONS.bottom);
        let color = if view.question.is_some() { &view.accent } else { &FAINT };
        target.colored_text(line, &self.tile, area, color);
    }

    fn search_box(&self, target: &Target, view: &View) {
        let area = d2d(SEARCH);
        target.fill(area, 10.0, &FIELD);
        let glass = rect(area.left + 6.0, area.top, area.left + 38.0, area.bottom);
        target.colored_text("\u{E721}", &self.symbol, glass, &FAINT);

        let beside = if view.scope.is_empty() { 12.0 } else { 104.0 };
        let scope = rect(area.right - 100.0, area.top, area.right - 12.0, area.bottom);
        target.colored_text(view.scope, &self.detail, scope, &view.accent);
        let area = rect(area.left + 44.0, area.top, area.right - beside, area.bottom);
        let wide = self.width_of(view.query);
        let caret = self.width_of(&view.query[..view.caret]);
        // Long text moves along with the caret.
        let shift = (caret - (area.right - area.left) + 2.0).max(0.0);
        if view.query.is_empty() {
            let beside = rect(area.left + 4.0, area.top, area.right, area.bottom);
            target.colored_text(view.hint, &self.typed, beside, &FAINT);
        }
        unsafe {
            target.render.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
            let line = rect(area.left - shift, area.top, area.left - shift + wide + 10.0, area.bottom);
            target.text(view.query, &self.typed, line);
            target.render.PopAxisAlignedClip();
        }
        let x = (area.left + caret - shift).round();
        target.fill(rect(x, area.top + 11.0, x + 1.5, area.bottom - 11.0), 0.0, &view.accent);
    }

    /// Of typed text.
    fn width_of(&self, text: &str) -> f32 {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut size = DWRITE_TEXT_METRICS::default();
        unsafe {
            self.write
                .CreateTextLayout(&text, &self.typed, f32::MAX, 100.0)
                .and_then(|layout| layout.GetMetrics(&mut size))
        }
        .map_or(0.0, |()| size.widthIncludingTrailingWhitespace)
    }

    fn item(&self, target: &Target, item: &Placed, chosen: bool, view: &View) {
        let area = d2d(item.area);
        if chosen {
            target.fill(inset(area, 2.0), 8.0, &CHOSEN);
        }
        let entry = &item.entry;
        let icon = |x: f32, y: f32, size: f32| match &entry.icon {
            Icon::Glyph(glyph) => {
                let area = rect(x - 16.0, y - 16.0, x + 16.0, y + 16.0);
                target.text(&glyph.to_string(), &self.symbol, area);
            }
            Icon::Shell(name) => {
                let Some(bitmap) = self.bitmaps.get(name) else { return };
                let half = size / 2.0;
                let area = rect(x - half, y - half, x + half, y + half);
                let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
                unsafe { target.render.DrawBitmap(bitmap, Some(&area), 1.0, mode, None) };
            }
        };
        let (x, y) = (item.area.center_x(), item.area.center_y());
        match item.look {
            Look::Button => icon(x, y, 16.0),
            Look::Tile => {
                icon(x, area.top + 32.0, 32.0);
                let name = rect(area.left + 6.0, area.top + 54.0, area.right - 6.0, area.top + 76.0);
                target.text(&entry.title, &self.tile, name);
            }
            Look::Row => {
                if chosen {
                    let mark = rect(area.left + 2.0, y - 8.0, area.left + 5.0, y + 8.0);
                    target.fill(mark, 1.5, &view.accent);
                }
                icon(area.left + 26.0, y, 24.0);
                // The name can take what the rest leaves over.
                let middle = area.right - if entry.detail.is_empty() { 12.0 } else { 200.0 };
                target.text(&entry.title, &self.name, rect(area.left + 50.0, area.top, middle, area.bottom));
                let detail = rect(middle + 10.0, area.top, area.right - 12.0, area.bottom);
                target.colored_text(&entry.detail, &self.detail, detail, &FAINT);
            }
        }
    }
}

fn upload(target: &Target, picture: &Picture) -> Result<ID2D1Bitmap> {
    let size = D2D_SIZE_U { width: picture.width, height: picture.height };
    let properties = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let pixels = Some(picture.pixels.as_ptr().cast());
    unsafe { target.render.CreateBitmap(size, pixels, picture.width * 4, &properties) }
}

fn d2d(r: Rect) -> D2D_RECT_F {
    rect(r.left, r.top, r.right, r.bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(count: usize) -> Vec<Entry> {
        let entry = |index: usize| Entry {
            title: index.to_string(),
            detail: String::new(),
            action: Action::AllApps,
            icon: Icon::Glyph('x'),
        };
        (0..count).map(entry).collect()
    }

    #[test]
    fn arrows_go_where_they_point() {
        // Two rows of six, then three files, then the buttons.
        let page = Page::home(entries(0), entries(12), entries(5));
        assert_eq!(page.items.iter().filter(|item| item.look == Look::Row).count(), 3);
        let next = |from, direction| page.next(from, direction);
        assert_eq!(next(1, Direction::Right), Some(2));
        assert_eq!(next(1, Direction::Down), Some(7));
        assert_eq!(next(7, Direction::Up), Some(1));
        assert_eq!(next(5, Direction::Right), None);
        assert_eq!(next(10, Direction::Down), Some(12), "the first file");
        assert_eq!(next(12, Direction::Down), Some(13));
        assert_eq!(page.items[next(14, Direction::Down).unwrap()].look, Look::Button);
        assert_eq!(next(0, Direction::Up), None);
    }

    #[test]
    fn everything_fits() {
        for (pins, used, recent) in [(0, 0, 9), (0, 12, 9), (3, 12, 9), (12, 12, 9), (40, 12, 9)] {
            let page = Page::home(entries(pins), entries(used), entries(recent));
            for item in page.items.iter().filter(|item| item.look != Look::Button) {
                assert!(item.area.bottom <= BOTTOM + 0.5, "{pins} {used} {recent}");
            }
        }
        let last = Page::list(&entries(ROWS), 0, "").items[ROWS - 1].area;
        assert!(last.bottom <= BOTTOM + 0.5);
    }
}
