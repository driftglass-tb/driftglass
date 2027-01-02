//! The notifications, with a calendar under them.

use super::dates::{self, CLOCK, Day};
use super::quick::Message as Outer;
use super::{calendar, open, pictures};
use crate::cards::script::images::Picture;
use crate::quick::notifications::{self, Notification};
use crate::quick::snooze::{self, Snoozed};
use crate::quick;
use crate::ui::host::Ui;
use crate::ui::*;
use crate::{settings, timer};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_DELETE;

/// The width of what's in a notification.
const INSIDE: f32 = 298.0;
const HIGHEST_PICTURE: f32 = 170.0;
/// Of each app, unless there's been asked for all.
const FEW: usize = 2;

type Did = Result<(), String>;

#[derive(Clone)]
pub enum Message {
    Look,
    LookAtSnoozed,
    LookAtQuiet,
    /// So that "today" moves on at midnight.
    Minute,
    Found(Result<Vec<Notification>, String>),
    Snoozed(Vec<Snoozed>),
    Quiet(Option<bool>),
    Picture(String, Option<Arc<Picture>>),
    Open(u32),
    Opened(Did),
    Dismiss(Vec<u32>),
    Clear,
    Cleared(Did),
    /// Shows or hides all of an app.
    Expand(String),
    /// Asks for how long, or stops asking.
    Snooze(u32),
    Until(u32, i64),
    Wake(String),
    SetQuiet(bool),
    Fold,
    Month(i64),
    Did(Did),
    Focus,
    Settings,
}

impl From<Message> for Outer {
    fn from(message: Message) -> Self {
        Outer::Notifications(message)
    }
}

#[derive(Default)]
pub struct Notifications {
    found: Option<Result<Vec<Notification>, String>>,
    expanded: HashSet<String>,
    snoozing: Option<u32>,
    snoozed: Vec<Snoozed>,
    is_quiet: Option<bool>,
    is_clearing: bool,
    is_folded: bool,
    month: i64,
    /// By name, whether each is there. Asked for once.
    pictures: HashMap<String, bool>,
}

fn logo_of(app: &str) -> String {
    format!("app:{app}")
}

impl Notifications {
    pub fn enter(&mut self, ui: &mut Ui<Outer>) {
        self.is_folded = settings::calendar_folded();
        self.month = 0;
        let mut every = |ms: u64, message: Message| ui.every(Duration::from_millis(ms), message.into());
        every(2000, Message::Look);
        every(5000, Message::LookAtSnoozed);
        every(4000, Message::LookAtQuiet);
        every(60_000, Message::Minute);
    }

    fn do_it(ui: &Ui<Outer>, work: impl FnOnce() -> Did + Send + 'static) {
        ui.run(move || Message::Did(work()).into());
    }

