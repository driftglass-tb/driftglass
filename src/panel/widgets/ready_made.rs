//! The widgets that come with it, and what those made with the form show.

use super::saved::{Custom, Size, Widget};
use super::{Message, Panel, forecast};
use crate::canvas::grey;
use crate::cards::value::Value;
use crate::panel::calendar;
use crate::panel::dates::{self, CLOCK, Day};
use crate::ui::*;

pub struct Kind {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub about: &'static str,
    pub size: Size,
    /// The app of Windows that does the same.
    app: Option<(&'static str, &'static str)>,
}

pub const KINDS: [Kind; 8] = [
    kind("weather", "Weather", "⛅", "Now and the next few hours", Size::Wide, None),
    kind("notes", "Notes", "📝", "A quick notepad", Size::Wide, Some(("Sticky Notes", "sticky-notes"))),
    kind("todo", "To-do", "✅", "A simple checklist", Size::Small, Some(("To Do", "to-do"))),
    kind("calendar", "Calendar", "📅", "A month at a time", Size::Large, Some(("Outlook", "calendar"))),
    kind("clocks", "World clocks", "🌍", "The time in other places", Size::Wide, Some(("Clock", "clock"))),
    kind("system", "System", "📈", "CPU, memory and disk space", Size::Wide, Some(("Task Manager", "task-manager"))),
    kind("timer", "Timer", "🍅", "Pomodoro or plain, in a floating window", Size::Small, None),
    kind("stopwatch", "Stopwatch", "⏱️", "Keeps going when this is closed", Size::Small, Some(("Clock", "clock"))),
];

const fn kind(
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    about: &'static str,
    size: Size,
    app: Option<(&'static str, &'static str)>,
) -> Kind {
    Kind { id, name, icon, about, size, app }
}

pub fn find(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|kind| kind.id == id)
}

/// Leads to the app of Windows that does the same.
pub fn app_button(name: &str, target: &str) -> Element<Message> {
    let button = plain_button(format!("{name} ↗"), Message::Open(target.into())).dim().font_size(11.0);
    button.tip(format!("Open {name}"))
}

/// How many values a graph has.
pub const HISTORY: usize = 60;

pub fn zones_of(widget: &Widget) -> Vec<String> {
    match widget.data.get("zones") {
        Value::List(zones) => zones.iter().map(|zone| zone.text().to_string()).collect(),
        _ => vec!["America/New_York".into(), "Asia/Tokyo".into()],
    }
}

/// How long a stopwatch has run, in ms.
pub fn elapsed(widget: &Widget, now: i64) -> i64 {
    let since = widget.number("since") as i64;
    widget.number("before") as i64 + if since > 0 { now - since } else { 0 }
}

/// With a cross that's only there with the mouse over it.
fn removable(children: Vec<Element<Message>>, name: &str, remove: Message) -> Element<Message> {
    let cross = plain_button("✕", remove).label(format!("Remove {name}")).tip("Remove").on_hover();
    row(children.into_iter().chain([cross]).collect::<Vec<_>>()).group().at_least(26.0)
}

fn space_of(bytes: u64) -> String {
    if bytes >= 1_000_000_000_000 {
        format!("{:.1} TB", bytes as f64 / (1u64 << 40) as f64)
    } else {
        format!("{:.0} GB", bytes as f64 / (1u64 << 30) as f64)
    }
}

impl Panel {
    /// The name above a widget, with what's next to it.
    pub fn head(&self, widget: &Widget) -> Element<Message> {
        let own = self.state.custom_of(widget);
        let name = text(self.name_of(widget)).font_size(12.0).bold().grow();
        let more = match find(&widget.kind).filter(|_| own.is_none()) {
            Some(kind) if kind.id == "weather" => {
                Some(plain_button("Full forecast", Message::Show(1)).dim().font_size(11.0))
            }
            Some(kind) if kind.id == "timer" => self.timer_mode(widget),
            Some(kind) => kind.app.map(|(name, target)| app_button(name, target)),
            None => None,
        };
        row(some([Some(name), more.map(|more| more.pad(7.0, 2.0))])).at_least(22.0)
    }

