//! Where everything sits, in DIPs (pixels at 100% scaling) from the window's
//! top left corner.

const EDGE: f32 = 4.0;
const CLOCK_WIDTH: f32 = 92.0;

const BAR_START_WIDTH: f32 = 48.0;
const BAR_QUICK_WIDTH: f32 = 40.0;
const BAR_TRAY_WIDTH: f32 = 32.0;
const BAR_MAX_TASK_WIDTH: f32 = 180.0;

const DOCK_CELL: f32 = 52.0;
const DOCK_HEIGHT: f32 = 60.0;
/// Gap between the dock and the bottom of the screen.
const DOCK_MARGIN: f32 = 10.0;
/// Room above the dock for the name of the hovered item.
const DOCK_LABEL_SPACE: f32 = 38.0;
/// Gap between a corner dock and the side of the screen, and between docks.
pub const DOCK_GAP: f32 = 10.0;
/// How high the docks reach above the bottom of the screen.
pub const DOCK_SPACE: f32 = DOCK_HEIGHT + DOCK_MARGIN;
const DOCK_TRAY_WIDTH: f32 = 36.0;
const METER_WIDTH: f32 = 78.0;
const WEATHER_WIDTH: f32 = 112.0;
/// Leaves room for a long name even when the dock itself is short.
const DOCK_MIN_WINDOW_WIDTH: f32 = 340.0;

const HINT_WIDTH: f32 = 120.0;
const HINT_HEIGHT: f32 = 8.0;
/// In Touch mode, so that a finger can find them.
const THICK_HINT_HEIGHT: f32 = 14.0;
const HINT_MARGIN: f32 = 2.0;
const BUMP_HEIGHT: f32 = 22.0;
const CORNER_HINT_WIDTH: f32 = 50.0;
const CORNER_HINT_GAP: f32 = 6.0;
/// Same idea as `HINT_ZONE`, but measured from the corner of the screen.
pub const CORNER_ZONE: (f32, f32) = (90.0, 14.0);
/// The mouse only has to reach this area at the screen edge, not the hint itself.
pub const HINT_ZONE: (f32, f32) = (240.0, 10.0);
/// Beside the hint, touching the very edge of the screen opens the dock too.
pub const EDGE_ZONE_HEIGHT: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn new(left: f32, top: f32, width: f32, height: f32) -> Self {
        Self { left, top, right: left + width, bottom: top + height }
    }
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn center_x(&self) -> f32 {
        (self.left + self.right) / 2.0
    }
    pub fn center_y(&self) -> f32 {
        (self.top + self.bottom) / 2.0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Start,
    Task(usize),
    /// Opens the panel with the tray icons.
    Tray,
    QuickSettings,
    Clock,
    Cpu,
    Memory,
    Weather,
    /// Opens the widgets panel.
    Widgets,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bar,
    Dock,
    /// What's left of a tucked-away dock. The main one has a bump in the middle
    /// that shows the time.
    Hint { bump: Option<Rect> },
}

pub struct Layout {
    pub kind: Kind,
    /// Size of the whole window, which is larger than the visible dock.
    pub width: f32,
    pub height: f32,
    /// The visible background.
    pub panel: Rect,
    pub items: Vec<(Item, Rect)>,
}

impl Layout {
    pub fn bar(width: f32, height: f32, task_count: usize) -> Self {
        let cell = |left, width| Rect::new(left, 0.0, width, height);
        let start = cell(EDGE, BAR_START_WIDTH);
        let clock = cell(width - EDGE - CLOCK_WIDTH, CLOCK_WIDTH);
        let quick = cell(clock.left - BAR_QUICK_WIDTH, BAR_QUICK_WIDTH);
        let tray = cell(quick.left - BAR_TRAY_WIDTH, BAR_TRAY_WIDTH);
        let space = tray.left - start.right;
        let task = shrink_to_fit(BAR_MAX_TASK_WIDTH, space, task_count);

        let mut items = vec![
            (Item::Start, start),
            (Item::Tray, tray),
            (Item::QuickSettings, quick),
            (Item::Clock, clock),
        ];
        items.extend((0..task_count).map(|i| {
            (Item::Task(i), cell(start.right + i as f32 * task, task))
        }));
        Self { kind: Kind::Bar, width, height, panel: cell(0.0, width), items }
    }

