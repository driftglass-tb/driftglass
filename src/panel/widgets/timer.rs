//! The timer in the panel. The timer itself is a window of its own (`crate::timer`): this
//! starts it and follows along.

use super::saved::{Size, Widget, set};
use super::{Message, Panel};
use crate::cards::value::Value;
use crate::pomodoro::Phase;
use crate::timer;
use crate::ui::host::Ui;
use crate::ui::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_UP};

const FOCUS: Color = rgb(0xFF, 0x73, 0x59);
const REST: Color = rgb(0x6B, 0xD9, 0x8C);
const ON_COLOR: Color = rgb(0x1D, 0x12, 0x10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Plain,
    Focus,
    Short,
    Long,
}

impl Part {
    fn id(self) -> &'static str {
        ["plain", "focus", "short", "long"][self as usize]
    }
    /// Seconds for each number, the largest time and the usual one.
    fn about(self) -> (&'static [u32], u32, u32) {
        match self {
            Self::Plain => (&[3600, 60, 1], 86_399, 600),
            Self::Focus => (&[60, 1], 5999, 1500),
            Self::Short => (&[60, 1], 5999, 300),
            Self::Long => (&[60, 1], 5999, 900),
        }
    }
}

#[derive(Clone)]
pub enum TimerMessage {
    Mode,
    Part(Part),
    Preset(u32),
    /// What's typed in one of the numbers.
    Digits(Part, usize, String),
    Step(Part, usize, i32),
    Typed,
    Auto,
    Start,
    Command(&'static str),
}

/// What's being typed: which widget, which of its numbers, and the text.
pub type Typing = Option<(String, usize, String)>;

fn time_of(widget: &Widget, part: Part) -> u32 {
    let (_, most, usual) = part.about();
    let saved = widget.data.get("times").get(part.id()).number();
    // Earlier versions kept minutes.
    let old = widget.data.get(if part == Part::Plain { "minutes" } else { part.id() }).number();
    let time = saved.or(old.filter(|minutes| *minutes > 0.0).map(|minutes| minutes * 60.0));
    time.map_or(usual, |time| (time.max(0.0) as u32).min(most))
}

fn set_time(widget: &mut Widget, part: Part, time: u32) {
    let all = [Part::Plain, Part::Focus, Part::Short, Part::Long];
    let times = all.map(|other| (other.id(), Value::Number(if other == part { time } else { time_of(widget, other) } as f64)));
    set(&mut widget.data, "times", Value::object(times));
}

/// Each number of a time.
fn numbers(time: u32, units: &[u32]) -> Vec<u32> {
    let mut left = time;
    units
        .iter()
        .map(|unit| {
            let number = left / unit;
            left %= unit;
            number
        })
        .collect()
}

fn is_plain(widget: &Widget) -> bool {
    widget.data.get("mode").text() == "timer"
}

fn plan(widget: &Widget) -> Option<String> {
    let time = |part| time_of(widget, part);
    let times = if is_plain(widget) { vec![time(Part::Plain)] } else { vec![time(Part::Focus), time(Part::Short), time(Part::Long)] };
    if times.contains(&0) {
        return None;
    }
    let times = times.iter().map(u32::to_string).collect::<Vec<_>>().join(" ");
    let auto = widget.data.get("auto").is_true() as u8;
    Some(if is_plain(widget) { format!("timer {times}") } else { format!("pomodoro {times} {auto}") })
}

/// Seconds as 1:05:00 or 05:00.
fn clock(seconds: u32) -> String {
    let hours = if seconds >= 3600 { format!("{}:", seconds / 3600) } else { String::new() };
    format!("{hours}{:02}:{:02}", seconds / 60 % 60, seconds % 60)
}

impl Panel {
    pub fn update_timer(&mut self, id: String, message: TimerMessage, ui: &mut Ui<Message>) {
        let Some(widget) = self.state.widgets.iter_mut().find(|widget| widget.id == id) else { return };
        match message {
            TimerMessage::Mode => {
                let mode = if is_plain(widget) { "pomodoro" } else { "timer" };
                set(&mut widget.data, "mode", Value::Text(mode.into()));
            }
            TimerMessage::Part(part) => {
                self.parts.retain(|(other, _)| *other != id);
                self.parts.push((id, part));
                return;
            }
            TimerMessage::Preset(time) => set_time(widget, Part::Plain, time),
            TimerMessage::Digits(part, index, typed) => {
                let (units, most, _) = part.about();
                let mut all = numbers(time_of(widget, part), units);
                all[index] = typed.parse().unwrap_or(0);
                let time: u32 = all.iter().zip(units).map(|(number, unit)| number * unit).sum();
                set_time(widget, part, time.min(most));
                let is_full = typed.len() == 2;
                self.typing = Some((id.clone(), index, typed));
                if is_full && index + 1 < units.len() {
                    ui.focus(&format!("digits {id} {}", index + 1));
                }
            }
            TimerMessage::Step(part, index, by) => {
                let (units, most, _) = part.about();
                let time = time_of(widget, part) as i64 + by as i64 * units[index] as i64;
                set_time(widget, part, time.clamp(0, most as i64) as u32);
                self.typing = None;
            }
            // Tidies up, say 90 seconds into 1:30.
            TimerMessage::Typed => {
                self.typing = None;
                return;
            }
            TimerMessage::Auto => {
                let is_on = widget.data.get("auto").is_true();
                set(&mut widget.data, "auto", Value::Bool(!is_on));
            }
            TimerMessage::Start => {
                self.typing = None;
                match plan(widget) {
                    None => ui.toast("Set a time first."),
                    Some(plan) if timer::start(&id, &plan) => ui.after(std::time::Duration::from_millis(250), Message::Tick500),
                    Some(_) => ui.toast("Could not start the timer."),
                }
                return;
            }
            TimerMessage::Command(command) => {
                timer::command(&id, command);
                ui.after(std::time::Duration::from_millis(60), Message::Tick500);
                return;
            }
        }
        self.changed(ui);
    }

