//! The widgets panel: a grid of them that can be arranged, the forecast, and adding more.

mod forecast;
mod form;
mod grid;
mod ready_made;
mod saved;
mod timer;

use super::dates::{self, CLOCK};
use super::{files, open};
use crate::cards::script::installed;
use crate::cards::value::Value;
use crate::start::extensions;
use crate::ui::host::{App, Place, Ui, backdrop};
use crate::ui::*;
use crate::widgets::{Widgets, disks};
use crate::{cards, http, weather};
use form::{Dialog, FormMessage};
use forecast::Weather;
use grid::{Glide, ROW, extent, places};
use ready_made::{HISTORY, app_button, elapsed, zones_of};
use saved::{Custom, Size, State, Widget, set};
use std::collections::HashMap;
use std::time::Duration;
use timer::{Part, TimerMessage, Typing};
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SDECIMAL, LOCALE_STHOUSAND};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
use windows::core::{BOOL, PCWSTR};

/// Left and right of what's in the panel.
const SIDE: f32 = 20.0;
/// How close to the edge something has to be held to scroll, and how far that goes at a time.
const EDGE: f32 = 40.0;
const EDGE_STEP: f32 = 9.0;
/// So that not every letter is saved by itself.
const SAVE_DELAY: Duration = Duration::from_millis(300);
/// After that didn't work.
const SAVE_AGAIN: Duration = Duration::from_secs(10);

/// A widget that's being moved, or resized by its corner.
struct Lifted {
    id: String,
    is_resizing: bool,
    /// Where in it the mouse is.
    grip: (f32, f32),
    mouse: (f32, f32),
    /// Its left and top in the grid while it's moved.
    at: (f32, f32),
    /// How it was, for when it's cancelled.
    before: Vec<Widget>,
}

#[derive(Clone)]
pub enum Message {
    Show(usize),
    Close,
    Open(String),
    Save,
    /// Something moves that isn't the mouse.
    Frame,
    Second,
    Tick500,
    Tick100,
    Clocks,
    GetForecast,
    Forecast(Result<Value, String>),
    GetValue(String),
    /// With the address and path that it's from.
    Value(String, (String, String), Result<(String, String), String>),
    // Of the ready-made ones, by their id.
    Note(String, String),
    Draft(String, String),
    AddTask(String),
    Tick(String, usize),
    RemoveTask(String, usize),
    Month(String, i64),
    FindZone(String),
    ZoneSearch(String, String),
    AddZone(String, String),
    RemoveZone(String, usize),
    /// Starts or stops it, or goes back to zero.
    Stopwatch(String, bool),
    Timer(String, TimerMessage),
    // Arranging.
    Arrange(bool),
    Move(String, Drag),
    Resize(String, Drag),
    NextSize(String),
    Remove(String),
    Restore(usize, Box<Widget>),
    Nudge(String, i32),
    // Adding.
    Gallery,
    CloseDialog,
    Installed(Vec<(String, String, String)>),
    Add(String, Size),
    OpenCard(String),
    NewForm,
    Edit(String),
    Delete(String),
    Export(String),
    Exported(Option<Result<(), String>>),
    Import,
    Imported(Option<Result<String, String>>),
    Form(FormMessage),
}

pub struct Panel {
    is_forecast: bool,
    is_arranging: bool,
    state: State,
    is_unsaved: bool,
    dialog: Option<Dialog>,
    lifted: Option<Lifted>,
    glide: Glide,
    is_calm: bool,
    weather: Weather,
    /// What's known about the PC, and what it was before.
    stats: Widgets,
    cpu: Vec<f32>,
    memory: Vec<f32>,
    memory_text: String,
    disks: Vec<(String, u64, u64)>,
    /// Those that are open, by widget.
    timers: Vec<(String, crate::timer::State)>,
    parts: Vec<(String, Part)>,
    typing: Typing,
    drafts: HashMap<String, String>,
    months: Vec<(String, i64)>,
    /// A value and its time, or what's wrong.
    values: HashMap<String, Result<(String, String), String>>,
    zones: Vec<String>,
    /// Cards of extensions and widgets with a script: how to open each, its name and what it does.
    installed: Vec<(String, String, String)>,
}

impl Panel {
    pub fn new(view: usize, ui: &mut Ui<Message>) -> Self {
        let mut panel = Self {
            is_forecast: view == 1,
            is_arranging: false,
            state: State::load(),
            is_unsaved: false,
            dialog: None,
            lifted: None,
            glide: Glide::default(),
            is_calm: is_calm(),
            weather: Weather::Loading,
            stats: Widgets::new(),
            cpu: Vec::new(),
            memory: Vec::new(),
            memory_text: String::new(),
            disks: Vec::new(),
            timers: Vec::new(),
            parts: Vec::new(),
            typing: None,
            drafts: HashMap::new(),
            months: Vec::new(),
            values: HashMap::new(),
            zones: Vec::new(),
            installed: Vec::new(),
        };
        panel.start(ui);
        panel
    }

    fn has(&self, kind: &str) -> bool {
        !self.is_forecast && self.state.widgets.iter().any(|widget| widget.kind == kind)
    }

    /// Keeps what's shown up to date, and nothing else.
    fn start(&mut self, ui: &mut Ui<Message>) {
        ui.stop_timers();
        if self.is_unsaved {
            ui.after(SAVE_DELAY, Message::Save);
        }
        let mut every = |ms: u64, message| ui.every(Duration::from_millis(ms), message);
        if self.is_forecast || self.has("weather") {
            every(15 * 60_000, Message::GetForecast);
        }
        if self.has("system") {
            every(1000, Message::Second);
        }
        if self.has("timer") {
            every(500, Message::Tick500);
        }
        if self.has("stopwatch") {
            every(100, Message::Tick100);
        }
        // Also so that "today" moves on at midnight.
        every(5000, Message::Clocks);
        let values = self.state.widgets.iter().filter(|_| !self.is_forecast).filter_map(|widget| {
            let custom = self.state.custom_of(widget).filter(|custom| custom.kind == "value")?;
            let minutes = custom.get("minutes").parse::<u64>().ok().filter(|minutes| *minutes > 0).unwrap_or(15);
            Some((widget.id.clone(), minutes.min(60 * 24)))
        });
        for (id, minutes) in values.collect::<Vec<_>>() {
            every(minutes * 60_000, Message::GetValue(id));
        }
    }

