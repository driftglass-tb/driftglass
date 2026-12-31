//! From a tree of elements to a list of what's where, in the order it's drawn.

use super::paint::Painter;
use super::{Align, Area, Element, Id, Justify, Kind};
use crate::canvas::rect;
use std::collections::HashMap;

const SLIDER_HEIGHT: f32 = 22.0;
const LEAST_BAR: f32 = 28.0;
/// The room for a scroll bar that can be grabbed.
pub const BAR_WIDTH: f32 = 10.0;

/// An element in its place. What was in it comes after it in the list.
pub struct Node<M> {
    pub id: Id,
    pub parent: Option<usize>,
    pub area: Area,
    /// The part of the window where it can be seen.
    pub clip: Area,
    pub fade: f32,
    pub element: Element<M>,
    /// For what scrolls: how much doesn't fit, and how far it is.
    pub hidden: f32,
    pub offset: f32,
    /// The one that the mouse has to be over for this to be seen, or not.
    pub seen_with: Option<(usize, bool)>,
    pub is_usable: bool,
}

impl<M> Node<M> {
    /// Where the bar starts and how long it is.
    pub fn bar(&self) -> (f32, f32) {
        let shown = self.area.bottom - self.area.top;
        let length = (shown * shown / (shown + self.hidden)).max(LEAST_BAR).min(shown);
        ((shown - length) * self.offset / self.hidden.max(1.0), length)
    }
    pub fn contains(&self, at: (f32, f32)) -> bool {
        contains(&self.area, at) && contains(&self.clip, at)
    }
}

pub fn contains(area: &Area, (x, y): (f32, f32)) -> bool {
    (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y)
}

pub fn both(one: &Area, other: &Area) -> Area {
    rect(
        one.left.max(other.left),
        one.top.max(other.top),
        one.right.min(other.right),
        one.bottom.min(other.bottom),
    )
}

pub struct Layout<'a, M> {
    pub painter: &'a Painter,
    pub scrolled: &'a HashMap<Id, f32>,
    pub nodes: Vec<Node<M>>,
}

/// What an element gets from what it's in.
#[derive(Clone, Copy)]
struct Within {
    parent: Option<usize>,
    clip: Area,
    fade: f32,
    seen_with: Option<(usize, bool)>,
    /// The last one that `on_hover` can be about.
    group: Option<usize>,
    is_usable: bool,
}

fn gaps(gap: f32, count: usize) -> f32 {
    gap * count.saturating_sub(1) as f32
}

impl<'a, M> Layout<'a, M> {
    pub fn new(painter: &'a Painter, scrolled: &'a HashMap<Id, f32>) -> Self {
        Self { painter, scrolled, nodes: Vec::new() }
    }

    /// Everything of `root` in `area`.
    pub fn run(mut self, root: Element<M>, area: Area) -> Vec<Node<M>> {
        let within = Within { parent: None, clip: area, fade: 1.0, seen_with: None, group: None, is_usable: true };
        self.place(root, area, within, Id::of("root"));
        self.nodes
    }

    /// How wide it would be with all the room there is.
    pub fn natural(&self, element: &Element<M>) -> f32 {
        if let Some(width) = element.width {
            return width;
        }
        let [left, _, right, _] = element.pad;
        let widest = |all: &[Element<M>]| all.iter().map(|child| self.natural(child)).fold(0.0, f32::max);
        left + right + match &element.kind {
            Kind::Row(all) => all.iter().map(|child| self.natural(child)).sum::<f32>() + gaps(element.gap, all.len()),
            Kind::Column(all) => widest(all),
            Kind::Stack(all) => all
                .iter()
                .map(|child| self.natural(child) + child.at.map_or(0.0, |(x, _)| x))
                .fold(0.0, f32::max),
            Kind::Grid(columns, all) => widest(all) * *columns as f32 + gaps(element.gap, *columns),
            // Rounding could otherwise make it a hair too narrow for itself.
            Kind::Text { text, style, .. } => self.painter.measure(text, style, f32::MAX).0.ceil() + 1.0,
            Kind::Slider { .. } | Kind::Input(_) => 120.0,
            Kind::Switch(_) => 38.0,
            Kind::Check(_) => 15.0,
            Kind::Image(_) | Kind::Drawing(_) => 0.0,
        }
    }