    fn timer_state(&self, id: &str) -> Option<timer::State> {
        self.timers.iter().find(|(other, _)| other == id).map(|(_, state)| *state)
    }

    pub fn timer_mode(&self, widget: &Widget) -> Option<Element<Message>> {
        if self.timer_state(&widget.id).is_some() {
            return None;
        }
        let (name, tip) = if is_plain(widget) { ("Plain ⇄", "Switch to Pomodoro") } else { ("Pomodoro ⇄", "Switch to a plain timer") };
        Some(plain_button(name, Message::Timer(widget.id.clone(), TimerMessage::Mode)).dim().font_size(11.0).tip(tip))
    }

    pub fn timer(&self, widget: &Widget) -> Element<Message> {
        match self.timer_state(&widget.id) {
            None => self.setup(widget),
            Some(state) if state.phase == Phase::Countdown && state.left == 0 => done(widget),
            Some(state) => running(widget, state),
        }
    }

    fn setup(&self, widget: &Widget) -> Element<Message> {
        let id = &widget.id;
        let send = |message| Message::Timer(id.clone(), message);
        let (is_small, is_large, is_plain) = (widget.size == Size::Small, widget.size == Size::Large, is_plain(widget));
        let part = if is_plain {
            Part::Plain
        } else {
            self.parts.iter().find(|(other, _)| other == id).map_or(Part::Focus, |(_, part)| *part)
        };
        let color = match part {
            Part::Plain => theme().accent,
            Part::Focus => FOCUS,
            _ => REST,
        };
        let go = go_button("Start", color, part == Part::Plain, send(TimerMessage::Start)).height(32.0).round(16.0);
        let digits = self.digits(widget, part, match widget.size {
            Size::Small => if is_plain { 29.0 } else { 34.0 },
            Size::Wide => if is_plain { 32.0 } else { 38.0 },
            Size::Large => 60.0,
        });

        let chip = |name: String, is_chosen: bool, message| {
            let chip = button(name, send(message)).pad(2.0, 4.0).round(12.0).font_size(11.5).role(Role::Radio(is_chosen));
            if is_chosen { chip.back(SOFT) } else { chip.back(crate::canvas::grey(0.0, 0.0)).dim() }
        };
        let choices = if is_plain {
            let presets: &[(&str, u32)] = match widget.size {
                Size::Small => &[("1m", 60), ("5m", 300), ("15m", 900), ("1h", 3600)],
                Size::Wide => &[("30s", 30), ("1m", 60), ("5m", 300), ("10m", 600), ("30m", 1800), ("1h", 3600)],
                Size::Large => {
                    &[("30 sec", 30), ("1 min", 60), ("5 min", 300), ("10 min", 600), ("30 min", 1800), ("1 hour", 3600)]
                }
            };
            let now = time_of(widget, Part::Plain);
            let chips = presets.iter().map(|(name, time)| chip((*name).into(), now == *time, TimerMessage::Preset(*time)));
            grid(if is_small { 4 } else { 3 }, chips.collect::<Vec<_>>()).gap(3.0)
        } else {
            let names = if is_small { ["Focus", "Break", "Long"] } else { ["Focus", "Short break", "Long break"] };
            let parts = [Part::Focus, Part::Short, Part::Long].into_iter().zip(names).map(|(other, name)| {
                let is_chosen = part == other;
                if is_small {
                    return chip(name.into(), is_chosen, TimerMessage::Part(other)).tip("Set how long this is");
                }
                let line = row([text(name).grow(), text(clock(time_of(widget, other))).dim()]).pad(10.0, 5.0).round(6.0);
                let line = line.hover(SOFT).click(send(TimerMessage::Part(other))).role(Role::Radio(is_chosen)).tip("Set how long this is");
                if is_chosen { line.back(SOFT) } else { line }
            });
            let parts: Vec<_> = parts.collect();
            if is_small { grid(3, parts).gap(3.0) } else { column(parts).gap(4.0) }
        };
        let auto = (!is_plain && !is_small).then(|| {
            let label = if is_large { "Start each part automatically" } else { "Auto-continue" };
            let auto = check_row(widget.data.get("auto").is_true(), label, send(TimerMessage::Auto)).pad(10.0, 0.0);
            auto.tip("Start each break and focus session without waiting for you")
        });
        if is_small || is_large {
            column(some([Some(digits), Some(choices), auto, Some(go)])).gap(6.0).justify(Justify::Between).grow()
        } else {
            let left = column([digits, go]).justify(Justify::Evenly).grow();
            let right = column(some([Some(choices), auto])).gap(6.0).justify(Justify::Center).grow();
            row([left, right]).gap(16.0).align(Align::Stretch).grow()
        }
    }