    fn enter(&mut self, is_forecast: bool, ui: &mut Ui<Message>) {
        self.put_back();
        (self.is_forecast, self.is_arranging) = (is_forecast, false);
        ui.scroll_to("page", 0.0);
        self.start(ui);
    }

    fn changed(&mut self, ui: &mut Ui<Message>) {
        if !self.is_unsaved {
            self.is_unsaved = true;
            ui.after(SAVE_DELAY, Message::Save);
        }
    }

    fn save(&mut self, ui: Option<&mut Ui<Message>>) {
        if !self.is_unsaved {
            return;
        }
        self.is_unsaved = self.state.save().is_err();
        if self.is_unsaved && let Some(ui) = ui {
            ui.toast("Your changes could not be saved.");
            ui.after(SAVE_AGAIN, Message::Save);
        }
    }

    fn widget(&mut self, id: &str) -> Option<&mut Widget> {
        self.state.widgets.iter_mut().find(|widget| widget.id == id)
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.state.widgets.iter().position(|widget| widget.id == id)
    }

    fn name_of(&self, widget: &Widget) -> String {
        let ready = ready_made::find(&widget.kind).map(|kind| kind.name.to_string());
        self.state.custom_of(widget).map(|custom| custom.name.clone()).or(ready).unwrap_or("Missing widget".into())
    }

    fn draft_of(&self, id: &str) -> &str {
        self.drafts.get(id).map_or("", String::as_str)
    }

    fn custom(&self, id: &str) -> Option<&Custom> {
        self.state.custom.iter().find(|custom| custom.id == id)
    }

    fn add(&mut self, kind: &str, size: Size, ui: &mut Ui<Message>) {
        self.put_back();
        self.state.widgets.push(Widget::new(kind, size));
        self.close_dialog(ui);
        self.changed(ui);
        self.enter(false, ui);
        ui.scroll_to("page", f32::MAX);
    }

    /// Changes a list in the data of a widget.
    fn change_list(&mut self, id: &str, name: &str, now: Vec<Value>, change: impl FnOnce(&mut Vec<Value>), ui: &mut Ui<Message>) {
        let Some(widget) = self.widget(id) else { return };
        let mut list = now;
        change(&mut list);
        set(&mut widget.data, name, Value::List(list));
        self.changed(ui);
    }

    fn tasks(&self, id: &str) -> Vec<Value> {
        self.index_of(id).map(|index| self.state.widgets[index].data.get("items").list().to_vec()).unwrap_or_default()
    }

    fn zones_at(&self, id: &str) -> Vec<Value> {
        let zones = self.index_of(id).map(|index| zones_of(&self.state.widgets[index])).unwrap_or_default();
        zones.into_iter().map(Value::Text).collect()
    }
}

/// Whether Windows is set to not move things around.
fn is_calm() -> bool {
    let mut moves = BOOL(1);
    let into = Some((&raw mut moves).cast());
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, into, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    !moves.as_bool()
}

/// One figure from the JSON of an address, and when that was.
fn get_value(address: &str, path: &str) -> Result<(String, String), String> {
    let json = http::get_url(address).map_err(|error| error.message())?;
    let json = Value::parse(&json).ok_or("That address didn’t return JSON.")?;
    Ok((value_at(&json, path)?, dates::format(CLOCK, dates::now(), None)))
}

fn value_at(json: &Value, path: &str) -> Result<String, String> {
    let parts = path.split(['.', '[', ']']).filter(|part| !part.is_empty());
    let mut count = None;
    let found = parts.fold(json, |value, part| match value {
        Value::List(items) => {
            count = (part == "length").then_some(items.len());
            part.parse::<usize>().ok().and_then(|index| items.get(index)).unwrap_or(&Value::Null)
        }
        value => {
            count = None;
            value.get(part)
        }
    });
    let count = count.map(|count| Value::Number(count as f64));
    let found = count.as_ref().unwrap_or(found);
    match found {
        Value::Null | Value::List(_) | Value::Object(_) => Err("There’s no single value at that place.".into()),
        Value::Number(number) => Ok(number_text(*number, &separator(LOCALE_STHOUSAND), &separator(LOCALE_SDECIMAL))),
        value => Ok(value.show()),
    }
}

fn separator(which: u32) -> String {
    let mut text = [0u16; 8];
    let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), which, Some(&mut text)) }.max(1) as usize;
    String::from_utf16_lossy(&text[..length - 1])
}

/// With at most four decimals.
fn number_text(number: f64, thousands: &str, decimal: &str) -> String {
    let text = format!("{:.4}", number.abs());
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped += thousands;
        }
        grouped.push(digit);
    }
    let part = part.trim_end_matches('0');
    let sign = if number < 0.0 && (grouped != "0" || !part.is_empty()) { "-" } else { "" };
    let part = if part.is_empty() { String::new() } else { format!("{decimal}{part}") };
    format!("{sign}{grouped}{part}")
}

