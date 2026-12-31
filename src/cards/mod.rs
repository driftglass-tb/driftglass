//! Widgets that are drawn natively, described by Adaptive Cards. See docs/cards.md.
//!
//! For now each card is a window of its own, in its own process. A card says which data
//! it needs, and only shows that: there's no code in it.

mod card;
mod expression;
pub mod script;
mod sources;
mod value;
mod view;

use crate::canvas::*;
use crate::glass::{Glass, GlassMaker};
use crate::monitor::Monitor;
use crate::render::DOCK_RADIUS;
use crate::start::catalog::sha256;
use crate::start::extensions;
use crate::surface::Surface;
use crate::{AnyResult, peek, settings};
use script::worker::{Answer, Worker};
use script::{Need, Package};
use card::{Align, Color, Element, Kind, Text};
use sources::Source;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;
use value::Value;
use view::Painter;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("DriftglassCard");
const READY_MADE: [(&str, &str); 1] = [("system", include_str!("system.json"))];
/// Before the id of an extension, a `/` and the id of one of its widgets.
pub const EXTENSION: &str = "extension:";
/// Before the folder of a widget with a script.
pub const SCRIPT: &str = "script:";

/// In DIPs.
const PADDING: f32 = 14.0;
/// Above the docks.
const FIRST_GAP: (f32, f32) = (10.0, 80.0);
const TICK_MS: u32 = 1000;

/// From a background thread: there's something in `Card::arrivals`.
const WM_ARRIVED: u32 = WM_APP + 1;

struct Arrived {
    /// Which version of the file asked for it.
    version: usize,
    what: What,
}

enum What {
    /// From the source with this name.
    Data(String, Value),
    /// From the script.
    View(Answer),
}

struct Card {
    hwnd: HWND,
    /// Not for ready-made ones.
    file: Option<PathBuf>,
    /// The id of the extension that it's from.
    extension: Option<String>,
    /// Whether the file says what a script needs, and isn't a card itself.
    is_script: bool,
    /// When the file and its script were changed, if they're there. Nothing before the first look.
    changed: Option<[Option<SystemTime>; 2]>,
    /// Goes up when the card is replaced, so that data for the old one is ignored.
    version: usize,
    card: Value,
    sources: Vec<Source>,
    arrivals: (Sender<Arrived>, Receiver<Arrived>),
    /// What the sources gave, by their name.
    data: Vec<(String, Value)>,
    /// From the last time that the data could be filled in.
    items: Vec<Element>,
    /// Only for widgets with a script, which makes the items.
    worker: Option<Worker>,
    /// There's new data that the script hasn't had, because it was busy.
    is_waiting: bool,
    /// What's wrong with the file as it is now, and with filling in the data.
    file_error: Option<String>,
    data_error: Option<String>,
    glass: Option<(GlassMaker, Glass)>,
    tint: u32,
    painter: Painter,
    target: Target,
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

/// Not while it's already being used, because moving a window can call us again.
fn with_card(work: impl FnOnce(&mut Card)) {
    CARD.with(|card| {
        if let Ok(mut card) = card.try_borrow_mut()
            && let Some(card) = card.as_mut()
        {
            work(card);
        }
    });
}

/// Shows the card of an extension, in a process of its own.
pub fn open(which: &str) -> Result<(), String> {
    if !which.starts_with(EXTENSION) {
        return Err("Unknown widget.".into());
    }
    let exe = std::env::current_exe();
    exe.and_then(|exe| Command::new(exe).args(["--card", which]).spawn()).map_err(|error| error.to_string())?;
    // We got the click, so we're the one who can let it take focus.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    Ok(())
}

/// Shows a ready-made card by its name, one of an extension, or one from a file.
pub fn run(which: &str) -> AnyResult<()> {
    unsafe {
        let title = HSTRING::from(which);
        if let Ok(open) = FindWindowW(CLASS, &title) {
            let _ = SetForegroundWindow(open);
            return Ok(());
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _ = end_programs_with_this();
        let ready_made = READY_MADE.iter().find(|(name, _)| *name == which).map(|(_, json)| *json);
        let (mut file, mut extension) = (ready_made.is_none().then(|| PathBuf::from(which)), None);
        if let Some((id, widget)) = which.strip_prefix(EXTENSION).and_then(|name| name.split_once('/')) {
            (file, extension) = (Some(extensions::card(id, widget)?), Some(id.to_string()));
        }
        let folder = which.strip_prefix(SCRIPT).filter(|_| cfg!(debug_assertions));
        if let Some(folder) = folder {
            file = Some(PathBuf::from(folder).join(script::MANIFEST));
        }
        let glass = settings::transparency_effects()
            .then(|| GlassMaker::new().and_then(|maker| maker.make().map(|glass| (maker, glass))))
            .and_then(Result::ok);
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let (left, bottom) = first_position()?;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            CLASS,
            &title,
            WS_POPUP,
            left,
            bottom,
            0,
            0,
            glass.as_ref().map(|(_, glass)| glass.hwnd()),
            None,
            Some(instance),
            None,
        )?;
        peek::exempt(hwnd);

        let factory = create_factory()?;
        let mut card = Card {
            hwnd,
            file,
            extension,
            is_script: folder.is_some(),
            changed: None,
            version: 0,
            card: Value::Null,
            sources: Vec::new(),
            arrivals: channel(),
            data: Vec::new(),
            items: Vec::new(),
            worker: None,
            is_waiting: false,
            file_error: None,
            data_error: None,
            glass,
            tint: settings::glass_tint(),
            target: Target::new(&factory)?,
            painter: Painter::new(factory)?,
        };
        if let Some(json) = ready_made {
            card.load(json);
        }
        card.tick();
        let _ = ShowWindow(hwnd, SW_SHOW);
        if let Some((_, glass)) = &card.glass {
            glass.set_visible(true);
        }
        CARD.set(Some(card));
        SetTimer(Some(hwnd), 1, TICK_MS, None);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        CARD.take();
        Ok(())
    }
}

/// So that a provider that's still busy doesn't stay behind when the card closes.
unsafe fn end_programs_with_this() -> windows::core::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = size_of_val(&limits) as u32;
    unsafe {
        // Never closed here: Windows does that when this process ends.
        let job = CreateJobObjectW(None, None)?;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size)?;
        AssignProcessToJobObject(job, GetCurrentProcess())
    }
}

