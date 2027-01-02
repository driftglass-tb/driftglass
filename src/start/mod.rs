//! Our own start menu: opens with the Windows key and finds what's typed.
//!
//! It has a thread to itself, so the docks and the menu never wait for each other.
//! Finding files and loading icons happens on two more.

mod above;
pub mod act;
mod calc;
pub mod catalog;
pub mod extensions;
pub mod field;
mod hook;
mod memory;
mod search;
mod sources;
mod view;

use crate::accent::Accent;
use crate::glass::{Glass, GlassMaker};
use crate::layout::DOCK_GAP;
use crate::monitor::Monitor;
use crate::{app_windows, icons, peek};
use crate::settings::{self, Style};
use crate::surface::Surface;
use crate::touch::{self, Keyboard};
use extensions::{Command, Launch};
use field::Field;
pub use hook::set_enabled;
pub fn native_taskbar_pins() -> Vec<(String, String)> { sources::taskbar_pins() }
/// Starts an app, by its path or its place in the shell.
pub fn open_app(target: String) { act::open(target, false) }
/// Runs a program with its arguments.
pub fn run_command(command: &str) { act::run(search::Runner::Direct, command, false) }
use memory::Memory;
use search::{Action, App, Entry, Icon, Power, Scope, Sources};
use sources::{Files, Picture};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use view::{COLUMNS, Direction, HEIGHT, Look, Page, Painter, Pictures, RADIUS, ROW, ROWS, SEARCH, View, WIDTH};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

/// Between the menu and the dock, in DIPs.
const GAP: f32 = 8.0;
/// How long the list of apps is used before looking for new ones.
const FRESH: Duration = Duration::from_secs(30);

const WM_TOGGLE: u32 = WM_APP + 1;
/// A background thread has found something.
const WM_FOUND: u32 = WM_APP + 2;
/// The on-screen keyboard came or went.
const WM_KEYBOARD: u32 = WM_APP + 3;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static OPEN: AtomicBool = AtomicBool::new(false);
/// Goes up when what's typed changes, so that extensions stop looking for the old text.
static QUESTION: AtomicU32 = AtomicU32::new(0);

pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Can be used from any thread.
pub fn toggle() {
    let hwnd = HWND(WINDOW.load(Ordering::Relaxed) as _);
    let _ = unsafe { PostMessageW(Some(hwnd), WM_TOGGLE, WPARAM(0), LPARAM(0)) };
}

/// Waits until it has closed. Does nothing if it isn't open.
pub fn close() {
    if is_open() {
        let hwnd = HWND(WINDOW.load(Ordering::Relaxed) as _);
        unsafe { SendMessageTimeoutW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 200, None) };
    }
}

/// Gets everything ready in the background. The Windows key stays as it is until then.
pub fn start() {
    std::thread::spawn(|| {
        if run().is_err() {
            hook::set_enabled(false);
        }
    });
}

fn run() -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let menu = Menu::new()?;
        let hwnd = menu.hwnd;
        MENU.set(Some(menu));
        WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
        hook::set_enabled(settings::own_start_menu());
        hook::start();
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message); // makes characters of keys
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

enum Found {
    Apps(Vec<App>),
    Commands(Vec<Command>),
    /// From extensions, for the question with this number.
    Answers(u32, Vec<Entry>),
    Picture(String, Option<Picture>),
    /// For this query.
    Files(String, Vec<Entry>),
    Recent(Vec<Entry>),
}

enum ShellJob {
    Apps,
    Picture(String, i32),
}

struct Question {
    number: u32,
    launches: Vec<Launch>,
}

enum FileJob {
    Find(String),
    Recent,
    Commands,
}

struct Menu {
    hwnd: HWND,
    glass: Option<Glass>,
    _glass_maker: Option<GlassMaker>,
    surface: Option<Surface>,
    painter: Painter,
    monitor: Option<Monitor>,
    accent: Accent,
    shell: Sender<ShellJob>,
    file_finder: Sender<FileJob>,
    asker: Sender<Question>,
    found: Receiver<Found>,

