//! Places and draws what's in a card. All lengths are in DIPs.

use super::card::{Action, Align, Canvas, Color, Element, Input, Kind, Text, Width};
use super::drawing::{self, Paint};
use super::script::images::{Picture, WEB};
use crate::accent::Accent;
use crate::canvas::{TEXT, Target, grey, inset, rect};
use crate::start::field::Field;
use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{HSTRING, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

const COLUMN_GAP: f32 = 12.0;
const EMPHASIS_PADDING: f32 = 10.0;
const PROGRESS_HEIGHT: f32 = 5.0;
const GRAPH_HEIGHT: f32 = 52.0;
/// The graph has room for this many values, with the newest on the right.
const GRAPH_VALUES: usize = 60;

/// The bar, with the space next to it.
pub const SCROLL_BAR: f32 = 10.0;
const SHORTEST_BAR: f32 = 16.0;
const LOWEST_SCROLL: f32 = 20.0;

const CONTROL_HEIGHT: f32 = 32.0;
const CONTROL_PADDING: f32 = 12.0;
const CONTROL_RADIUS: f32 = 6.0;

const TRACK: D2D1_COLOR_F = grey(1.0, 0.13);
const EMPHASIS: D2D1_COLOR_F = grey(1.0, 0.055);
const SUBTLE: f32 = 0.68;

enum Shape {
    Text(IDWriteTextLayout, D2D1_COLOR_F),
    Box,
    Progress(f32, D2D1_COLOR_F),
    Graph(Vec<f32>, D2D1_COLOR_F),
    /// The rest is with the control.
    Button(IDWriteTextLayout, bool),
    Input,
    /// With how much larger it's shown.
    Canvas(Vec<drawing::Shape>, f32),
    /// Its name.
    Image(String),
    Scroll(Scroll),
}

/// A part that can be scrolled.
pub struct Scroll {
    pub name: String,
    /// How much of it doesn't fit, and how far it's scrolled.
    pub hidden: f32,
    pub offset: f32,
}

pub struct Placed {
    pub area: D2D_RECT_F,
    shape: Shape,
    pub control: Option<Control>,
    /// The place in the list of the scrolled part that it's in.
    pub within: Option<usize>,
}

impl Placed {
    fn new(area: D2D_RECT_F, shape: Shape, control: Option<Control>) -> Self {
        Self { area, shape, control, within: None }
    }

    pub fn scroll(&self) -> Option<&Scroll> {
        if let Shape::Scroll(scroll) = &self.shape { Some(scroll) } else { None }
    }
}

impl Scroll {
    /// Where the bar is in `area`, from its top, and how long it is.
    pub fn bar(&self, area: &D2D_RECT_F) -> (f32, f32) {
        let shown = area.bottom - area.top;
        let length = (shown * shown / (shown + self.hidden)).max(SHORTEST_BAR).min(shown);
        ((shown - length) * self.offset / self.hidden, length)
    }
}

/// Moves what's in each scrolled part. `offsets` has how far, by its name.
pub fn scroll(placed: &mut [Placed], offsets: &HashMap<String, f32>) {
    for index in 0..placed.len() {
        if let Shape::Scroll(scroll) = &mut placed[index].shape {
            scroll.offset = offsets.get(&scroll.name).map_or(0.0, |offset| offset.clamp(0.0, scroll.hidden));
        } else if let Some(offset) = placed[index].within.and_then(|part| placed[part].scroll()).map(|part| part.offset) {
            placed[index].area.top -= offset;
            placed[index].area.bottom -= offset;
        }
    }
}

/// Something that can be used, and not only looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Button(Action),
    Input(Input),
    Canvas {
        /// From its own lengths to ours.
        scale: f32,
        press: Option<f64>,
        moves: Option<f64>,
        key: Option<f64>,
    },
}