    /// Of each child in a row.
    fn widths(&self, all: &[Element<M>], gap: f32, width: f32) -> Vec<f32> {
        let mut left = (width - gaps(gap, all.len())).max(0.0);
        let shares: f32 = all.iter().map(|child| child.grow).sum();
        let mut widths: Vec<f32> = all
            .iter()
            .map(|child| {
                let width = if child.grow > 0.0 { 0.0 } else { self.natural(child).min(left) };
                left -= width;
                width
            })
            .collect();
        for (width, child) in widths.iter_mut().zip(all).filter(|(_, child)| child.grow > 0.0) {
            *width = left * child.grow / shares;
        }
        widths
    }

    fn child_width(&self, child: &Element<M>, align: Align, width: f32) -> f32 {
        if align == Align::Stretch && child.width.is_none() { width } else { self.natural(child).min(width) }
    }

    fn rows(&self, columns: usize, all: &[Element<M>], gap: f32, width: f32) -> (f32, Vec<f32>) {
        let column = ((width - gaps(gap, columns)) / columns as f32).max(0.0);
        let height = |row: &[Element<M>]| row.iter().map(|child| self.height(child, column)).fold(0.0, f32::max);
        (column, all.chunks(columns).map(height).collect())
    }

    pub fn height(&self, element: &Element<M>, width: f32) -> f32 {
        if let Some(height) = element.height {
            return height;
        }
        self.content_height(element, width).min(element.most).max(element.least)
    }

    /// Without its own limits.
    fn content_height(&self, element: &Element<M>, width: f32) -> f32 {
        let [left, top, right, bottom] = element.pad;
        let width = (width - left - right).max(0.0);
        let inside = match &element.kind {
            Kind::Row(all) => {
                let widths = self.widths(all, element.gap, width);
                all.iter().zip(widths).map(|(child, width)| self.height(child, width)).fold(0.0, f32::max)
            }
            Kind::Column(all) => {
                let height = |child| self.height(child, self.child_width(child, element.align, width));
                all.iter().map(height).sum::<f32>() + gaps(element.gap, all.len())
            }
            Kind::Stack(all) => {
                let height = |child: &Element<M>| {
                    let (width, top) = child.at.map_or((width, 0.0), |(_, y)| (self.natural(child), y));
                    top + self.height(child, width)
                };
                all.iter().map(height).fold(0.0, f32::max)
            }
            Kind::Grid(columns, all) => {
                let rows = self.rows(*columns, all, element.gap, width).1;
                rows.iter().sum::<f32>() + gaps(element.gap, rows.len())
            }
            Kind::Text { text, style, .. } => self.painter.measure(text, style, width).1.ceil(),
            Kind::Slider { .. } => SLIDER_HEIGHT,
            Kind::Switch(_) => 20.0,
            Kind::Check(_) => 15.0,
            Kind::Input(input) => {
                let line = self.painter.line_height(&input.style);
                let around = if input.is_plain { 0.0 } else { 14.0 };
                (line * input.lines.unwrap_or(1) as f32 + around).ceil()
            }
            Kind::Image(_) | Kind::Drawing(_) => 0.0,
        };
        inside + top + bottom
    }