    /// A large time where each number can be typed, turned with the wheel or stepped with the
    /// arrow keys.
    fn digits(&self, widget: &Widget, part: Part, size: f32) -> Element<Message> {
        let id = &widget.id;
        let units = part.about().0;
        let all = numbers(time_of(widget, part), units);
        let parts = units.iter().zip(all).enumerate().flat_map(|(index, (unit, number))| {
            let name = match unit {
                3600 => "Hours",
                60 => "Minutes",
                _ => "Seconds",
            };
            let typed = self.typing.as_ref().filter(|(other, at, _)| other == id && *at == index).map(|(.., typed)| typed.clone());
            let shown = typed.unwrap_or_else(|| format!("{number:02}"));
            let send = {
                let id = id.clone();
                move |message| Message::Timer(id.clone(), message)
            };
            let (change, turn, key) = (send.clone(), send.clone(), send.clone());
            let number = input(&shown, "", move |text| change(TimerMessage::Digits(part, index, text)))
                .digits()
                .longest(2)
                .plain_input()
                .font_size(size)
                .weight(300)
                .text_align(Align::Center)
                .width((size * 1.32).round())
                .key(&format!("digits {id} {index}"))
                .label(name)
                .tip(format!("{name}: type, scroll or use the arrow keys"))
                .enter(send(TimerMessage::Start))
                .done(send(TimerMessage::Typed))
                .wheel(move |by| turn(TimerMessage::Step(part, index, by)))
                .keys(move |pressed| match pressed {
                    VK_UP => Some(key(TimerMessage::Step(part, index, 1))),
                    VK_DOWN => Some(key(TimerMessage::Step(part, index, -1))),
                    _ => None,
                });
            let colon = (index > 0).then(|| text(":").font_size(size).weight(300).fade(0.55));
            some([colon, Some(number)])
        });
        row(parts.collect::<Vec<_>>()).gap(1.0).justify(Justify::Center)
    }
}

fn go_button(label: &str, color: Color, is_plain: bool, message: Message) -> Element<Message> {
    let on_color = if is_plain { theme().on_accent } else { ON_COLOR };
    main_button(label, message).back(color).hover(with_alpha(color, 0.85)).color(on_color)
}

fn done(widget: &Widget) -> Element<Message> {
    let command = |command| Message::Timer(widget.id.clone(), TimerMessage::Command(command));
    let size = if widget.size == Size::Large { 40.0 } else { 26.0 };
    let more = |label: &str, name| plain_button(label, command(name)).font_size(11.5).dim().grow();
    column([
        text("Time’s up").font_size(size).weight(300).text_align(Align::Center),
        go_button("Dismiss", theme().accent, true, command("close")).height(38.0).round(19.0),
        row([more("Run again", "toggle"), more("+1 minute", "skip")]).gap(3.0),
    ])
    .justify(Justify::Evenly)
    .grow()
}

fn running(widget: &Widget, state: timer::State) -> Element<Message> {
    let command = |command| Message::Timer(widget.id.clone(), TimerMessage::Command(command));
    let is_plain = state.phase == Phase::Countdown;
    let color = match state.phase {
        Phase::Countdown => theme().accent,
        Phase::Focus => FOCUS,
        _ => REST,
    };
    let (is_small, is_large) = (widget.size == Size::Small, widget.size == Size::Large);
    let across = if is_large { 210.0 } else if is_small { 116.0 } else { 122.0 };
    let part = (state.left as f32 / state.length.max(1) as f32).min(1.0);
    let ring = drawing(move |painter, area| {
        let center = ((area.left + area.right) / 2.0, (area.top + area.bottom) / 2.0);
        painter.arc(center, across / 2.0 - 4.0, 1.0, 6.0, crate::canvas::grey(1.0, 0.13));
        painter.arc(center, across / 2.0 - 4.0, part, 6.0, color);
    });
    let name = match state.phase {
        Phase::Countdown => "Timer",
        Phase::Focus => "Focus",
        Phase::ShortBreak if is_small => "Break",
        Phase::ShortBreak => "Short break",
        Phase::LongBreak => "Long break",
    };
    let size = if is_large { 52.0 } else { 28.0 } * if state.left >= 3600 { 0.8 } else { 1.0 };
    let finished = state.round - (state.phase == Phase::Focus && state.round > 0) as u32;
    let dots = (!is_small && !is_plain).then(|| {
        let dot = |index| {
            let dot = column([]).size(7.0).round(3.5);
            dot.back(if index < finished { color } else { crate::canvas::grey(1.0, 0.19) })
        };
        row((0..4).map(dot).collect::<Vec<_>>()).gap(6.0).justify(Justify::Center)
    });
    let inside = column(some([
        Some(text(name).font_size(if is_large { 14.0 } else { 11.0 }).dim().text_align(Align::Center)),
        Some(text(clock(state.left)).font_size(size).weight(300).text_align(Align::Center)),
        dots,
    ]));
    let ring = stack([ring, inside.gap(1.0).justify(Justify::Center)]).size(across);

    let small = |symbol: char, name: &str, what| {
        let button = icon_button(symbol, name, command(what)).font_size(13.0).round(16.0);
        button.back(SOFT).hover(crate::canvas::grey(1.0, 0.15))
    };
    let stop = small('\u{E71A}', "Stop", "close");
    let (symbol, name) = if state.is_running { ('\u{E769}', "Pause") } else { ('\u{E768}', "Start") };
    let on_color = if is_plain { theme().on_accent } else { ON_COLOR };
    let pause = small(symbol, name, "toggle").back(color).hover(with_alpha(color, 0.85)).color(on_color);
    if is_small {
        // In the corners that the ring leaves free.
        let buttons = column([space(), row([stop, space(), pause])]);
        let ring = column([ring]).align(Align::Center).justify(Justify::Center);
        return stack([ring, buttons]).grow();
    }
    let (symbol, name) = if is_plain { ('\u{E710}', "Add a minute") } else { ('\u{E893}', "Skip to the next part") };
    let buttons = row([stop, pause, small(symbol, name, "skip")]).gap(10.0);
    if is_large {
        column([ring, buttons]).align(Align::Center).justify(Justify::Evenly).grow()
    } else {
        row([ring, buttons]).justify(Justify::Evenly).grow()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_a_plan() {
        let mut widget = Widget::new("timer", Size::Small);
        assert_eq!(plan(&widget).unwrap(), "pomodoro 1500 300 900 0");
        set(&mut widget.data, "auto", Value::Bool(true));
        // As an earlier version saved it, in minutes.
        set(&mut widget.data, "short", Value::Number(6.0));
        set_time(&mut widget, Part::Focus, 90);
        assert_eq!(plan(&widget).unwrap(), "pomodoro 90 360 900 1");
        set(&mut widget.data, "mode", Value::Text("timer".into()));
        assert_eq!(plan(&widget).unwrap(), "timer 600");
        set_time(&mut widget, Part::Plain, 0);
        assert_eq!(plan(&widget), None);
    }

    #[test]
    fn shows_times_as_numbers() {
        assert_eq!(numbers(3725, &[3600, 60, 1]), [1, 2, 5]);
        assert_eq!(numbers(5999, &[60, 1]), [99, 59]);
        assert_eq!((clock(3725), clock(65)), ("1:02:05".into(), "01:05".into()));
    }
}
