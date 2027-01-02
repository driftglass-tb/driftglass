//! Widgets that are drawn natively, described by Adaptive Cards. See docs/cards.md.
//!
//! For now each card is a window of its own, in its own process. A card says which data
//! it needs, and only shows that: there's no code in it.

mod card;
mod controls;
mod drawing;
mod expression;
pub mod script;
mod sources;
pub mod value;
mod view;

use crate::canvas::*;
use crate::glass::{Glass, GlassMaker};
use crate::monitor::Monitor;
use crate::render::DOCK_RADIUS;
use crate::start::extensions;
use crate::surface::Surface;
use crate::touch::{self, Keyboard};
use crate::{AnyResult, peek, settings};
use script::saved::Saved;
use script::trust::{self, Blocked, Origin, Remembered};
use script::worker::{Answer, Worker};
use script::{Need, Package};
use card::{Align, Color, Element, Kind, Text};
use sources::{Arrival, Source};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use value::Value;
use view::{Painter, Placed, Use};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{ClientToScreen, MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_ESCAPE};
use windows::Win32::UI::Input::Touch::GESTURENOTIFYSTRUCT;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

pub const CLASS: PCWSTR = w!("DriftglassCard");
const READY_MADE: [(&str, &str); 1] = [("system", include_str!("system.json"))];
/// Before the id of an extension, a `/` and the id of one of its widgets.
pub const EXTENSION: &str = "extension:";
/// Before the name of an installed widget with a script.
pub const WIDGET: &str = "widget:";
/// Before the folder of one that's somewhere else, for whoever is making it.
pub const SCRIPT: &str = "script:";

/// After the name of one that was open before.
pub const AGAIN: &str = "--again";

/// In DIPs.
const PADDING: f32 = 14.0;
/// Beside the edge of the screen and other widgets.
const FIRST_GAP: f32 = 10.0;
const TICK_MS: u32 = 1000;

/// Of what a widget can do, at most on one page.
const LINES: usize = 6;
const BLOCKED: &str = "Driftglass has blocked this widget, because something is wrong with it.";
/// The screen is about to show something new, for what moves.
const WM_FRAME: u32 = WM_APP + 2;
/// The on-screen keyboard came or went.
const WM_KEYBOARD: u32 = WM_APP + 3;

/// Whether something moves, and whether the last `WM_FRAME` was handled.
static IS_MOVING: AtomicBool = AtomicBool::new(false);
static IS_HANDLED: AtomicBool = AtomicBool::new(true);

/// From a background thread: there's something in `Card::arrivals`.
const WM_ARRIVED: u32 = WM_APP + 1;

struct Arrived {
    /// Which version of the file asked for it.
    version: usize,
    what: What,
}