/// The left and bottom of a new card, next to the ones that are already there.
fn first_position() -> AnyResult<(i32, i32)> {
    let mut cursor = POINT::default();
    unsafe { GetCursorPos(&mut cursor) }?;
    let monitor = Monitor::get(unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) })
        .ok_or("Could not find the monitor.")?;
    let pixels = |dips: f32| (dips * monitor.dpi as f32 / 96.0) as i32;
    let mut left = monitor.bounds.left + pixels(FIRST_GAP.0);
    let mut other = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, other, CLASS, PCWSTR::null()) } {
        let mut area = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut area) }.is_ok() {
            left = left.max(area.right + pixels(FIRST_GAP.0));
        }
        other = Some(hwnd);
    }
    Ok((left, monitor.bounds.bottom - pixels(FIRST_GAP.1)))
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => with_card(Card::tick),
        WM_ARRIVED => with_card(Card::arrived),
        // It can be dragged by any part of it.
        WM_NCHITTEST => return LRESULT(HTCAPTION as isize),
        WM_NCLBUTTONDBLCLK => {}
        WM_MOVE => with_card(Card::place_glass),
        // Maybe on a monitor with another scale.
        WM_EXITSIZEMOVE | WM_DISPLAYCHANGE => with_card(Card::draw),
        WM_DPICHANGED => {}
        WM_NCRBUTTONUP => show_menu(hwnd),
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

fn show_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let mut at = POINT::default();
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Close"));
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(hwnd); // or it wouldn't close with a click elsewhere
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        if chosen.as_bool() {
            let _ = DestroyWindow(hwnd);
        }
    }
}