/// How the controls are being used, by their place among all of them.
#[derive(Default)]
pub struct Use {
    pub hover: Option<usize>,
    pub pressed: Option<usize>,
    pub focus: Option<usize>,
    /// Shown for the keyboard only.
    pub shows_focus: bool,
    /// What's typed in the inputs, by name.
    pub fields: HashMap<String, Field>,
}

pub struct Painter {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    accent: Accent,
    /// Of the package, by their name.
    images: HashMap<String, ID2D1Bitmap>,
    /// Where the screen ends, so that everything in a scrolled part can be reached.
    pub lowest: f32,
}

/// One line of ordinary text.
fn label(text: &str) -> Text {
    Text {
        text: text.into(),
        size: 13.0,
        bold: false,
        subtle: false,
        color: Color::Default,
        align: Align::Left,
        wrap: false,
    }
}

impl Painter {
    pub fn new(factory: ID2D1Factory) -> Result<Self> {
        let write = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
        Ok(Self { factory, write, accent: Accent::load(), images: HashMap::new(), lowest: f32::MAX })
    }

    /// The same, but only for those from the web.
    pub fn change_web_images(&mut self, target: &Target, new: Vec<Picture>, keeps: impl Fn(&str) -> bool) -> Result<()> {
        self.change_images(target, new, |name| !name.starts_with(WEB) || keeps(name))
    }

    /// Adds those, and leaves out what it doesn't keep.
    pub fn change_images(&mut self, target: &Target, new: Vec<Picture>, keeps: impl Fn(&str) -> bool) -> Result<()> {
        self.images.retain(|name, _| keeps(name));
        let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
        let about = D2D1_BITMAP_PROPERTIES { pixelFormat: format, dpiX: 96.0, dpiY: 96.0 };
        for Picture { name, width, height, pixels } in new {
            let size = D2D_SIZE_U { width, height };
            let image = unsafe { target.render.CreateBitmap(size, Some(pixels.as_ptr().cast()), width * 4, &about) }?;
            self.images.insert(name, image);
        }
        Ok(())
    }

    /// As it is, or `width` wide. Nothing for one that isn't there.
    fn image_size(&self, name: &str, width: Option<f32>, room: f32) -> (f32, f32) {
        let Some(image) = self.images.get(name) else { return (0.0, 0.0) };
        let own = unsafe { image.GetSize() };
        let width = width.unwrap_or(own.width).min(room);
        (width, own.height * width / own.width)
    }