    pub fn body(&self, widget: &Widget) -> Element<Message> {
        if let Some(custom) = self.state.custom_of(widget) {
            return self.made(widget, custom);
        }
        match widget.kind.as_str() {
            "weather" => forecast::small(&self.weather, widget.size),
            "notes" => {
                let id = widget.id.clone();
                let typed = move |text| Message::Note(id.clone(), text);
                let note = input(widget.data.get("text").text(), "Write a note…", typed).many_lines(1).plain_input();
                column([note.label("Note").key(&format!("note {}", widget.id)).grow()])
            }
            "todo" => self.to_do(widget),
            "calendar" => match widget.size {
                Size::Small => calendar::today(),
                Size::Wide => calendar::weeks(25.0),
                Size::Large => {
                    let month = self.months.iter().find(|(id, _)| *id == widget.id).map_or(0, |(_, month)| *month);
                    let id = widget.id.clone();
                    calendar::month(month, Day::today(), 34.0, move |month| Message::Month(id.clone(), month), None)
                }
            },
            "clocks" => self.clocks(widget),
            "system" => self.system(widget.size),
            "timer" => self.timer(widget),
            "stopwatch" => stopwatch(widget),
            _ if widget.kind.starts_with("custom:") => words("This custom widget was deleted.").dim(),
            _ => words("This version doesn’t know this widget.").dim(),
        }
    }

    fn to_do(&self, widget: &Widget) -> Element<Message> {
        let id = &widget.id;
        let items = widget.data.get("items").list().iter().enumerate().map(|(index, item)| {
            let (name, is_done) = (item.get("text").text(), item.get("done").is_true());
            let label = text(name).fade(if is_done { 0.5 } else { 1.0 }).tip(name).grow();
            let label = if is_done { label.struck() } else { label };
            let tick = row([check(is_done), label]).grow().round(4.0).click(Message::Tick(id.clone(), index));
            removable(vec![tick.role(Role::Check(is_done)).label(name)], name, Message::RemoveTask(id.clone(), index))
        });
        let own = id.clone();
        let add = input(self.draft_of(id), "Add a task…", move |text| Message::Draft(own.clone(), text));
        column([
            column(items.collect::<Vec<_>>()).gap(0.0).grow().scrolls(&format!("tasks {id}")),
            add.key(&format!("task {id}")).enter(Message::AddTask(id.clone())),
        ])
    }

    fn clocks(&self, widget: &Widget) -> Element<Message> {
        let (id, now) = (&widget.id, dates::now());
        let zones = zones_of(widget).into_iter().enumerate().map(|(index, zone)| {
            let name = zone.rsplit('/').next().unwrap_or(&zone).replace('_', " ");
            let children = vec![
                text(&name).grow(),
                text(dates::format("dayofweek.abbreviated", now, Some(&zone))).dim(),
                text(dates::format(CLOCK, now, Some(&zone))).font_size(16.0).bold(),
            ];
            removable(children, &name, Message::RemoveZone(id.clone(), index))
        });
        column([
            column(zones.collect::<Vec<_>>()).gap(0.0).grow().scrolls(&format!("zones {id}")),
            button("Add a place…", Message::FindZone(id.clone())),
        ])
    }

    fn system(&self, size: Size) -> Element<Message> {
        let graph = |name: &str, history: &[f32], tip: &str| {
            let now = history.last().map_or(String::new(), |now| format!("{:.0}%", now * 100.0));
            let values = history.to_vec();
            let accent = theme().accent;
            let graph = drawing(move |painter, area| {
                painter.target.fill(area, 6.0, &grey(0.0, 0.2));
                painter.graph(area, &values, HISTORY, accent);
            });
            column([row([text(name).dim().grow(), text(now)]), graph.grow()]).gap(4.0).tip(tip).grow()
        };
        let memory = (size != Size::Small).then(|| graph("Memory", &self.memory, &self.memory_text));
        let graphs = row(some([Some(graph("CPU", &self.cpu, "")), memory])).gap(12.0).align(Align::Stretch).grow();
        let count = if size == Size::Large { 6 } else { 1 };
        let disks = self.disks.iter().take(count).map(|(name, used, total)| {
            let part = *used as f32 / (*total).max(1) as f32;
            let accent = theme().accent;
            let bar = drawing(move |painter, area| {
                painter.target.fill(area, 2.5, &SOFT);
                let right = area.left + (area.right - area.left) * part;
                painter.target.fill(Area { right, ..area }, 2.5, &accent);
            });
            column([row([text(name).dim().grow(), text(format!("{} free", space_of(total - used)))]), bar.height(5.0)]).gap(3.0)
        });
        column([graphs, column(disks.collect::<Vec<_>>()).gap(5.0)])
    }

    // ------------------------------------------------------------ made with the form

