//! Draws what has a place.

use super::edit::Editor;
use super::layout::{BAR_WIDTH, Node, both};
use super::{Align, Area, Color, Element, Font, Id, Input, Kind, Style, TEXT, theme, with_alpha};
use crate::canvas::{Target, create_factory, grey, inset, rect};
use crate::cards::script::images::Picture;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{BOOL, HSTRING, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

/// Around what's typed.
const INPUT_PADDING: (f32, f32) = (9.0, 7.0);
/// Layouts that weren't needed for this many pictures are forgotten.
const KEEP: u32 = 3;

struct Laid {
    layout: IDWriteTextLayout,
    size: (f32, f32),
    used: Cell<u32>,
}

type Key = (String, Style, u32);

pub struct Painter {
    pub target: Target,
    pub factory: ID2D1Factory,
    write: IDWriteFactory,
    /// Making these is the slow part, and most stay the same.
    laid: RefCell<HashMap<Key, Laid>>,
    pass: Cell<u32>,
    images: HashMap<String, ID2D1Bitmap>,
}

/// How everything is being used.
pub struct Use<'a> {
    pub mouse: Option<(f32, f32)>,
    /// Whether only what's in front can be used, from this place in the list.
    pub from: usize,
    pub pressed: Option<Id>,
    pub focus: Option<Id>,
    pub shows_focus: bool,
    /// The slider that's being moved, and where it is.
    pub slider: Option<(Id, f32)>,
    pub editors: &'a HashMap<Id, Editor>,
    /// A finger can't hover, so then everything is always there.
    pub has_touch: bool,
}

impl Use<'_> {
    pub fn is_over<M>(&self, nodes: &[Node<M>], index: usize) -> bool {
        index >= self.from && self.mouse.is_some_and(|at| nodes[index].contains(at))
    }

    /// Whether it isn't waiting for the mouse.
    pub fn is_seen<M>(&self, nodes: &[Node<M>], index: usize) -> bool {
        let Some((group, wants_mouse)) = nodes[index].seen_with else { return true };
        let has_focus = || self.shows_focus && nodes.iter().enumerate().any(|(other, node)| {
            Some(node.id) == self.focus && is_within(nodes, other, group)
        });
        let is_used = self.is_over(nodes, group) || has_focus();
        if wants_mouse { is_used || self.has_touch } else { !is_used }
    }
}

pub fn is_within<M>(nodes: &[Node<M>], mut index: usize, of: usize) -> bool {
    while index != of {
        let Some(parent) = nodes[index].parent else { return false };
        index = parent;
    }
    true
}

impl Painter {
    pub fn new() -> Result<Self> {
        let factory = create_factory()?;
        Ok(Self {
            target: Target::new(&factory)?,
            factory,
            write: unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?,
            laid: RefCell::default(),
            pass: Cell::new(0),
            images: HashMap::new(),
        })
    }

    pub fn add_image(&mut self, picture: &Picture) {
        let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
        let about = D2D1_BITMAP_PROPERTIES { pixelFormat: format, dpiX: 96.0, dpiY: 96.0 };
        let size = D2D_SIZE_U { width: picture.width, height: picture.height };
        let pixels = Some(picture.pixels.as_ptr().cast());
        if let Ok(image) = unsafe { self.target.render.CreateBitmap(size, pixels, picture.width * 4, &about) } {
            self.images.insert(picture.name.clone(), image);
        }
    }

    // ------------------------------------------------------------ text