    pub fn update(&mut self, message: Message, ui: &mut Ui<Outer>) {
        match message {
            Message::Look => ui.run_last("notifications", || Message::Found(notifications::list()).into()),
            Message::LookAtSnoozed => ui.run_last("snoozed", || Message::Snoozed(snooze::waiting().unwrap_or_default()).into()),
            Message::LookAtQuiet => ui.run_last("quiet", || {
                Message::Quiet(quick::tiles().ok().and_then(|tiles| tiles.is_on("quiet"))).into()
            }),
            Message::Minute => {}
            Message::Found(found) => {
                self.found = Some(found);
                self.get_pictures(ui);
            }
            Message::Snoozed(snoozed) => self.snoozed = snoozed,
            Message::Quiet(is_quiet) => self.is_quiet = is_quiet,
            Message::Picture(name, picture) => {
                if let Some(picture) = picture {
                    self.pictures.insert(name, true);
                    ui.add_picture(Picture { name: picture.name.clone(), pixels: picture.pixels.clone(), ..*picture });
                }
            }
            Message::Open(id) => {
                // The app that opens takes the focus, but closing now could be before it's dismissed.
                ui.set_busy(true);
                ui.run(move || Message::Opened(notifications::open(id)).into());
            }
            Message::Opened(did) => {
                ui.set_busy(false);
                match did {
                    Ok(()) => ui.close(),
                    Err(error) => {
                        ui.toast(error);
                        self.update(Message::Look, ui);
                    }
                }
            }
            Message::Dismiss(ids) => {
                // Gone at once, because Windows takes a moment.
                if let Some(Ok(found)) = &mut self.found {
                    found.retain(|one| !ids.contains(&one.id));
                }
                Self::do_it(ui, move || notifications::dismiss(&ids));
            }
            Message::Clear => {
                self.is_clearing = true;
                ui.run(|| Message::Cleared(notifications::dismiss_all()).into());
            }
            Message::Cleared(did) => {
                self.is_clearing = false;
                self.update(Message::Did(did), ui);
            }
            Message::Expand(app) => {
                if !self.expanded.remove(&app) {
                    self.expanded.insert(app);
                }
            }
            Message::Snooze(id) => self.snoozing = (self.snoozing != Some(id)).then_some(id),
            Message::Until(id, until) => {
                self.snoozing = None;
                Self::do_it(ui, move || notifications::snooze(id, until));
            }
            Message::Wake(id) => Self::do_it(ui, move || snooze::wake(&id)),
            Message::SetQuiet(is_on) => {
                self.is_quiet = Some(is_on);
                Self::do_it(ui, move || quick::set_tile("quiet", is_on));
            }
            Message::Fold => {
                self.is_folded = !self.is_folded;
                settings::save_calendar_folded(self.is_folded);
            }
            Message::Month(month) => self.month = month,
            Message::Did(did) => {
                ui.check(did);
                for look in [Message::Look, Message::LookAtSnoozed, Message::LookAtQuiet] {
                    self.update(look, ui);
                }
            }
            Message::Focus => {
                if timer::start("focus", "pomodoro 1500 300 900 0") {
                    ui.close();
                } else {
                    ui.toast("Could not start the timer.");
                }
            }
            Message::Settings => {
                ui.check(open("notification-settings"));
            }
        }
    }

    /// Those of what's shown, and not those that are behind "3 more".
    fn get_pictures(&mut self, ui: &Ui<Outer>) {
        let Some(Ok(found)) = &self.found else { return };
        type Get = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;
        let mut wanted: Vec<(String, u32, Get)> = Vec::new();
        for (app, items) in groups(found) {
            if self.pictures.contains_key(&logo_of(&app)) || items[0].app.is_empty() {
                continue;
            }
            let id = items[0].app.clone();
            wanted.push((logo_of(&app), 64, Box::new(move || notifications::logo(&id).ok().flatten())));
        }
        for one in found {
            let id = one.id;
            for (is_there, is_logo, side) in [(one.has_logo, true, 128), (one.has_picture, false, 800)] {
                let name = format!("{}:{id}", if is_logo { "logo" } else { "picture" });
                if is_there && !self.pictures.contains_key(&name) {
                    wanted.push((name, side, Box::new(move || notifications::picture(id, is_logo))));
                }
            }
        }
        for (name, side, get) in wanted {
            self.pictures.insert(name.clone(), false);
            ui.run(move || {
                let picture = get().and_then(|bytes| pictures::read(&name, &bytes, side));
                Message::Picture(name, picture.map(Into::into)).into()
            });
        }
    }

    fn has_picture(&self, name: &str) -> bool {
        self.pictures.get(name) == Some(&true)
    }

    // ------------------------------------------------------------ what it looks like

