//! The settings window: sections with rows, and a search through all of them.

mod extensions;
mod profiles;

use super::{open, set_option};
use crate::bar::change_hotkey;
use crate::settings::{self, Hotkey, Style};
use crate::ui::host::{App, Place, Ui, backdrop};
use crate::ui::*;
use crate::{autostart, canvas, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// How wide the list of sections is, and a page at most.
const SIDE: f32 = 232.0;
const WIDEST: f32 = 760.0;
const RELEASES: &str = "https://github.com/driftglass-tb/driftglass/releases";
/// The slider goes from "only a quick flick" to "opens easily"; the option is a speed.
const SPEEDS: (f32, f32) = (1000.0, 5000.0);

#[derive(Clone, Copy, PartialEq)]
enum Section {
    General,
    Docks,
    Start,
    Extensions,
    Notifications,
    Profiles,
}

const SECTIONS: [(Section, &str, char); 6] = [
    (Section::General, "General", '\u{E713}'),
    (Section::Docks, "Docks", '\u{E75B}'),
    (Section::Start, "Start menu", '\u{E8FC}'),
    (Section::Extensions, "Extensions", '\u{EA86}'),
    (Section::Notifications, "Notifications & timers", '\u{EA8F}'),
    (Section::Profiles, "Profiles & backup", '\u{E8F1}'),
];

type Did = Result<(), String>;

#[derive(Clone)]
pub enum Message {
    Section(usize),
    Search(String),
    ToSearch,
    /// Clears the search.
    Escape,
    Open(String),
    Set(&'static str, f64),
    /// Waits for a new shortcut, or stops that.
    Record(bool),
    Pressed(VIRTUAL_KEY),
    CheckUpdate,
    Checked(Result<(String, bool), String>),
    Update,
    Updated(Did),
    Extensions(extensions::Message),
    Profiles(profiles::Message),
}

/// How far looking for a new version is.
enum Update {
    /// With what to say about it.
    Idle(String),
    Checking,
    Newer(String),
    Downloading,
    Restarting,
}

/// What's set now. It can also change elsewhere: in the notifications, say.
#[derive(Clone, PartialEq)]
struct Options {
    is_full_width: bool,
    login: bool,
    fullscreen_time: bool,
    timer_sound: bool,
    start_menu: bool,
    touch_mode: bool,
    aim_speed: u32,
    dock_size: u32,
    glass_tint: u32,
    has_glass: bool,
    calendar_folded: bool,
    hotkey: Hotkey,
}

impl Options {
    fn load() -> Self {
        Self {
            is_full_width: settings::load_style() == Style::Bar,
            login: autostart::is_enabled(),
            fullscreen_time: settings::fullscreen_time(),
            timer_sound: settings::timer_sound(),
            start_menu: settings::own_start_menu(),
            touch_mode: settings::touch_mode(),
            aim_speed: settings::aim_speed(),
            dock_size: settings::dock_size(),
            glass_tint: settings::glass_tint(),
            has_glass: settings::transparency_effects(),
            calendar_folded: settings::calendar_folded(),
            hotkey: Hotkey::load(),
        }
    }
}

pub struct Settings {
    section: usize,
    query: String,
    options: Options,
    is_recording: bool,
    update: Update,
    extensions: extensions::Extensions,
    profiles: profiles::Profiles,
}

/// Something in a section.
enum Part {
    /// With more words to find it by.
    Setting(Element<Message>, &'static str),
    /// Only there when the whole section is.
    Other(Element<Message>),
}

impl Settings {
    pub fn new(ui: &mut Ui<Message>) -> Self {
        Self {
            section: 0,
            query: String::new(),
            options: Options::load(),
            is_recording: false,
            update: Update::Idle(format!("You have version {}", update::VERSION)),
            extensions: extensions::Extensions::new(ui),
            profiles: profiles::Profiles::load(),
        }
    }

    fn record(&mut self, key: VIRTUAL_KEY, ui: &mut Ui<Message>) {
        let is_down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) < 0 };
        match key {
            VK_ESCAPE => self.is_recording = false,
            VK_CONTROL | VK_MENU | VK_SHIFT | VK_LWIN | VK_RWIN | VK_LCONTROL | VK_RCONTROL | VK_LMENU | VK_RMENU
            | VK_LSHIFT | VK_RSHIFT => {}
            key => {
                let modifiers = [(VK_MENU, MOD_ALT), (VK_CONTROL, MOD_CONTROL), (VK_SHIFT, MOD_SHIFT)];
                let modifiers = modifiers.into_iter().filter(|(key, _)| is_down(*key)).map(|(_, modifier)| modifier.0).sum();
                self.is_recording = false;
                ui.check(set_hotkey(modifiers, key.0 as u32));
                self.options = Options::load();
            }
        }
    }
}

fn set_hotkey(modifiers: u32, key: u32) -> Did {
    match Hotkey::new(modifiers, key) {
        Some(hotkey) if change_hotkey(hotkey) => {
            hotkey.save();
            Ok(())
        }
        Some(hotkey) => Err(format!("{hotkey} is used by another app.")),
        None => Err("Use Ctrl or Alt with a letter, a number or F1 to F12.".into()),
    }
}

impl App for Settings {
    type Message = Message;

    fn returned(&mut self, ui: &mut Ui<Message>) {
        self.options = Options::load();
        self.extensions.look(ui); // after editing one
    }

    fn update(&mut self, message: Message, ui: &mut Ui<Message>) {
        match message {
            Message::Section(section) => {
                (self.section, self.query) = (section, String::new());
                ui.scroll_to("page", 0.0);
            }
            Message::Search(query) => {
                self.query = query;
                ui.scroll_to("page", 0.0);
            }
            Message::ToSearch => ui.focus("search"),
            Message::Escape => self.query.clear(),
            Message::Open(target) => {
                ui.check(open(&target));
            }
            Message::Set(name, value) => {
                // Shown at once, and saved after it.
                match name {
                    "aimSpeed" => self.options.aim_speed = value as u32,
                    "dockSize" => self.options.dock_size = value as u32,
                    "glassTint" => self.options.glass_tint = value as u32,
                    _ => {}
                }
                ui.check(set_option(name, value));
                self.options = Options::load();
            }
            Message::Record(is_on) => self.is_recording = is_on,
            Message::Pressed(key) => self.record(key, ui),
            Message::CheckUpdate => {
                self.update = Update::Checking;
                ui.run(|| Message::Checked(update::check()));
            }
            Message::Checked(Ok((version, true))) => self.update = Update::Newer(version),
            Message::Checked(Ok((_, false))) => {
                self.update = Update::Idle(format!("Version {} is the latest", update::VERSION));
            }
            Message::Checked(Err(error)) | Message::Updated(Err(error)) => self.update = Update::Idle(error),
            Message::Update => {
                self.update = Update::Downloading;
                ui.run(|| Message::Updated(update::install().map(|_| ())));
            }
            Message::Updated(Ok(())) => self.update = Update::Restarting, // which closes this window
            Message::Extensions(message) => self.extensions.update(message, ui),
            Message::Profiles(message) => {
                self.profiles.update(message, ui);
                self.options = Options::load();
            }
        }
    }

    fn view(&mut self, ui: &Ui<Message>) -> Element<Message> {
        let page = self.page();
        let width = (ui.size.0 - SIDE - 46.0).min(WIDEST);
        let page = column([page.width(width)]).align(Align::Center).pads([18.0, 8.0, 28.0, 32.0]).grow().scrolls("page");
        let whole = row([self.side(), page]).gap(0.0).align(Align::Stretch);
        let whole = backdrop(Place::Window, whole).keys(|key| {
            let has_control = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
            (key == VK_F && has_control).then_some(Message::ToSearch)
        });
        if self.query.is_empty() { whole } else { whole.escape(Message::Escape) }
    }
}

impl Settings {
    fn side(&self) -> Element<Message> {
        let item = |name: &str, symbol: char, message: Message, is_current: bool| {
            let mark = column([]).width(3.0).height(16.0).round(2.0);
            let mark = if is_current { mark.back(theme().accent) } else { mark };
            let item = row([mark, icon(symbol, 16.0).width(18.0), text(name).font_size(14.0).grow()]).gap(9.0);
            let item = item.pads([0.0, 8.0, 12.0, 8.0]).round(6.0).click(message).label(name);
            if is_current { item.back(canvas::grey(1.0, 0.1)) } else { item.hover(SOFT) }
        };
        let search = input(&self.query, "Search settings", Message::Search).key("search");
        let sections = SECTIONS.iter().enumerate().map(|(index, (_, name, symbol))| {
            item(name, *symbol, Message::Section(index), self.query.is_empty() && index == self.section)
        });
        column([
            search,
            column(sections.collect::<Vec<_>>()).gap(3.0),
            space(),
            item("Windows settings", '\u{E8A7}', Message::Open("windows-settings".into()), false),
        ])
        .gap(10.0)
        .width(SIDE)
        .pads([16.0, 10.0, 12.0, 14.0])
    }

    /// The chosen section, or whatever matches the search in all of them.
    fn page(&self) -> Element<Message> {
        let query = self.query.trim().to_lowercase();
        let mut shown = Vec::new();
        for (index, (section, name, _)) in SECTIONS.into_iter().enumerate() {
            if query.is_empty() && index != self.section {
                continue;
            }
            let is_whole = name.to_lowercase().contains(&query);
            let parts = self.parts(section).into_iter().filter_map(|part| match part {
                Part::Setting(element, terms) => {
                    let found = format!("{} {terms}", all_text(&element)).to_lowercase().contains(&query);
                    (is_whole || found).then_some(element)
                }
                Part::Other(element) => is_whole.then_some(element),
            });
            let parts: Vec<_> = parts.collect();
            if parts.is_empty() {
                continue;
            }
            let title = (!query.is_empty()).then(|| heading(name, 14.0).pads([0.0, 0.0, 0.0, 5.0]));
            shown.push(column(some(std::iter::once(title).chain(parts.into_iter().map(Some)))).gap(5.0));
        }
        let title = if query.is_empty() { SECTIONS[self.section].1 } else { "Search results" };
        if shown.is_empty() {
            shown.push(text("No settings match that.").font_size(14.0).dim());
        }
        column([heading(title, 26.0), column(shown).gap(26.0)]).gap(18.0)
    }

    fn parts(&self, section: Section) -> Vec<Part> {
        let options = &self.options;
        match section {
            Section::General => vec![
                switch_part("login", options.login, "Start at login", "Opens Driftglass when you sign in to Windows", "startup launch boot"),
                switch_part("touchMode", options.touch_mode, "Touch mode", "Makes the docks, panes and Start menu bigger, for fingers", "tablet touchscreen large size scale"),
                Part::Setting(self.shortcut(), "hotkey keyboard keys"),
                Part::Setting(self.updates(), "update version release upgrade"),
            ],
            Section::Docks => self.docks(),
            Section::Start => vec![switch_part(
                "startMenu",
                options.start_menu,
                "Use the Driftglass start menu",
                "Opens with the Windows key. Ctrl+Esc always opens the one in Windows",
                "search win",
            )],
            Section::Extensions => self.extensions.parts(),
            Section::Notifications => vec![
                Part::Setting(
                    switch_row(
                        !options.calendar_folded,
                        "Calendar under the notifications",
                        "Can also be folded away there",
                        Message::Set("calendarFolded", !options.calendar_folded as u8 as f64),
                    ),
                    "",
                ),
                switch_part("timerSound", options.timer_sound, "Alarm sound for timers", "Plays when a timer ends", "pomodoro quiet"),
            ],
            Section::Profiles => self.profiles.parts(),
        }
    }

    fn shortcut(&self) -> Element<Message> {
        let label = if self.is_recording { "Press keys…".into() } else { self.options.hotkey.to_string() };
        let keys = button(&label, Message::Record(!self.is_recording)).width(134.0).done(Message::Record(false));
        let keys = keys.label(format!("Shortcut: {label}"));
        let keys = if self.is_recording {
            keys.line(theme().accent).keys(|key| Some(Message::Pressed(key)))
        } else {
            keys
        };
        setting("Switch to the Windows taskbar", "This shortcut goes there and back. Click it, then press a new one", keys)
    }

    fn updates(&self) -> Element<Message> {
        let check = || button("Check for updates", Message::CheckUpdate);
        let waits = |label: &str| button(label, Message::CheckUpdate).disabled(true);
        let version = update::VERSION;
        let (note, action) = match &self.update {
            Update::Idle(note) => (note.clone(), check()),
            Update::Checking => (format!("You have version {version}"), waits("Checking…")),
            Update::Newer(new) => {
                (format!("Version {new} is available. You have {version}"), main_button("Update and restart", Message::Update))
            }
            Update::Downloading => ("Downloading. The docks close for a moment, then come back".into(), waits("Updating…")),
            Update::Restarting => ("Restarting Driftglass".into(), waits("Restarting…")),
        };
        let news = plain_button("What’s new ↗", Message::Open(RELEASES.into())).dim();
        setting("Updates", &note, row([news, action]))
    }

    fn docks(&self) -> Vec<Part> {
        let options = &self.options;
        let size = row([
            slider((70.0, 130.0), options.dock_size as f32, "Dock size", |value| Message::Set("dockSize", value.round() as f64)).ignores_wheel(),
            text(format!("{}%", options.dock_size)).width(40.0).text_align(Align::End),
        ]);
        let size = setting("Dock size", "100% suits the screen: docks are already smaller on small ones", size.width(260.0));
        let tint = row([
            slider((20.0, 95.0), options.glass_tint as f32, "Glass darkness", |value| Message::Set("glassTint", value as f64)).ignores_wheel(),
            text(format!("{}%", options.glass_tint)).width(34.0).text_align(Align::End),
        ]);
        let no_glass = if options.has_glass { "" } else { "Turn on Transparency effects in Windows to use this" };
        let ease = (100.0 * (SPEEDS.1 - options.aim_speed as f32) / (SPEEDS.1 - SPEEDS.0)).round();
        let set_ease = |value: f32| Message::Set("aimSpeed", (SPEEDS.1 - value / 100.0 * (SPEEDS.1 - SPEEDS.0)).round() as f64);
        let ease = row([
            text("Quick flick").font_size(12.0).dim(),
            slider((0.0, 100.0), ease, "How easily the docks open", set_ease).ignores_wheel(),
            text("Easily").font_size(12.0).dim(),
        ]);
        let is_dock = !options.is_full_width;
        let time = switch_row(
            options.fullscreen_time,
            "Time over fullscreen apps",
            "Turn this off if it’s in the way of games",
            Message::Set("fullscreenTime", !options.fullscreen_time as u8 as f64),
        );
        let opening = setting("Opening over a maximized app", "How fast the mouse has to head for the middle dock", ease.width(260.0));
        vec![
            Part::Setting(self.layouts(), "layout style taskbar"),
            Part::Setting(size.disabled(!is_dock), "scale big small height taskbar icons"),
            Part::Setting(setting("Glass darkness", no_glass, tint.width(260.0)).disabled(!options.has_glass), "appearance transparency tint colour opacity"),
            Part::Setting(opening.disabled(!is_dock), "speed mouse sensitivity"),
            Part::Setting(time.disabled(!is_dock), "clock video"),
        ]
    }

    fn layouts(&self) -> Element<Message> {
        let choice = |is_full: bool, name: &str, about: &str| {
            let is_chosen = self.options.is_full_width == is_full;
            let color = if is_chosen { theme().accent } else { TEXT };
            let screen = drawing(move |painter, area| draw_screen(painter, area, is_full));
            let line = if is_chosen { theme().accent } else { theme().line };
            let choice = column([
                screen.height(112.0).round(8.0).line(line),
                column([text(name).font_size(14.0).bold().color(color), note(about)]).gap(1.0),
            ]);
            choice.click(Message::Set("fullWidth", is_full as u8 as f64)).round(8.0).role(Role::Radio(is_chosen)).label(name).tip(about)
        };
        let choices = [
            choice(false, "Floating docks", "Tuck away when an app is maximized"),
            choice(true, "Full-width bar", "Always visible, and maximized apps make room"),
        ];
        boxed(vec![grid(2, choices).gap(12.0)])
    }
}

/// A small screen with the docks or the bar at its bottom.
fn draw_screen(painter: &paint::Painter, area: Area, is_full: bool) {
    let accent = theme().accent;
    let dark = rgb(0x14, 0x16, 0x1C);
    let mixed = |one: f32, other: f32| one * 0.38 + other * 0.62;
    let light = Color { r: mixed(accent.r, dark.r), g: mixed(accent.g, dark.g), b: mixed(accent.b, dark.b), a: 1.0 };
    painter.blend(area, 8.0, light, dark);
    let width = area.right - area.left;
    let glass = canvas::grey(1.0, 0.3);
    if is_full {
        painter.target.fill(canvas::rect(area.left + 1.0, area.bottom - 15.0, area.right - 1.0, area.bottom - 2.0), 3.0, &glass);
    } else {
        for (left, right) in [(7.0, 7.0 + width * 0.17), (width * 0.33, width * 0.67), (width * 0.83 - 7.0, width - 7.0)] {
            let dock = canvas::rect(area.left + left, area.bottom - 20.0, area.left + right, area.bottom - 7.0);
            painter.target.fill(dock, 5.0, &glass);
        }
    }
}

// ---------------------------------------------------------------- rows

/// Everything that can be read in it.
fn all_text(element: &Element<Message>) -> String {
    match &element.kind {
        Kind::Text { text, .. } => format!("{text} "),
        _ => element.children().iter().map(all_text).collect(),
    }
}

fn boxed(children: Vec<Element<Message>>) -> Element<Message> {
    let theme = theme();
    column(children).gap(10.0).back(theme.card).line(theme.line).round(8.0).pad(16.0, 13.0)
}

/// What it's called, with a note under it if that says something.
fn named(title: &str, about: &str) -> Element<Message> {
    column(some([Some(words(title).font_size(14.0)), (!about.is_empty()).then(|| note(about))])).gap(2.0).grow()
}

fn setting(title: &str, about: &str, control: Element<Message>) -> Element<Message> {
    boxed(vec![row([named(title, about), control]).gap(14.0).at_least(32.0)])
}

/// All of it switches.
fn switch_row(is_on: bool, title: &str, about: &str, message: Message) -> Element<Message> {
    let row = row([named(title, about), switch(is_on)]).gap(14.0).at_least(32.0);
    boxed(vec![row]).click(message).role(Role::Switch(is_on)).label(title).about(about)
}

fn switch_part(name: &'static str, is_on: bool, title: &str, about: &str, terms: &'static str) -> Part {
    Part::Setting(switch_row(is_on, title, about, Message::Set(name, !is_on as u8 as f64)), terms)
}

/// A line to type a name in, with a button.
fn name_row(
    (title, about): (&str, &str),
    (key, value): (&str, &str),
    action: &str,
    change: impl Fn(String) -> Message + 'static,
    go: Message,
) -> Element<Message> {
    let line = row([
        input(value, "Name", change).key(key).label(format!("{title}: name")).longest(40).enter(go.clone()).grow(),
        button(action, go),
    ]);
    setting(title, about, line.width(260.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::host::Host;

    fn host() -> Host<Settings> {
        Host::without_window(Place::Window, (964.0, 680.0), 1.5, Settings::new)
    }

    #[test]
    fn finds_settings() {
        let mut host = host();
        host.save_picture("settings");
        assert!(host.text().contains("Start at login") && !host.text().contains("Glass darkness"));
        host.click_on("Search settings");
        host.write("speed");
        host.save_picture("settings-search");
        assert!(host.text().contains("Opening over a maximized app") && !host.text().contains("Start at login"));
        host.write("xyz");
        assert!(host.text().contains("No settings match that."));
        host.press(VK_ESCAPE);
        assert!(host.app.query.is_empty() && host.text().contains("Start at login"));
        host.click_on("Docks");
        host.save_picture("settings-docks");
        assert!(host.text().contains("Glass darkness"));
    }

    #[test]
    fn records_a_shortcut_until_escape() {
        let mut host = host();
        let name = format!("Shortcut: {}", Hotkey::load());
        host.click_on(&name);
        assert!(host.app.is_recording);
        host.press(VK_SHIFT);
        assert!(host.app.is_recording);
        host.press(VK_ESCAPE);
        assert!(!host.app.is_recording);
        host.click_on(&name);
        host.click_on("Search settings");
        assert!(!host.app.is_recording, "it's over when something else is used");
    }

    #[test]
    fn shows_what_a_widget_asks_for() {
        use crate::cards::value::Value;
        let mut host = host();
        host.click_on("Extensions");
        let offer = r#"{"key":"github/1/x","title":"Clock","version":"1.0","description":"The time","state":"new",
            "publisher":{"name":"Someone"},"source":{"repository":"a/b","commit":"c","folder":"widgets/clock"}}"#;
        let question = r#"{"package":"p","lines":[{"what":"Sees the time","detail":"Every second","isNew":true}],"note":""}"#;
        let (offer, question) = (Value::parse(offer).unwrap(), Value::parse(question).unwrap());
        host.app.extensions.show_for_test(offer, question);
        host.save_picture("settings-extensions");
        assert!(host.text().contains("• Sees the time (new)") && host.text().contains("Every second"));
        host.click_on("Profiles & backup");
        host.save_picture("settings-profiles");
        assert!(host.text().contains("Save as a profile"));
    }
}