    memory: Memory,
    apps: Vec<App>,
    apps_from: Option<Instant>,
    /// Of the extensions that are turned on.
    commands: Vec<Command>,
    /// What their programs found. `None` while they're still looking.
    answers: Option<Vec<Entry>>,
    pictures: Pictures,
    recent: Vec<Entry>,
    /// Files that fit the query.
    files: Vec<Entry>,
    /// The open windows, while looking for one.
    windows: Option<Vec<Entry>>,

    field: Field,
    /// Showing every app instead of the pinned ones.
    all_apps: bool,
    entries: Vec<Entry>,
    /// The first one that's visible.
    first: usize,
    page: Page,
    chosen: Option<usize>,
    /// The user went to it, so it stays chosen when more is found.
    went_there: bool,
    /// Was asked whether to do this, and when.
    confirming: Option<(Power, Instant)>,
    /// The first half of a character that comes in two parts.
    half_character: Option<u16>,
    /// What had focus before.
    previous: HWND,
    last_mouse: POINT,
    /// How far a swipe has been followed, in pixels from the top of the screen.
    swiped_to: i32,
    /// Missing if Windows doesn't have it.
    keyboard: Option<Keyboard>,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

/// Calls that come in while we're already busy are skipped.
fn with_menu<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    MENU.with(|menu| menu.try_borrow_mut().ok()?.as_mut().map(f))
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_TOGGLE => {
            with_menu(|menu| if is_open() { menu.close(true) } else { menu.open() });
        }
        WM_FOUND => {
            with_menu(Menu::take_found);
        }
        WM_ACTIVATE if wp.0 as u16 as u32 == WA_INACTIVE => {
            with_menu(|menu| menu.close(false));
        }
        WM_CLOSE => {
            with_menu(|menu| menu.close(true));
        }
        WM_CHAR => {
            with_menu(|menu| menu.typed(wp.0 as u16));
        }
        WM_KEYDOWN => {
            let is_repeat = lp.0 & (1 << 30) != 0;
            with_menu(|menu| menu.key(VIRTUAL_KEY(wp.0 as u16), is_repeat));
        }
        WM_MOUSEMOVE => {
            with_menu(|menu| menu.mouse_moved(at));
        }
        WM_LBUTTONUP => {
            with_menu(|menu| {
                if touch::is_touch() && menu.is_on_search(at) {
                    menu.show_keyboard();
                }
                if let Some(index) = menu.item_at(at) {
                    menu.choose(Some(index));
                    menu.act(index, false);
                }
            });
        }
        WM_RBUTTONUP => show_options(hwnd, at),
        WM_MOUSEWHEEL => {
            with_menu(|menu| menu.scroll(if (wp.0 >> 16) as i16 > 0 { -3 } else { 3 }));
        }
        WM_GESTURE => {
            let Some(swipe) = touch::swipe(lp) else {
                return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            };
            with_menu(|menu| menu.swiped(swipe.at.1, swipe.is_new));
        }
        WM_KEYBOARD => {
            with_menu(|menu| if is_open() { menu.draw() });
        }
        WM_DPICHANGED => {} // placed when it opens
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

const OPTION_PIN: i32 = 1;
const OPTION_ADMIN: i32 = 2;
const OPTION_FOLDER: i32 = 3;

/// The right-click menu. Not inside `with_menu`, because messages keep arriving.
fn show_options(hwnd: HWND, at: (i32, i32)) {
    let entry = with_menu(|menu| {
        let index = menu.item_at(at)?;
        menu.choose(Some(index));
        let entry = menu.page.items[index].entry.clone();
        let id = menu.id_of(&entry);
        let pinned = id.as_ref().is_some_and(|id| menu.memory.pins.contains(id));
        Some((entry, id, pinned))
    });
    let Some(Some((entry, id, pinned))) = entry else { return };
    let pin = (OPTION_PIN, if pinned { "Unpin" } else { "Pin" });
    let options: &[(i32, &str)] = match entry.action {
        Action::App(_) => &[
            pin,
            (OPTION_ADMIN, "Run as administrator"),
        ],
        Action::Run(..) => &[(OPTION_ADMIN, "Run as administrator")],
        Action::File(_) => &[(OPTION_FOLDER, "Show in folder")],
        _ if id.is_some() => &[pin],
        _ => return,
    };
    let choice = unsafe {
        let Ok(popup) = CreatePopupMenu() else { return };
        for (id, text) in options {
            let _ = AppendMenuW(popup, MF_STRING, *id as usize, &HSTRING::from(*text));
        }
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
        let choice = TrackPopupMenu(popup, flags, cursor.x, cursor.y, None, hwnd, None).0;
        let _ = DestroyMenu(popup);
        choice
    };
    with_menu(|menu| match (choice, &entry.action) {
        (OPTION_PIN, _) => {
            if let Some(id) = &id {
                menu.memory.toggle_pin(id);
                menu.refresh();
            }
        }
        (OPTION_ADMIN, Action::App(id)) => {
            act::open(format!("shell:AppsFolder\\{id}"), true);
            menu.close(false);
        }
        (OPTION_ADMIN, Action::Run(runner, command)) => {
            act::run(*runner, command, true);
            menu.close(false);
        }
        (OPTION_FOLDER, Action::File(path)) => {
            act::show_in_folder(path);
            menu.close(false);
        }
        _ => {}
    });
}

/// A background thread that answers jobs, newest first. `make` runs on that thread.
fn worker<J: Send + 'static, F: FnMut(J) -> Found>(
    window: isize,
    found: Sender<Found>,
    make: impl FnOnce() -> F + Send + 'static,
) -> Sender<J> {
    let (sender, jobs) = channel::<J>();
    std::thread::spawn(move || {
        // The shell only finds the icons of ordinary programs from this kind of thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let mut answer = make();
        let mut waiting = Vec::new();
        loop {
            if waiting.is_empty() {
                let Ok(job) = jobs.recv() else { return };
                waiting.push(job);
            }
            waiting.extend(jobs.try_iter());
            let Some(job) = waiting.pop() else { continue };
            if found.send(answer(job)).is_err() {
                return;
            }
            let hwnd = HWND(window as _);
            let _ = unsafe { PostMessageW(Some(hwnd), WM_FOUND, WPARAM(0), LPARAM(0)) };
        }
    });
    sender
}