    fn make(&self, text: &str, style: &Style, width: f32) -> Result<IDWriteTextLayout> {
        let font = if style.font == Font::Icons { w!("Segoe Fluent Icons") } else { w!("Segoe UI") };
        unsafe {
            let format = self.write.CreateTextFormat(
                font,
                None,
                DWRITE_FONT_WEIGHT(style.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.size as f32 / 10.0,
                w!(""),
            )?;
            // Measuring how wide it is only works from the left.
            format.SetTextAlignment(match style.align {
                Align::Center if width != f32::MAX => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::End if width != f32::MAX => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            })?;
            let mut height = f32::MAX;
            if style.lines > 0 {
                let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                format.SetTrimming(&trimming, &self.write.CreateEllipsisTrimmingSign(&format)?)?;
                if style.lines == 1 {
                    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                } else {
                    height = self.line_height(style) * style.lines as f32 + 0.5;
                }
            } else {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            }
            let content = HSTRING::from(text);
            let layout = self.write.CreateTextLayout(&content, &format, width, height)?;
            if style.is_struck {
                let all = DWRITE_TEXT_RANGE { startPosition: 0, length: content.len() as u32 };
                layout.SetStrikethrough(true, all)?;
            }
            Ok(layout)
        }
    }

    fn with_layout<R>(&self, text: &str, style: &Style, width: f32, work: impl FnOnce(&Laid) -> R) -> Option<R> {
        let key = (text.to_string(), *style, width.to_bits());
        if !self.laid.borrow().contains_key(&key) {
            let layout = self.make(text, style, width).ok()?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe { layout.GetMetrics(&mut metrics) }.ok()?;
            let most = if style.lines > 1 { self.line_height(style) * style.lines as f32 } else { f32::MAX };
            let size = (metrics.widthIncludingTrailingWhitespace, metrics.height.min(most));
            self.laid.borrow_mut().insert(key.clone(), Laid { layout, size, used: Cell::new(0) });
        }
        let laid = self.laid.borrow();
        let found = laid.get(&key)?;
        found.used.set(self.pass.get());
        Some(work(found))
    }

    pub fn measure(&self, text: &str, style: &Style, width: f32) -> (f32, f32) {
        self.with_layout(text, style, width, |laid| laid.size).unwrap_or_default()
    }

    pub fn line_height(&self, style: &Style) -> f32 {
        self.measure("Ag", &Style { lines: 1, is_struck: false, align: Align::Start, ..*style }, f32::MAX).1
    }

    fn text(&self, text: &str, style: &Style, color: Color, area: Area) {
        let (width, room) = (area.right - area.left, area.bottom - area.top);
        self.with_layout(text, style, width, |laid| {
            // In the middle if there's more room than it needs.
            let top = area.top + if style.lines == 1 { (room - laid.size.1) / 2.0 } else { 0.0 };
            self.layout_at(&laid.layout, (area.left, top), color);
        });
    }

    fn layout_at(&self, layout: &IDWriteTextLayout, (x, y): (f32, f32), color: Color) {
        unsafe {
            self.target.brush.SetColor(&color);
            let options = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
            self.target.render.DrawTextLayout(Vector2 { X: x, Y: y }, layout, &self.target.brush, options);
        }
    }

    // ------------------------------------------------------------ what's typed

    /// What's shown, which is dots for a password.
    fn shown<M>(input: &Input<M>, text: &str) -> String {
        if input.is_secret { "•".repeat(text.chars().count()) } else { text.into() }
    }

    fn input_layout<M>(&self, input: &Input<M>, text: &str, width: f32) -> Option<IDWriteTextLayout> {
        let style = Style { lines: if input.lines.is_some() { 0 } else { 1 }, ..input.style };
        // One line goes on, and is moved so that the caret is in sight.
        let width = if input.lines.is_some() || input.style.align == Align::Center { width } else { f32::MAX };
        self.with_layout(&Self::shown(input, text), &style, width, |laid| laid.layout.clone())
    }

    fn inside_input<M>(input: &Input<M>, area: Area) -> Area {
        let (x, y) = if input.is_plain { (0.0, 0.0) } else { INPUT_PADDING };
        rect(area.left + x, area.top + y, area.right - x, area.bottom - y)
    }

    /// The left, top and height of the caret, from the start of the text.
    fn caret_in<M>(input: &Input<M>, layout: &IDWriteTextLayout, text: &str, at: usize) -> (f32, f32, f32) {
        let before = &text[..at];
        let at = if input.is_secret { before.chars().count() } else { before.encode_utf16().count() };
        let (mut x, mut y, mut hit) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        let _ = unsafe { layout.HitTestTextPosition(at as u32, false, &mut x, &mut y, &mut hit) };
        (x, y, hit.height)
    }

    /// How far the text is moved for the caret to be in sight.
    fn moved<M>(input: &Input<M>, caret: (f32, f32, f32), inside: &Area) -> (f32, f32) {
        let (width, height) = (inside.right - inside.left, inside.bottom - inside.top);
        if input.lines.is_some() {
            (0.0, (caret.1 + caret.2 - height).max(0.0))
        } else {
            ((caret.0 - width + 2.0).max(0.0), 0.0)
        }
    }

    /// Where in the window the caret is.
    pub fn caret<M>(&self, input: &Input<M>, editor: &Editor, area: Area) -> Option<Area> {
        let inside = Self::inside_input(input, area);
        let layout = self.input_layout(input, &editor.text, inside.right - inside.left)?;
        let caret = Self::caret_in(input, &layout, &editor.text, editor.caret);
        let moved = Self::moved(input, caret, &inside);
        let (x, y) = (inside.left + caret.0 - moved.0, inside.top + caret.1 - moved.1);
        Some(rect(x, y, x + 1.0, y + caret.2))
    }

    /// The place in the text that's closest to one in the window.
    pub fn place_at<M>(&self, input: &Input<M>, editor: &Editor, area: Area, (x, y): (f32, f32)) -> Option<usize> {
        let inside = Self::inside_input(input, area);
        let layout = self.input_layout(input, &editor.text, inside.right - inside.left)?;
        let caret = Self::caret_in(input, &layout, &editor.text, editor.caret);
        let moved = Self::moved(input, caret, &inside);
        let (mut is_after, mut is_inside, mut hit) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
        let (x, y) = (x - inside.left + moved.0, y - inside.top + moved.1);
        unsafe { layout.HitTestPoint(x, y, &mut is_after, &mut is_inside, &mut hit) }.ok()?;
        let units = (hit.textPosition + if is_after.as_bool() { hit.length } else { 0 }) as usize;
        let mut passed = 0;
        let at = editor.text.char_indices().find(|(_, c)| {
            let is_there = passed >= units;
            passed += if input.is_secret { 1 } else { c.len_utf16() };
            is_there
        });
        Some(at.map_or(editor.text.len(), |(at, _)| at))
    }

    fn input<M>(&self, input: &Input<M>, area: Area, editor: Option<&Editor>, is_focused: bool, is_over: bool, fade: f32) {
        let theme = theme();
        if !input.is_plain {
            self.target.fill(area, 6.0, &grey(0.0, 0.25 * fade));
            self.target.outline(area, 6.0, &faded(theme.line, fade));
        } else if input.lines.is_none() {
            // A number that can be changed.
            let level = if is_focused { 0.17 } else if is_over { 0.08 } else { 0.0 };
            self.target.fill(area, 8.0, &grey(1.0, level));
        }
        if is_focused && (!input.is_plain || input.lines.is_none()) {
            let side = if input.is_plain { 6.0 } else { 3.0 };
            let line = rect(area.left + side, area.bottom - 2.0, area.right - side, area.bottom);
            self.target.fill(line, 1.0, &theme.accent);
        }
        let inside = Self::inside_input(input, area);
        let typed = editor.map_or(input.value.as_str(), |editor| editor.text.as_str());
        let width = inside.right - inside.left;
        let Some(layout) = self.input_layout(input, typed, width) else { return };
        let caret = editor.map(|editor| Self::caret_in(input, &layout, typed, editor.caret));
        let moved = caret.filter(|_| is_focused).map_or((0.0, 0.0), |caret| Self::moved(input, caret, &inside));
        let from = (inside.left - moved.0, inside.top - moved.1);
        unsafe {
            let clip = rect(inside.left - 1.0, inside.top, inside.right + 1.0, inside.bottom);
            self.target.render.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            if let Some(editor) = editor.filter(|editor| is_focused && !editor.selection().is_empty()) {
                self.selection(input, &layout, editor, from);
            }
            if typed.is_empty() {
                let style = Style { lines: if input.lines.is_some() { 0 } else { 1 }, ..input.style };
                self.text(&input.hint, &style, grey(1.0, 0.45 * fade), inside);
            } else {
                self.layout_at(&layout, from, faded(TEXT, fade));
            }
            if let Some((x, y, height)) = caret.filter(|_| is_focused) {
                let (x, y) = ((from.0 + x).round(), from.1 + y);
                self.target.fill(rect(x, y, x + 1.0, y + height), 0.0, &TEXT);
            }
            self.target.render.PopAxisAlignedClip();
        }
    }

    fn selection<M>(&self, input: &Input<M>, layout: &IDWriteTextLayout, editor: &Editor, from: (f32, f32)) {
        let units = |text: &str| if input.is_secret { text.chars().count() } else { text.encode_utf16().count() } as u32;
        let (start, length) = (units(&editor.text[..editor.selection().start]), units(editor.selected()));
        let mut count = 0;
        unsafe {
            // The first call only says how many there are.
            let _ = layout.HitTestTextRange(start, length, from.0, from.1, None, &mut count);
            let mut parts = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
            if layout.HitTestTextRange(start, length, from.0, from.1, Some(&mut parts), &mut count).is_ok() {
                for part in parts {
                    // An empty line is selected too.
                    let right = part.left + part.width.max(4.0);
                    let area = rect(part.left, part.top, right, part.top + part.height);
                    self.target.fill(area, 0.0, &with_alpha(theme().accent, 0.45));
                }
            }
        }
    }

    // ------------------------------------------------------------ everything

    /// Forgets what hasn't been used in a while. Before every picture.
    pub fn begin(&self) {
        let pass = self.pass.get() + 1;
        self.pass.set(pass);
        self.laid.borrow_mut().retain(|_, laid| laid.used.get() + KEEP >= pass);
    }

    pub fn paint<M>(&self, nodes: &[Node<M>], usage: &Use) {
        for (index, node) in nodes.iter().enumerate() {
            let seen = both(&node.clip, &inset(node.area, -3.0));
            if node.fade <= 0.0 || seen.left >= seen.right || seen.top >= seen.bottom || !usage.is_seen(nodes, index) {
                continue;
            }
            let is_cut = node.parent.is_some() && node.clip != nodes[0].area;
            if is_cut {
                unsafe { self.target.render.PushAxisAlignedClip(&node.clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            }
            self.node(node, usage, usage.is_over(nodes, index) && node.is_usable);
            if is_cut {
                unsafe { self.target.render.PopAxisAlignedClip() };
            }
        }
        // On top of what's in them.
        for (index, node) in nodes.iter().enumerate().filter(|(_, node)| node.hidden > 0.0) {
            let (top, length) = node.bar();
            let at = |x: f32| rect(node.area.right - x, node.area.top + top, node.area.right - 2.0, node.area.top + top + length);
            let is_near = usage.mouse.is_some_and(|(x, _)| x > node.area.right - BAR_WIDTH) && usage.is_over(nodes, index);
            let is_near = is_near || usage.pressed == Some(node.id);
            self.target.fill(at(if is_near { 8.0 } else { 5.0 }), 3.0, &grey(1.0, if is_near { 0.45 } else { 0.25 }));
        }
    }

    fn node<M>(&self, node: &Node<M>, usage: &Use, is_over: bool) {
        let Node { area, element, fade, .. } = node;
        let (target, theme, fade) = (&self.target, theme(), *fade);
        let is_pressed = usage.pressed == Some(node.id);
        let is_focused = usage.focus == Some(node.id);
        let back = if is_over && element.hover.is_some() { element.hover } else { element.back };
        if let Some(back) = back {
            let fade = if is_pressed && element.hover.is_some() { fade * 0.8 } else { fade };
            self.back(element, *area, faded(back, fade));
        }
        match &element.kind {
            Kind::Row(_) | Kind::Column(_) | Kind::Grid(..) | Kind::Stack(_) => {}
            Kind::Text { text, style, color } => self.text(text, style, faded(*color, fade), *area),
            Kind::Slider { value, least, most, .. } => {
                let value = usage.slider.filter(|(id, _)| *id == node.id).map_or(*value, |(_, value)| value);
                let part = ((value - least) / (most - least)).clamp(0.0, 1.0);
                let middle = (area.top + area.bottom) / 2.0;
                let x = area.left + 8.0 + part * (area.right - area.left - 16.0);
                let track = |left, right| rect(left, middle - 2.0, right, middle + 2.0);
                target.fill(track(area.left, area.right), 2.0, &grey(1.0, 0.2 * fade));
                target.fill(track(area.left, x), 2.0, &faded(theme.accent, fade));
                let knob = |radius: f32| rect(x - radius, middle - radius, x + radius, middle + radius);
                target.fill(knob(8.0), 8.0, &faded(theme.accent, fade));
                let inner = if is_over || is_pressed { 5.0 } else { 4.0 };
                target.fill(knob(inner), inner, &grey(1.0, fade));
            }
            Kind::Switch(is_on) => {
                let middle = (area.top + area.bottom) / 2.0;
                let area = rect(area.left, middle - 10.0, area.left + 38.0, middle + 10.0);
                let (back, dot) = if *is_on { (theme.accent, theme.on_accent) } else { (grey(0.0, 0.3), TEXT) };
                target.fill(area, 10.0, &faded(back, fade));
                if !is_on {
                    target.outline(area, 10.0, &grey(1.0, 0.5 * fade));
                }
                let x = if *is_on { area.right - 10.0 } else { area.left + 10.0 };
                target.fill(rect(x - 6.0, middle - 6.0, x + 6.0, middle + 6.0), 6.0, &faded(dot, fade));
            }
            Kind::Check(is_on) => {
                let middle = (area.top + area.bottom) / 2.0;
                let area = rect(area.left, middle - 7.5, area.left + 15.0, middle + 7.5);
                if *is_on {
                    target.fill(area, 3.0, &faded(theme.accent, fade));
                    let style = Style { size: 100, weight: 400, font: Font::Icons, align: Align::Center, lines: 1, is_struck: false };
                    self.text("\u{E73E}", &style, faded(theme.on_accent, fade), area);
                } else {
                    target.fill(area, 3.0, &grey(0.0, 0.25 * fade));
                    target.outline(area, 3.0, &grey(1.0, 0.5 * fade));
                }
            }
            Kind::Input(input) => {
                self.input(input, *area, usage.editors.get(&node.id), is_focused, is_over, fade);
            }
            Kind::Image(name) => self.image(name, *area, element.radius, fade),
            Kind::Drawing(draw) => draw(self, *area),
        }
        if let Some(line) = element.line {
            target.outline(*area, element.radius, &faded(line, fade));
        }
        if is_focused && usage.shows_focus && !matches!(element.kind, Kind::Input(_)) {
            for (by, color) in [(-1.0, theme.accent), (-2.0, theme.accent)] {
                target.outline(inset(*area, by), element.radius - by, &color);
            }
        }
    }

    fn back<M>(&self, element: &Element<M>, area: Area, color: Color) {
        if element.is_foot {
            // Its upper corners are out of sight.
            let whole = rect(area.left, area.top - element.radius, area.right, area.bottom);
            unsafe {
                self.target.render.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
                self.target.fill(whole, element.radius, &color);
                self.target.render.PopAxisAlignedClip();
            }
        } else {
            self.target.fill(area, element.radius, &color);
        }
    }

    fn image(&self, name: &str, area: Area, radius: f32, fade: f32) {
        let Some(image) = self.images.get(name) else { return };
        let (size, width, height) = (unsafe { image.GetSize() }, area.right - area.left, area.bottom - area.top);
        let scale = (width / size.width).max(height / size.height);
        let left = area.left + (width - size.width * scale) / 2.0;
        let top = area.top + (height - size.height * scale) / 2.0;
        let whole = rect(left, top, left + size.width * scale, top + size.height * scale);
        let about = D2D1_BRUSH_PROPERTIES {
            opacity: fade,
            transform: Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: left, M32: top },
        };
        unsafe {
            let Ok(brush) = self.target.render.CreateBitmapBrush(image, None, Some(&about)) else { return };
            let shape = D2D1_ROUNDED_RECT { rect: both(&whole, &area), radiusX: radius, radiusY: radius };
            self.target.render.FillRoundedRectangle(&shape, &brush);
        }
    }

    // ------------------------------------------------------------ for drawings

    pub fn arc(&self, center: (f32, f32), radius: f32, part: f32, width: f32, color: Color) {
        let center = Vector2 { X: center.0, Y: center.1 };
        let _ = self.target.arc(&self.factory, center, radius, part, width, &color);
    }

    /// Values from 0 to 1, the newest last, with room for `most` of them.
    pub fn graph(&self, area: Area, values: &[f32], most: usize, color: Color) {
        let step = (area.right - area.left) / (most - 1) as f32;
        let points: Vec<Vector2> = values
            .iter()
            .rev()
            .take(most)
            .enumerate()
            .map(|(back, value)| Vector2 {
                X: area.right - back as f32 * step,
                Y: area.bottom - 1.0 - value * (area.bottom - area.top - 2.0),
            })
            .collect();
        let _ = self.graph_of(area, &points, color);
    }

    fn graph_of(&self, area: Area, points: &[Vector2], color: Color) -> Result<()> {
        let (Some(newest), Some(oldest)) = (points.first(), points.last()) else { return Ok(()) };
        let Target { render, brush } = &self.target;
        unsafe {
            for is_line in [false, true] {
                let path = self.factory.CreatePathGeometry()?;
                let sink = path.Open()?;
                let start = Vector2 { X: newest.X, Y: area.bottom };
                let begin = if is_line { D2D1_FIGURE_BEGIN_HOLLOW } else { D2D1_FIGURE_BEGIN_FILLED };
                sink.BeginFigure(if is_line { *newest } else { start }, begin);
                sink.AddLines(points);
                if !is_line {
                    sink.AddLines(&[Vector2 { X: oldest.X, Y: area.bottom }]);
                }
                sink.EndFigure(if is_line { D2D1_FIGURE_END_OPEN } else { D2D1_FIGURE_END_CLOSED });
                sink.Close()?;
                brush.SetColor(&if is_line { color } else { with_alpha(color, 0.15) });
                if is_line {
                    render.DrawGeometry(&path, brush, 1.5, None);
                } else {
                    render.FillGeometry(&path, brush, None);
                }
            }
        }
        Ok(())
    }

    /// From one colour to another, from left to right.
    pub fn blend(&self, area: Area, radius: f32, from: Color, to: Color) {
        let stops = [(0.0, from), (1.0, to)].map(|(position, color)| D2D1_GRADIENT_STOP { position, color });
        let about = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 { X: area.left, Y: area.top },
            endPoint: Vector2 { X: area.right, Y: area.top },
        };
        unsafe {
            let render = &self.target.render;
            let Ok(stops) = render.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let Ok(brush) = render.CreateLinearGradientBrush(&about, None, &stops) else { return };
            render.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: area, radiusX: radius, radiusY: radius }, &brush);
        }
    }

    /// A line of dashes around it.
    pub fn dashes(&self, area: Area, radius: f32, color: Color) {
        let about = D2D1_STROKE_STYLE_PROPERTIES { dashStyle: D2D1_DASH_STYLE_DASH, ..Default::default() };
        unsafe {
            let Ok(style) = self.factory.CreateStrokeStyle(&about, None) else { return };
            let shape = D2D1_ROUNDED_RECT { rect: inset(area, 1.0), radiusX: radius, radiusY: radius };
            self.target.brush.SetColor(&color);
            self.target.render.DrawRoundedRectangle(&shape, &self.target.brush, 2.0, &style);
        }
    }

    /// In a rounded box next to `at`, within `window`.
    pub fn tip(&self, text: &str, at: (f32, f32), window: Area) {
        let style = Style { size: 120, weight: 400, font: Font::Text, align: Align::Start, lines: 0, is_struck: false };
        let most = (window.right - window.left - 40.0).min(300.0);
        let (width, height) = self.measure(text, &style, most);
        let (width, height) = (width.ceil() + 17.0, height.ceil() + 10.0);
        let left = at.0.min(window.right - width - 6.0).max(window.left + 6.0);
        let below = at.1 + 20.0;
        let top = if below + height > window.bottom - 6.0 { at.1 - height - 8.0 } else { below };
        let area = rect(left, top, left + width, top + height);
        self.target.fill(area, 5.0, &grey(0.17, 1.0));
        self.target.outline(area, 5.0, &grey(1.0, 0.2));
        self.text(text, &style, TEXT, rect(left + 8.0, top + 5.0, left + 8.0 + most, top + height));
    }
}

fn faded(color: Color, by: f32) -> Color {
    with_alpha(color, color.a * by)
}