    /// The main dock: Start and the open windows. Sits in the bottom centre.
    pub fn dock(screen_width: f32, task_count: usize) -> Self {
        let fixed = 2.0 * EDGE + DOCK_CELL;
        // It's centred, so the wider corner dock decides the room on both sides.
        let corner = Self::clock_dock().width.max(Self::widgets_dock().width) + DOCK_GAP;
        let task = shrink_to_fit(DOCK_CELL, screen_width - 2.0 * corner - fixed, task_count);
        let panel_width = fixed + task * task_count as f32;
        let width = panel_width.max(DOCK_MIN_WINDOW_WIDTH);
        let panel =
            Rect::new((width - panel_width) / 2.0, DOCK_LABEL_SPACE, panel_width, DOCK_HEIGHT);

        let mut left = panel.left + EDGE;
        let mut next = |item, width| {
            let rect = Rect::new(left, panel.top, width, DOCK_HEIGHT);
            left += width;
            (item, rect)
        };
        let mut items = vec![next(Item::Start, DOCK_CELL)];
        items.extend((0..task_count).map(|i| next(Item::Task(i), task)));

        let height = panel.bottom + DOCK_MARGIN;
        Self { kind: Kind::Dock, width, height, panel, items }
    }

    /// The tray, quick settings and the clock. Sits in the bottom right corner.
    pub fn clock_dock() -> Self {
        let panel_width = 2.0 * EDGE + DOCK_TRAY_WIDTH + DOCK_CELL + CLOCK_WIDTH;
        let panel = Rect::new(0.0, DOCK_LABEL_SPACE, panel_width, DOCK_HEIGHT);
        let tray = Rect::new(EDGE, panel.top, DOCK_TRAY_WIDTH, DOCK_HEIGHT);
        let quick = Rect::new(tray.right, panel.top, DOCK_CELL, DOCK_HEIGHT);
        let clock = Rect::new(quick.right, panel.top, CLOCK_WIDTH, DOCK_HEIGHT);
        Self {
            kind: Kind::Dock,
            width: panel_width + DOCK_GAP,
            height: panel.bottom + DOCK_MARGIN,
            panel,
            items: vec![(Item::Tray, tray), (Item::QuickSettings, quick), (Item::Clock, clock)],
        }
    }

    /// The panel button, weather, memory and CPU. Sits in the bottom left corner.
    pub fn widgets_dock() -> Self {
        let panel_width = 2.0 * EDGE + 2.0 * METER_WIDTH + WEATHER_WIDTH + DOCK_CELL;
        let panel = Rect::new(DOCK_GAP, DOCK_LABEL_SPACE, panel_width, DOCK_HEIGHT);
        let more = Rect::new(panel.left + EDGE, panel.top, DOCK_CELL, DOCK_HEIGHT);
        let weather = Rect::new(more.right, panel.top, WEATHER_WIDTH, DOCK_HEIGHT);
        let memory = Rect::new(weather.right, panel.top, METER_WIDTH, DOCK_HEIGHT);
        let cpu = Rect::new(memory.right, panel.top, METER_WIDTH, DOCK_HEIGHT);
        Self {
            kind: Kind::Dock,
            width: panel.right,
            height: panel.bottom + DOCK_MARGIN,
            panel,
            items: vec![
                (Item::Widgets, more),
                (Item::Weather, weather),
                (Item::Memory, memory),
                (Item::Cpu, cpu),
            ],
        }
    }