/// What extensions and widgets with a script there are to open.
fn find_installed() -> Vec<(String, String, String)> {
    let own = installed::list().into_iter().filter(|one| one.get("error").text().is_empty()).map(|one| {
        let is_reviewed = one.get("level").text() != "signed";
        let about = if is_reviewed { one.get("description").text().into() } else { format!("By {}, not reviewed", one.get("publisher").text()) };
        (format!("{}{}", cards::WIDGET, one.get("name").text()), one.get("title").text().into(), about)
    });
    let enabled = extensions::all().into_iter().filter(|extension| extension.enabled);
    let others = enabled.flat_map(|extension| {
        let (id, name) = (extension.id, extension.name);
        extension.widgets.into_iter().map(move |widget| {
            let about = if widget.detail.is_empty() { &name } else { &widget.detail };
            (format!("{}{id}/{}", cards::EXTENSION, widget.id), widget.title, format!("Full access to your PC. {about}"))
        })
    });
    own.chain(others).collect()
}

impl App for Panel {
    type Message = Message;

    fn show(&mut self, view: usize, ui: &mut Ui<Message>) -> bool {
        if self.is_forecast == (view == 1) {
            return false;
        }
        if self.dialog.is_none() {
            self.enter(view == 1, ui);
        }
        true
    }

    fn closing(&mut self) {
        self.put_back();
        self.save(None);
    }

    fn update(&mut self, message: Message, ui: &mut Ui<Message>) {
        match message {
            Message::Show(view) => self.enter(view == 1, ui),
            Message::Close => ui.close(),
            Message::Open(target) => {
                ui.check(open(&target));
            }
            // Not while something is held, because that can still be cancelled.
            Message::Save if self.lifted.is_some() => ui.after(SAVE_DELAY, Message::Save),
            Message::Save => self.save(Some(ui)),
            Message::Tick100 | Message::Clocks => {}
            Message::Frame => self.keep_scrolling(ui),
            Message::Second => {
                self.stats.refresh();
                for (history, now) in [(&mut self.cpu, self.stats.cpu), (&mut self.memory, self.stats.memory)] {
                    history.push(now);
                    if history.len() > HISTORY {
                        history.remove(0);
                    }
                }
                self.memory_text.clone_from(&self.stats.memory_text);
                self.disks = disks();
            }
            Message::Tick500 => {
                let timers = self.state.widgets.iter().filter(|widget| widget.kind == "timer");
                self.timers = timers.filter_map(|widget| Some((widget.id.clone(), crate::timer::state(&widget.id)?))).collect();
            }
            Message::GetForecast => {
                if matches!(self.weather, Weather::Failed(_)) {
                    self.weather = Weather::Loading;
                }
                ui.run_last("forecast", || {
                    let read = |json: String| Value::parse(&json).ok_or_else(String::new);
                    Message::Forecast(weather::forecast().and_then(read))
                });
            }
            Message::Forecast(Ok(forecast)) => self.weather = Weather::Known(forecast),
            // An old one is better than none.
            Message::Forecast(Err(error)) => {
                if !matches!(self.weather, Weather::Known(_)) {
                    self.weather = Weather::Failed(error);
                }
            }
            Message::GetValue(id) => {
                let custom = self.index_of(&id).and_then(|index| self.state.custom_of(&self.state.widgets[index]));
                if let Some(custom) = custom {
                    let from = (custom.get("url").to_string(), custom.get("path").to_string());
                    ui.run(move || {
                        let value = get_value(&from.0, &from.1);
                        Message::Value(id, from, value)
                    });
                }
            }
            Message::Value(id, from, value) => {
                // It can have been changed since it was asked for.
                let custom = self.index_of(&id).and_then(|index| self.state.custom_of(&self.state.widgets[index]));
                if custom.is_some_and(|custom| (custom.get("url"), custom.get("path")) == (from.0.as_str(), from.1.as_str())) {
                    self.values.insert(id, value);
                }
            }
            Message::Note(id, text) => {
                if let Some(widget) = self.widget(&id) {
                    set(&mut widget.data, "text", Value::Text(text));
                    self.changed(ui);
                }
            }
            Message::Draft(id, text) => {
                self.drafts.insert(id, text);
            }
            Message::AddTask(id) => {
                let text = self.drafts.remove(&id).unwrap_or_default().trim().to_string();
                if !text.is_empty() {
                    let task = Value::object([("text", Value::Text(text)), ("done", Value::Bool(false))]);
                    self.change_list(&id, "items", self.tasks(&id), |tasks| tasks.push(task), ui);
                    ui.scroll_to(&format!("tasks {id}"), f32::MAX);
                }
            }
            Message::Tick(id, index) => {
                let tick = |tasks: &mut Vec<Value>| {
                    if let Some(task) = tasks.get_mut(index) {
                        let is_done = task.get("done").is_true();
                        set(task, "done", Value::Bool(!is_done));
                    }
                };
                self.change_list(&id, "items", self.tasks(&id), tick, ui);
            }
            Message::RemoveTask(id, index) => {
                let remove = |tasks: &mut Vec<Value>| drop((index < tasks.len()).then(|| tasks.remove(index)));
                self.change_list(&id, "items", self.tasks(&id), remove, ui);
            }
            Message::Month(id, month) => {
                self.months.retain(|(other, _)| *other != id);
                self.months.push((id, month));
            }
            Message::FindZone(id) => {
                if self.zones.is_empty() {
                    self.zones = dates::zones();
                }
                self.open_dialog(Dialog::Zones(id, String::new()), ui);
                ui.focus("zone");
            }
            Message::ZoneSearch(id, text) => {
                self.dialog = Some(Dialog::Zones(id, text));
                ui.scroll_to("found zones", 0.0);
            }
            Message::AddZone(id, zone) => {
                self.change_list(&id, "zones", self.zones_at(&id), |zones| zones.push(Value::Text(zone)), ui);
                self.close_dialog(ui);
            }
            Message::RemoveZone(id, index) => {
                let remove = |zones: &mut Vec<Value>| drop((index < zones.len()).then(|| zones.remove(index)));
                self.change_list(&id, "zones", self.zones_at(&id), remove, ui);
            }
            Message::Stopwatch(id, is_reset) => {
                let now = dates::now();
                if let Some(widget) = self.widget(&id) {
                    let is_running = widget.number("since") > 0.0;
                    let (before, since) = match (is_reset, is_running) {
                        (true, _) => (0, 0),
                        (false, true) => (elapsed(widget, now), 0),
                        (false, false) => (widget.number("before") as i64, now),
                    };
                    set(&mut widget.data, "before", Value::Number(before as f64));
                    set(&mut widget.data, "since", Value::Number(since as f64));
                    self.changed(ui);
                }
            }
            Message::Timer(id, message) => self.update_timer(id, message, ui),
            Message::Arrange(is_on) => {
                self.put_back();
                self.is_arranging = is_on;
            }
            Message::Move(id, drag) => self.dragged(id, drag, false, ui),
            Message::Resize(id, drag) => self.dragged(id, drag, true, ui),
            Message::NextSize(id) => {
                if let Some(widget) = self.widget(&id) {
                    widget.size = match widget.size {
                        Size::Small => Size::Wide,
                        Size::Wide => Size::Large,
                        Size::Large => Size::Small,
                    };
                    self.changed(ui);
                }
            }
            Message::Remove(id) => {
                if let Some(index) = self.index_of(&id) {
                    let widget = self.state.widgets.remove(index);
                    let says = format!("{} removed.", self.name_of(&widget));
                    ui.toast_with(says, "Undo", Message::Restore(index, Box::new(widget)));
                    self.is_arranging &= !self.state.widgets.is_empty();
                    self.changed(ui);
                    self.start(ui);
                }
            }
            Message::Restore(index, widget) => {
                ui.hide_toast();
                self.state.widgets.insert(index.min(self.state.widgets.len()), *widget);
                self.changed(ui);
                self.start(ui);
            }
            Message::Nudge(id, by) => {
                let Some(from) = self.index_of(&id) else { return };
                let to = from as i32 + by;
                if (0..self.state.widgets.len() as i32).contains(&to) {
                    let widget = self.state.widgets.remove(from);
                    self.state.widgets.insert(to as usize, widget);
                    self.changed(ui);
                }
            }
            Message::Gallery => {
                self.open_dialog(Dialog::Gallery { sure: None }, ui);
                ui.run(|| Message::Installed(find_installed()));
            }
            Message::CloseDialog => self.close_dialog(ui),
            Message::Installed(installed) => self.installed = installed,
            Message::Add(kind, size) => self.add(&kind, size, ui),
            Message::OpenCard(card) => {
                if ui.check(cards::open(&card)).is_some() {
                    ui.close();
                }
            }
            Message::NewForm => self.open_form(None, ui),
            Message::Edit(id) => {
                let custom = self.custom(&id).cloned();
                self.open_form(custom, ui);
            }
            Message::Delete(id) => {
                let Some(Dialog::Gallery { sure }) = &mut self.dialog else { return };
                if sure.as_ref() != Some(&id) {
                    *sure = Some(id);
                    return;
                }
                *sure = None;
                self.state.custom.retain(|custom| custom.id != id);
                self.state.widgets.retain(|widget| widget.kind.strip_prefix("custom:") != Some(&id));
                self.changed(ui);
                self.start(ui);
            }
            Message::Export(id) => {
                if let Some(custom) = self.custom(&id) {
                    let (name, text) = form::write_file(custom);
                    let owner = ui.hwnd.0 as isize;
                    ui.set_busy(true);
                    ui.run(move || Message::Exported(files::save(owner, &name, &text)));
                }
            }
            Message::Exported(done) => {
                ui.set_busy(self.dialog.is_some());
                if done.is_some_and(|done| ui.check(done).is_some()) {
                    ui.toast("Saved.");
                }
            }
            Message::Import => {
                let owner = ui.hwnd.0 as isize;
                ui.run(move || Message::Imported(files::open(owner)));
            }
            Message::Imported(text) => {
                if let Some(text) = text {
                    self.import(text, ui);
                }
            }
            Message::Form(message) => self.update_form(message, ui),
        }
    }