enum What {
    /// From the source with this name.
    From(String, Arrival),
    /// From the script.
    View(Answer),
    /// Whether the list of what's blocked arrived.
    Blocked(Result<(), String>),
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
    changed: Option<[Option<SystemTime>; 3]>,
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
    needs: Value,
    saved: Option<Saved>,
    /// There's something in `saved` that isn't in its file yet.
    is_unsaved: bool,
    /// What the script hasn't had yet: names of data that changed, and what was clicked.
    changes: Vec<String>,
    events: Vec<Value>,
    /// Where the script is from, and whether we're still asking if it may run.
    origin: Option<Origin>,
    is_asking: bool,
    /// The first line of what it can do that's shown, and how many fit.
    ask_from: usize,
    ask_count: usize,
    /// When to look at the list of what's blocked, and whether a new one is on its way.
    check_blocked: Instant,
    is_fetching: bool,
    /// It can't start without one.
    needs_list: bool,
    /// Our own settings of the widget are shown, instead of what's in it.
    in_settings: bool,
    settings_error: Option<String>,
    /// What's on the screen, and how it's used.
    placed: Vec<Placed>,
    usage: Use,
    /// How far each scrolled part is, by its name.
    scrolled: HashMap<String, f32>,
    /// The bar that's being dragged, by the name of its part, and where on it.
    dragged: Option<(String, f32)>,
    /// The part that a finger scrolls, by its name, and how far it was followed on the screen.
    swiped: Option<(String, i32)>,
    /// Missing if Windows doesn't have it.
    keyboard: Option<Keyboard>,
    /// How far the window is moved up for the on-screen keyboard, in pixels.
    raised: i32,
    /// What the inputs started with, to notice another value.
    given: HashMap<String, String>,
    /// The first half of a character that's being typed.
    half: Option<u16>,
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

/// Whether it's one from the widgets panel. Those come back after a restart.
fn is_from_panel(which: &str) -> bool {
    which.starts_with(EXTENSION) || which.starts_with(WIDGET)
}

/// Shows the card of an extension, in a process of its own.
pub fn open(which: &str) -> Result<(), String> {
    if !is_from_panel(which) {
        return Err("Unknown widget.".into());
    }
    let exe = std::env::current_exe();
    exe.and_then(|exe| Command::new(exe).args(["--card", which]).spawn()).map_err(|error| error.to_string())?;
    // We got the click, so we're the one who can let it take focus.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    Ok(())
}

/// Shows the widgets again that were open when Windows ended.
pub fn reopen(exe: &Path) {
    for (which, _) in settings::open_widgets() {
        let _ = Command::new(exe).args(["--card", &which, AGAIN]).spawn();
    }
}

/// One of those. It doesn't take focus, and one that's gone since then isn't an error.
pub fn run_again(which: &str) {
    let is_open = || unsafe { FindWindowW(CLASS, &HSTRING::from(which)) }.is_ok();
    let at = settings::open_widgets().into_iter().find(|(other, _)| other == which).map(|(_, at)| at);
    if let Some(at) = at
        && is_from_panel(which)
        && !is_open()
        && show(which, Some(at)).is_err()
    {
        settings::forget_open_widget(which);
    }
}

/// Shows a ready-made card by its name, one of an extension, or one from a file.
pub fn run(which: &str) -> AnyResult<()> {
    show(which, None)
}

/// `at` is its left and bottom, if it's one that was open before.
fn show(which: &str, at: Option<(i32, i32)>) -> AnyResult<()> {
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
        let folder = match which.strip_prefix(WIDGET) {
            Some(name) => Some(script::installed::find(name)?),
            None => which.strip_prefix(SCRIPT).map(PathBuf::from),
        };
        if let Some(folder) = &folder {
            file = Some(folder.join(script::MANIFEST));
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
        let (left, bottom) = match at {
            Some(at) => at,
            None => first_position()?,
        };
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            CLASS,
            &title,
            WS_POPUP,
            left,
            bottom - 1,
            1, // so that it's on one monitor, also at the very bottom of that
            1,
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
            needs: Value::Null,
            saved: None,
            is_unsaved: false,
            changes: Vec::new(),
            events: Vec::new(),
            origin: None,
            is_asking: false,
            ask_from: 0,
            ask_count: 1,
            check_blocked: Instant::now(),
            is_fetching: false,
            needs_list: false,
            in_settings: false,
            settings_error: None,
            placed: Vec::new(),
            usage: Use::default(),
            scrolled: HashMap::new(),
            dragged: None,
            swiped: None,
            keyboard: Keyboard::new(hwnd, WM_KEYBOARD).ok(),
            raised: 0,
            given: HashMap::new(),
            half: None,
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
        let _ = ShowWindow(hwnd, if at.is_some() { SW_SHOWNOACTIVATE } else { SW_SHOW });
        remember_place(hwnd);
        if let Some((_, glass)) = &card.glass {
            glass.set_visible(true);
        }
        CARD.set(Some(card));
        SetTimer(Some(hwnd), 1, TICK_MS, None);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message); // for what's typed
            DispatchMessageW(&message);
        }
        if let Some(mut card) = CARD.take() {
            card.save();
        }
        // Someone closed it. When Windows ends, it doesn't get here.
        if is_from_panel(which) {
            settings::forget_open_widget(which);
        }
        Ok(())
    }
}