    /// A corner dock when it's tucked away.
    pub fn corner_hint(on_left: bool, is_thick: bool) -> Self {
        let thickness = hint_height(is_thick);
        let left = if on_left { CORNER_HINT_GAP } else { 0.0 };
        Self {
            kind: Kind::Hint { bump: None },
            width: CORNER_HINT_WIDTH + CORNER_HINT_GAP,
            height: thickness + HINT_MARGIN,
            panel: Rect::new(left, 0.0, CORNER_HINT_WIDTH, thickness),
            items: Vec::new(),
        }
    }

    /// The main dock when it's tucked away.
    pub fn hint(time: &str, is_thick: bool) -> Self {
        let thickness = hint_height(is_thick);
        // 12-hour times need more room.
        let bump_width = if time.chars().count() > 5 { 70.0 } else { 50.0 };
        let bump = Rect::new((HINT_WIDTH - bump_width) / 2.0, 0.0, bump_width, BUMP_HEIGHT);
        Self {
            kind: Kind::Hint { bump: Some(bump) },
            width: HINT_WIDTH,
            height: BUMP_HEIGHT + HINT_MARGIN,
            panel: Rect::new(0.0, BUMP_HEIGHT - thickness, HINT_WIDTH, thickness),
            items: Vec::new(),
        }
    }

    /// Where the first task is, and how many there are.
    pub fn tasks(&self) -> Option<(Rect, usize)> {
        let mut tasks = self.items.iter().filter(|(item, _)| matches!(item, Item::Task(_)));
        let (_, first) = tasks.next()?;
        Some((*first, 1 + tasks.count()))
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Item> {
        self.items.iter().find(|(_, rect)| rect.contains(x, y)).map(|(item, _)| *item)
    }
}

fn hint_height(is_thick: bool) -> f32 {
    if is_thick { THICK_HINT_HEIGHT } else { HINT_HEIGHT }
}

fn shrink_to_fit(ideal: f32, space: f32, count: usize) -> f32 {
    ideal.min(space.max(0.0) / count.max(1) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_of(layout: &Layout, wanted: Item) -> Rect {
        layout.items.iter().find(|(item, _)| *item == wanted).unwrap().1
    }

    #[test]
    fn bar_items_are_where_clicks_expect_them() {
        let bar = Layout::bar(1920.0, 48.0, 2);
        assert_eq!(bar.hit(EDGE, 10.0), Some(Item::Start));
        assert_eq!(bar.hit(EDGE + BAR_START_WIDTH + BAR_MAX_TASK_WIDTH + 1.0, 10.0), Some(Item::Task(1)));
        assert_eq!(bar.hit(EDGE + BAR_START_WIDTH + 2.0 * BAR_MAX_TASK_WIDTH + 1.0, 10.0), None);
        assert_eq!(bar.hit(1910.0, 10.0), Some(Item::Clock));
    }

    #[test]
    fn many_bar_tasks_shrink_instead_of_overlapping() {
        let bar = Layout::bar(1920.0, 48.0, 60);
        let last = rect_of(&bar, Item::Task(59));
        assert!(last.right <= rect_of(&bar, Item::Tray).left + 0.01);
        assert!(last.width() < BAR_MAX_TASK_WIDTH);
    }

    #[test]
    fn dock_grows_with_tasks_but_never_reaches_the_corners() {
        assert!(Layout::dock(1920.0, 9).panel.width() > Layout::dock(1920.0, 3).panel.width());
        for count in [0, 1, 9, 100] {
            let dock = Layout::dock(1920.0, count);
            let end = dock.items.last().unwrap().1.right;
            assert!((end + EDGE - dock.panel.right).abs() < 0.01);
            for corner in [Layout::clock_dock(), Layout::widgets_dock()] {
                assert!(dock.panel.width() / 2.0 + corner.width + DOCK_GAP <= 960.01);
            }
        }
    }

    #[test]
    fn dock_label_area_is_not_clickable() {
        let dock = Layout::dock(1920.0, 3);
        let task = rect_of(&dock, Item::Task(1));
        assert_eq!(dock.hit(task.center_x(), task.center_y()), Some(Item::Task(1)));
        assert_eq!(dock.hit(task.center_x(), 5.0), None);
    }
}