    fn view(&mut self, ui: &Ui<Message>) -> Element<Message> {
        let page = if self.is_forecast {
            forecast::full(&self.weather)
        } else if self.state.widgets.is_empty() {
            let add = main_button("Add a widget", Message::Gallery);
            column([text("No widgets yet.").dim(), add]).align(Align::Center).pads([0.0, 200.0, 0.0, 0.0])
        } else {
            self.grid(ui)
        };
        let page = column([page]).pads([SIDE, 4.0, SIDE, 20.0]).grow().scrolls("page");
        let whole = backdrop(Place::Left, column([self.bar(), page]).gap(0.0));
        let whole = whole.escape(if self.is_arranging { Message::Arrange(false) } else { Message::Close });
        stack(some([Some(whole), self.dialog(ui)]))
    }
}

// ---------------------------------------------------------------- arranging

impl Panel {
    fn bar(&self) -> Element<Message> {
        let title = |title: &str| heading(title, 18.0);
        let close = plain_button("✕", Message::Close).label("Close").tip("Close");
        let bar = if self.is_forecast {
            vec![title("Weather"), space(), button("All widgets", Message::Show(0)), close]
        } else if self.is_arranging {
            let how = text("Drag to move. Pull a corner to resize.").dim().grow();
            vec![title("Arrange"), how, main_button("Done", Message::Arrange(false)), close]
        } else {
            let arrange = (!self.state.widgets.is_empty()).then(|| button("Arrange", Message::Arrange(true)));
            let add = main_button("Add widget", Message::Gallery);
            some([Some(title("Widgets")), Some(space()), arrange, Some(add), Some(close)])
        };
        row(bar).pads([SIDE, 14.0, SIDE, 10.0]).height(TOP - 4.0)
    }

    fn sizes(&self) -> Vec<Size> {
        self.state.widgets.iter().map(|widget| widget.size).collect()
    }