/// For after a restart. Its bottom, because it grows upwards.
fn remember_place(hwnd: HWND) {
    let (mut area, mut title) = (RECT::default(), [0u16; 512]);
    let length = unsafe { GetWindowTextW(hwnd, &mut title) } as usize;
    let which = String::from_utf16_lossy(&title[..length]);
    if is_from_panel(&which) && unsafe { GetWindowRect(hwnd, &mut area) }.is_ok() {
        settings::save_open_widget(&which, (area.left, area.bottom));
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
    let mut left = monitor.bounds.left + pixels(FIRST_GAP);
    let mut other = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, other, CLASS, PCWSTR::null()) } {
        let mut area = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut area) }.is_ok() {
            left = left.max(area.right + pixels(FIRST_GAP));
        }
        other = Some(hwnd);
    }
    Ok((left, monitor.bounds.bottom - monitor.above_docks()))
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_FRAME => {
            IS_HANDLED.store(true, Ordering::Relaxed);
            with_card(|card| {
                if card.refresh_sources() {
                    card.update();
                }
            });
        }
        WM_TIMER => with_card(Card::tick),
        WM_ARRIVED => with_card(Card::arrived),
        // It can be dragged by any part of it.
        WM_NCHITTEST => {
            let mut over = false;
            // Only what's inside gets swipes, so that's what a part that scrolls is.
            with_card(|card| over = card.is_over_control(point(lp)) || card.scrolls_at(point(lp)).is_some());
            return LRESULT(if over { HTCLIENT } else { HTCAPTION } as isize);
        }
        WM_MOUSEMOVE => with_card(|card| card.mouse_moved(point(lp), wp.0 & MK_LBUTTON.0 as usize != 0)),
        // This one has a place on the screen, and not in the window.
        WM_MOUSEWHEEL => with_card(|card| card.wheel(point(lp), (wp.0 >> 16) as i16)),
        WM_MOUSELEAVE => with_card(Card::mouse_left),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = point(lp);
            let mut at = POINT { x, y };
            let _ = unsafe { ClientToScreen(hwnd, &mut at) };
            let mut is_used = true;
            with_card(|card| is_used = card.is_over_control((at.x, at.y)));
            if is_used || touch::is_touch() {
                with_card(|card| card.mouse_down((x, y)));
            } else {
                // Between what's in a part that scrolls, a mouse drags the card like elsewhere.
                let place = LPARAM(((at.y as u16 as isize) << 16) | at.x as u16 as isize);
                return unsafe { DefWindowProcW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), place) };
            }
        }
        WM_GESTURENOTIFY => {
            let place = unsafe { &*(lp.0 as *const GESTURENOTIFYSTRUCT) };
            with_card(|card| card.touched((place.ptsLocation.x as i32, place.ptsLocation.y as i32)));
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
        WM_GESTURE => {
            let Some(swipe) = touch::swipe(lp) else {
                return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            };
            with_card(|card| card.swipe(swipe.at.1, swipe.is_new));
        }
        WM_KEYBOARD => with_card(Card::rise),
        WM_LBUTTONUP => with_card(|card| card.mouse_up(point(lp))),
        WM_CAPTURECHANGED => with_card(|card| (card.usage.pressed, card.dragged) = (None, None)),
        WM_CHAR => with_card(|card| card.typed(wp.0 as u16)),
        WM_KEYDOWN => {
            let mut is_used = false;
            with_card(|card| is_used = card.key(VIRTUAL_KEY(wp.0 as u16)));
            if !is_used && wp.0 == VK_ESCAPE.0 as usize {
                let _ = unsafe { DestroyWindow(hwnd) };
            }
        }
        WM_NCLBUTTONDBLCLK => {}
        WM_MOVE => with_card(Card::place_glass),
        // Maybe on a monitor with another scale.
        WM_EXITSIZEMOVE => {
            with_card(|card| {
                card.raised = 0; // this is where it's wanted now
                card.draw();
            });
            remember_place(hwnd);
        }
        WM_DISPLAYCHANGE => with_card(Card::draw),
        WM_DPICHANGED => {}
        WM_NCRBUTTONUP | WM_RBUTTONUP => show_menu(hwnd),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// Until nothing moves anymore. Timers aren't regular enough for this.
fn send_frames(hwnd: HWND) {
    IS_MOVING.store(true, Ordering::Relaxed);
    let hwnd = hwnd.0 as isize;
    std::thread::spawn(move || {
        while IS_MOVING.load(Ordering::Relaxed) {
            // Waits for the next one. Without a screen it doesn't.
            if unsafe { DwmFlush() }.is_err() {
                std::thread::sleep(Duration::from_millis(100));
            }
            if IS_HANDLED.swap(false, Ordering::Relaxed) {
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_FRAME, WPARAM(0), LPARAM(0)) };
            }
        }
    });
}

