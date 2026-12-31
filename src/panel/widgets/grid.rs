//! Where the widgets go, and moving them around.

use super::saved::{Size, Widget};
use crate::ui::Area;
use crate::canvas::rect;
use std::collections::HashMap;
use std::time::Instant;

pub const COLUMNS: usize = 4;
pub const GAP: f32 = 12.0;
pub const ROW: f32 = 168.0;
/// How long it takes to get most of the way.
const GLIDE: f32 = 0.05;

/// The column and row of each. Later ones fill the holes that larger ones leave.
fn pack(sizes: &[Size]) -> Vec<(usize, usize)> {
    let mut taken: Vec<[bool; COLUMNS]> = Vec::new();
    sizes
        .iter()
        .map(|size| {
            let (wide, high) = size.cells();
            for at in 0.. {
                let (row, column) = (at / COLUMNS, at % COLUMNS);
                if column + wide > COLUMNS {
                    continue;
                }
                taken.resize(taken.len().max(row + high), [false; COLUMNS]);
                let is_free = taken[row..row + high].iter().all(|row| row[column..column + wide].iter().all(|cell| !cell));
                if is_free {
                    taken[row..row + high].iter_mut().for_each(|row| row[column..column + wide].fill(true));
                    return (column, row);
                }
            }
            unreachable!()
        })
        .collect()
}

fn column_width(width: f32) -> f32 {
    (width - (COLUMNS - 1) as f32 * GAP) / COLUMNS as f32
}

/// How large one of that size is.
pub fn extent(size: Size, width: f32) -> (f32, f32) {
    let (wide, high) = size.cells();
    let length = |count: usize, one: f32| count as f32 * (one + GAP) - GAP;
    (length(wide, column_width(width)), length(high, ROW))
}

/// The place of each in a grid that's so wide.
pub fn places(sizes: &[Size], width: f32) -> Vec<Area> {
    let places = pack(sizes).into_iter().zip(sizes).map(|((column, row), size)| {
        let (left, top) = (column as f32 * (column_width(width) + GAP), row as f32 * (ROW + GAP));
        let (wide, high) = extent(*size, width);
        rect(left, top, left + wide, top + high)
    });
    places.collect()
}

/// Where in the list `sizes[moved]` lands closest to `at`. Staying in the same place is a bit
/// closer, so that it doesn't go back and forth.
pub fn closest(sizes: &[Size], moved: usize, at: (f32, f32), width: f32) -> usize {
    let mut others = sizes.to_vec();
    let size = others.remove(moved);
    let distance = |index: usize| {
        let mut all = others.clone();
        all.insert(index, size);
        let place = places(&all, width)[index];
        (place.left - at.0).hypot(place.top - at.1) - if index == moved { 1.0 } else { 0.0 }
    };
    (0..=others.len()).min_by(|one, other| distance(*one).total_cmp(&distance(*other))).unwrap_or(moved)
}

/// The size that's closest to one that was pulled to.
pub fn size_near((wide, high): (f32, f32), width: f32) -> Size {
    let distance = |size: Size| {
        let own = extent(size, width);
        (own.0 - wide).hypot(own.1 - high)
    };
    Size::ALL.map(|(size, ..)| size).into_iter().min_by(|one, other| distance(*one).total_cmp(&distance(*other))).unwrap_or(Size::Small)
}

/// Lets everything glide to its place, instead of jumping there.
#[derive(Default)]
pub struct Glide {
    shown: HashMap<String, Area>,
    last: Option<Instant>,
}

impl Glide {
    /// Where each is now, and whether something still moves.
    pub fn step(&mut self, widgets: &[Widget], places: &[Area], now: Instant, is_calm: bool) -> (Vec<Area>, bool) {
        // After a pause, it starts with one ordinary step.
        let passed = self.last.map_or(0.0, |last| now.duration_since(last).as_secs_f32()).min(0.03);
        let part = if is_calm { 1.0 } else { 1.0 - (-passed / GLIDE).exp() };
        let mut is_moving = false;
        let before = std::mem::take(&mut self.shown);
        let mut shown = Vec::new();
        for (widget, place) in widgets.iter().zip(places) {
            let area = before.get(&widget.id).map_or(*place, |from| {
                let near = |from: f32, to: f32| if (to - from).abs() < 0.5 { to } else { from + (to - from) * part };
                rect(near(from.left, place.left), near(from.top, place.top), near(from.right, place.right), near(from.bottom, place.bottom))
            });
            is_moving |= area != *place;
            self.shown.insert(widget.id.clone(), area);
            shown.push(area);
        }
        self.last = is_moving.then_some(now);
        (shown, is_moving)
    }

    /// From where it was let go.
    pub fn put(&mut self, id: &str, area: Area) {
        self.shown.insert(id.into(), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Size::*;

    #[test]
    fn fills_the_holes() {
        assert_eq!(pack(&[Wide, Large, Small, Small, Wide, Wide]), [(0, 0), (2, 0), (0, 1), (1, 1), (0, 2), (2, 2)]);
        // The wide one doesn't fit next to three small ones, but the next small one does.
        assert_eq!(pack(&[Small, Small, Small, Wide, Small]), [(0, 0), (1, 0), (2, 0), (0, 1), (3, 0)]);
    }

    #[test]
    fn finds_the_closest_place() {
        let sizes = [Small, Small, Small, Small];
        let width = 724.0;
        assert_eq!(closest(&sizes, 0, (0.0, 0.0), width), 0);
        assert_eq!(closest(&sizes, 0, (380.0, 10.0), width), 2);
        assert_eq!(closest(&sizes, 3, (-40.0, -20.0), width), 0);
        assert_eq!(size_near((350.0, 200.0), width), Wide);
        assert_eq!(size_near((300.0, 330.0), width), Large);
        assert_eq!(size_near((10.0, 10.0), width), Small);
    }

    #[test]
    fn glides_there_and_stops() {
        let widgets = [Widget::new("notes", Small)];
        let (from, to) = (places(&[Small], 724.0), vec![rect(184.0, 0.0, 356.0, 168.0)]);
        let mut glide = Glide::default();
        let mut now = Instant::now();
        assert_eq!(glide.step(&widgets, &from, now, false), (from.clone(), false), "it starts in its place");
        let mut steps = 0;
        loop {
            now += std::time::Duration::from_millis(16);
            let (shown, is_moving) = glide.step(&widgets, &to, now, false);
            steps += 1;
            if !is_moving {
                assert_eq!(shown, to);
                break;
            }
            assert!(steps < 100);
        }
        assert!(steps > 5);
        assert_eq!(glide.step(&widgets, &from, now, true), (from, false));
    }
}