impl Card {
    /// Once a second: looks for changes to the file, and for data that's due.
    fn tick(&mut self) {
        let mut is_changed = self.items.is_empty();
        if let Some(file) = &self.file {
            let when = |file: &Path| file.metadata().and_then(|file| file.modified()).ok();
            let script = self.is_script.then(|| when(&file.with_file_name(script::SCRIPT))).flatten();
            let changed = [when(file), script];
            if self.changed != Some(changed) {
                self.changed = Some(changed);
                is_changed = true;
                let file = file.clone();
                if self.is_script {
                    if let Err(error) = self.load_script(file.parent().unwrap_or(&file)) {
                        self.file_error = Some(error);
                    }
                } else {
                    match std::fs::read_to_string(&file) {
                        Ok(json) => self.load(&json),
                        Err(error) => self.file_error = Some(format!("The card can’t be read: {error}")),
                    }
                }
            }
        }
        for source in &mut self.sources {
            let (hwnd, version, name) = (self.hwnd.0 as isize, self.version, source.name.clone());
            let arrivals = self.arrivals.0.clone();
            let send = move |data| {
                let _ = arrivals.send(Arrived { version, what: What::Data(name, data) });
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_ARRIVED, WPARAM(0), LPARAM(0)) };
            };
            if let Some(data) = source.refresh(send) {
                store(&mut self.data, &source.name, data);
                is_changed = true;
            }
        }
        if let Some(worker) = &self.worker {
            worker.check();
        }
        if is_changed {
            self.update();
        }
    }

    /// The card is then only for its size and what it needs.
    fn load_script(&mut self, folder: &Path) -> Result<(), String> {
        let Package { manifest, script } = Package::read(folder)?;
        let needs = manifest.get("needs");
        let sources = sources::read_needs(needs)?;
        let version = self.version + 1;
        let (hwnd, arrivals) = (self.hwnd.0 as isize, self.arrivals.0.clone());
        let send = move |answer| {
            let _ = arrivals.send(Arrived { version, what: What::View(answer) });
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_ARRIVED, WPARAM(0), LPARAM(0)) };
        };
        // Every widget its own, so that they can't reach each other.
        let name = sha256(folder.to_string_lossy().as_bytes()).map_err(|error| error.message())?;
        let worker = Worker::start(&format!("Driftglass.{}", &name[..32]), script, send);
        self.worker = Some(worker.map_err(|error| format!("The widget can’t be started: {error}"))?);
        let Value::Object(needs) = needs else { return Ok(()) };
        self.data = needs.iter().filter(|(_, need)| Need::can_fail(need)).map(|(name, _)| (name.clone(), script::loading())).collect();
        self.card = Value::object([("driftglass", Value::object([("size", manifest.get("size").clone())]))]);
        (self.sources, self.version, self.file_error, self.data_error) = (sources, version, None, None);
        Ok(())
    }

    /// Keeps showing the last version that worked if there's a mistake in this one.
    fn load(&mut self, json: &str) {
        if let Err(error) = self.try_load(json) {
            self.file_error = Some(error);
        }
    }

    fn try_load(&mut self, json: &str) -> Result<(), String> {
        let card = Value::parse(json).ok_or("This isn’t valid JSON.")?;
        card::check(card.get("body"))?;
        let sources = sources::read(&card, self.extension.as_deref())?;
        let asked = |card: &Value| card.get("driftglass").get("sources").clone();
        // Then the data it already has is still right.
        let is_same = asked(&card) == asked(&self.card);
        let data = if is_same { self.data.clone() } else { Vec::new() };
        card::build(&card, &Value::Object(data.clone()))?;
        // Nothing was changed until here, so a mistake leaves the last version as it was.
        if !is_same {
            self.sources = sources;
            self.version += 1;
        }
        (self.card, self.data, self.file_error) = (card, data, None);
        Ok(())
    }

    fn arrived(&mut self) {
        while let Ok(Arrived { version, what }) = self.arrivals.1.try_recv() {
            if version != self.version {
                continue;
            }
            match what {
                What::Data(name, data) => {
                    if let Some(source) = self.sources.iter_mut().find(|source| source.name == name) {
                        source.arrived();
                        store(&mut self.data, &name, data);
                        self.update();
                    }
                }
                What::View(answer) => {
                    if let Some(worker) = &mut self.worker {
                        worker.answered();
                    }
                    match answer.and_then(|view| card::from_view(&view)) {
                        Ok(items) => (self.items, self.data_error) = (items, None),
                        Err(error) => self.data_error = Some(error),
                    }
                    self.draw();
                    if self.is_waiting {
                        self.update();
                    }
                }
            }
        }
    }

    /// Fills in the data and draws it.
    fn update(&mut self) {
        if let Some(worker) = &mut self.worker {
            self.is_waiting = !worker.ask(&Value::Object(self.data.clone()));
        } else if self.card != Value::Null {
            match card::build(&self.card, &Value::Object(self.data.clone())) {
                Ok(items) => (self.items, self.data_error) = (items, None),
                Err(error) => self.data_error = Some(error),
            }
        }
        self.draw();
    }

    fn draw(&mut self) {
        let _ = self.try_draw();
    }

    fn try_draw(&mut self) -> AnyResult<()> {
        let monitor = Monitor::get(unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) })
            .ok_or("Could not find the monitor.")?;
        let (width, least) = match self.card.get("driftglass").get("size").text() {
            "small" => (168.0, 168.0),
            "large" => (352.0, 348.0),
            _ => (352.0, 168.0),
        };
        let mut placed = Vec::new();
        let inside = width - 2.0 * PADDING;
        let mut bottom = self.painter.place(&self.items, (PADDING, PADDING), inside, &mut placed)?;
        if let Some(error) = self.file_error.as_ref().or(self.data_error.as_ref()) {
            let text = Text {
                text: error.clone(),
                size: 11.5,
                bold: false,
                subtle: false,
                color: Color::Attention,
                align: Align::Left,
                wrap: true,
            };
            let error = [Element { spacing: 0.0, kind: Kind::Text(text) }];
            let top = if self.items.is_empty() { bottom } else { bottom + 8.0 };
            bottom = self.painter.place(&error, (PADDING, top), inside, &mut placed)?;
        }

        let scale = monitor.dpi as f32 / 96.0;
        let screen = monitor.bounds;
        let height = ((bottom + PADDING).max(least) * scale).ceil() as i32;
        let height = height.min(screen.bottom - screen.top);
        let surface = Surface::new((width * scale).round() as i32, height)?;
        let whole = rect(0.0, 0.0, width, height as f32 / scale);
        let tint = if self.glass.is_some() { glass_tint(self.tint) } else { SOLID_TINT };
        self.target.paint(&surface, monitor.dpi as f32, |target| {
            target.fill(whole, DOCK_RADIUS, &tint);
            target.outline(whole, DOCK_RADIUS, &EDGE_LINE);
            self.painter.paint(target, &placed);
        })?;

        // It grows upwards, so that it stays above the docks, and stays on the screen.
        let mut area = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut area) }?;
        let left = area.left.min(screen.right - surface.width).max(screen.left);
        let top = (area.bottom - height).min(screen.bottom - height).max(screen.top);
        surface.present(self.hwnd, left, top, 1.0)?;
        self.place_glass();
        Ok(())
    }

    fn place_glass(&mut self) {
        let mut area = RECT::default();
        if let Some((_, glass)) = &mut self.glass
            && unsafe { GetWindowRect(self.hwnd, &mut area) }.is_ok()
        {
            let monitor = unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) };
            let scale = Monitor::get(monitor).map_or(1.0, |monitor| monitor.dpi as f32 / 96.0);
            let _ = glass.place(area, DOCK_RADIUS * scale, 1.0);
        }
    }
}

fn store(all: &mut Vec<(String, Value)>, name: &str, data: Value) {
    match all.iter_mut().find(|(other, _)| other == name) {
        Some((_, old)) => *old = data,
        None => all.push((name.to_string(), data)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_made(name: &str) -> Value {
        Value::parse(READY_MADE.iter().find(|(other, _)| *other == name).unwrap().1).unwrap()
    }

    #[test]
    fn ready_made_cards_work_before_their_data() {
        for (name, _) in READY_MADE {
            let card = ready_made(name);
            assert_eq!(sources::read(&card, None).map(|sources| sources.len()), Ok(1), "{name}");
            assert!(!card::build(&card, &Value::Object(Vec::new())).unwrap().is_empty(), "{name}");
        }
    }
}