fn point(lp: LPARAM) -> (i32, i32) {
    (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32)
}

fn show_menu(hwnd: HWND) {
    let mut has_settings = false;
    let mut is_own = false;
    with_card(|card| {
        has_settings = card.has_settings();
        is_own = card.origin.as_ref().is_some_and(|origin| origin.level == trust::Level::Own);
    });
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let mut at = POINT::default();
        if is_own {
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 3, w!("Development"));
        }
        if has_settings {
            let _ = AppendMenuW(menu, MF_STRING, 2, w!("Settings"));
        }
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Close"));
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(hwnd); // or it wouldn't close with a click elsewhere
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        match chosen.0 {
            1 => {
                let _ = DestroyWindow(hwnd);
            }
            2 => with_card(Card::open_settings),
            _ => {}
        }
    }
}

impl Card {
    /// Once a second: looks for changes to the file, and for data that's due.
    fn tick(&mut self) {
        let mut is_changed = self.items.is_empty();
        if let Some(file) = &self.file {
            let when = |file: &Path| file.metadata().and_then(|file| file.modified()).ok();
            let other = |name: &str| self.is_script.then(|| when(&file.with_file_name(name))).flatten();
            let changed = [when(file), other(script::SCRIPT), other(script::SIGNATURE)];
            if self.changed != Some(changed) {
                self.changed = Some(changed);
                is_changed = true;
                let file = file.clone();
                if self.is_script {
                    if let Err(error) = self.load_script(file.parent().unwrap_or(&file)) {
                        // Nothing of a package that isn't right keeps running.
                        self.stop_script();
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
        is_changed |= self.refresh_sources();
        if let Some(worker) = &self.worker {
            worker.check();
        }
        if self.is_script && Instant::now() > self.check_blocked {
            self.check_blocked = Instant::now() + Duration::from_secs(60);
            let is_ours = self.origin.as_ref().is_some_and(|origin| origin.level != trust::Level::Own);
            if (is_ours || self.needs_list) && !self.is_fetching && Blocked::saved().is_none_or(|(_, is_old)| is_old) {
                self.get_blocked();
            }
            // Maybe another widget got a new one.
            self.stop_if_blocked();
        }
        self.save();
        if is_changed {
            self.update();
        }
    }

    /// Whether there's something new.
    fn refresh_sources(&mut self) -> bool {
        let mut is_changed = false;
        for source in &mut self.sources {
            let (hwnd, version, name) = (self.hwnd.0 as isize, self.version, source.name.clone());
            let arrivals = self.arrivals.0.clone();
            let send = move |arrival| {
                let _ = arrivals.send(Arrived { version, what: What::From(name.clone(), arrival) });
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_ARRIVED, WPARAM(0), LPARAM(0)) };
            };
            if let Some(data) = source.refresh(self.saved.as_ref(), send) {
                self.changes.push(source.name.clone());
                store(&mut self.data, &source.name, data);
                is_changed = true;
            }
        }
        is_changed
    }

    fn get_blocked(&mut self) {
        self.is_fetching = true;
        let (hwnd, arrivals) = (self.hwnd.0 as isize, self.arrivals.0.clone());
        std::thread::spawn(move || {
            let _ = arrivals.send(Arrived { version: 0, what: What::Blocked(Blocked::fetch()) });
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_ARRIVED, WPARAM(0), LPARAM(0)) };
        });
    }

