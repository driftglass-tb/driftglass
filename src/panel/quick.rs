//! Quick settings: tiles, sliders and the pages behind their arrows.

use super::notifications::{self, Notifications};
use super::{open, open_settings, pictures, press, project};
use crate::cards::script::images::Picture;
use crate::quick::bluetooth::{self, Device, Question};
use crate::quick::wifi::{self, Network};
use crate::quick::{self, Playing, Sound, Tiles};
use crate::ui::host::{App, Place, Ui, backdrop};
use crate::ui::*;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    Main,
    Notifications,
    Wifi,
    Bluetooth,
    Sound,
    Project,
}

/// What a tile's arrow, or the tile itself, leads to.
#[derive(Clone, Copy)]
enum Leads {
    Nowhere,
    Page(View),
    /// Windows' own settings.
    Windows(&'static str),
}

struct Tile {
    id: &'static str,
    name: &'static str,
    icon: char,
    /// While it's off, if that's another one.
    off: char,
    leads: Leads,
    /// Only opens something, and isn't on or off.
    is_button: bool,
}

const fn tile(id: &'static str, name: &'static str, icon: char, leads: Leads) -> Tile {
    Tile { id, name, icon, off: icon, leads, is_button: false }
}

const TILES: [Tile; 12] = [
    tile("wifi", "Wi-Fi", '\u{E701}', Leads::Page(View::Wifi)),
    tile("bluetooth", "Bluetooth", '\u{E702}', Leads::Page(View::Bluetooth)),
    tile("airplane", "Aeroplane mode", '\u{E709}', Leads::Nowhere),
    tile("night", "Night light", '\u{F08C}', Leads::Windows("night-light")),
    tile("dark", "Dark mode", '\u{E793}', Leads::Windows("dark-settings")),
    Tile { off: '\u{F781}', ..tile("microphone", "Microphone", '\u{E720}', Leads::Windows("microphone-settings")) },
    tile("quiet", "Do not disturb", '\u{E708}', Leads::Windows("notification-settings")),
    tile("hotspot", "Mobile hotspot", '\u{E88A}', Leads::Windows("hotspot-settings")),
    Tile { is_button: true, ..tile("project", "Project", '\u{EBC6}', Leads::Page(View::Project)) },
    Tile { is_button: true, ..tile("cast", "Cast", '\u{EC15}', Leads::Nowhere) },
    Tile { is_button: true, ..tile("captions", "Live captions", '\u{ED1F}', Leads::Nowhere) },
    Tile { is_button: true, ..tile("access", "Accessibility", '\u{E776}', Leads::Windows("accessibility")) },
];

const MODES: [(&str, &str, char); 4] = [
    ("internal", "PC screen only", '\u{E7F8}'),
    ("clone", "Duplicate", '\u{E8C8}'),
    ("extend", "Extend", '\u{E740}'),
    ("external", "Second screen only", '\u{E7F4}'),
];

const CHEVRON: char = '\u{E76C}';
const OPENED: char = '\u{E70D}';
const ART: &str = "art";

type Did = Result<(), String>;

#[derive(Clone)]
pub enum Message {
    Show(View),
    Open(&'static str),
    Settings,
    Close,
    /// Time to look again.
    LookAtTiles,
    LookAtSound,
    LookAtMixer,
    LookAtPlaying,
    LookAtNetworks,
    LookAtDevices,
    Tiles(Result<std::sync::Arc<Tiles>, String>),
    Sound(Option<std::sync::Arc<Sound>>),
    Mixer(Vec<(String, f32)>),
    Playing(Option<Playing>),
    /// Of the title and artist that it's for.
    Art(String, Option<std::sync::Arc<Picture>>),
    Brightness(Vec<Option<u32>>),
    Networks(Result<Vec<Network>, String>),
    /// Whether these are new ones.
    Devices(bool, Result<Vec<Device>, String>),
    /// Something small ended.
    Did(Did),
    SetTile(&'static str, bool),
    TileSet(&'static str, bool, Did),
    Tool(&'static str),
    Volume(f32),
    Mute,
    Output(String),
    AppVolume(String, f32),
    Media(&'static str),
    AllScreens(f32),
    Screen(usize, f32),
    ShowScreens,
    Mode(&'static str),
    /// Opens or closes something in a list.
    Item(String),
    Password(String),
    Automatic,
    Connect(String),
    Disconnect,
    Forget(String),
    Adding(bool),
    Pair(Device),
    ConnectDevice(Device),
    RemoveDevice(Device),
    /// Ended, with what to say about it.
    Worked(Did, Option<String>),
    Question(Question),
    Pin(String),
    Answer(bool),
    Notifications(notifications::Message),
}

pub struct Quick {
    view: View,
    tiles: Option<std::sync::Arc<Tiles>>,
    /// What was asked for, until it's done.
    changing: Vec<(&'static str, bool)>,
    sound: Option<std::sync::Arc<Sound>>,
    mixer: Option<Vec<(String, f32)>>,
    playing: Option<Playing>,
    /// What the picture is of, and whether it's there.
    art: (String, bool),
    screens: Vec<Option<u32>>,
    shows_screens: bool,
    networks: Option<Result<Vec<Network>, String>>,
    /// How often it looked, because it doesn't ask Windows to look around every time.
    looks: u32,
    devices: Option<Result<Vec<Device>, String>>,
    paired: Vec<String>,
    is_adding: bool,
    /// The item of a list that's open, by name.
    item: Option<String>,
    password: String,
    is_automatic: bool,
    is_sure: bool,
    /// What a button says while it's busy.
    working: Option<&'static str>,
    question: Option<Question>,
    pin: String,
    pub notifications: Notifications,
}

impl Quick {
    pub fn new(view: usize, ui: &mut Ui<Message>) -> Self {
        let mut quick = Self {
            view: View::Main,
            tiles: None,
            changing: Vec::new(),
            sound: None,
            mixer: None,
            playing: None,
            art: (String::new(), false),
            screens: Vec::new(),
            shows_screens: false,
            networks: None,
            looks: 0,
            devices: None,
            paired: Vec::new(),
            is_adding: false,
            item: None,
            password: String::new(),
            is_automatic: true,
            is_sure: false,
            working: None,
            question: None,
            pin: String::new(),
            notifications: Notifications::default(),
        };
        quick.enter(if view == 1 { View::Notifications } else { View::Main }, ui);
        quick
    }

    fn enter(&mut self, view: View, ui: &mut Ui<Message>) {
        self.leave();
        ui.stop_timers();
        self.view = view;
        (self.item, self.is_adding, self.looks) = (None, false, 0);
        let mut every = |ms: u64, message| ui.every(Duration::from_millis(ms), message);
        match view {
            View::Main => {
                every(3000, Message::LookAtTiles);
                every(1000, Message::LookAtSound);
                every(1000, Message::LookAtPlaying);
                ui.run(|| Message::Brightness(quick::brightness()));
            }
            View::Wifi => every(2500, Message::LookAtNetworks),
            View::Bluetooth => every(3000, Message::LookAtDevices),
            View::Sound => {
                every(1000, Message::LookAtSound);
                every(1500, Message::LookAtMixer);
            }
            View::Project => {}
            View::Notifications => self.notifications.enter(ui),
        }
    }

    fn leave(&self) {
        if self.is_adding {
            std::thread::spawn(bluetooth::stop_nearby);
        }
    }

    fn is_on(&self, tile: &str) -> Option<bool> {
        let asked = self.changing.iter().find(|(other, _)| *other == tile).map(|(_, is_on)| *is_on);
        asked.or_else(|| self.tiles.as_ref()?.is_on(tile))
    }

    /// Something in a list, that ends with looking at it again.
    fn work(&mut self, ui: &Ui<Message>, says: &'static str, work: impl FnOnce() -> Did + Send + 'static, then: Option<String>) {
        self.working = Some(says);
        ui.run(move || Message::Worked(work(), then));
    }

    fn look_again(&mut self, ui: &mut Ui<Message>) {
        match self.view {
            View::Wifi => self.update(Message::LookAtNetworks, ui),
            View::Bluetooth => self.update(Message::LookAtDevices, ui),
            View::Sound | View::Main => self.update(Message::LookAtSound, ui),
            _ => {}
        }
    }
}

impl App for Quick {
    type Message = Message;

    fn show(&mut self, view: usize, ui: &mut Ui<Message>) -> bool {
        let is_notifications = self.view == View::Notifications;
        if is_notifications == (view == 1) {
            return false;
        }
        self.enter(if view == 1 { View::Notifications } else { View::Main }, ui);
        true
    }

    fn closing(&mut self) {
        self.leave();
        bluetooth::answer(None);
    }

    fn update(&mut self, message: Message, ui: &mut Ui<Message>) {
        match message {
            Message::Show(view) => self.enter(view, ui),
            Message::Open(target) => {
                ui.check(open(target));
            }
            Message::Settings => open_settings(), // which takes the focus, and so closes this
            Message::Close => ui.close(),
            Message::LookAtTiles => ui.run_last("tiles", || Message::Tiles(quick::tiles().map(Into::into))),
            Message::LookAtSound => ui.run_last("sound", || Message::Sound(quick::sound().ok().map(Into::into))),
            Message::LookAtMixer => ui.run_last("mixer", || Message::Mixer(quick::mixer().unwrap_or_default())),
            Message::LookAtPlaying => ui.run_last("playing", || Message::Playing(quick::playing().ok().flatten())),
            Message::LookAtNetworks => {
                if self.is_on("wifi") == Some(false) {
                    self.networks = Some(Err("Wi-Fi is off.".into()));
                    return;
                }
                let scans = self.looks.is_multiple_of(5);
                self.looks += 1;
                ui.run_last("networks", move || Message::Networks(wifi::networks(scans)));
            }
            Message::LookAtDevices => {
                if self.is_on("bluetooth") == Some(false) {
                    self.devices = Some(Err("Bluetooth is off.".into()));
                    return;
                }
                let is_adding = self.is_adding;
                ui.run_last("devices", move || {
                    Message::Devices(is_adding, if is_adding { bluetooth::nearby() } else { bluetooth::paired() })
                });
            }
            Message::Tiles(Ok(tiles)) => self.tiles = Some(tiles),
            Message::Tiles(Err(error)) => {
                if self.tiles.is_none() {
                    ui.toast(error);
                }
            }
            // While it's being changed, this can be from before that.
            Message::Sound(sound) => {
                if !ui.is_running("volume") {
                    self.sound = sound;
                }
            }
            Message::Mixer(mut apps) => {
                for (app, volume) in &mut apps {
                    let known = self.mixer.iter().flatten().find(|(other, _)| other == app);
                    if let Some((_, now)) = known.filter(|_| ui.is_running(&format!("volume of {app}"))) {
                        *volume = *now;
                    }
                }
                self.mixer = Some(apps);
            }
            Message::Playing(playing) => {
                if let Some(Playing { title, artist, .. }) = &playing {
                    let of = format!("{title}\n{artist}");
                    if of != self.art.0 {
                        self.art = (of.clone(), false);
                        ui.run(move || {
                            let bytes = quick::artwork().ok().flatten();
                            let art = bytes.and_then(|bytes| pictures::read(ART, &bytes, 256));
                            Message::Art(of, art.map(Into::into))
                        });
                    }
                }
                self.playing = playing;
            }
            Message::Art(of, art) => {
                if of == self.art.0 && let Some(art) = art {
                    self.art.1 = true;
                    ui.add_picture(copy(&art));
                }
            }
            Message::Brightness(screens) => self.screens = screens,
            Message::Networks(networks) => self.networks = Some(networks),
            Message::Devices(is_new, devices) if is_new == self.is_adding => {
                if let (false, Ok(devices)) = (is_new, &devices) {
                    self.paired = devices.iter().map(|device| device.name.clone()).collect();
                }
                self.devices = Some(devices.map(|mut devices| {
                    devices.retain(|device| !is_new || !self.paired.contains(&device.name));
                    devices
                }));
            }
            Message::Devices(..) => {}
            Message::Did(did) => {
                ui.check(did);
                self.look_again(ui);
            }
            Message::SetTile(tile, is_on) => {
                self.changing.retain(|(other, _)| *other != tile);
                self.changing.push((tile, is_on));
                ui.run(move || Message::TileSet(tile, is_on, quick::set_tile(tile, is_on)));
            }
            Message::TileSet(tile, is_on, did) => {
                self.changing.retain(|(other, _)| *other != tile);
                if ui.check(did).is_some() && let Some(tiles) = &mut self.tiles {
                    // So that it doesn't go back until Windows is asked again.
                    let mut now = Tiles::clone(tiles);
                    now.on.iter_mut().filter(|(other, _)| *other == tile).for_each(|(_, on)| *on = is_on);
                    *tiles = now.into();
                }
                self.looks = 0;
                (self.networks, self.devices) = (None, None);
                self.update(Message::LookAtTiles, ui);
                self.look_again(ui);
            }
            Message::Tool(keys) => {
                ui.check(press(keys));
            }
            Message::Volume(percent) => {
                if let Some(sound) = &self.sound {
                    let outputs = sound.outputs.iter().map(|output| quick::Output {
                        id: output.id.clone(),
                        name: output.name.clone(),
                        is_current: output.is_current,
                    });
                    self.sound = Some(Sound { volume: percent / 100.0, is_muted: false, outputs: outputs.collect() }.into());
                }
                ui.run_last("volume", move || Message::Did(quick::set_volume(percent / 100.0)));
            }
            Message::Mute => {
                let is_muted = self.sound.as_ref().is_some_and(|sound| sound.is_muted);
                ui.run(move || Message::Did(quick::set_muted(!is_muted)));
            }
            Message::Output(id) => ui.run(move || Message::Did(quick::set_output(&id))),
            Message::AppVolume(app, percent) => {
                let known = self.mixer.iter_mut().flatten().find(|(name, _)| *name == app);
                if let Some((_, volume)) = known {
                    *volume = percent / 100.0;
                }
                ui.run_last(&format!("volume of {app}"), move || Message::Did(quick::set_app_volume(&app, percent / 100.0)));
            }
            Message::Media(command) => ui.run(move || {
                let did = quick::control_media(command);
                std::thread::sleep(Duration::from_millis(300)); // for the app to have done it
                match did {
                    Ok(()) => Message::LookAtPlaying,
                    Err(error) => Message::Did(Err(error)),
                }
            }),
            Message::AllScreens(percent) => {
                for (index, screen) in self.screens.iter_mut().enumerate() {
                    if let Some(now) = screen {
                        *now = percent as u32;
                        set_screen(ui, index, percent);
                    }
                }
            }
            Message::Screen(index, percent) => {
                if let Some(screen) = self.screens.get_mut(index) {
                    *screen = Some(percent as u32);
                    set_screen(ui, index, percent);
                }
            }
            Message::ShowScreens => self.shows_screens = !self.shows_screens,
            Message::Mode(mode) => {
                ui.check(project(mode));
            }
            Message::Item(name) => {
                self.item = (self.item.as_ref() != Some(&name)).then_some(name);
                (self.password, self.is_automatic, self.is_sure) = (String::new(), true, false);
                if self.view == View::Wifi {
                    ui.focus("password");
                }
            }
            Message::Password(password) => self.password = password,
            Message::Automatic => self.is_automatic = !self.is_automatic,
            Message::Connect(name) if self.working.is_none() => {
                let (password, is_automatic) = (self.password.clone(), self.is_automatic);
                self.work(ui, "Connecting…", move || wifi::connect(&name, &password, is_automatic), None);
            }
            Message::Connect(_) => {}
            Message::Disconnect => self.work(ui, "Disconnecting…", wifi::disconnect, None),
            Message::Forget(profile) => self.work(ui, "Forgetting…", move || wifi::forget(&profile), None),
            Message::Adding(is_adding) => {
                self.leave();
                (self.is_adding, self.devices, self.item) = (is_adding, None, None);
                self.update(Message::LookAtDevices, ui);
            }
            Message::Pair(device) => {
                let (mailer, says) = (ui.mailer(), format!("{} is paired.", device.name));
                let tell = move |question| mailer.send(Message::Question(question));
                self.work(ui, "Pairing…", move || bluetooth::pair(&device.ids[0], tell), Some(says));
            }
            Message::ConnectDevice(device) => {
                let says = if device.connected { "Disconnecting…" } else { "Connecting…" };
                let work = move || {
                    bluetooth::connect(device.container, !device.connected)?;
                    std::thread::sleep(Duration::from_millis(2500)); // for Windows to notice
                    Ok(())
                };
                self.work(ui, says, work, None);
            }
            Message::RemoveDevice(_) if !self.is_sure => self.is_sure = true,
            Message::RemoveDevice(device) => self.work(ui, "Removing…", move || bluetooth::remove(&device.ids), None),
            Message::Worked(did, says) => {
                self.working = None;
                self.is_sure = false;
                if matches!(self.question, Some(Question::Match(_) | Question::Enter)) {
                    self.question = None; // it took too long
                    ui.set_busy(false);
                }
                if ui.check(did).is_some() {
                    self.item = None;
                    if let Some(says) = says {
                        ui.toast(says);
                        return self.update(Message::Adding(false), ui);
                    }
                }
                self.look_again(ui);
            }
            Message::Question(question) => {
                (self.question, self.pin) = (Some(question), String::new());
                ui.set_busy(true); // looking at the device's screen shouldn't close this
                ui.focus("pin");
            }
            Message::Pin(pin) => self.pin = pin,
            Message::Answer(is_yes) => {
                if !matches!(self.question.take(), Some(Question::Show(_))) {
                    bluetooth::answer(is_yes.then(|| self.pin.clone()));
                }
                ui.set_busy(false);
            }
            Message::Notifications(message) => self.notifications.update(message, ui),
        }
    }

    fn view(&mut self, ui: &Ui<Message>) -> Element<Message> {
        let (page, foot) = match self.view {
            View::Main => (self.main(), self.main_foot()),
            View::Wifi => (self.wifi(), more("More Wi-Fi settings", "wifi-settings")),
            View::Bluetooth => (self.bluetooth(), more("More Bluetooth settings", "bluetooth-settings")),
            View::Sound => (self.sound_page(), more("More sound settings", "sound-settings")),
            View::Project => (self.project(), more("More display settings", "display-settings")),
            View::Notifications => (self.notifications.view(ui), notifications::foot()),
        };
        let page = page.gap(14.0).pads([20.0, 20.0, 20.0, 16.0]).grow().scrolls("page");
        let foot = row(foot).gap(2.0).pad(10.0, 6.0).height(46.0).back(crate::canvas::grey(0.0, 0.18)).round(14.0).foot();
        let whole = backdrop(Place::Right, column([page, foot]).gap(0.0)).escape(Message::Close);
        stack(some([Some(whole), self.pairing(ui)]))
    }
}

fn copy(picture: &Picture) -> Picture {
    Picture { name: picture.name.clone(), pixels: picture.pixels.clone(), ..*picture }
}

fn set_screen(ui: &mut Ui<Message>, index: usize, percent: f32) {
    ui.run_last(&format!("screen {index}"), move || Message::Did(quick::set_brightness(index, percent as u32)));
}

/// Leads to something of Windows.
fn away(label: &str, target: &'static str) -> Element<Message> {
    plain_button(format!("{label} ↗"), Message::Open(target)).dim().font_size(12.0)
}

fn more(label: &str, target: &'static str) -> Vec<Element<Message>> {
    vec![away(label, target)]
}

fn percent(value: f32) -> Element<Message> {
    text(format!("{value:.0}")).text_align(Align::End).width(34.0)
}

/// Two lines next to an icon.
fn about(symbol: char, name: &str, detail: String, is_on: bool) -> Element<Message> {
    let color = if is_on { theme().accent } else { TEXT };
    row([icon(symbol, 17.0).width(20.0).color(color), column([text(name), text(detail).font_size(11.5).dim()]).gap(1.0).grow()])
        .gap(12.0)
}

impl Quick {
    // ------------------------------------------------------------ the first page

    fn main(&self) -> Element<Message> {
        column(some([
            self.playing_card(),
            Some(self.tiles()),
            Some(column(some([self.brightness(), Some(self.volume(true))])).gap(6.0)),
        ]))
    }

    fn main_foot(&self) -> Vec<Element<Message>> {
        let battery = self.tiles.as_ref().and_then(|tiles| tiles.battery);
        let battery = battery.map(|(percent, is_charging)| {
            text(format!("{percent}%{}", if is_charging { ", charging" } else { "" })).font_size(12.0).dim().pads([6.0, 0.0, 0.0, 0.0])
        });
        let own = [icon('\u{E713}', 14.0), text("Driftglass settings").font_size(12.0)];
        let own = row(own).gap(7.0).pad(7.0, 5.0).round(6.0).hover(SOFT).click(Message::Settings).label("Driftglass settings");
        some([
            battery,
            Some(away("Windows panel", "quick-settings").tip("For everything that isn’t here")),
            Some(space()),
            Some(own),
        ])
    }

    fn playing_card(&self) -> Option<Element<Message>> {
        let playing = self.playing.as_ref().filter(|playing| !playing.title.is_empty())?;
        let button = |symbol, name: &str, command, is_there: bool| icon_button(symbol, name, Message::Media(command)).disabled(!is_there);
        let about = column([text(&playing.title).bold(), text(&playing.artist).font_size(11.5).dim()]).gap(1.0);
        let buttons = row([
            button('\u{E892}', "Previous", "previous", playing.has_previous),
            button(if playing.is_playing { '\u{E769}' } else { '\u{E768}' }, "Play or pause", "toggle", true),
            button('\u{E893}', "Next", "next", playing.has_next),
        ]);
        let art = self.art.1.then(|| image(ART).size(52.0).round(5.0));
        let theme = theme();
        let card = row(some([art, Some(about.grow()), Some(buttons.gap(0.0))])).gap(12.0).pad(10.0, 10.0);
        Some(card.back(theme.card).line(theme.line).round(8.0))
    }

    fn tiles(&self) -> Element<Message> {
        // Its size, until we know.
        const USUAL: [&str; 8] = ["wifi", "bluetooth", "airplane", "night", "dark", "microphone", "quiet", "hotspot"];
        let is_there = |tile: &&Tile| {
            let is_known = self.tiles.as_ref().map_or(USUAL.contains(&tile.id), |tiles| tiles.is_on(tile.id).is_some());
            tile.is_button || is_known // this PC may not have it
        };
        grid(3, TILES.iter().filter(is_there).map(|tile| self.tile(tile)).collect::<Vec<_>>()).gap(12.0)
    }

    fn tile(&self, tile: &Tile) -> Element<Message> {
        let theme = theme();
        let is_on = !tile.is_button && self.is_on(tile.id).unwrap_or(false);
        let is_changing = self.changing.iter().any(|(other, _)| *other == tile.id);
        let color = if is_on { theme.on_accent } else { TEXT };
        let hover = crate::canvas::grey(1.0, if is_on { 0.22 } else { 0.1 });
        let network = self.tiles.as_ref().map(|tiles| tiles.network.as_str()).filter(|name| is_on && tile.id == "wifi" && !name.is_empty());
        let name = network.unwrap_or(tile.name);

        let symbol = icon(if is_on { tile.icon } else { tile.off }, 17.0).color(color).grow();
        let main = row([symbol]).align(Align::Stretch).grow().hover(hover).round(6.0).disabled(is_changing);
        let main = match (tile.is_button, tile.leads) {
            (true, leads) => main.click(self.lead(tile, leads)).role(Role::Button).label(tile.name).tip(tile.name),
            _ => {
                let state = if is_on { "on" } else { "off" };
                let main = main.click(Message::SetTile(tile.id, !is_on)).role(Role::Switch(is_on));
                main.label(tile.name).tip(format!("{} is {state}", tile.name))
            }
        };
        let tip = match tile.leads {
            Leads::Page(_) if !tile.is_button => Some(format!("Manage {}", tile.name)),
            Leads::Windows(_) if !tile.is_button => Some(format!("{} settings", tile.name)),
            _ => None,
        };
        let line = if is_on { crate::canvas::grey(0.0, 0.19) } else { theme.line };
        let arrow = tip.map(|tip| {
            let arrow = row([icon(CHEVRON, 10.0).color(color).grow()]).align(Align::Stretch).width(33.0).hover(hover).round(6.0);
            let arrow = arrow.click(self.lead(tile, tile.leads)).label(&tip).tip(tip);
            row([column([]).width(1.0).back(line), arrow]).gap(0.0).align(Align::Stretch)
        });
        let shape = row(some([Some(main), arrow])).gap(0.0).align(Align::Stretch).height(48.0).round(6.0);
        let shape = if is_on { shape.back(theme.accent) } else { shape.back(crate::canvas::grey(1.0, 0.09)).line(theme.line) };
        column([shape, text(name).font_size(12.0).text_align(Align::Center)]).gap(6.0)
    }

    fn lead(&self, tile: &Tile, leads: Leads) -> Message {
        match leads {
            Leads::Nowhere => Message::Tool(tile.id),
            Leads::Page(view) => Message::Show(view),
            Leads::Windows(target) => Message::Open(target),
        }
    }

    fn brightness(&self) -> Option<Element<Message>> {
        let known: Vec<u32> = self.screens.iter().copied().flatten().collect();
        if known.is_empty() {
            return None;
        }
        let average = (known.iter().sum::<u32>() / known.len() as u32) as f32;
        let has_more = known.len() > 1;
        let arrow = if self.shows_screens { OPENED } else { CHEVRON };
        let arrow = icon_button(arrow, "Each screen", Message::ShowScreens).font_size(11.0).role(Role::Expander(self.shows_screens));
        let all = row([
            icon('\u{E706}', 16.0).size(32.0),
            slider((0.0, 100.0), average, "Brightness of every screen", Message::AllScreens),
            percent(average),
            if has_more { arrow } else { column([]).width(32.0) },
        ]);
        let name = |index: usize| match self.screens.len() {
            2 => ["Left", "Right"][index].to_string(),
            3 => ["Left", "Middle", "Right"][index].to_string(),
            _ => format!("Screen {}", index + 1),
        };
        let each = self.screens.iter().enumerate().filter_map(|(index, value)| {
            let (name, value) = (name(index), (*value)? as f32);
            let change = move |value| Message::Screen(index, value);
            Some(row([
                text(&name).dim().width(54.0),
                slider((0.0, 100.0), value, format!("{name} brightness"), change),
                percent(value),
            ]))
        });
        let each = (has_more && self.shows_screens).then(|| column(each.collect::<Vec<_>>()).gap(4.0).pads([40.0, 2.0, 40.0, 2.0]));
        Some(column(some([Some(all), each])).gap(4.0))
    }

    fn volume(&self, has_arrow: bool) -> Element<Message> {
        let (volume, is_muted) = self.sound.as_ref().map_or((0.0, false), |sound| (sound.volume, sound.is_muted));
        let symbol = match volume {
            _ if is_muted => '\u{E74F}',
            0.0 => '\u{E74F}',
            ..0.34 => '\u{E993}',
            ..0.67 => '\u{E994}',
            _ => '\u{E995}',
        };
        let volume = (volume * 100.0).round();
        let arrow = has_arrow.then(|| icon_button(CHEVRON, "Sound output and volume mixer", Message::Show(View::Sound)).font_size(11.0));
        row(some([
            Some(icon_button(symbol, if is_muted { "Turn sound on" } else { "Mute" }, Message::Mute)),
            Some(slider((0.0, 100.0), volume, "Volume", Message::Volume).fade(if is_muted { 0.5 } else { 1.0 })),
            Some(percent(volume)),
            arrow,
        ]))
        .disabled(self.sound.is_none())
    }

    // ------------------------------------------------------------ those behind the arrows

    fn title(&self, name: &str, tile: Option<&'static str>) -> Element<Message> {
        let switch = tile.map(|tile| {
            let is_on = self.is_on(tile).unwrap_or(false);
            let is_changing = self.changing.iter().any(|(other, _)| *other == tile);
            let switch = row([switch(is_on)]).round(10.0).click(Message::SetTile(tile, !is_on));
            switch.role(Role::Switch(is_on)).label(name).disabled(is_changing)
        });
        let back = icon_button('\u{E72B}', "Back", Message::Show(View::Main));
        row(some([Some(back), Some(heading(name, 15.0).grow()), switch])).pads([0.0, 0.0, 8.0, 0.0])
    }

    /// The parts of a page with a list, or why that's empty.
    fn listed<T>(&self, found: &Option<Result<Vec<T>, String>>, waiting: &str, none: &str, draw: impl Fn(&T) -> Element<Message>) -> Element<Message> {
        let say = |what: &str| words(what).dim().text_align(Align::Center).pad(12.0, 26.0);
        let items = match found {
            None => vec![say(waiting)],
            Some(Err(error)) => {
                let settings = error.contains("location").then(|| {
                    row([button("Location settings ↗", Message::Open("location-privacy"))]).justify(Justify::Center)
                });
                some([Some(say(error)), settings])
            }
            Some(Ok(items)) if items.is_empty() => vec![say(none)],
            Some(Ok(items)) => items.iter().map(draw).collect(),
        };
        column(items).gap(2.0).at_most(400.0).scrolls("list")
    }

    fn item(&self, name: &str, head: Element<Message>, inside: Vec<Element<Message>>) -> Element<Message> {
        let is_open = self.item.as_deref() == Some(name);
        let head = head.pad(10.0, 9.0).round(6.0).click(Message::Item(name.into())).role(Role::Expander(is_open));
        let inside = is_open.then(|| column(inside).gap(9.0).pads([42.0, 0.0, 10.0, 11.0]));
        let item = column(some([Some(head), inside])).gap(0.0).round(6.0).group().key(&format!("item {name}"));
        if is_open { item.back(SOFT) } else { item.back(crate::canvas::grey(0.0, 0.0)).hover(SOFT) }
    }

    /// Says what it's doing while it's busy.
    fn doing(&self, label: &str, message: Message) -> Element<Message> {
        main_button(self.working.unwrap_or(label), message).disabled(self.working.is_some())
    }

    fn wifi(&self) -> Element<Message> {
        let list = self.listed(&self.networks, "Looking for networks…", "No networks found yet.", |network| {
            let symbol = match network.signal {
                76.. => '\u{E701}',
                51.. => '\u{E874}',
                26.. => '\u{E873}',
                _ => '\u{E872}',
            };
            let state = if network.connected { "Connected, " } else if network.profile.is_empty() { "" } else { "Saved, " };
            let detail = format!("{state}{}", if network.secure { "Secured" } else { "Open" });
            self.item(&network.name, about(symbol, &network.name, detail, network.connected), self.inside_network(network))
        });
        column([self.title("Wi-Fi", Some("wifi")), list])
    }

    fn inside_network(&self, network: &Network) -> Vec<Element<Message>> {
        let is_known = !network.profile.is_empty();
        let forget = is_known.then(|| {
            button("Forget", Message::Forget(network.profile.clone())).disabled(self.working.is_some())
        });
        let buttons = |last: Element<Message>| row(some([forget, Some(last)])).justify(Justify::End);
        if network.connected {
            return vec![buttons(self.doing("Disconnect", Message::Disconnect))];
        }
        if !network.is_supported() {
            return vec![
                note("This network needs more than a password, such as a work or school account."),
                row([button("Windows settings ↗", Message::Open("wifi-settings"))]).justify(Justify::End),
            ];
        }
        let connect = Message::Connect(network.name.clone());
        some([
            (!network.secure).then(|| note("Others may be able to see what you send over an open network.")),
            (!is_known && network.secure).then(|| {
                input(&self.password, "Password", Message::Password).secret().key("password").enter(connect.clone())
            }),
            (!is_known).then(|| row([check_row(self.is_automatic, "Connect automatically", Message::Automatic)])),
            Some(buttons(self.doing("Connect", connect))),
        ])
    }

    fn bluetooth(&self) -> Element<Message> {
        let (waiting, none) = if self.is_adding {
            ("Looking for devices…", "Nothing found yet. Put the device in pairing mode.")
        } else {
            ("Loading…", "No devices yet.")
        };
        let list = self.listed(&self.devices, waiting, none, |device| {
            let detail = if self.is_adding { "Not paired" } else if device.connected { "Connected" } else { "Paired" };
            let symbol = if device.is_audio { '\u{E7F6}' } else { '\u{E702}' };
            self.item(&device.name, about(symbol, &device.name, detail.into(), device.connected), self.inside_device(device))
        });
        let add = button(if self.is_adding { "Show my devices" } else { "Add a device" }, Message::Adding(!self.is_adding));
        column([
            self.title("Bluetooth", Some("bluetooth")),
            list,
            row([add.disabled(self.working.is_some())]).justify(Justify::End),
        ])
    }

    fn inside_device(&self, device: &Device) -> Vec<Element<Message>> {
        if self.is_adding {
            return vec![row([self.doing("Pair", Message::Pair(device.clone()))]).justify(Justify::End)];
        }
        let is_removing = self.working == Some("Removing…");
        let remove = if is_removing { "Removing…" } else if self.is_sure { "Remove it?" } else { "Remove" };
        let remove = button(remove, Message::RemoveDevice(device.clone())).color(BAD).disabled(self.working.is_some());
        let connect = device.is_audio.then(|| {
            let label = if device.connected { "Disconnect" } else { "Connect" };
            let label = if is_removing { label } else { self.working.unwrap_or(label) };
            main_button(label, Message::ConnectDevice(device.clone())).disabled(self.working.is_some())
        });
        some([
            (!device.is_audio).then(|| note("It connects by itself when it’s on and close by.")),
            Some(row(some([Some(remove), connect])).justify(Justify::End)),
        ])
    }

    fn pairing(&self, ui: &Ui<Message>) -> Option<Element<Message>> {
        let big = |pin: &String| text(pin).font_size(32.0).weight(300).text_align(Align::Center);
        let (title, inside, buttons) = match self.question.as_ref()? {
            Question::Match(pin) => ("Do the numbers match?", big(pin), "Yes"),
            Question::Enter => {
                let pin = input(&self.pin, "PIN", Message::Pin).key("pin").enter(Message::Answer(true));
                ("Enter the device’s PIN", pin, "Pair")
            }
            Question::Show(pin) => ("Type this on the device", big(pin), "OK"),
        };
        let cancel = (buttons != "OK").then(|| button("Cancel", Message::Answer(false)));
        let buttons = row(some([cancel, Some(main_button(buttons, Message::Answer(true)))])).justify(Justify::End);
        Some(dialog(title, 300.0, ui.size.1 - 20.0, Message::Answer(false), vec![inside, buttons]))
    }

    fn sound_page(&self) -> Element<Message> {
        let outputs = self.sound.iter().flat_map(|sound| &sound.outputs).map(|output| {
            let symbol = if output.is_current { '\u{E73E}' } else { '\u{E7F5}' };
            let color = if output.is_current { theme().accent } else { TEXT };
            let item = row([icon(symbol, 17.0).width(20.0).color(color), text(&output.name).grow()]).gap(12.0).pad(10.0, 9.0).round(6.0);
            let item = item.click(Message::Output(output.id.clone())).role(Role::Radio(output.is_current)).tip(&output.name).label(&output.name);
            if output.is_current { item.back(SOFT) } else { item.hover(SOFT) }
        });
        let apps = self.mixer.iter().flatten().map(|(app, volume)| {
            let mut letters = app.chars();
            let name = letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default();
            let (volume, own) = ((volume * 100.0).round(), app.clone());
            row([
                text(name).width(96.0).tip(app),
                slider((0.0, 100.0), volume, format!("{app} volume"), move |value| Message::AppVolume(own.clone(), value))
                    .key(&format!("volume of {app}")),
                percent(volume),
            ])
        });
        let mut apps: Vec<_> = apps.collect();
        if apps.is_empty() && self.mixer.is_some() {
            apps.push(note("No apps are playing sound."));
        }
        let small = |title: &str| heading(title, 12.0).dim();
        column([
            self.title("Sound", None),
            self.volume(false),
            small("Output"),
            column(outputs.collect::<Vec<_>>()).gap(2.0).at_most(230.0).scrolls("outputs"),
            small("Volume mixer"),
            column(apps).gap(2.0),
        ])
    }

    fn project(&self) -> Element<Message> {
        let modes = MODES.map(|(mode, name, symbol)| {
            let item = row([icon(symbol, 17.0).width(20.0), text(name).grow()]).gap(12.0).pad(10.0, 9.0).round(6.0).hover(SOFT);
            item.click(Message::Mode(mode)).label(name)
        });
        column([self.title("Project", None), column(modes).gap(2.0)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::host::Host;
    use windows::Win32::NetworkManagement::WiFi::{DOT11_AUTH_ALGO_RSNA, DOT11_AUTH_ALGO_RSNA_PSK};
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_TAB;
    use windows::core::GUID;

    /// With nothing of this PC in it.
    fn quick(view: View) -> Host<Quick> {
        Host::without_window(Place::Right, (364.0, 470.0), 1.5, |ui| {
            let mut quick = Quick::new(0, ui);
            ui.stop_timers();
            quick.view = view;
            let on = TILES.iter().filter(|tile| !tile.is_button).map(|tile| (tile.id, ["wifi", "dark"].contains(&tile.id)));
            quick.tiles = Some(Tiles { on: on.collect(), network: "Home".into(), battery: Some((82, true)) }.into());
            quick.sound = Some(sound().into());
            quick.mixer = Some(vec![("spotify".into(), 0.8), ("System sounds".into(), 1.0)]);
            quick
        })
    }

    fn sound() -> Sound {
        let output = |name: &str, is_current| quick::Output { id: name.into(), name: name.into(), is_current };
        Sound { volume: 0.4, is_muted: false, outputs: vec![output("Speakers", true), output("Headphones", false)] }
    }

    fn network(name: &str, profile: &str, connected: bool) -> Network {
        let auth = if name == "Work" { DOT11_AUTH_ALGO_RSNA } else { DOT11_AUTH_ALGO_RSNA_PSK };
        Network { name: name.into(), profile: profile.into(), signal: 60, secure: true, connected, auth }
    }

    #[test]
    fn shows_the_tiles() {
        let mut host = quick(View::Main);
        let playing = |title: &str| Playing {
            title: title.into(),
            artist: "Someone".into(),
            is_playing: true,
            has_next: true,
            has_previous: false,
        };
        host.app.playing = Some(playing("A song"));
        host.app.screens = vec![Some(30), Some(70), None];
        host.app.shows_screens = true;
        host.save_picture("quick");
        let text = host.text();
        for part in ["Home", "Aeroplane mode", "A song", "82%, charging", "Left", "Middle"] {
            assert!(text.contains(part), "{part} isn't in {text}");
        }
        assert!(!text.contains("Right"), "that screen can't be changed");
    }

    #[test]
    fn asks_for_a_password() {
        let mut host = quick(View::Wifi);
        host.app.networks = Some(Ok(vec![network("Home", "Home", true), network("Cafe", "", false), network("Work", "", false)]));
        host.press(VK_TAB);
        host.click_on("CafeSecured");
        assert_eq!(host.focused().as_deref(), Some("Password"), "the password has the keyboard");
        host.write("secret");
        host.save_picture("wifi");
        assert_eq!(host.app.password, "secret");
        let tree = host.read_out();
        assert!(tree.nodes.iter().all(|(_, node)| node.value() != Some("secret")), "nobody reads it out");
        host.click_on("Connect automatically");
        assert!(!host.app.is_automatic);
        host.click_on("WorkSecured");
        assert!(host.text().contains("needs more than a password") && host.app.password.is_empty());
    }

    #[test]
    fn asks_twice_before_removing_a_device() {
        let mut host = quick(View::Bluetooth);
        let device = Device {
            name: "Buds".into(),
            ids: Vec::new(),
            container: GUID::zeroed(),
            connected: false,
            is_audio: true,
        };
        host.app.tiles = Some(Tiles { on: vec![("bluetooth", true)], ..Tiles::default() }.into());
        host.app.devices = Some(Ok(vec![device]));
        host.click_on("BudsPaired");
        host.save_picture("bluetooth");
        host.click_on("Remove");
        assert!(host.text().contains("Remove it?") && host.app.working.is_none());
        host.app.question = Some(Question::Match("123 456".into()));
        host.save_picture("pairing");
        assert!(host.text().contains("123 456"));
        host.click_on("Cancel");
        assert!(host.app.question.is_none());
    }

    #[test]
    fn a_slider_ends_with_its_app() {
        // No program has these names, so nothing of this PC changes.
        let mut host = quick(View::Sound);
        let app = |name: &str| (format!("driftglass test {name}"), 0.8);
        host.app.mixer = Some(vec![app("one"), app("two")]);
        host.save_picture("mixer");
        let at = host.middle_of("driftglass test one volume");
        host.hold(at);
        assert_eq!(host.app.mixer.as_ref().unwrap()[0].1, 0.5);
        host.app.mixer = Some(vec![app("two")]);
        host.save_picture("mixer-after");
        host.move_to((at.0 - 60.0, at.1));
        assert_eq!(host.app.mixer, Some(vec![app("two")]), "that one wasn't held");
    }

    #[test]
    fn has_the_other_pages() {
        let mut host = quick(View::Sound);
        host.save_picture("sound");
        assert!(host.text().contains("Spotify") && host.text().contains("Headphones"));
        host.click_on("Back");
        host.click_on("Project");
        host.save_picture("project");
        assert!(host.text().contains("Second screen only"));
    }
}
