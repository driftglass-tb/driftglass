//! A month at a time.

use super::dates::{Day, first_weekday};
use crate::ui::*;

/// `offset` is in months from now. `step` gets another one, and 0 goes back to this month.
/// With `pick`, a day can be chosen.
pub fn month<M: Clone + 'static>(
    offset: i64,
    chosen: Day,
    row: f32,
    step: impl Fn(i64) -> M,
    pick: Option<&dyn Fn(Day) -> M>,
) -> Element<M> {
    let (year, month, _) = Day::today().parts();
    let first = Day::of(year, month + offset, 1);
    let start = Day(first.0 - (first.weekday() - first_weekday()).rem_euclid(7));
    let shown = first.parts().1;
    let head = row_of([
        Some(heading(first.format("month year"), 13.0).grow()),
        (offset != 0).then(|| plain_button("Today", step(0)).dim()),
        Some(plain_button("‹", step(offset - 1)).label("Previous month").tip("Previous month")),
        Some(plain_button("›", step(offset + 1)).label("Next month").tip("Next month")),
    ]);
    let day = |day: Day| cell(day, chosen, day.parts().1 != shown, row, pick);
    column([head, days(start, 42, row, day)])
}

/// This week and the next.
pub fn weeks<M: Clone + 'static>(row: f32) -> Element<M> {
    let today = Day::today();
    let start = Day(today.0 - (today.weekday() - first_weekday()).rem_euclid(7));
    let day = |day: Day| cell(day, today, false, row, None);
    column([heading(today.format("month year"), 13.0), days(start, 14, row, day)])
}

/// Only today, in large.
pub fn today<M: 'static>() -> Element<M> {
    let today = Day::today();
    column([
        space(),
        text(today.format("dayofweek.full")).bold().color(theme().accent),
        text(today.parts().2.to_string()).font_size(62.0).weight(200).height(66.0),
        text(today.format("month year")).dim(),
        space(),
    ])
}

fn row_of<M>(children: impl IntoIterator<Item = Option<Element<M>>>) -> Element<M> {
    row(some(children)).gap(4.0)
}

fn days<M: 'static>(start: Day, count: i64, row: f32, day: impl Fn(Day) -> Element<M>) -> Element<M> {
    let names = (0..7).map(|index| {
        let name = Day(start.0 + index).format("dayofweek.abbreviated");
        text(name.chars().take(1).collect::<String>()).dim().text_align(Align::Center).height(row)
    });
    let all: Vec<_> = names.chain((0..count).map(|index| day(Day(start.0 + index)))).collect();
    grid(7, all).gap(1.0)
}

fn cell<M: Clone + 'static>(
    day: Day,
    chosen: Day,
    is_other: bool,
    row: f32,
    pick: Option<&dyn Fn(Day) -> M>,
) -> Element<M> {
    let is_chosen = day == chosen;
    let number = text(day.parts().2.to_string()).text_align(Align::Center);
    let number = if is_chosen { number.bold().color(theme().on_accent) } else { number };
    let cell = column([number.grow()]).height(row).round(6.0).fade(if is_other && !is_chosen { 0.3 } else { 1.0 });
    let cell = if is_chosen { cell.back(theme().accent) } else { cell };
    match pick {
        Some(pick) => {
            let cell = cell.click(pick(day)).label(day.format("dayofweek day month year")).role(Role::Radio(is_chosen));
            if is_chosen { cell } else { cell.hover(SOFT) }
        }
        None => cell,
    }
}