    fn blocked_arrived(&mut self, result: Result<(), String>) {
        self.is_fetching = false;
        match result {
            Ok(()) if self.needs_list => self.changed = None, // it was waiting for this
            Ok(()) => self.stop_if_blocked(),
            Err(error) if self.needs_list => {
                self.file_error = Some(error);
                self.draw();
            }
            _ => {}
        }
    }

    /// Without reading the package again, because that could have been changed.
    fn stop_if_blocked(&mut self) {
        let is_blocked = |origin: &Origin| Blocked::saved().is_some_and(|(list, _)| list.has(origin));
        if self.origin.as_ref().is_some_and(is_blocked) {
            self.stop_script();
            self.file_error = Some(BLOCKED.into());
            self.draw();
        }
    }

    /// Stops the last one, if there is one, and shows nothing of it.
    fn stop_script(&mut self) {
        self.save();
        (self.worker, self.saved, self.origin) = (None, None, None);
        (self.is_asking, self.ask_from, self.needs_list) = (false, 0, false);
        self.items.clear();
        self.sources.clear();
        self.data_error = None;
        self.version += 1;
        IS_MOVING.store(false, Ordering::Relaxed);
        self.show_settings(false);
    }

    /// The card is then only for its size and what it needs.
    fn load_script(&mut self, folder: &Path) -> Result<(), String> {
        let package = Package::read(folder)?;
        let remembered = Remembered::load()?;
        let origin = trust::origin(&package, script::signature(folder).as_deref(), &remembered)?;
        sources::read_needs(package.manifest.get("needs"))?;
        Saved::new(package.manifest.get("needs"))?;
        if origin.level != trust::Level::Own {
            let Some((blocked, _)) = Blocked::saved() else {
                self.stop_script();
                self.file_error = Some("Checking if this widget is blocked…".into());
                (self.needs_list, self.check_blocked) = (true, Instant::now());
                return Ok(());
            };
            if blocked.has(&origin) {
                return Err(BLOCKED.into());
            }
        }
        script::installed::note(folder, &origin, &remembered);
        let Package { manifest, script, .. } = package;
        if !remembered.allows(&origin, manifest.get("needs")) {
            self.stop_script();
            (self.card, self.origin, self.is_asking, self.file_error) = (manifest, Some(origin), true, None);
            return Ok(());
        }
        let needs = manifest.get("needs");
        let sources = sources::read_needs(needs)?;
        let pictures = script::images::read(manifest.get("images"))?;
        self.painter.change_images(&self.target, pictures, |_| false).map_err(|error| error.message())?;
        // Every widget its own, so that they can't reach each other.
        let name = &origin.private_name();
        self.save();
        let saved = Saved::load(name, needs)?;
        let version = self.version + 1;
        let (hwnd, arrivals) = (self.hwnd.0 as isize, self.arrivals.0.clone());
        let send = move |answer| {
            let _ = arrivals.send(Arrived { version, what: What::View(answer) });
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_ARRIVED, WPARAM(0), LPARAM(0)) };
        };
        let worker = Worker::start(&format!("Driftglass.{name}"), script, send);
        self.worker = Some(worker.map_err(|error| format!("The widget can’t be started: {error}"))?);
        (self.needs, self.origin, self.is_asking) = (needs.clone(), Some(origin), false);
        let Value::Object(needs) = needs else { return Ok(()) };
        let loading = needs.iter().filter(|(_, need)| Need::can_fail(need));
        self.data = loading.map(|(name, _)| (name.clone(), script::loading())).collect();
        self.data.extend(saved.for_script());
        self.changes = self.data.iter().map(|(name, _)| name.clone()).collect();
        self.events.clear();
        self.show_settings(saved.is_incomplete());
        self.saved = Some(saved);
        let is_moving = sources.iter().any(Source::is_fast);
        if is_moving && !IS_MOVING.load(Ordering::Relaxed) {
            send_frames(self.hwnd);
        } else {
            IS_MOVING.store(is_moving, Ordering::Relaxed);
        }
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
            if let What::Blocked(result) = what {
                self.blocked_arrived(result);
                continue;
            }
            if version != self.version {
                continue;
            }
            match what {
                What::Blocked(_) => {}
                What::From(name, Arrival::Data(data, more)) => {
                    let source = self.sources.iter_mut().find(|source| source.name == name);
                    // It's only asked again when its images are there too.
                    if source.is_some_and(|source| if more { !source.is_old() } else { source.arrived() }) {
                        self.changes.push(name.clone());
                        store(&mut self.data, &name, data);
                        self.update();
                    }
                }
                What::From(name, Arrival::Images(images)) => {
                    let Some(source) = self.sources.iter_mut().find(|source| source.name == name) else { continue };
                    source.images = images.known;
                    if source.has_images_after() {
                        source.arrived();
                    }
                    let known: Vec<&String> = self.sources.iter().flat_map(|source| &source.images).map(|(name, _)| name).collect();
                    let _ = self.painter.change_web_images(&self.target, images.new, |name| known.iter().any(|known| *known == name));
                    self.draw();
                }
                What::View(answer) => {
                    if let Some(worker) = &mut self.worker {
                        worker.answered();
                    }
                    let answer = answer.and_then(|answer| {
                        self.store(answer.get("saved"))?;
                        card::from_view(&answer)
                    });
                    match answer {
                        Ok(items) => (self.items, self.data_error) = (items, None),
                        Err(error) => self.data_error = Some(error),
                    }
                    self.draw();
                    if !self.changes.is_empty() || !self.events.is_empty() {
                        self.update();
                    }
                }
            }
        }
    }

    /// Fills in the data and draws it.
    fn update(&mut self) {
        if let Some(worker) = &mut self.worker {
            let is_new = |(name, _): &&(String, Value)| self.changes.contains(name);
            let data = Value::Object(self.data.iter().filter(is_new).cloned().collect());
            if worker.ask(&Value::object([("data", data), ("events", Value::List(self.events.clone()))])) {
                self.changes.clear();
                self.events.clear();
            }
            // Otherwise it's busy, and gets this with the next one.
            if !self.items.is_empty() && !self.in_settings {
                return; // there's nothing new to draw until it answers
            }
        } else if self.card != Value::Null && !self.is_script {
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
            _ if self.is_asking => (352.0, 168.0),
            "small" => (168.0, 168.0),
            "large" => (352.0, 348.0),
            _ => (352.0, 168.0),
        };
        self.painter.lowest = (monitor.bounds.bottom - monitor.bounds.top) as f32 * 96.0 / monitor.dpi as f32 - PADDING;
        let mut placed = Vec::new();
        let inside = width - 2.0 * PADDING;
        let ours = if self.is_asking {
            // As many as fit, so that the buttons are always there.
            let most = self.painter.lowest - PADDING;
            self.ask_count = LINES;
            loop {
                let view = self.ask_view();
                let bottom = self.painter.place(&view, (PADDING, PADDING), inside, &mut Vec::new())?;
                if bottom <= most || self.ask_count == 1 {
                    break Some(view);
                }
                self.ask_count -= 1;
            }
        } else {
            self.in_settings.then(|| self.settings_view())
        };
        let items = ours.as_ref().unwrap_or(&self.items);
        let mut bottom = self.painter.place(items, (PADDING, PADDING), inside, &mut placed)?;
        let error = if self.in_settings { None } else { self.data_error.as_ref() };
        if let Some(error) = self.file_error.as_ref().or(error).or(self.settings_error.as_ref()) {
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
            let top = if items.is_empty() { bottom } else { bottom + 8.0 };
            bottom = self.painter.place(&error, (PADDING, top), inside, &mut placed)?;
        }

        view::scroll(&mut placed, &self.scrolled);
        self.show_controls(placed);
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
            self.painter.paint(target, &self.placed, &self.usage);
        })?;

        // It grows upwards, so that it stays above the docks, and stays on the
        // screen, except for what's moved off it by the on-screen keyboard.
        let mut area = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut area) }?;
        let left = area.left.min(screen.right - surface.width).max(screen.left);
        let top = (area.bottom - height).min(screen.bottom - height).max(screen.top - self.raised);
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
