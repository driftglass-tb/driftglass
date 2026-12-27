//! Works out when the mouse is on its way to the dock, so that the dock can be
//! there before the mouse is. Distances are in DIPs.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Only movement this recent counts towards the mouse's speed.
const MEMORY: Duration = Duration::from_millis(60);
/// How close to the bottom of the screen the mouse has to be.
const REACH: f32 = 260.0;
/// Height of the middle of the dock above the bottom of the screen.
const TARGET_HEIGHT: f32 = 40.0;

/// Position relative to the bottom centre of the screen; `up` is height above it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub up: f32,
}

pub struct Aim {
    /// Slowest downward speed that opens the dock early, in DIPs per second.
    pub min_speed: f32,
    trail: VecDeque<(Instant, Point)>,
}

impl Aim {
    pub fn new(min_speed: u32) -> Self {
        Self { min_speed: min_speed as f32, trail: VecDeque::new() }
    }

    pub fn reset(&mut self) {
        self.trail.clear();
    }

    /// Records where the mouse is. True if it's heading for the dock.
    pub fn update(&mut self, now: Instant, at: Point, dock_width: f32) -> bool {
        while self.trail.front().is_some_and(|(time, _)| now - *time > MEMORY) {
            self.trail.pop_front();
        }
        self.trail.push_back((now, at));
        let (start, from) = self.trail[0];
        let seconds = (now - start).as_secs_f32();
        if seconds <= 0.0 || !(0.0..=REACH).contains(&at.up) {
            return false;
        }
        let down_speed = (from.up - at.up) / seconds;
        if down_speed < self.min_speed {
            return false;
        }
        // Where will it be when it's level with the dock?
        let time_left = (at.up - TARGET_HEIGHT).max(0.0) / down_speed;
        let landing = at.x + (at.x - from.x) / seconds * time_left;
        landing.abs() <= dock_width / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moves in a straight line, a sample every 15 ms. Returns the height at
    /// which the dock would open.
    fn opens_at(from: (f32, f32), to: (f32, f32), ms: u64) -> Option<f32> {
        let (mut aim, start) = (Aim::new(2500), Instant::now());
        (0..=ms / 15).find_map(|i| {
            let t = (i * 15) as f32 / ms as f32;
            let at = Point { x: from.0 + (to.0 - from.0) * t, up: from.1 + (to.1 - from.1) * t };
            let now = start + Duration::from_millis(i * 15);
            aim.update(now, at, 670.0).then_some(at.up)
        })
    }

    #[test]
    fn opens_well_before_the_mouse_arrives() {
        assert!(opens_at((0.0, 700.0), (0.0, 40.0), 250).unwrap() > 150.0);
        // Diagonally, from well outside the dock's width, to an icon near its end.
        assert!(opens_at((-900.0, 700.0), (-280.0, 40.0), 250).unwrap() > 150.0);
    }

    #[test]
    fn ignores_other_movement() {
        assert_eq!(opens_at((0.0, 260.0), (0.0, 60.0), 900), None, "slow");
        assert_eq!(opens_at((0.0, 700.0), (0.0, 40.0), 500), None, "unhurried");
        assert_eq!(opens_at((0.0, 40.0), (0.0, 700.0), 250), None, "upwards");
        assert_eq!(opens_at((-800.0, 100.0), (800.0, 90.0), 350), None, "sideways");
        assert_eq!(opens_at((800.0, 700.0), (900.0, 40.0), 250), None, "beside the dock");
        assert_eq!(opens_at((0.0, 900.0), (0.0, 400.0), 200), None, "stops far above");
    }
}