    fn grid(&mut self, ui: &Ui<Message>) -> Element<Message> {
        let width = ui.size.0 - 2.0 * SIDE;
        let mut sizes = self.sizes();
        if self.is_arranging {
            sizes.push(Size::Small); // for adding one more
        }
        let all = places(&sizes, width);
        let (shown, is_moving) = self.glide.step(&self.state.widgets, &all, ui.now, self.is_calm);
        if is_moving {
            ui.keeps_moving();
        }
        let lifted = self.lifted.as_ref().filter(|lifted| !lifted.is_resizing);
        let mut cards = Vec::new();
        let mut front = Vec::new();
        for ((widget, area), place) in self.state.widgets.iter().zip(&shown).zip(&all) {
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            let card = self.card(widget).key(&format!("card {}", widget.id)).width(width).height(height);
            match lifted.filter(|lifted| lifted.id == widget.id) {
                Some(lifted) => {
                    let slot = drawing(|painter, area| painter.dashes(area, 12.0, with_alpha(theme().accent, 0.7)));
                    let slot = slot.width(place.right - place.left).height(place.bottom - place.top);
                    front.push(slot.at(place.left, place.top));
                    front.push(card.back(rgb(0x2B, 0x2B, 0x2B)).at(lifted.at.0, lifted.at.1));
                }
                None => cards.push(card.at(area.left, area.top)),
            }
        }
        if let Some(place) = self.is_arranging.then(|| all.last()).flatten() {
            let dashes = drawing(|painter, area| painter.dashes(area, 12.0, crate::canvas::grey(1.0, 0.3)));
            let middle = |element: Element<Message>| element.text_align(Align::Center);
            let label = column([middle(text("+").font_size(28.0).weight(300)), middle(text("Add widget"))]).gap(2.0);
            let more = stack([dashes, label.justify(Justify::Center)]).round(12.0).hover(SOFT).click(Message::Gallery);
            cards.push(more.label("Add widget").width(place.right - place.left).height(ROW).at(place.left, place.top));
        }
        cards.extend(front);
        let bottom = all.iter().map(|area| area.bottom).fold(0.0, f32::max);
        stack(cards).height(bottom)
    }

    fn card(&self, widget: &Widget) -> Element<Message> {
        let content = column([self.head(widget), self.body(widget).grow()]).gap(7.0).pad(13.0, 11.0);
        let cover = self.is_arranging.then(|| self.cover(widget));
        let theme = theme();
        stack(some([Some(content.inert(self.is_arranging)), cover])).back(theme.card).line(theme.line).round(12.0)
    }

    /// What lies over a widget while arranging.
    fn cover(&self, widget: &Widget) -> Element<Message> {
        let id = &widget.id;
        let lifted = self.lifted.as_ref().filter(|lifted| lifted.id == *id);
        let is_resizing = lifted.is_some_and(|lifted| lifted.is_resizing);
        let accent = theme().accent;
        let (moved, pulled, key) = (id.clone(), id.clone(), id.clone());
        let remove = plain_button("✕", Message::Remove(id.clone())).pad(0.0, 0.0).size(26.0).round(13.0).quiet();
        let remove = remove.back(rgb(0x33, 0x33, 0x33)).line(crate::canvas::grey(1.0, 0.25)).hover(rgb(0xC4, 0x41, 0x2F));
        let corner = drawing(move |painter, area| {
            // A quarter of a circle in the corner of the widget.
            let (x, y) = (area.right - 8.0, area.bottom - 8.0);
            for index in 0..=8 {
                let angle = index as f32 / 8.0 * std::f32::consts::FRAC_PI_2;
                let (x, y) = (x - 11.0 + 11.0 * angle.cos(), y - 11.0 + 11.0 * angle.sin());
                painter.target.fill(crate::canvas::rect(x - 1.5, y - 1.5, x + 1.5, y + 1.5), 1.5, &crate::canvas::grey(1.0, 0.8));
            }
        });
        let corner = corner.size(38.0).drag(move |drag| Message::Resize(pulled.clone(), drag)).click(Message::NextSize(id.clone()));
        let corner = corner.quiet().label("Change its size").tip("Drag to resize");
        let size = is_resizing.then(|| {
            let label = text(widget.size.name()).pad(12.0, 5.0).round(14.0).back(rgb(0x22, 0x22, 0x22));
            column([label]).align(Align::Center).justify(Justify::Center)
        });
        let buttons = column([
            row([space(), remove.label("Remove").tip("Remove")]).pads([0.0, 7.0, 7.0, 0.0]),
            space(),
            row([space(), corner]),
        ]);
        let (back, line) = if is_resizing { (with_alpha(accent, 0.15), accent) } else { (crate::canvas::grey(0.0, 0.25), crate::canvas::grey(1.0, 0.3)) };
        stack(some([size, Some(buttons.gap(0.0))]))
            .back(back)
            .hover(if is_resizing { back } else { crate::canvas::grey(1.0, 0.08) })
            .line(line)
            .round(12.0)
            .key(&format!("cover {id}"))
            .role(Role::Group)
            .label(format!("{}. Arrow keys move it, Enter changes its size, Delete removes it.", self.name_of(widget)))
            .drag(move |drag| Message::Move(moved.clone(), drag))
            .keys(move |pressed| {
                let id = key.clone();
                match pressed {
                    VK_LEFT | VK_UP => Some(Message::Nudge(id, -1)),
                    VK_RIGHT | VK_DOWN => Some(Message::Nudge(id, 1)),
                    VK_RETURN => Some(Message::NextSize(id)),
                    VK_DELETE => Some(Message::Remove(id)),
                    _ => None,
                }
            })
    }

    /// Where a place in the window is in the grid.
    fn in_grid(at: (f32, f32), ui: &Ui<Message>) -> (f32, f32) {
        (at.0 - SIDE, at.1 - TOP + ui.offset("page").0)
    }