    pub fn view(&self, ui: &Ui<Outer>) -> Element<Outer> {
        let count = self.found.iter().flatten().flatten().count();
        let title = heading("Notifications", 15.0);
        let counted = match count {
            0 => String::new(),
            1 => "1 notification".into(),
            count => format!("{count} notifications"),
        };
        let bell = self.is_quiet.map(|is_quiet| {
            let (symbol, color) = if is_quiet { ('\u{E7ED}', theme().accent) } else { ('\u{EA8F}', TEXT) };
            let bell = icon_button(symbol, format!("Do not disturb is {}", if is_quiet { "on" } else { "off" }), Message::SetQuiet(!is_quiet).into());
            bell.font_size(14.0).size(28.0).color(color).role(Role::Switch(is_quiet)).label("Do not disturb")
        });
        let clear = (count > 0).then(|| {
            let clear = plain_button(if self.is_clearing { "Clearing…" } else { "Clear all" }, Message::Clear.into());
            clear.disabled(self.is_clearing)
        });
        let head = row(some([Some(title), Some(text(counted).dim().grow()), bell, clear]));

        let list = match &self.found {
            None => vec![empty("Loading…")],
            Some(Err(error)) => {
                let why = if error == "no-access" { "Windows doesn’t let this app see your notifications." } else { error };
                let settings = button("Notification settings ↗", Message::Settings.into());
                vec![empty(why), row([settings]).justify(Justify::Center)]
            }
            Some(Ok(found)) if found.is_empty() => vec![empty("No new notifications")],
            Some(Ok(found)) => groups(found).into_iter().map(|(app, items)| self.group(&app, &items, ui)).collect(),
        };
        let list = column(list).gap(10.0).at_most(440.0).scrolls("notifications");
        let list = list.pads([0.0, 0.0, 8.0, 0.0]).fade(if self.is_clearing { 0.4 } else { 1.0 });

        let later = self.snoozed.iter().map(|one| {
            let when = if dates::local(one.until).0 == Day::today() { CLOCK } else { "dayofweek.abbreviated hour minute" };
            row([
                icon('\u{E823}', 12.0).dim(),
                text(&one.title).font_size(11.5).dim().grow(),
                text(dates::format(when, one.until, None)).font_size(11.5).dim(),
                plain_button("Show now", Message::Wake(one.id.clone()).into()).font_size(11.0),
            ])
        });
        let later = (!self.snoozed.is_empty()).then(|| column(later.collect::<Vec<_>>()).gap(2.0));

        let arrow = icon_button(if self.is_folded { '\u{E76C}' } else { '\u{E70D}' }, "Show or hide the calendar", Message::Fold.into());
        let today = row([
            text(Day::today().format("dayofweek day month")).bold().grow(),
            arrow.font_size(11.0).role(Role::Expander(!self.is_folded)),
        ]);
        let month = (!self.is_folded).then(|| {
            calendar::month(self.month, Day::today(), 28.0, |month| Message::Month(month).into(), None)
        });
        let line = column([]).height(1.0).back(theme().line);
        let days = column(some([Some(line), Some(today), month])).gap(6.0);
        column(some([Some(head), Some(list), later, Some(days)]))
    }

    fn group(&self, app: &str, items: &[&Notification], ui: &Ui<Outer>) -> Element<Outer> {
        let first = items[0];
        let name = if first.name.is_empty() { "Unknown app" } else { &first.name };
        let logo = logo_of(app);
        let logo = if self.has_picture(&logo) {
            image(&logo).size(16.0).round(3.0)
        } else {
            let letter = name.chars().next().unwrap_or('?').to_uppercase().to_string();
            let letter = text(letter).font_size(10.0).bold().text_align(Align::Center).color(theme().on_accent);
            column([letter.grow()]).size(16.0).round(3.0).back(theme().accent)
        };
        let ids = items.iter().map(|one| one.id).collect();
        let clear = plain_button("Clear", Message::Dismiss(ids).into()).font_size(11.0).tip("Dismiss all from this app");
        let head = row([logo, text(name).font_size(12.0).dim().grow(), clear.label(format!("Clear all from {name}")).on_hover()]);
        let is_expanded = self.expanded.contains(app);
        let shown = if is_expanded { items.len() } else { items.len().min(FEW) };
        let more = (items.len() > FEW).then(|| {
            let label = if is_expanded { "Show fewer".into() } else { format!("{} more", items.len() - shown) };
            row([plain_button(label, Message::Expand(app.into()).into()).dim().font_size(12.0)])
        });
        let cards = items[..shown].iter().map(|one| Some(self.card(one, ui)));
        column(some(std::iter::once(Some(head.at_least(24.0).pad(2.0, 0.0))).chain(cards).chain([more]))).gap(3.0).group().key(&format!("group {app}"))
    }