    /// Adds `items` under each other to `placed`, and says where they end.
    pub fn place(
        &self,
        items: &[Element],
        (left, top): (f32, f32),
        width: f32,
        placed: &mut Vec<Placed>,
    ) -> Result<f32> {
        let mut y = top;
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                y += item.spacing;
            }
            let mut add = |height: f32, shape| {
                placed.push(Placed::new(rect(left, y, left + width, y + height), shape, None));
                y + height
            };
            y = match &item.kind {
                Kind::Text(text) => {
                    let layout = self.layout(text, width)?;
                    let mut size = DWRITE_TEXT_METRICS::default();
                    unsafe { layout.GetMetrics(&mut size) }?;
                    let color = self.color(text.color, TEXT);
                    let color = D2D1_COLOR_F { a: if text.subtle { SUBTLE } else { 1.0 }, ..color };
                    add(size.height.ceil(), Shape::Text(layout, color))
                }
                Kind::Progress(part, color) => {
                    add(PROGRESS_HEIGHT, Shape::Progress(*part, self.color(*color, self.accent.color())))
                }
                Kind::Graph(values, color) => {
                    let color = self.color(*color, self.accent.color());
                    add(GRAPH_HEIGHT, Shape::Graph(values.clone(), color))
                }
                Kind::Container { items, emphasis: false } => self.place(items, (left, y), width, placed)?,
                Kind::Container { items, emphasis: true } => {
                    let behind = placed.len();
                    let area = rect(left, y, left + width, y);
                    placed.push(Placed::new(area, Shape::Box, None));
                    let inside = (left + EMPHASIS_PADDING, y + EMPHASIS_PADDING);
                    let room = (width - 2.0 * EMPHASIS_PADDING).max(0.0);
                    let bottom = self.place(items, inside, room, placed)? + EMPHASIS_PADDING;
                    placed[behind].area.bottom = bottom;
                    bottom
                }
                Kind::Columns(columns) => {
                    let mut x = left;
                    let mut lowest = y;
                    for (width, (_, items)) in self.widths(columns, width)?.into_iter().zip(columns) {
                        lowest = lowest.max(self.place(items, (x, y), width, placed)?);
                        x += width + COLUMN_GAP;
                    }
                    lowest
                }
                Kind::Button { text, does, wide, .. } => {
                    let own = self.button_width(text)?;
                    let taken = if *wide { width } else { own.min(width) };
                    let layout = self.layout(&label(text), (taken - 2.0 * CONTROL_PADDING).max(0.0))?;
                    let area = rect(left, y, left + taken, y + CONTROL_HEIGHT);
                    let shape = Shape::Button(layout, matches!(item.kind, Kind::Button { primary: true, .. }));
                    placed.push(Placed::new(area, shape, Some(Control::Button(does.clone()))));
                    area.bottom
                }
                Kind::Input(input) => {
                    let area = rect(left, y, left + width, y + CONTROL_HEIGHT);
                    placed.push(Placed::new(area, Shape::Input, Some(Control::Input(input.clone()))));
                    area.bottom
                }
                Kind::Canvas(Canvas { width: own, height, shapes, press, moves, key }) => {
                    let scale = width / own;
                    let area = rect(left, y, left + width, y + height * scale);
                    let control = Control::Canvas { scale, press: *press, moves: *moves, key: *key };
                    // One that does nothing with it is for moving the window.
                    let control = (press.is_some() || moves.is_some() || key.is_some()).then_some(control);
                    placed.push(Placed::new(area, Shape::Canvas(shapes.clone(), scale), control));
                    area.bottom
                }
                Kind::Image { name, width: wanted, align } => {
                    let (taken, height) = self.image_size(name, *wanted, width);
                    let left = left + (width - taken) * match align {
                        Align::Left => 0.0,
                        Align::Center => 0.5,
                        Align::Right => 1.0,
                    };
                    let area = rect(left, y, left + taken, y + height);
                    placed.push(Placed::new(area, Shape::Image(name.clone()), None));
                    area.bottom
                }
                Kind::Scroll { name, height, items } => {
                    let part = placed.len();
                    let height = height.min(self.lowest - y).max(LOWEST_SCROLL);
                    let scroll = Scroll { name: name.clone(), hidden: 0.0, offset: 0.0 };
                    placed.push(Placed::new(rect(left, y, left + width, y), Shape::Scroll(scroll), None));
                    let mut bottom = self.place(items, (left, y), width, placed)?;
                    if bottom - y > height {
                        placed.truncate(part + 1);
                        bottom = self.place(items, (left, y), (width - SCROLL_BAR).max(0.0), placed)?;
                    }
                    placed[part + 1..].iter_mut().for_each(|item| item.within = Some(part));
                    let end = bottom.min(y + height);
                    placed[part].area.bottom = end;
                    if let Shape::Scroll(scroll) = &mut placed[part].shape {
                        scroll.hidden = bottom - end;
                    }
                    end
                }
            };
        }
        Ok(y)
    }

    /// Of each column, which together never take more than `width`.
    fn widths(&self, columns: &[(Width, Vec<Element>)], width: f32) -> Result<Vec<f32>> {
        let mut left = (width - COLUMN_GAP * columns.len().saturating_sub(1) as f32).max(0.0);
        let mut widths = vec![0.0; columns.len()];
        let mut shares = 0.0;
        for (taken, (width, items)) in widths.iter_mut().zip(columns) {
            *taken = match width {
                Width::Auto => self.natural_width(items)?.min(left),
                Width::Fixed(width) => width.min(left),
                Width::Share(share) => {
                    shares += share;
                    continue;
                }
            };
            left -= *taken;
        }
        for (taken, (width, _)) in widths.iter_mut().zip(columns) {
            if let Width::Share(share) = width {
                *taken = left * share / shares;
            }
        }
        Ok(widths)
    }

    /// What `items` would take if there was room for everything.
    fn natural_width(&self, items: &[Element]) -> Result<f32> {
        let mut widest = 0f32;
        for item in items {
            widest = widest.max(match &item.kind {
                Kind::Text(text) => {
                    let mut size = DWRITE_TEXT_METRICS::default();
                    unsafe { self.layout(text, f32::MAX)?.GetMetrics(&mut size) }?;
                    size.width.ceil() + 1.0
                }
                Kind::Container { items, emphasis } => {
                    self.natural_width(items)? + if *emphasis { 2.0 * EMPHASIS_PADDING } else { 0.0 }
                }
                Kind::Columns(columns) => {
                    let mut sum = COLUMN_GAP * columns.len().saturating_sub(1) as f32;
                    for (width, items) in columns {
                        sum += if let Width::Fixed(width) = width { *width } else { self.natural_width(items)? };
                    }
                    sum
                }
                Kind::Progress(..) | Kind::Graph(..) => 60.0,
                Kind::Button { text, .. } => self.button_width(text)?,
                Kind::Input(_) => 120.0,
                Kind::Canvas(canvas) => canvas.width,
                Kind::Image { name, width, .. } => self.image_size(name, *width, f32::MAX).0,
                Kind::Scroll { items, .. } => self.natural_width(items)? + SCROLL_BAR,
            });
        }
        Ok(widest)
    }

    fn button_width(&self, text: &str) -> Result<f32> {
        let mut size = DWRITE_TEXT_METRICS::default();
        unsafe { self.layout(&label(text), f32::MAX)?.GetMetrics(&mut size) }?;
        Ok(size.width.ceil() + 1.0 + 2.0 * CONTROL_PADDING)
    }

    fn layout(&self, text: &Text, width: f32) -> Result<IDWriteTextLayout> {
        let weight = if text.bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        unsafe {
            let format = self.write.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                text.size,
                w!(""),
            )?;
            // Measuring how wide it is only works from the left.
            let align = if width == f32::MAX { Align::Left } else { text.align };
            format.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            if !text.wrap {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let trimming =
                    DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                format.SetTrimming(&trimming, &self.write.CreateEllipsisTrimmingSign(&format)?)?;
            }
            self.write.CreateTextLayout(&HSTRING::from(&text.text), &format, width, f32::MAX)
        }
    }

    fn color(&self, color: Color, default: D2D1_COLOR_F) -> D2D1_COLOR_F {
        match color {
            Color::Default => default,
            Color::Accent => self.accent.color(),
            Color::Good => D2D1_COLOR_F { r: 0.42, g: 0.85, b: 0.55, a: 1.0 },
            Color::Warning => D2D1_COLOR_F { r: 1.0, g: 0.78, b: 0.33, a: 1.0 },
            Color::Attention => D2D1_COLOR_F { r: 1.0, g: 0.5, b: 0.43, a: 1.0 },
        }
    }

    /// `usage` is of the controls.
    pub fn paint(&self, target: &Target, placed: &[Placed], usage: &Use) {
        let mut index = 0;
        for Placed { area, shape, control, within } in placed {
            let this = control.as_ref().map(|_| index);
            index += this.map_or(0, |_| 1);
            let is = |other: Option<usize>| this.is_some() && this == other;
            let clip = within.map(|part| placed[part].area);
            if let Some(clip) = clip {
                if area.bottom < clip.top || area.top > clip.bottom {
                    continue;
                }
                unsafe { target.render.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            }
            match shape {
                Shape::Text(layout, color) => unsafe {
                    target.brush.SetColor(color);
                    let at = Vector2 { X: area.left, Y: area.top };
                    let options = D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
                    target.render.DrawTextLayout(at, layout, &target.brush, options);
                },
                Shape::Box => target.fill(*area, 8.0, &EMPHASIS),
                Shape::Progress(part, color) => {
                    let radius = PROGRESS_HEIGHT / 2.0;
                    target.fill(*area, radius, &TRACK);
                    if *part > 0.0 {
                        // At least a dot, so that a little doesn't look like nothing.
                        let width = ((area.right - area.left) * part).max(PROGRESS_HEIGHT);
                        target.fill(D2D_RECT_F { right: area.left + width, ..*area }, radius, color);
                    }
                }
                Shape::Graph(values, color) => {
                    target.fill(*area, 6.0, &grey(0.0, 0.2));
                    let _ = self.graph(target, *area, values, color);
                }
                Shape::Button(layout, primary) => {
                    let level = match (is(usage.pressed), is(usage.hover)) {
                        (true, _) => 0.06,
                        (_, true) => 0.17,
                        _ => 0.11,
                    };
                    let accent = self.accent.color();
                    let strength = if is(usage.hover) || is(usage.pressed) { 0.85 } else { 1.0 };
                    let back = if *primary { D2D1_COLOR_F { a: strength, ..accent } } else { grey(1.0, level) };
                    target.fill(*area, CONTROL_RADIUS, &back);
                    // Dark on a light accent, or it can't be read.
                    let light = 0.3 * accent.r + 0.59 * accent.g + 0.11 * accent.b;
                    let color = if *primary && light > 0.55 { grey(0.05, 1.0) } else { TEXT };
                    let mut size = DWRITE_TEXT_METRICS::default();
                    unsafe {
                        let _ = layout.GetMetrics(&mut size);
                        target.brush.SetColor(&color);
                        let y = area.top + (CONTROL_HEIGHT - size.height) / 2.0;
                        let at = Vector2 { X: area.left + CONTROL_PADDING, Y: y };
                        let options = D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
                        target.render.DrawTextLayout(at, layout, &target.brush, options);
                    }
                }
                Shape::Input => {
                    if let Some(Control::Input(input)) = control {
                        let _ = self.input(target, *area, input, usage.fields.get(&input.name), is(usage.focus));
                    }
                }
                Shape::Canvas(shapes, scale) => {
                    unsafe {
                        target.render.PushAxisAlignedClip(area, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        let (x, y) = (area.left, area.top);
                        let place = Matrix3x2 { M11: *scale, M12: 0.0, M21: 0.0, M22: *scale, M31: x, M32: y };
                        target.render.SetTransform(&place);
                        let color = |paint| match paint {
                            Paint::Named(color) => self.color(color, TEXT),
                            Paint::Subtle => grey(1.0, SUBTLE),
                            Paint::Exact(color) => color,
                        };
                        let factories = (&self.factory, &self.write);
                        let _ = drawing::paint(&target.render, &target.brush, factories, shapes, &self.images, color);
                        target.render.SetTransform(&Matrix3x2::identity());
                        target.render.PopAxisAlignedClip();
                    }
                }
                Shape::Image(name) => {
                    if let Some(image) = self.images.get(name) {
                        let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
                        unsafe { target.render.DrawBitmap(image, Some(area), 1.0, mode, None) };
                    }
                }
                Shape::Scroll(scroll) if scroll.hidden > 0.0 => {
                    let (top, length) = scroll.bar(area);
                    let bar = rect(area.right - 4.0, area.top + top, area.right, area.top + top + length);
                    target.fill(bar, 2.0, &grey(1.0, 0.3));
                }
                Shape::Scroll(_) => {}
            }
            if usage.shows_focus && is(usage.focus) {
                target.outline(inset(*area, -2.0), CONTROL_RADIUS + 2.0, &TEXT);
            }
            if clip.is_some() {
                unsafe { target.render.PopAxisAlignedClip() };
            }
        }
    }

    fn input(
        &self,
        target: &Target,
        area: D2D_RECT_F,
        input: &Input,
        field: Option<&Field>,
        is_focused: bool,
    ) -> Result<()> {
        target.fill(area, CONTROL_RADIUS, &grey(0.0, 0.25));
        target.outline(area, CONTROL_RADIUS, &grey(1.0, 0.16));
        if is_focused {
            let line = rect(area.left + 3.0, area.bottom - 2.0, area.right - 3.0, area.bottom);
            target.fill(line, 1.0, &self.accent.color());
        }
        let (typed, caret) = field.map_or((input.value.as_str(), 0), |field| (field.text.as_str(), field.caret));
        let dots = |text: &str| "•".repeat(text.chars().count());
        let shown = if input.is_secret { dots(typed) } else { typed.to_string() };
        let before = if input.is_secret { dots(&typed[..caret]) } else { typed[..caret].to_string() };
        let is_hint = typed.is_empty();
        let layout = self.layout(&label(if is_hint { &input.hint } else { &shown }), f32::MAX)?;
        let inside = rect(area.left + 10.0, area.top, area.right - 10.0, area.bottom);
        let (mut x, mut y, mut hit) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        unsafe {
            let at = before.encode_utf16().count() as u32;
            layout.HitTestTextPosition(if is_hint { 0 } else { at }, false, &mut x, &mut y, &mut hit)?;
            // So that the caret is always in sight.
            let moved = if is_focused { (x - (inside.right - inside.left) + 2.0).max(0.0) } else { 0.0 };
            let top = area.top + (CONTROL_HEIGHT - hit.height) / 2.0;
            target.render.PushAxisAlignedClip(&inside, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.brush.SetColor(&grey(1.0, if is_hint { 0.45 } else { 1.0 }));
            let at = Vector2 { X: inside.left - moved, Y: top };
            target.render.DrawTextLayout(at, &layout, &target.brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            if is_focused {
                let x = inside.left - moved + x;
                target.fill(rect(x, top, x + 1.0, top + hit.height), 0.0, &TEXT);
            }
            target.render.PopAxisAlignedClip();
        }
        Ok(())
    }

    fn graph(&self, target: &Target, area: D2D_RECT_F, values: &[f32], color: &D2D1_COLOR_F) -> Result<()> {
        let values = &values[values.len().saturating_sub(GRAPH_VALUES)..];
        let step = (area.right - area.left) / (GRAPH_VALUES - 1) as f32;
        let points: Vec<Vector2> = values
            .iter()
            .rev()
            .enumerate()
            .map(|(back, value)| Vector2 {
                X: area.right - back as f32 * step,
                Y: area.bottom - 2.0 - value * (area.bottom - area.top - 4.0),
            })
            .collect();
        let (Some(newest), Some(oldest)) = (points.first(), points.last()) else { return Ok(()) };
        unsafe {
            let line = self.factory.CreatePathGeometry()?;
            let sink = line.Open()?;
            sink.BeginFigure(*newest, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&points);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;

            let under = self.factory.CreatePathGeometry()?;
            let sink = under.Open()?;
            sink.BeginFigure(Vector2 { X: newest.X, Y: area.bottom }, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&points);
            sink.AddLines(&[Vector2 { X: oldest.X, Y: area.bottom }]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;

            target.brush.SetColor(&D2D1_COLOR_F { a: 0.15, ..*color });
            target.render.FillGeometry(&under, &target.brush, None);
            target.brush.SetColor(color);
            target.render.DrawGeometry(&line, &target.brush, 1.5, None);
        }
        Ok(())
    }
}
