//! The weather, from the full forecast.

use super::Message;
use crate::cards::value::Value;
use crate::panel::dates::{Day, clock_of};
use crate::ui::*;
use crate::{canvas, weather};

/// How that part of the panel is doing.
pub enum Weather {
    Loading,
    Failed(String),
    Known(Value),
}

fn degrees(value: &Value) -> String {
    value.number().map_or("–".into(), |degrees| format!("{}°", degrees.round() as i64))
}

/// Text that's an icon, and what it means.
fn sky(code: &Value, is_day: bool) -> (&'static str, &'static str) {
    weather::describe(code.number().unwrap_or(1000.0) as u32, is_day)
}

/// One of a list in the forecast.
fn nth<'a>(part: &'a Value, name: &str, index: usize) -> &'a Value {
    part.get(name).list().get(index).unwrap_or(&Value::Null)
}

fn rain(value: &Value) -> String {
    let percent = value.number().unwrap_or(0.0);
    if percent >= 10.0 { format!("{percent}%") } else { String::new() }
}

/// So many hours, each in a column, starting so many from now.
fn hours(forecast: &Value, from: usize, count: usize) -> Element<Message> {
    let (hourly, now) = (forecast.get("hourly"), forecast.get("current").get("time").text());
    let times = hourly.get("time").list();
    // Times are written so that they sort as text.
    let hour = now.get(..13).unwrap_or(now);
    let start = times.iter().position(|time| time.text() >= hour).unwrap_or(0);
    let first = start + from;
    let columns = (first..times.len()).take(count).map(|index| {
        let is_day = nth(hourly, "is_day", index).number() != Some(0.0);
        let time = if index == start { "Now".into() } else { clock_of(times[index].text()) };
        let middle = |element: Element<Message>| element.text_align(Align::Center);
        column([
            middle(text(time).font_size(12.0).dim()),
            middle(text(sky(nth(hourly, "weather_code", index), is_day).0).font_size(18.0)),
            middle(text(degrees(nth(hourly, "temperature_2m", index))).font_size(12.0).bold()),
            middle(text(rain(nth(hourly, "precipitation_probability", index))).font_size(11.0).color(theme().accent)),
        ])
        .gap(1.0)
    });
    grid(count, columns.collect::<Vec<_>>()).gap(2.0)
}

fn high_and_low(daily: &Value) -> String {
    format!("High {}, low {}", degrees(nth(daily, "temperature_2m_max", 0)), degrees(nth(daily, "temperature_2m_min", 0)))
}

/// Nothing if it's known.
fn problem(weather: &Weather) -> Option<Element<Message>> {
    let Weather::Failed(error) = weather else {
        return matches!(weather, Weather::Loading).then(|| text("Loading the forecast…").dim());
    };
    let is_off = error == "no-location";
    let what = if is_off { "Windows location is turned off, so there’s no local forecast." } else { "The forecast couldn’t be loaded." };
    let settings = is_off.then(|| button("Location settings", Message::Open("location-settings".into())));
    Some(column([words(what).dim(), row(some([settings, Some(button("Try again", Message::GetForecast))]))]))
}

/// In a widget.
pub fn small(weather: &Weather, size: super::Size) -> Element<Message> {
    let Weather::Known(forecast) = weather else { return column(some([problem(weather)])) };
    let (current, daily) = (forecast.get("current"), forecast.get("daily"));
    let (icon, name) = sky(current.get("weather_code"), current.get("is_day").number() != Some(0.0));
    let now = row([
        text(icon).font_size(22.0),
        text(degrees(current.get("temperature_2m"))).font_size(26.0).weight(300),
        text(name).dim().grow(),
    ]);
    if size == super::Size::Small {
        return column([now, words(high_and_low(daily)).dim()]);
    }
    let days = (size == super::Size::Large).then(|| {
        let days = daily.get("time").list().iter().enumerate().skip(1).take(4).map(|(index, day)| {
            row([
                text(weekday(day.text())).grow(),
                text(sky(nth(daily, "weather_code", index), true).0),
                text(degrees(nth(daily, "temperature_2m_min", index))).dim().width(34.0).text_align(Align::End),
                text(degrees(nth(daily, "temperature_2m_max", index))).width(34.0).text_align(Align::End),
            ])
        });
        column(days.collect::<Vec<_>>())
    });
    column(some([Some(now), Some(hours(forecast, 0, 6)), days]))
}