    fn card(&self, one: &Notification, ui: &Ui<Outer>) -> Element<Outer> {
        let id = one.id;
        let mut texts = one.texts.iter().filter(|text| !text.is_empty());
        let title = texts.next().unwrap_or(&one.name);
        let rest = texts.cloned().collect::<Vec<_>>().join("\n");
        let is_snoozing = self.snoozing == Some(id);

        // Leaves room for the time, or the buttons in its place.
        let room = if ui.has_touch() { 110.0 } else { 58.0 };
        let title = words(title).bold().pads([0.0, 0.0, room, 0.0]);
        let rest = (!rest.is_empty()).then(|| text(rest).lines(3).font_size(12.5).dim());
        let logo = format!("logo:{id}");
        let logo = self.has_picture(&logo).then(|| image(&logo).size(38.0).round(if one.is_round { 19.0 } else { 5.0 }));
        let body = row(some([logo, Some(column(some([Some(title), rest])).gap(2.0).grow())])).gap(11.0).align(Align::Start);

        let picture = format!("picture:{id}");
        let picture = ui.picture_size(&picture).filter(|_| self.has_picture(&picture)).map(|(width, height)| {
            image(&picture).height((INSIDE * height as f32 / width as f32).min(HIGHEST_PICTURE)).round(6.0)
        });
        let times = is_snoozing.then(|| {
            let times = times().into_iter().map(|(name, until)| {
                let tip = dates::format("dayofweek.abbreviated hour minute", until, None);
                button(name, Message::Until(id, until).into()).font_size(11.5).pad(2.0, 5.0).tip(tip).grow()
            });
            row(times.collect::<Vec<_>>()).gap(4.0)
        });
        let theme = theme();
        let content = column(some([Some(body), picture, times])).pad(12.0, 9.0);
        let small = |symbol: char, name: &str, message: Message| {
            icon_button(symbol, name, message.into()).font_size(12.0).size(26.0).on_hover()
        };
        let buttons = row([small('\u{E823}', "Snooze", Message::Snooze(id)), small('\u{E711}', "Dismiss", Message::Dismiss(vec![id]))]);
        let when = text(when(one.time)).font_size(11.0).dim();
        // The buttons take the place of the time while the mouse is here.
        let corner = row([space(), when]).pads([0.0, 10.0, if ui.has_touch() { 66.0 } else { 11.0 }, 0.0]).align(Align::Start);
        let buttons = row([space(), buttons.gap(1.0)]).pads([0.0, 5.0, 5.0, 0.0]).align(Align::Start);
        let corner = if ui.has_touch() { corner } else { corner.off_hover() };
        stack([content, corner, buttons])
            .back(theme.card)
            .hover(crate::canvas::grey(1.0, 0.09))
            .line(theme.line)
            .round(8.0)
            .group()
            .click(Message::Open(id).into())
            .aside(Message::Dismiss(vec![id]).into())
            .keys(move |key| (key == VK_DELETE).then(|| Message::Dismiss(vec![id]).into()))
            .key(&format!("notification {id}"))
            .label(one.texts.join(", "))
            .tip(format!("Open in {}", one.name))
    }
}

pub fn foot() -> Vec<Element<Outer>> {
    let focus = row([icon('\u{E768}', 14.0), text("Focus for 25 min").font_size(12.0)]).gap(7.0).pad(7.0, 5.0).round(6.0).hover(SOFT);
    let focus = focus.click(Message::Focus.into()).label("Focus for 25 min").tip("A Pomodoro timer in a floating window");
    let settings = plain_button("Settings ↗", Message::Settings.into()).dim().font_size(12.0);
    vec![focus, space(), settings.tip("Which apps can notify you, and do not disturb")]
}

fn empty(what: &str) -> Element<Outer> {
    words(what).dim().text_align(Align::Center).pad(12.0, 26.0)
}

/// By app, in the order of their newest one.
fn groups(found: &[Notification]) -> Vec<(String, Vec<&Notification>)> {
    let mut groups: Vec<(String, Vec<&Notification>)> = Vec::new();
    for one in found {
        let app = if one.app.is_empty() { &one.name } else { &one.app };
        match groups.iter_mut().find(|(other, _)| other == app) {
            Some((_, items)) => items.push(one),
            None => groups.push((app.clone(), vec![one])),
        }
    }
    groups
}

fn when(time: i64) -> String {
    let minutes = (dates::now() - time) / 60_000;
    let (day, today) = (dates::local(time).0, Day::today());
    match today.0 - day.0 {
        _ if minutes < 1 => "Now".into(),
        _ if minutes < 60 => format!("{minutes}m"),
        0 => dates::format(CLOCK, time, None),
        1 => "Yesterday".into(),
        _ => day.format("day month.abbreviated"),
    }
}

/// To snooze until.
fn times() -> Vec<(&'static str, i64)> {
    let now = dates::now();
    let (today, hour) = dates::local(now);
    let mut times = vec![("10 min", now + 600_000), ("1 hour", now + 3_600_000)];
    if hour < 17 {
        times.push(("This evening", dates::at(today, 18)));
    }
    // In the small hours, "tomorrow" is still ahead today.
    times.push(if hour < 6 { ("This morning", dates::at(today, 9)) } else { ("Tomorrow", dates::at(Day(today.0 + 1), 9)) });
    times
}

