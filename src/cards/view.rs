//! Places and draws what's in a card. All lengths are in DIPs.

use super::card::{Align, Color, Element, Kind, Text, Width};
use crate::accent::Accent;
use crate::canvas::{TEXT, Target, grey, rect};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{HSTRING, Result, w};
use windows_numerics::Vector2;

const COLUMN_GAP: f32 = 12.0;
const EMPHASIS_PADDING: f32 = 10.0;
const PROGRESS_HEIGHT: f32 = 5.0;
const GRAPH_HEIGHT: f32 = 52.0;
/// The graph has room for this many values, with the newest on the right.
const GRAPH_VALUES: usize = 60;

const TRACK: D2D1_COLOR_F = grey(1.0, 0.13);
const EMPHASIS: D2D1_COLOR_F = grey(1.0, 0.055);
const SUBTLE: f32 = 0.68;

enum Shape {
    Text(IDWriteTextLayout, D2D1_COLOR_F),
    Box,
    Progress(f32, D2D1_COLOR_F),
    Graph(Vec<f32>, D2D1_COLOR_F),
}

pub struct Placed {
    area: D2D_RECT_F,
    shape: Shape,
}

pub struct Painter {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    accent: Accent,
}

impl Painter {
    pub fn new(factory: ID2D1Factory) -> Result<Self> {
        let write = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
        Ok(Self { factory, write, accent: Accent::load() })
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
                placed.push(Placed { area: rect(left, y, left + width, y + height), shape });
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
                    placed.push(Placed { area, shape: Shape::Box });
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
            });
        }
        Ok(widest)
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

    pub fn paint(&self, target: &Target, placed: &[Placed]) {
        for Placed { area, shape } in placed {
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
            }
        }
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