    fn place(&mut self, mut element: Element<M>, area: Area, within: Within, id: Id) {
        let id = element.key.as_deref().map_or(id, Id::of);
        let index = self.nodes.len();
        let [left, top, right, bottom] = element.pad;
        let inside = rect(area.left + left, area.top + top, area.right - right, area.bottom - bottom);
        let (width, room) = ((inside.right - inside.left).max(0.0), (inside.bottom - inside.top).max(0.0));
        let (align, justify, gap) = (element.align, element.justify, element.gap);

        let content = if element.scrolls { self.content_height(&element, area.right - area.left) } else { 0.0 };
        let hidden = (content - (area.bottom - area.top)).max(0.0);
        let offset = self.scrolled.get(&id).map_or(0.0, |offset| offset.clamp(0.0, hidden));
        let y = inside.top - offset;

        let kids = match &mut element.kind {
            Kind::Row(all) | Kind::Column(all) | Kind::Grid(_, all) | Kind::Stack(all) => std::mem::take(all),
            _ => Vec::new(),
        };
        let areas: Vec<Area> = match &element.kind {
            Kind::Row(_) => {
                let widths = self.widths(&kids, gap, width);
                let has_share = kids.iter().any(|child| child.grow > 0.0);
                let used = widths.iter().sum::<f32>() + gaps(gap, kids.len());
                let (before, between) = if has_share { (0.0, 0.0) } else { spread(justify, width - used, kids.len()) };
                let mut x = inside.left + before;
                kids.iter()
                    .zip(widths)
                    .map(|(child, width)| {
                        let height = if align == Align::Stretch && child.height.is_none() { room } else { self.height(child, width) };
                        let top = inside.top + aligned(align, room - height);
                        let area = rect(x, top, x + width, top + height);
                        x += width + gap + between;
                        area
                    })
                    .collect()
            }
            Kind::Column(_) => {
                let shares: f32 = kids.iter().map(|child| child.grow).sum();
                // What scrolls can be as high as it likes.
                let shares = if hidden > 0.0 { 0.0 } else { shares };
                let sizes: Vec<(f32, f32)> = kids
                    .iter()
                    .map(|child| {
                        let width = self.child_width(child, align, width);
                        (width, if shares > 0.0 && child.grow > 0.0 { 0.0 } else { self.height(child, width) })
                    })
                    .collect();
                let used = sizes.iter().map(|(_, height)| height).sum::<f32>() + gaps(gap, kids.len());
                let left = (room - used).max(0.0);
                let (before, between) =
                    if shares > 0.0 || hidden > 0.0 { (0.0, 0.0) } else { spread(justify, left, kids.len()) };
                let mut y = y + before;
                kids.iter()
                    .zip(sizes)
                    .map(|(child, (taken, height))| {
                        let height = if shares > 0.0 && child.grow > 0.0 { left * child.grow / shares } else { height };
                        let x = inside.left + aligned(align, width - taken);
                        let area = rect(x, y, x + taken, y + height);
                        y += height + gap + between;
                        area
                    })
                    .collect()
            }
            Kind::Grid(columns, _) => {
                let (column, rows) = self.rows(*columns, &kids, gap, width);
                let mut areas = Vec::new();
                let mut y = y;
                for (row, height) in kids.chunks(*columns).zip(rows) {
                    for index in 0..row.len() {
                        let x = inside.left + index as f32 * (column + gap);
                        areas.push(rect(x, y, x + column, y + height));
                    }
                    y += height + gap;
                }
                areas
            }
            Kind::Stack(_) => kids
                .iter()
                .map(|child| match child.at {
                    Some((left, top)) => {
                        let (left, top) = (inside.left + left, y + top);
                        let width = self.natural(child);
                        rect(left, top, left + width, top + self.height(child, width))
                    }
                    None => inside,
                })
                .collect(),
            _ => Vec::new(),
        };

        let is_about = element.on_hover || element.off_hover;
        let seen_with = if is_about { within.group.map(|group| (group, element.on_hover)) } else { within.seen_with };
        let fade = within.fade * element.fade * if element.is_disabled { 0.4 } else { 1.0 };
        let is_usable = within.is_usable && !element.is_disabled && !element.is_inert;
        let inner = Within {
            parent: Some(index),
            clip: if element.scrolls { both(&within.clip, &area) } else { within.clip },
            fade,
            seen_with,
            group: if element.group { Some(index) } else { within.group },
            is_usable,
        };
        self.nodes.push(Node {
            id,
            parent: within.parent,
            area,
            clip: within.clip,
            fade,
            element,
            hidden,
            offset,
            seen_with,
            is_usable,
        });
        for (index, (child, area)) in kids.into_iter().zip(areas).enumerate() {
            self.place(child, area, inner, id.child(index));
        }
    }
}

fn aligned(align: Align, left: f32) -> f32 {
    match align {
        Align::Start | Align::Stretch => 0.0,
        Align::Center => left / 2.0,
        Align::End => left,
    }
}

/// How much goes before the first one, and between all of them.
fn spread(justify: Justify, left: f32, count: usize) -> (f32, f32) {
    let left = left.max(0.0);
    match justify {
        Justify::Start => (0.0, 0.0),
        Justify::Center => (left / 2.0, 0.0),
        Justify::End => (left, 0.0),
        Justify::Between if count > 1 => (0.0, left / (count - 1) as f32),
        Justify::Between => (0.0, 0.0),
        Justify::Evenly => (left / (count + 1) as f32, left / (count + 1) as f32),
    }
}