fn weekday(day: &str) -> String {
    Day::parse(day).map(|day| day.format("dayofweek.full")).unwrap_or_default()
}

/// All of it.
pub fn full(weather: &Weather) -> Element<Message> {
    let Weather::Known(forecast) = weather else { return column(some([problem(weather)])) };
    let (current, daily) = (forecast.get("current"), forecast.get("daily"));
    let (icon, name) = sky(current.get("weather_code"), current.get("is_day").number() != Some(0.0));
    let fact = |name: &str, value: String| column([text(name).dim(), text(value).bold()]).gap(2.0);
    let wind = current.get("wind_speed_10m").number().unwrap_or(0.0).round();
    let unit = forecast.get("current_units").get("wind_speed_10m").text().replace("mp/h", "mph");
    let chance = nth(daily, "precipitation_probability_max", 0).number().unwrap_or(0.0);
    let facts = grid(3, [
        fact("Feels like", degrees(current.get("apparent_temperature"))),
        fact("Wind", format!("{wind} {unit}")),
        fact("Humidity", format!("{}%", current.get("relative_humidity_2m").number().unwrap_or(0.0))),
        fact("Rain today", format!("{chance}%")),
        fact("Sunrise", clock_of(nth(daily, "sunrise", 0).text())),
        fact("Sunset", clock_of(nth(daily, "sunset", 0).text())),
    ]);
    let now = card([row([
        text(icon).font_size(56.0),
        text(degrees(current.get("temperature_2m"))).font_size(62.0).weight(200),
        column([text(name).font_size(15.0).bold(), text(high_and_low(daily)).dim()]).gap(2.0).grow(),
        facts.gap(12.0),
    ])
    .gap(20.0)]);

    let numbers = |name: &str| daily.get(name).list().iter().filter_map(Value::number).map(|value| value as f32).collect::<Vec<_>>();
    let (lows, highs) = (numbers("temperature_2m_min"), numbers("temperature_2m_max"));
    let low = lows.iter().copied().fold(f32::MAX, f32::min);
    let range = (highs.iter().copied().fold(f32::MIN, f32::max) - low).max(1.0);
    let days = daily.get("time").list().iter().enumerate().map(|(index, day)| {
        let part = |all: &[f32]| (all.get(index).copied().unwrap_or(low) - low) / range;
        let (from, to) = (part(&lows), part(&highs));
        let bar = drawing(move |painter, area| {
            let width = area.right - area.left;
            painter.target.fill(area, 2.5, &SOFT);
            let shown = canvas::rect(area.left + from * width, area.top, area.left + to * width, area.bottom);
            painter.blend(shown, 2.5, rgb(0x61, 0xCC, 0xFF), rgb(0xFF, 0xC8, 0x61));
        });
        let line = row([
            text(if index == 0 { "Today".into() } else { weekday(day.text()) }).width(90.0),
            text(sky(nth(daily, "weather_code", index), true).0).font_size(18.0).width(30.0),
            text(rain(nth(daily, "precipitation_probability_max", index))).font_size(11.0).color(theme().accent).width(48.0),
            text(degrees(nth(daily, "temperature_2m_min", index))).dim().text_align(Align::End).width(40.0),
            bar.height(5.0).grow(),
            text(degrees(nth(daily, "temperature_2m_max", index))).width(40.0),
        ]);
        let above = (index > 0).then(|| column([]).height(1.0).back(theme().line));
        column(some([above, Some(line.pad(0.0, 6.0))])).gap(0.0)
    });
    let days: Vec<_> = std::iter::once(text("Next 7 days").bold()).chain(days).collect();
    column([
        now.pad(20.0, 18.0),
        card([text("Next 24 hours").bold(), hours(forecast, 0, 12), hours(forecast, 12, 12)]),
        card(days).gap(2.0),
        row([
            text("Weather data by Open-Meteo.com, for your approximate location.").dim().grow(),
            super::app_button("Weather app", "weather"),
        ]),
    ])
    .gap(14.0)
}