    fn dragged(&mut self, id: String, drag: Drag, is_resizing: bool, ui: &mut Ui<Message>) {
        match drag.phase {
            Phase::Start => {
                let Some(index) = self.index_of(&id) else { return };
                let width = ui.size.0 - 2.0 * SIDE;
                let place = places(&self.sizes(), width)[index];
                let from = Self::in_grid(drag.from, ui);
                let before = self.state.widgets.clone();
                let (grip, at) = ((from.0 - place.left, from.1 - place.top), (place.left, place.top));
                self.lifted = Some(Lifted { id, is_resizing, grip, mouse: drag.at, at, before });
                self.follow(ui);
            }
            Phase::Move => {
                let Some(lifted) = &mut self.lifted else { return };
                let was_near = Self::edge(lifted.mouse, ui) != 0.0;
                lifted.mouse = drag.at;
                self.follow(ui);
                if !was_near {
                    self.keep_scrolling(ui);
                }
            }
            Phase::End => {
                if let Some(lifted) = self.lifted.take() {
                    self.put_down(&lifted.id, lifted.is_resizing, lifted.at, ui);
                    self.changed(ui);
                }
            }
            Phase::Cancel => {
                if let Some(lifted) = &self.lifted {
                    let (id, is_resizing, at) = (lifted.id.clone(), lifted.is_resizing, lifted.at);
                    self.put_down(&id, is_resizing, at, ui);
                    self.put_back();
                }
            }
        }
    }

    /// Everything as it was before something was moved or resized.
    fn put_back(&mut self) {
        if let Some(lifted) = self.lifted.take() {
            self.state.widgets = lifted.before;
        }
    }

    /// So that it glides to its place from where it is.
    fn put_down(&mut self, id: &str, is_resizing: bool, (left, top): (f32, f32), ui: &Ui<Message>) {
        if !is_resizing && let Some(index) = self.index_of(id) {
            let (wide, high) = extent(self.state.widgets[index].size, ui.size.0 - 2.0 * SIDE);
            self.glide.put(id, crate::canvas::rect(left, top, left + wide, top + high));
        }
    }

    /// Puts it where the mouse is now.
    fn follow(&mut self, ui: &Ui<Message>) {
        let width = ui.size.0 - 2.0 * SIDE;
        let sizes = self.sizes();
        let Some(lifted) = &mut self.lifted else { return };
        let Some(index) = self.state.widgets.iter().position(|widget| widget.id == lifted.id) else { return };
        let at = Self::in_grid(lifted.mouse, ui);
        if lifted.is_resizing {
            let place = places(&sizes, width)[index];
            self.state.widgets[index].size = grid::size_near((at.0 - place.left, at.1 - place.top), width);
        } else {
            lifted.at = (at.0 - lifted.grip.0, at.1 - lifted.grip.1);
            let to = grid::closest(&sizes, index, lifted.at, width);
            let widget = self.state.widgets.remove(index);
            self.state.widgets.insert(to, widget);
        }
    }

    /// Which way to scroll, because something is held near the top or bottom.
    fn edge(mouse: (f32, f32), ui: &Ui<Message>) -> f32 {
        let (offset, hidden) = ui.offset("page");
        if mouse.1 < TOP + EDGE && offset > 0.0 {
            -EDGE_STEP
        } else if mouse.1 > ui.size.1 - EDGE && offset < hidden {
            EDGE_STEP
        } else {
            0.0
        }
    }

    fn keep_scrolling(&mut self, ui: &mut Ui<Message>) {
        let Some(lifted) = &self.lifted else { return };
        let by = Self::edge(lifted.mouse, ui);
        if by != 0.0 {
            ui.scroll_to("page", ui.offset("page").0 + by);
            ui.after(Duration::from_millis(16), Message::Frame);
        }
        self.follow(ui);
    }
}