impl Menu {
    fn new() -> Result<Self> {
        let glass_maker = GlassMaker::new().ok();
        let glass = glass_maker.as_ref().and_then(|maker| maker.make().ok());
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: w!("DriftglassStart"),
                ..Default::default()
            };
            RegisterClassW(&class);
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                class.lpszClassName,
                w!("Start"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                glass.as_ref().map(Glass::hwnd),
                None,
                Some(instance),
                None,
            )?
        };
        peek::exempt(hwnd);
        let _ = touch::watch_swipes(hwnd);

        let (sender, found) = channel();
        let window = hwnd.0 as isize;
        let shell = worker(window, sender.clone(), || |job| match job {
            ShellJob::Apps => Found::Apps(sources::apps()),
            ShellJob::Picture(name, size) => {
                let picture = sources::picture(&name, size);
                Found::Picture(name, picture)
            }
        });
        let asker = worker(window, sender.clone(), || |question: Question| {
            let is_wanted = || QUESTION.load(Ordering::Relaxed) == question.number;
            let launches = question.launches.iter();
            let answers = launches.flat_map(|launch| launch.results(is_wanted)).collect();
            Found::Answers(question.number, answers)
        });
        let file_finder = worker(window, sender, || {
            let mut files = Files::new();
            move |job| match job {
                FileJob::Find(query) => {
                    let entries = files.find(&query);
                    Found::Files(query, entries)
                }
                FileJob::Commands => Found::Commands(extensions::commands()),
                FileJob::Recent => Found::Recent(sources::recent_files(ROWS)),
            }
        });
        let _ = shell.send(ShellJob::Apps);
        let _ = file_finder.send(FileJob::Recent);
        let _ = file_finder.send(FileJob::Commands);
        Ok(Self {
            hwnd,
            glass,
            _glass_maker: glass_maker,
            surface: None,
            painter: Painter::new()?,
            monitor: None,
            accent: Accent::load(),
            shell,
            file_finder,
            asker,
            found,
            memory: Memory::load(),
            apps: Vec::new(),
            apps_from: None,
            commands: Vec::new(),
            answers: None,
            pictures: Pictures::new(),
            recent: Vec::new(),
            files: Vec::new(),
            windows: None,
            field: Field::default(),
            all_apps: false,
            entries: Vec::new(),
            first: 0,
            page: Page::default(),
            chosen: None,
            went_there: false,
            confirming: None,
            half_character: None,
            previous: HWND::default(),
            last_mouse: POINT::default(),
            swiped_to: 0,
            keyboard: Keyboard::new(hwnd, WM_KEYBOARD).ok(),
        })
    }

    fn open(&mut self) {
        let mut cursor = POINT::default();
        let monitor = unsafe {
            let _ = GetCursorPos(&mut cursor);
            Monitor::get(MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST))
        };
        let Some(monitor) = monitor else { return };
        // Not so big in Touch mode that it no longer fits.
        let room = monitor.bounds.bottom - monitor.bounds.top - monitor.above_docks();
        let largest = (room as f32 * 96.0 / (GAP + HEIGHT)) as u32;
        let monitor = Monitor { dpi: monitor.for_fingers(settings::touch_mode()).dpi.min(largest).max(monitor.dpi), ..monitor };
        if self.monitor.is_none_or(|old| old.dpi != monitor.dpi) {
            self.pictures.clear(); // they need another size
        }
        self.monitor = Some(monitor);
        self.last_mouse = cursor; // only counts once it moves
        self.accent = Accent::load();
        self.all_apps = false;
        self.field.clear();
        self.files.clear();
        if self.apps_from.is_none_or(|time| time.elapsed() > FRESH) {
            let _ = self.shell.send(ShellJob::Apps);
        }
        let _ = self.file_finder.send(FileJob::Recent);
        let _ = self.file_finder.send(FileJob::Commands); // they may have been edited

        OPEN.store(true, Ordering::Relaxed);
        self.start_over();
        unsafe {
            self.previous = GetForegroundWindow();
            if let Some(glass) = &self.glass {
                glass.set_visible(true);
            }
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            // Windows only gives focus to who had the last input, so this makes that us.
            let nothing = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
            SendInput(&[nothing], size_of::<INPUT>() as i32);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }
    }

    /// `give_back`: focus goes to what had it before.
    fn close(&mut self, give_back: bool) {
        if !OPEN.swap(false, Ordering::Relaxed) {
            return;
        }
        QUESTION.fetch_add(1, Ordering::Relaxed); // nobody waits for the answers now
        if let Some(keyboard) = &self.keyboard {
            keyboard.hide();
        }
        unsafe {
            if give_back && !self.previous.is_invalid() {
                let _ = SetForegroundWindow(self.previous);
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        if let Some(glass) = &mut self.glass {
            glass.remove();
        }
        self.surface = None;
        self.painter.rest();
        if self.pictures.len() > 200 {
            self.pictures.clear();
        }
        self.confirming = None;
    }

    fn take_found(&mut self) {
        let mut changed = false;
        while let Ok(found) = self.found.try_recv() {
            match found {
                Found::Apps(mut apps) => {
                    for app in &mut apps {
                        app.uses += self.memory.starts.get(&app.id).unwrap_or(&0);
                    }
                    self.apps = apps;
                    self.apps_from = Some(Instant::now());
                    changed = true;
                }
                Found::Commands(commands) => {
                    if self.commands != commands {
                        self.commands = commands;
                        self.ask_extensions();
                        changed = true;
                    }
                }
                Found::Answers(number, answers) => {
                    if number == QUESTION.load(Ordering::Relaxed) {
                        self.answers = Some(answers);
                        changed = true;
                    }
                }
                Found::Picture(name, picture) => {
                    self.pictures.insert(name, picture);
                }
                Found::Recent(recent) => {
                    changed |= self.recent != recent;
                    self.recent = recent;
                }
                Found::Files(query, files) => {
                    if self.wanted_files() == Some(&query) {
                        changed |= self.files != files;
                        self.files = files;
                    }
                }
            }
        }
        if changed {
            self.refresh();
        } else if is_open() {
            self.draw();
        }
    }

    /// Shows something else, from the top.
    fn start_over(&mut self) {
        self.first = 0;
        self.chosen = None;
        self.went_there = false;
        self.confirming = None;
        self.refresh();
    }

    /// Works out what to show, and shows it.
    fn refresh(&mut self) {
        let before = self.chosen.and_then(|index| Some(self.page.items.get(index)?.entry.clone()));
        let (scope, rest) = Scope::of(&self.field.text);
        if scope != Scope::Windows {
            self.windows = None;
        } else if self.windows.is_none() {
            self.windows = Some(self.open_windows());
        }
        if let Some(asked) = extensions::asked(&self.commands, &self.field.text) {
            self.entries = asked.entries;
            let is_looking = !asked.launches.is_empty() && self.answers.is_none();
            self.entries.extend(self.answers.iter().flatten().cloned());
            // Not while more is coming, or Enter could search the web by accident.
            if !is_looking && !rest.is_empty() {
                self.entries.push(search::web(rest));
            }
        } else if !self.field.text.trim().is_empty() {
            let files = if self.wanted_files().is_none() { &self.recent } else { &self.files };
            let windows = self.windows.as_deref().unwrap_or_default();
            let from = Sources { apps: &self.apps, commands: &self.commands, windows, files };
            self.entries = search::find_in(scope, rest, from);
        } else if self.all_apps {
            let entry = |app: &App| Entry { detail: String::new(), ..app.entry() };
            self.entries = self.apps.iter().map(entry).collect();
        } else {
            self.entries.clear();
        }
        self.lay_out();
        if self.went_there || self.is_home() {
            let is_same = |item: &view::Placed| Some(&item.entry) == before.as_ref();
            self.chosen = self.page.items.iter().position(is_same);
        }
        if self.chosen.is_none() && !self.is_home() && !self.entries.is_empty() {
            self.chosen = Some(0);
        }
        self.get_pictures();
        if is_open() {
            self.draw();
        }
    }

    /// What to look for among files, if anything.
    fn wanted_files(&self) -> Option<&str> {
        if extensions::asked(&self.commands, &self.field.text).is_some() {
            return None;
        }
        let (scope, rest) = Scope::of(&self.field.text);
        (matches!(scope, Scope::Everything | Scope::Files) && !rest.is_empty()).then_some(rest)
    }

    /// Asks the programs of extensions, if this starts with one of their keywords.
    fn ask_extensions(&mut self) {
        let number = QUESTION.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        self.answers = None;
        if let Some(asked) = extensions::asked(&self.commands, &self.field.text)
            && !asked.launches.is_empty()
        {
            let _ = self.asker.send(Question { number, launches: asked.launches });
        }
    }

    /// What it's pinned by, if it can be.
    fn id_of(&self, entry: &Entry) -> Option<String> {
        match &entry.action {
            Action::App(id) => Some(id.clone()),
            _ => self.commands.iter().find(|command| command.entry() == *entry).map(|command| command.id.clone()),
        }
    }

    /// The one that was used last comes first.
    fn open_windows(&self) -> Vec<Entry> {
        let entry = |(hwnd, title): (HWND, String)| {
            let (program, id) = icons::shell_names(hwnd);
            let app = id.and_then(|id| self.apps.iter().find(|app| app.id.eq_ignore_ascii_case(&id)));
            let program = program.unwrap_or_default();
            let (detail, icon) = match app {
                Some(app) => (app.name.clone(), app.entry().icon),
                None => {
                    let file = std::path::Path::new(&program).file_stem().unwrap_or_default();
                    (file.to_string_lossy().into_owned(), Icon::Shell(program))
                }
            };
            Entry { title, detail, icon, action: Action::Window(hwnd.0 as isize) }
        };
        app_windows::list().into_iter().map(entry).collect()
    }

    fn is_home(&self) -> bool {
        self.field.text.trim().is_empty() && !self.all_apps
    }

    fn lay_out(&mut self) {
        self.page = if !self.is_home() {
            self.first = self.first.min(self.entries.len().saturating_sub(ROWS));
            let (scope, rest) = Scope::of(&self.field.text);
            let asked = extensions::asked(&self.commands, &self.field.text);
            let is_looking = self.answers.is_none() && asked.is_some_and(|asked| !asked.launches.is_empty());
            let note = if is_looking { "Looking…" } else { scope.note(rest) };
            Page::list(&self.entries, self.first, note)
        } else {
            let by_id = |id: &String| {
                let app = self.apps.iter().find(|app| app.id == *id).map(App::entry);
                app.or_else(|| self.commands.iter().find(|command| command.id == *id).map(Command::entry))
            };
            let pins = self.memory.pins.iter().filter_map(by_id).collect();
            let is_used = |app: &&App| app.uses > 0 && !self.memory.pins.contains(&app.id);
            let mut used: Vec<&App> = self.apps.iter().filter(is_used).collect();
            used.sort_by_key(|app| std::cmp::Reverse(app.uses));
            let used = used.into_iter().take(2 * COLUMNS).map(App::entry).collect();
            Page::home(pins, used, self.recent.clone())
        };
    }

    /// Asks for the icons that are missing.
    fn get_pictures(&mut self) {
        let dpi = self.monitor.map_or(96, |monitor| monitor.dpi as i32);
        // The last job is done first.
        for item in self.page.items.iter().rev() {
            if let Icon::Shell(name) = &item.entry.icon
                && !self.pictures.contains_key(name)
            {
                self.pictures.insert(name.clone(), None);
                let _ = self.shell.send(ShellJob::Picture(name.clone(), 32 * dpi / 96));
            }
        }
    }

    fn draw(&mut self) {
        let Some(monitor) = self.monitor else { return };
        let dpi = monitor.dpi as f32;
        let pixels = |dips: f32| (dips * dpi / 96.0).round() as i32;
        let glass = self.glass.as_ref().filter(|_| settings::transparency_effects());
        let question = self.confirming.map(|(power, _)| match power {
            Power::Restart => "Restart now? Choose it again",
            Power::SignOut => "Sign out now? Choose it again",
            _ => "Shut down now? Choose it again",
        });
        let view = View {
            page: &self.page,
            query: &self.field.text,
            caret: self.field.caret,
            hint: if self.all_apps { "All apps" } else { "Search apps, files and settings" },
            scope: Scope::of(&self.field.text).0.name(),
            tip: if self.is_home() { search::PREFIXES } else { "" },
            chosen: self.chosen,
            question,
            accent: self.accent.color(),
            glass: glass.map(|_| settings::glass_tint()),
        };
        if self.painter.draw(&mut self.surface, dpi, &view, &self.pictures).is_err() {
            return;
        }
        let Some(surface) = &self.surface else { return };

        let screen = monitor.bounds;
        let below = match settings::load_style() {
            Style::Bar => monitor.bar_height(),
            // The gap above them is added below.
            // They have a scale of their own.
            Style::Dock => Monitor::get(monitor.handle).unwrap_or(monitor).above_docks() - pixels(DOCK_GAP),
        };
        let left = (screen.left + screen.right - pixels(WIDTH)) / 2;
        let mut bottom = screen.bottom - below;
        // It can be on another screen.
        if let Some(keyboard) = self.keyboard.as_ref().and_then(Keyboard::area)
            && unsafe { IntersectRect(&mut RECT::default(), &keyboard, &screen) }.as_bool()
        {
            bottom = bottom.min(keyboard.top);
        }
        let top = (bottom - pixels(GAP + HEIGHT)).max(screen.top);
        let _ = surface.present(self.hwnd, left, top, 1.0);
        let area = RECT { left, top, right: left + surface.width, bottom: top + surface.height };
        if let Some(under) = &mut self.glass {
            if view.glass.is_some() {
                let _ = under.place(area, RADIUS * dpi / 96.0, 1.0);
                under.set_visible(true);
            } else {
                under.remove();
            }
        }
    }

    // ------------------------------------------------------------ input

    fn choose(&mut self, index: Option<usize>) {
        if self.chosen != index {
            self.chosen = index;
            self.went_there = true;
            self.confirming = None;
            self.draw();
        }
    }

    fn typed(&mut self, unit: u16) {
        // Characters such as emoji arrive as two messages.
        let units = match (self.half_character.take(), unit) {
            (_, 0xD800..=0xDBFF) => {
                self.half_character = Some(unit);
                return;
            }
            (Some(first), 0xDC00..=0xDFFF) => vec![first, unit],
            _ => vec![unit],
        };
        let text = String::from_utf16_lossy(&units);
        if text.chars().any(char::is_control) || (text == " " && self.field.text.is_empty()) {
            return; // those are handled as keys
        }
        self.field.insert(&text);
        self.query_changed();
    }

    fn query_changed(&mut self) {
        self.all_apps = false;
        if let Some(query) = self.wanted_files().map(str::to_string) {
            // Until the new ones arrive, those that still fit stay where they are.
            self.files.retain(|file| search::score(&query, &file.title).is_some());
            let _ = self.file_finder.send(FileJob::Find(query));
        } else {
            self.files.clear();
        }
        self.ask_extensions();
        self.start_over();
    }

    fn key(&mut self, key: VIRTUAL_KEY, is_repeat: bool) {
        let is_down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
        let control = is_down(VK_CONTROL);
        let typing = !self.field.text.is_empty();
        match key {
            VK_ESCAPE if self.confirming.is_some() => {
                self.confirming = None;
                self.draw();
            }
            VK_ESCAPE if typing || self.all_apps => {
                self.field.clear();
                self.query_changed();
            }
            VK_ESCAPE => self.close(true),
            // Holding it must not also answer the question it leads to.
            VK_RETURN if !is_repeat => {
                if let Some(index) = self.chosen {
                    self.act(index, control && is_down(VK_SHIFT));
                }
            }
            VK_UP => self.go(Direction::Up),
            VK_DOWN => self.go(Direction::Down),
            VK_TAB if is_down(VK_SHIFT) => self.go(Direction::Up),
            VK_TAB => self.go(Direction::Down),
            VK_NEXT => self.scroll(ROWS as i32),
            VK_PRIOR => self.scroll(-(ROWS as i32)),
            // With text, these move through the text.
            VK_LEFT if !typing => self.go(Direction::Left),
            VK_RIGHT if !typing => self.go(Direction::Right),
            VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
                match key {
                    VK_LEFT => self.field.left(),
                    VK_RIGHT => self.field.right(),
                    VK_HOME => self.field.home(),
                    _ => self.field.end(),
                }
                self.draw();
            }
            VK_BACK if typing => {
                if control { self.field.delete_word() } else { self.field.backspace() }
                self.query_changed();
            }
            VK_DELETE if typing => {
                self.field.delete();
                self.query_changed();
            }
            VK_V if control => {
                if let Some(text) = act::pasted(self.hwnd) {
                    self.field.insert(text.trim());
                    self.query_changed();
                }
            }
            _ => {}
        }
    }

    fn go(&mut self, direction: Direction) {
        let Some(from) = self.chosen else {
            return self.choose(Some(0));
        };
        // At the edge of a longer list, the list moves instead.
        let is_row = self.page.items.get(from).is_some_and(|item| item.look == Look::Row);
        if is_row && !self.is_home() {
            let last = ROWS - 1;
            if direction == Direction::Down && from == last && self.first + ROWS < self.entries.len() {
                return self.scroll(1);
            }
            if direction == Direction::Up && from == 0 && self.first > 0 {
                return self.scroll(-1);
            }
        }
        if let Some(next) = self.page.next(from, direction) {
            self.choose(Some(next));
        }
    }

    /// Moves a longer list by this many rows.
    fn scroll(&mut self, rows: i32) {
        let first = self.first.saturating_add_signed(rows as isize);
        let first = first.min(self.entries.len().saturating_sub(ROWS));
        if first != self.first {
            self.first = first;
            self.confirming = None;
            self.lay_out();
            self.get_pictures();
            self.draw();
        }
    }

    /// Moves a longer list along with a finger.
    fn swiped(&mut self, y: i32, is_new: bool) {
        let Some(monitor) = self.monitor else { return };
        if is_new {
            self.swiped_to = y;
        }
        let row = ROW * monitor.dpi as f32 / 96.0;
        let rows = ((self.swiped_to - y) as f32 / row) as i32;
        if rows != 0 {
            self.swiped_to -= (rows as f32 * row) as i32;
            self.scroll(rows);
        }
    }

    fn is_on_search(&self, (x, y): (i32, i32)) -> bool {
        self.monitor.is_some_and(|monitor| SEARCH.contains(monitor.to_dips(x), monitor.to_dips(y)))
    }

    fn show_keyboard(&self) {
        if let Some(keyboard) = &self.keyboard {
            keyboard.show();
        }
    }

    fn item_at(&self, (x, y): (i32, i32)) -> Option<usize> {
        let monitor = self.monitor?;
        self.page.at(monitor.to_dips(x), monitor.to_dips(y))
    }

    fn mouse_moved(&mut self, at: (i32, i32)) {
        // This also arrives when the menu appears or changes under a mouse at rest.
        let mut cursor = POINT::default();
        if unsafe { GetCursorPos(&mut cursor) }.is_err() || cursor == self.last_mouse {
            return;
        }
        self.last_mouse = cursor;
        if let Some(index) = self.item_at(at) {
            self.choose(Some(index));
        }
    }

    fn act(&mut self, index: usize, as_admin: bool) {
        let Some(item) = self.page.items.get(index) else { return };
        match item.entry.action.clone() {
            Action::AllApps => {
                self.all_apps = !self.all_apps;
                self.field.clear();
                return self.start_over();
            }
            Action::Power(power) if power.needs_confirming() => {
                let asked = self.confirming.filter(|(asked, _)| *asked == power);
                let Some((_, since)) = asked else {
                    self.confirming = Some((power, Instant::now()));
                    return self.draw();
                };
                // A double click isn't an answer.
                if since.elapsed() < Duration::from_millis(600) {
                    return;
                }
                act::power(power);
            }
            Action::Power(power) => act::power(power),
            Action::App(id) => {
                self.memory.count_start(&id);
                if let Some(app) = self.apps.iter_mut().find(|app| app.id == id) {
                    app.uses += 1;
                }
                act::open(format!("shell:AppsFolder\\{id}"), as_admin);
            }
            Action::File(path) | Action::Go(path) => act::open(path, false),
            Action::Launch(launch) => act::launch(launch),
            Action::Type(text) => {
                self.field.clear();
                self.field.insert(&text);
                return self.query_changed();
            }
            Action::Open(page) => act::open(page.to_string(), false),
            Action::Run(runner, command) => act::run(runner, &command, as_admin),
            Action::Window(hwnd) => app_windows::activate(HWND(hwnd as _)),
            Action::Web(query) => act::search_web(&query),
            Action::Copy(text) => {
                act::copy(self.hwnd, &text);
                return self.close(true);
            }
        }
        self.close(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a real desktop: run with `--ignored`. Never shows the menu.
    #[test]
    #[ignore]
    fn extensions_answer_while_typing() {
        let folder = std::env::temp_dir().join(format!("driftglass-menu-{}", std::process::id()));
        // Nothing else in the tests that's ignored needs this.
        unsafe { std::env::set_var("APPDATA", &folder) };
        extensions::create("Tools").unwrap();
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let mut menu = Menu::new().unwrap();
        let wait = |menu: &mut Menu, is_done: &dyn Fn(&Menu) -> bool| {
            let since = Instant::now();
            while !is_done(menu) {
                assert!(since.elapsed() < Duration::from_secs(15), "nothing arrived");
                std::thread::sleep(Duration::from_millis(10));
                menu.take_found();
            }
        };
        let write = |menu: &mut Menu, text: &str| text.encode_utf16().for_each(|unit| menu.typed(unit));
        wait(&mut menu, &|menu| !menu.commands.is_empty());

        write(&mut menu, "gh");
        assert_eq!(menu.entries[0].title, "Search GitHub for …");
        menu.act(0, false);
        assert_eq!(menu.field.text, "gh ", "waits for what to search");
        write(&mut menu, "rust");
        let titles = |menu: &Menu| menu.entries.iter().map(|entry| entry.title.clone()).collect::<Vec<_>>();
        assert_eq!(titles(&menu), ["Search GitHub for rust", "Search the web for “gh rust”"]);

        menu.field.clear();
        menu.query_changed();
        write(&mut menu, "ps power");
        assert!(menu.entries.is_empty(), "Enter does nothing until there are answers");
        wait(&mut menu, &|menu| menu.answers.is_some());
        assert!(titles(&menu)[0].to_lowercase().starts_with("power"), "{:?}", titles(&menu));

        // Pinned like an app, and still there after typing something else.
        let command = menu.commands[0].clone();
        assert_eq!(menu.id_of(&command.entry()), Some(command.id.clone()));
        menu.memory.toggle_pin(&command.id);
        menu.field.clear();
        menu.query_changed();
        assert_eq!(menu.page.items[0].entry.title, "Open the Tools folder");
        let _ = std::fs::remove_dir_all(folder);
    }
}