#[cfg(test)]
mod tests {
    use super::super::quick::Quick;
    use super::*;
    use crate::ui::host::{Host, Place};

    fn one(id: u32, name: &str, minutes: i64, texts: &[&str]) -> Notification {
        Notification {
            id,
            app: format!("{name}!App"),
            name: name.into(),
            time: dates::now() - minutes * 60_000,
            texts: texts.iter().map(|text| text.to_string()).collect(),
            has_logo: false,
            is_round: false,
            has_picture: false,
        }
    }

    fn host() -> Host<Quick> {
        Host::without_window(Place::Right, (364.0, 470.0), 1.5, |ui| {
            let mut quick = Quick::new(1, ui);
            ui.stop_timers();
            let long = "This goes on for a while, so that it needs more than the three lines that there are for it, because someone \
                        wrote a whole story in a message, and then some more of it, up to the very end.";
            quick.notifications.found = Some(Ok(vec![
                one(1, "Mail", 0, &["Lunch?", long]),
                one(2, "Chat", 5, &["Hi"]),
                one(3, "Mail", 90, &["Second", "Text"]),
                one(4, "Mail", 60 * 24 * 3, &["Third"]),
            ]));
            quick.notifications.is_quiet = Some(false);
            quick.notifications.is_folded = false;
            quick
        })
    }

    #[test]
    fn groups_them_by_app() {
        let mut host = host();
        host.save_picture("notifications");
        let text = host.text();
        assert!(text.contains("4 notifications") && text.contains("Now") && text.contains("5m"));
        assert!(!text.contains("Third"));
        host.click_on("1 more");
        assert!(host.text().contains("Third") && host.text().contains("Show fewer"));
    }

    #[test]
    fn clear_stays_with_its_app() {
        let mut host = host();
        host.hold(host.middle_of("Clear all from Chat"));
        // Something new puts the other app where this one was.
        if let Some(Ok(found)) = &mut host.app.notifications.found {
            found.swap(0, 1);
        }
        host.save_picture("notifications-moved");
        let mail = host.middle_of("Clear all from Mail");
        host.release(mail);
        assert_eq!(host.app.notifications.found.as_ref().unwrap().as_ref().unwrap().len(), 4);
    }

    #[test]
    fn a_finger_swipes_them_away() {
        let mut host = host();
        let left = |host: &Host<Quick>| -> Vec<u32> {
            let found = host.app.notifications.found.as_ref().unwrap().as_ref().unwrap();
            found.iter().map(|one| one.id).collect()
        };
        let (x, y) = host.middle_of("Hi");
        host.swipe(&[(x, y), (x + 20.0, y), (x + 60.0, y + 5.0)]);
        assert_eq!(left(&host), [1, 2, 3, 4], "not far enough");
        std::thread::sleep(Duration::from_millis(400));
        host.save_picture("swiped-back");
        assert_eq!(host.middle_of("Hi"), (x, y), "back in its place");
        host.swipe(&[(x, y), (x, y - 20.0), (x - 200.0, y - 20.0)]);
        assert_eq!(left(&host), [1, 2, 3, 4], "it was scrolling");
        let at = host.middle_of("Hi");
        host.swipe(&[at, (at.0 - 20.0, at.1), (at.0 - 200.0, at.1 + 20.0)]);
        assert_eq!(left(&host), [1, 3, 4]);
    }

    #[test]
    fn asks_for_how_long_to_snooze() {
        let mut host = host();
        let read = |host: &Host<Quick>, name: &str| {
            host.read_out().nodes.iter().filter(|(_, node)| node.label() == Some(name)).count()
        };
        assert_eq!((read(&host, "Snooze"), read(&host, "Dismiss")), (3, 3), "also for screen readers");
        host.click_on("Snooze");
        assert_eq!(host.app.notifications.snoozing, Some(2), "the last one on the screen");
        assert_eq!(read(&host, "10 min"), 1);
        host.save_picture("snoozing");
        assert!(host.text().contains("10 min") && host.text().contains("1 hour"));
        host.click_on("Snooze");
        assert_eq!(host.app.notifications.snoozing, None);
    }

    #[test]
    fn times_are_ahead() {
        assert!(times().iter().all(|(_, time)| *time > dates::now()));
        assert_eq!(when(dates::now() - 30_000), "Now");
    }
}