/// Where the grid starts in the window, before it's scrolled.
const TOP: f32 = 58.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::host::Host;

    #[test]
    fn finds_a_value() {
        let json = Value::parse(r#"{"prices":{"gbp":12345.678901},"items":[{"name":"First"}],"ok":true,"none":null}"#).unwrap();
        assert_eq!(value_at(&json, "items[0].name").unwrap(), "First");
        assert_eq!(value_at(&json, "items.length").unwrap(), "1");
        assert_eq!(value_at(&json, "ok").unwrap(), "true");
        assert!(value_at(&json, "prices.gbp").unwrap().contains("345"));
        for wrong in ["items", "items[1].name", "items.length.x", "none", "a.b", ""] {
            assert!(value_at(&json, wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn writes_numbers() {
        let text = |number| number_text(number, ",", ".");
        assert_eq!(text(1234567.5), "1,234,567.5");
        assert_eq!(text(-0.12345), "-0.1235");
        assert_eq!(text(100.0), "100");
        assert_eq!(text(-0.00001), "0");
        assert_eq!(number_text(1234.5, ".", ","), "1.234,5");
    }

    fn panel(state: &str) -> Host<Panel> {
        Host::without_window(Place::Left, (764.0, 740.0), 1.5, |ui| {
            let mut panel = Panel::new(1, ui);
            ui.stop_timers();
            panel.state = State::read(&Value::parse(state).unwrap()).unwrap();
            panel.is_forecast = false;
            panel.is_calm = true;
            panel
        })
    }

    const FULL: &str = r#"{"version":1,"custom":[
        {"id":"l","name":"Links","size":"small","kind":"links","config":{"links":"Example, https://example.com\nOther, https://b.example"}},
        {"id":"h","name":"Old one","size":"small","kind":"code","html":"<b>hi</b>"},
        {"id":"p","name":"A page","size":"small","kind":"page","config":{"url":"https://example.com/a"}}],
        "widgets":[{"id":"a","type":"weather","size":"wide","data":{}},{"id":"b","type":"calendar","size":"large","data":{}},
        {"id":"c","type":"todo","size":"small","data":{"items":[{"text":"Milk","done":true},{"text":"Call the garage","done":false}]}},
        {"id":"d","type":"timer","size":"small","data":{}},{"id":"e","type":"system","size":"wide","data":{}},
        {"id":"f","type":"notes","size":"wide","data":{"text":"Two\nlines"}},{"id":"g","type":"custom:l","size":"small","data":{}},
        {"id":"i","type":"stopwatch","size":"small","data":{"before":3725400}},{"id":"j","type":"custom:h","size":"small","data":{}},
        {"id":"k","type":"custom:p","size":"small","data":{}},{"id":"m","type":"clocks","size":"wide","data":{}},
        {"id":"n","type":"timer","size":"wide","data":{"mode":"timer"}},{"id":"o","type":"timer","size":"large","data":{}}]}"#;

    fn forecast() -> Value {
        let list = |count: usize, value: &dyn Fn(usize) -> String| (0..count).map(value).collect::<Vec<_>>().join(",");
        let json = format!(
            r#"{{"current":{{"time":"2027-01-05T10:15","temperature_2m":7.6,"apparent_temperature":4,"relative_humidity_2m":81,
            "weather_code":61,"wind_speed_10m":12.4,"is_day":1}},"current_units":{{"wind_speed_10m":"mp/h"}},
            "hourly":{{"time":[{}],"temperature_2m":[{}],"weather_code":[{}],"precipitation_probability":[{}],"is_day":[{}]}},
            "daily":{{"time":[{}],"weather_code":[{}],"temperature_2m_max":[{}],"temperature_2m_min":[{}],
            "precipitation_probability_max":[{}],"sunrise":["2027-01-05T08:05"],"sunset":["2027-01-05T16:10"]}}}}"#,
            list(48, &|hour| format!("\"2027-01-{:02}T{:02}:00\"", 5 + hour / 24, hour % 24)),
            list(48, &|hour| (hour % 9).to_string()),
            list(48, &|hour| ["0", "2", "61", "3"][hour / 3 % 4].into()),
            list(48, &|hour| (hour * 7 % 100).to_string()),
            list(48, &|hour| ((hour % 24 > 7) as u8).to_string()),
            list(7, &|day| format!("\"2027-01-{:02}\"", 5 + day)),
            list(7, &|day| ["61", "3", "0", "71", "95", "45", "2"][day].into()),
            list(7, &|day| (6 + day % 4).to_string()),
            list(7, &|day| (day as i32 % 3 - 2).to_string()),
            list(7, &|day| (day * 15).to_string()),
        );
        Value::parse(&json).unwrap()
    }

    fn order(host: &Host<Panel>) -> String {
        host.app.state.widgets.iter().map(|widget| widget.id.as_str()).collect()
    }

    fn widget<'a>(host: &'a Host<Panel>, id: &str) -> &'a Widget {
        &host.app.state.widgets[host.app.index_of(id).unwrap()]
    }

    #[test]
    fn shows_all_of_them() {
        let mut host = panel(FULL);
        host.app.weather = Weather::Known(forecast());
        host.app.cpu = (0..60).map(|index| (index as f32 / 9.0).sin().abs()).collect();
        host.app.memory = vec![0.6; 60];
        host.app.disks = vec![("C:".into(), 400 << 30, 900 << 30)];
        host.save_picture("widgets");
        let text = host.text();
        for part in ["8°", "Call the garage", "500 GB free", "1:02:05.4", "which Driftglass doesn’t run", "https://example.com/a", "New York"] {
            assert!(text.contains(part), "{part} isn't in {text}");
        }
        assert!(!text.contains("<b>"));
        host.turn((300.0, 400.0), -100.0);
        host.save_picture("widgets-below");
        host.app.is_arranging = true;
        host.save_picture("widgets-arranging");
        host.app.is_arranging = false;
        host.app.is_forecast = true;
        host.save_picture("forecast");
        assert!(host.text().contains("12 mph") && host.text().contains("Next 7 days"));
        host.app.weather = Weather::Failed("no-location".into());
        host.save_picture("forecast-failed");
        assert!(host.text().contains("location is turned off"));
    }

    #[test]
    fn ticks_and_writes() {
        let mut host = panel(FULL);
        host.click_on("Call the garage");
        assert!(widget(&host, "c").data.get("items").list()[1].get("done").is_true());
        host.click_on("Add a task…");
        host.write("  Bread ");
        host.press(VK_RETURN);
        assert_eq!(host.app.tasks("c")[2].get("text").text(), "Bread");
        assert_eq!(host.app.draft_of("c"), "");
        // Its cross is only there with the mouse over it, but it can be clicked then.
        let row = host.middle_of("Remove Milk");
        host.click_at(row);
        assert_eq!(host.app.tasks("c").len(), 2);
        host.click_on("Note");
        host.press(VK_END);
        host.write("!\r?");
        assert!(widget(&host, "f").data.get("text").text().contains("!\n?"));
        assert!(host.app.is_unsaved);
        host.app.save(None);
        assert_eq!(State::load().widgets.len(), 13);
    }

    #[test]
    fn sets_a_timer() {
        let mut host = panel(r#"{"custom":[],"widgets":[{"id":"t","type":"timer","size":"small","data":{"mode":"timer"}}]}"#);
        host.click_on("Hours");
        host.write("01");
        assert_eq!(host.focused().as_deref(), Some("Minutes"), "goes on by itself");
        host.write("90");
        host.write("5");
        let time = |host: &Host<Panel>| widget(host, "t").data.get("times").get("plain").number();
        assert_eq!(time(&host), Some(9005.0));
        host.press(VK_UP);
        assert_eq!(time(&host), Some(9006.0));
        host.turn(host.middle_of("Hours"), -1.0);
        assert_eq!(time(&host), Some(5406.0));
        host.click_on("15m");
        assert_eq!(time(&host), Some(900.0));
        host.click_on("Plain ⇄");
        host.click_on("Break");
        assert!(host.text().contains("Pomodoro"));
        host.save_picture("timer");
        host.app.timers = vec![("t".into(), crate::timer::State {
            left: 754,
            length: 1500,
            phase: crate::pomodoro::Phase::Focus,
            is_running: true,
            round: 2,
        })];
        host.save_picture("timer-running");
        assert!(host.text().contains("12:34"));
        for size in [Size::Wide, Size::Large] {
            host.app.state.widgets[0].size = size;
            host.save_picture(&format!("timer-running-{size:?}"));
        }
    }

    #[test]
    fn moves_with_the_mouse() {
        let mut host = panel(FULL);
        let before = order(&host);
        host.click_on("Arrange");
        let cover = |host: &Host<Panel>, name: &str| {
            host.middle_of(&format!("{name}. Arrow keys move it, Enter changes its size, Delete removes it."))
        };
        let (from, to) = (cover(&host, "To-do"), cover(&host, "Weather"));
        host.drag(from, (to.0 - 90.0, to.1));
        assert!(order(&host).starts_with("ca"), "{}", order(&host));
        host.click_on("Done");
        assert!(!host.app.is_arranging);
        host.click_on("Arrange");
        // Escape puts it back.
        let now = order(&host);
        assert_ne!(now, before);
        // Going to the forecast does too.
        host.hold(cover(&host, "To-do"));
        let far = cover(&host, "System");
        host.move_to(far);
        host.move_to(far);
        assert_ne!(order(&host), now);
        host.tell(Message::Show(1));
        assert_eq!(order(&host), now);
        host.release(far);
        host.tell(Message::Show(0));
        host.click_on("Arrange");
        // Closing it, or saving, while it's held does too.
        host.hold(cover(&host, "To-do"));
        let far = cover(&host, "System");
        host.move_to(far);
        host.move_to(far);
        assert_ne!(order(&host), now);
        host.tell(Message::Save);
        assert!(host.app.is_unsaved);
        host.app.closing();
        assert_eq!((order(&host), host.app.is_unsaved), (now.clone(), false));
        host.release(far);
        host.drag_and_cancel(cover(&host, "To-do"), cover(&host, "System"));
        assert_eq!(order(&host), now);
        assert!(host.app.is_arranging);
        // And so does ending it with the keyboard.
        host.hold(cover(&host, "To-do"));
        host.move_to(far);
        host.move_to(far);
        host.tell(Message::Arrange(false));
        host.release(far);
        assert_eq!(order(&host), now);
        host.tell(Message::Add("notes".into(), Size::Small));
        assert_eq!(host.app.state.widgets.len(), now.len() + 1);
    }

    #[test]
    fn arranges_with_the_keyboard() {
        let mut host = panel(FULL);
        host.click_on("Arrange");
        while !host.focused().is_some_and(|name| name.starts_with("Weather")) {
            host.press(VK_TAB);
        }
        host.press(VK_RIGHT);
        assert!(order(&host).starts_with("ba"));
        host.press(VK_RETURN);
        assert_eq!(widget(&host, "a").size, Size::Large);
        host.press(VK_DELETE);
        assert_eq!(host.app.index_of("a"), None);
        host.click_on("Undo");
        assert!(order(&host).starts_with("ba"));
        host.press(VK_ESCAPE);
        assert!(!host.app.is_arranging);
    }

    #[test]
    fn makes_one_with_the_form() {
        let mut host = panel(r#"{"custom":[],"widgets":[]}"#);
        host.click_on("Add a widget");
        host.save_picture("gallery");
        host.click_on("Make one with a form");
        host.click_on("Countdown");
        host.save_picture("form");
        host.click_on("Add widget");
        assert!(host.text().contains("Choose a date."));
        host.click_on("Name");
        host.write("Trip");
        host.click_on("Next month");
        let day = dates::Day::today().parts();
        let day = dates::Day::of(day.0, day.1 + 1, 15);
        host.click_on(&day.format("dayofweek day month year"));
        host.click_on("Add widget");
        assert!(host.app.dialog.is_none());
        assert_eq!((host.app.state.custom[0].name.as_str(), host.app.state.custom[0].get("date")), ("Trip", day.text().as_str()));
        assert!(host.text().contains("days until"));
        host.save_picture("countdown");
        host.click_on("Add widget");
        host.click_on("Delete Trip");
        host.click_on("Delete, and remove 1? Trip");
        assert!(host.app.state.widgets.is_empty() && host.app.state.custom.is_empty());
    }

    #[test]
    fn ignores_values_of_before_a_change() {
        let mut host = panel(r#"{"custom":[{"id":"c","name":"Price","size":"small","kind":"value",
            "config":{"url":"https://a.example","path":"new"}}],"widgets":[{"id":"v","type":"custom:c","size":"small","data":{}}]}"#);
        let mut arrives = |path: &str, value: &str| {
            let from = ("https://a.example".to_string(), path.to_string());
            host.tell(Message::Value("v".into(), from, Ok((value.into(), "10:00".into()))));
            host.text()
        };
        assert!(arrives("new", "12").contains("12"));
        let text = arrives("old", "99");
        assert!(text.contains("12") && !text.contains("99"));
    }

    #[test]
    fn adds_a_place() {
        let mut host = panel(r#"{"custom":[],"widgets":[{"id":"z","type":"clocks","size":"wide","data":{}}]}"#);
        host.click_on("Add a place…");
        host.write("amsterd");
        host.save_picture("places");
        host.click_on("Europe/Amsterdam");
        assert!(host.text().contains("Amsterdam"));
        assert_eq!(widget(&host, "z").data.get("zones").list().len(), 3);
    }
}