    fn made(&self, widget: &Widget, custom: &Custom) -> Element<Message> {
        match custom.kind.as_str() {
            "links" => {
                let links = lines_of(custom.get("links")).map(|(name, address)| {
                    let link = row([text(name).grow()]).back(SOFT).hover(grey(1.0, 0.15)).round(6.0).pad(11.0, 6.0);
                    link.click(Message::Open(address.into())).label(name).tip(address)
                });
                column(links.collect::<Vec<_>>()).gap(5.0).grow().scrolls(&format!("links {}", widget.id))
            }
            "countdown" => countdown(custom),
            "text" => {
                let words = words(custom.get("text")).font_size(15.0);
                column([words]).grow().scrolls(&format!("text {}", widget.id))
            }
            "value" => match self.values.get(&widget.id) {
                None => text("Loading…").dim(),
                Some(Err(error)) => words(error).dim(),
                Some(Ok((value, time))) => {
                    let shown = format!("{value}{}", custom.get("unit"));
                    let is_long = value.chars().count() > 9;
                    let shown = words(shown).font_size(if is_long { 13.0 } else { 32.0 }).weight(if is_long { 400 } else { 300 });
                    column([space(), shown, space(), text(format!("Updated {time}")).dim()])
                }
            },
            // Web pages aren't shown in here anymore.
            "page" => {
                let address = custom.get("url");
                column([
                    words(address).lines(3).dim().grow(),
                    button("Open in browser ↗", Message::Open(address.into())),
                ])
            }
            _ if custom.html.is_some() => column([
                words("This one is made with HTML, which Driftglass doesn’t run anymore.").lines(4).dim().grow(),
                button("Save its code…", Message::Export(custom.id.clone())),
            ]),
            _ => words("This version doesn’t know this widget.").dim(),
        }
    }
}

/// Name and address of each line. One without a name is called by its address.
pub fn lines_of(links: &str) -> impl Iterator<Item = (&str, &str)> {
    links.lines().filter(|line| !line.trim().is_empty()).map(|line| match line.rsplit_once(',') {
        Some((name, address)) if !name.trim().is_empty() => (name.trim(), address.trim()),
        _ => (line.trim().trim_start_matches(',').trim(), line.trim().trim_start_matches(',').trim()),
    })
}

fn countdown(custom: &Custom) -> Element<Message> {
    let Some(day) = Day::parse(custom.get("date")) else { return words("Choose a date.").dim() };
    let days = day.0 - Day::today().0;
    let what = custom.get("text");
    let what = if what.is_empty() { day.format("day month year") } else { what.into() };
    let (number, what) = match days {
        0 => ("Today".to_string(), what),
        days => {
            let unit = if days.abs() == 1 { "day" } else { "days" };
            (days.abs().to_string(), format!("{unit} {} {what}", if days > 0 { "until" } else { "since" }))
        }
    };
    column([space(), text(number).font_size(32.0).weight(300), words(what).dim(), space()])
}

fn stopwatch(widget: &Widget) -> Element<Message> {
    let tenths = elapsed(widget, dates::now()) / 100;
    let (seconds, tenth) = (tenths / 10, tenths % 10);
    let hours = if seconds >= 3600 { format!("{}:", seconds / 3600) } else { String::new() };
    let time = format!("{hours}{:02}:{:02}.{tenth}", seconds / 60 % 60, seconds % 60);
    let label = if widget.number("since") > 0.0 { "Stop" } else { "Start" };
    let id = &widget.id;
    column([
        space(),
        text(time).font_size(32.0).weight(300),
        space(),
        row([
            main_button(label, Message::Stopwatch(id.clone(), false)).grow(),
            button("Reset", Message::Stopwatch(id.clone(), true)).grow(),
        ]),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_links() {
        let links = "Example, https://example.com\n\nhttps://a.example/x\nOne, two, https://b.example\n , https://c.example";
        let all: Vec<_> = lines_of(links).collect();
        assert_eq!(all, [
            ("Example", "https://example.com"),
            ("https://a.example/x", "https://a.example/x"),
            ("One, two", "https://b.example"),
            ("https://c.example", "https://c.example"),
        ]);
    }

    #[test]
    fn a_stopwatch_goes_on() {
        let mut widget = Widget::new("stopwatch", Size::Small);
        assert_eq!(elapsed(&widget, 5000), 0);
        super::super::saved::set(&mut widget.data, "before", Value::Number(1500.0));
        super::super::saved::set(&mut widget.data, "since", Value::Number(4000.0));
        assert_eq!(elapsed(&widget, 5000), 2500);
    }
}
