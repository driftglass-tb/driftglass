//! The docks (or the full-width bar): follow the mouse, track open windows,
//! handle clicks.

use crate::accent::Accent;
use crate::aim::{Aim, Point};
use crate::dock::{Dock, FRAME_TIMER, MOUSE_LEFT};
use crate::glass::{Glass, GlassMaker};
use crate::icons::{self, IconLoader};
use crate::layout::{CORNER_ZONE, EDGE_ZONE_HEIGHT, HINT_ZONE, Item, Kind, Layout};
use crate::monitor::{Monitor, Reservation};
use crate::order::Order;
use crate::render::{DOCK_RADIUS, Renderer, View};
use crate::preview::Preview;
use crate::settings::{self, Hotkey, Style};
use crate::status::{self, Attention};
use crate::tray::{self, Click, OwnedIcon};
use crate::tray_panel::{PanelIcon, TrayPanel};
use crate::weather::Weather;
use crate::widgets::Widgets;
use crate::{AnyResult, app_windows, panel, start, taskbar, touch};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const TICK_MS: u32 = 100;
/// Windows tells us when windows change; this catches anything it misses.
const FULL_REFRESH_TICKS: u32 = 20;
const WIDGET_TICKS: u32 = 10;

/// How long the docks stay out after a tap on one. The mouse stays where the tap was, so it
/// can't tell when the finger is done.
const TOUCH_LINGER: Duration = Duration::from_secs(4);
/// The same, while there are windows to choose from.
const PICK_LINGER: Duration = Duration::from_secs(10);
/// How far a finger has to swipe to bring out the docks or tuck them away, in DIPs.
const SWIPE: f32 = 20.0;

/// How far the dock slides while appearing, in DIPs.
const SLIDE: f32 = 16.0;
/// Hints sit on top of apps, so they're see-through.
const HINT_OPACITY: f32 = 0.75;

/// Index in `Bar::docks`. The full-width bar uses the main one's window.
const MAIN: usize = 0;
const CLOCK: usize = 1;
const WIDGETS: usize = 2;

/// Extra time for the mouse to arrive after the dock has opened early.
const ARRIVAL_TIME: Duration = Duration::from_millis(300);
const AIM_MS: u32 = 15;

/// How long the mouse has to be on a button before the first preview. After that,
/// moving to another button shows its preview at once.
const PREVIEW_DELAY: Duration = Duration::from_millis(350);
/// Time to get from the button into the preview.
const PREVIEW_LINGER: Duration = Duration::from_millis(250);
/// How long the mouse has to be in the preview to show the window at full size.
const PEEK_DELAY: Duration = Duration::from_millis(200);

/// How long the Windows key has to be held to bring out the docks.
const HOLD_TIME: Duration = Duration::from_millis(350);
/// A key that does nothing. Pressing it with the Windows key tells Windows that this
/// wasn't just a tap, so that letting go doesn't open Start.
pub const NO_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// A flashing button goes on. Windows' name for it isn't in our bindings.
const HSHELL_FLASH: u32 = HSHELL_REDRAW | HSHELL_HIGHBIT;

/// How far the mouse has to go sideways before it's a drag and not a click, in DIPs.
const DRAG_START: f32 = 6.0;
/// How quickly buttons slide to their new place: the time to get about two thirds there.
const SLIDE_TIME: f32 = 0.045;
const SLIDE_MS: u32 = 10;

/// In the `wParam` of mouse messages, while the left button is down.
const MK_LBUTTON: usize = 1;

const TICK_TIMER: usize = 1;
// 2 is `dock::FRAME_TIMER`.
const AIM_TIMER: usize = 3;
const SLIDE_TIMER: usize = 4;

const MENU_CLOSE_WINDOW: i32 = 1;
const MENU_SWITCH: i32 = 2;
const MENU_SETTINGS: i32 = 3;
const MENU_EXIT: i32 = 4;
const MENU_PIN: i32 = 5;
const MENU_UNPIN: i32 = 6;

/// From the settings window: something in the registry has changed.
const WM_RELOAD: u32 = WM_APP + 1;
/// From the settings window: use this shortcut. Answers 1 if that worked.
const WM_SET_HOTKEY: u32 = WM_APP + 2;
const TITLE: PCWSTR = w!("Driftglass");

/// Tells the running docks to read their settings again.
pub fn reload() {
    if let Ok(hwnd) = unsafe { FindWindowW(w!("DriftglassBar"), TITLE) } {
        let _ = unsafe { PostMessageW(Some(hwnd), WM_RELOAD, WPARAM(0), LPARAM(0)) };
    }
}

/// Asks the running docks to use another shortcut. False if it's taken.
pub fn change_hotkey(hotkey: Hotkey) -> bool {
    let mut worked = 0;
    unsafe {
        let Ok(hwnd) = FindWindowW(w!("DriftglassBar"), TITLE) else { return false };
        let (modifiers, key) = (WPARAM(hotkey.modifiers.0 as usize), LPARAM(hotkey.key as isize));
        let result = Some(&raw mut worked);
        SendMessageTimeoutW(hwnd, WM_SET_HOTKEY, modifiers, key, SMTO_ABORTIFHUNG, 1000, result);
    }
    worked == 1
}

unsafe fn register(hwnd: HWND, hotkey: Hotkey) -> windows::core::Result<()> {
    unsafe { RegisterHotKey(Some(hwnd), 1, hotkey.modifiers | MOD_NOREPEAT, hotkey.key) }
}

/// An app with windows.
pub struct Task {
    /// See `icons::app_of`.
    app: String,
    /// In the order they were opened.
    pub windows: Vec<Window>,
    /// The one that was used last.
    front: HWND,
    pub icon: Option<IWICBitmapSource>,
    pub bitmap: Option<ID2D1Bitmap>,
    pub pinned: bool,
    pub pinned_title: Option<String>,
    /// Other identifiers for this app, such as its executable path and app ID.
    aliases: Vec<String>,
    pub status: Status,
    /// How far its button is from its place, while it's dragged or sliding. In DIPs.
    pub offset: f32,
}

/// What's shown on top of an app's button.
#[derive(Default)]
pub struct Status {
    /// The small icon that the app put there.
    source: Option<Arc<OwnedIcon>>,
    pub badge: Option<IWICBitmapSource>,
    pub badge_bitmap: Option<ID2D1Bitmap>,
    /// Used when there's no icon. Empty for just a dot.
    pub number: Option<String>,
    /// One of its windows wants to be looked at.
    pub attention: bool,
}

pub struct Window {
    pub hwnd: HWND,
    pub title: String,
}

impl Task {
    /// Everything it's known by. Which one is `app` depends on how it was found first.
    fn ids(&self) -> Vec<String> {
        let others = self.aliases.iter().filter(|id| **id != self.app);
        std::iter::once(&self.app).chain(others).cloned().collect()
    }
    pub fn has(&self, hwnd: HWND) -> bool {
        self.windows.iter().any(|window| window.hwnd == hwnd)
    }
    pub fn title(&self) -> &str {
        let front = self.windows.iter().find(|window| window.hwnd == self.front);
        front.or(self.windows.first()).map_or_else(
            || self.pinned_title.as_deref().unwrap_or(""),
            |window| &window.title,
        )
    }
}

/// What a pinned app is called while it isn't open.
fn pinned_name(app: &str) -> Option<String> {
    let path = std::path::Path::new(app);
    let file_name = || path.file_stem().map(|name| name.to_string_lossy().into_owned());
    // Anything else is an id, which the Start menu may know the name of.
    if path.is_absolute() { file_name() } else { icons::name_of_app(app).or_else(file_name) }
}

/// The left button is down on an app's button.
struct Drag {
    app: String,
    /// Where on the button it's held, from its left edge, in DIPs.
    grab: f32,
    /// Where the mouse went down, in DIPs.
    from: f32,
    /// It has moved far enough to not be a click.
    moving: bool,
}

struct Bar {
    docks: [Dock; 3],
    /// Windows' transparency effects are on.
    transparency: bool,
    glass_tint: u32,
    /// In percent of what suits the screen.
    dock_size: u32,
    touch_mode: bool,
    accent: Accent,
    hotkey: Hotkey,
    _glass_maker: Option<GlassMaker>,
    widgets: Widgets,
    renderer: Renderer,
    icons: IconLoader,
    tasks: Vec<Task>,
    order: Order,
    drag: Option<Drag>,
    last_slide: Instant,
    front_to_back: Vec<HWND>,
    active: HWND,
    attention: Attention,
    time: String,
    date: String,
    style: Style,
    /// Nothing is maximized on this monitor, so the docks stay out.
    pinned: bool,
    /// The main dock was called up, which brings the others out with it.
    all_out: bool,
    /// Since when the Windows key is down.
    win_since: Option<Instant>,
    /// It's being used for a shortcut, so it doesn't count as held.
    win_shortcut: bool,
    /// It was held for long enough, and still is.
    win_held: bool,
    /// A fullscreen app is showing on this monitor.
    fullscreen: bool,
    /// Whether to show the time over fullscreen apps.
    fullscreen_time: bool,
    aim: Aim,
    last_cursor: POINT,
    /// Where a finger last touched us, and until when that counts as the mouse being there.
    touched: Option<(POINT, Instant)>,
    /// Where a finger began to swipe over a dock, in pixels from the top, until that did something.
    swiped_from: Option<i32>,
    /// The app that was tapped to choose one of its windows from the preview.
    picking: Option<String>,
    tray: TrayPanel,
    preview: Preview,
    /// The app whose button the mouse is on, and since when.
    preview_for: Option<(String, Instant)>,
    /// When the mouse was last somewhere that keeps the preview up.
    preview_wanted: Instant,
    /// Since when the mouse is in the preview.
    in_preview: Option<Instant>,
    /// Its button was clicked, so no preview until the mouse has been elsewhere.
    preview_muted: Option<String>,
    /// The monitor we're on, with the scaling of the docks.
    monitor: Option<Monitor>,
    last_under_mouse: HMONITOR,
    reservation: Reservation,
    ticks: u32,
    menu_open: bool,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
    /// Set by window events; the next tick rebuilds the task list.
    static WINDOWS_CHANGED: Cell<bool> = const { Cell::new(true) };
    /// The message Explorer broadcasts when its taskbar is created.
    static EXPLORER_STARTED: Cell<u32> = const { Cell::new(0) };
    /// What Windows sends when something happens to a window.
    static SHELL_HOOK: Cell<u32> = const { Cell::new(0) };
    /// True while the user has switched back to the Windows taskbar.
    static USING_WINDOWS_TASKBAR: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` on the bar. Windows can call us back in the middle of a call we
/// made ourselves; those nested calls are skipped rather than run.
fn with_bar<R>(f: impl FnOnce(&mut Bar) -> R) -> Option<R> {
    BAR.with(|bar| {
        let mut bar = bar.try_borrow_mut().ok()?;
        let bar = bar.as_mut()?;
        let result = f(bar);
        bar.redraw_if_needed();
        Some(result)
    })
}

/// Creates the hidden bar window and registers the shortcut.
pub fn create() -> AnyResult<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("DriftglassBar"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let glass_maker = GlassMaker::new().ok();
        let new_window = |title, owner| CreateWindowExW(
            // Never takes focus, so clicking a task knows which window was active.
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class.lpszClassName,
            title,
            WS_POPUP,
            0,
            0,
            0,
            0,
            owner,
            None,
            Some(instance),
            None,
        );
        let new_dock = |title| -> windows::core::Result<Dock> {
            let glass = glass_maker.as_ref().and_then(|maker| maker.make().ok());
            Ok(Dock::new(new_window(title, glass.as_ref().map(Glass::hwnd))?, glass))
        };
        let docks = [
            new_dock(TITLE)?,
            new_dock(w!("Driftglass clock"))?,
            new_dock(w!("Driftglass widgets"))?,
        ];
        for dock in &docks {
            let _ = touch::watch_vertical_swipes(dock.hwnd);
        }
        let hwnd = docks[MAIN].hwnd;
        let hotkey = Hotkey::load();
        register(hwnd, hotkey)
            .map_err(|_| format!("Could not register {hotkey}; another app is using it."))?;

        let bar = Bar {
            docks,
            tray: TrayPanel::new(glass_maker.as_ref(), Some(tray_proc))?,
            preview: Preview::new(glass_maker.as_ref(), Some(preview_proc))?,
            preview_for: None,
            preview_wanted: Instant::now(),
            in_preview: None,
            preview_muted: None,
            transparency: settings::transparency_effects(),
            glass_tint: settings::glass_tint(),
            dock_size: settings::dock_size(),
            touch_mode: settings::touch_mode(),
            accent: Accent::load(),
            hotkey,
            _glass_maker: glass_maker,
            widgets: Widgets::new(),
            renderer: Renderer::new()?,
            icons: IconLoader::new()?,
            tasks: Vec::new(),
            order: Order::load(),
            drag: None,
            last_slide: Instant::now(),
            front_to_back: Vec::new(),
            active: HWND::default(),
            attention: Attention::default(),
            time: String::new(),
            date: String::new(),
            style: settings::load_style(),
            pinned: false,
            all_out: false,
            win_since: None,
            win_shortcut: false,
            win_held: false,
            fullscreen: false,
            fullscreen_time: settings::fullscreen_time(),
            aim: Aim::new(settings::aim_speed()),
            last_cursor: POINT::default(),
            touched: None,
            swiped_from: None,
            picking: None,
            monitor: None,
            last_under_mouse: HMONITOR::default(),
            reservation: Reservation::new(hwnd),
            ticks: 0,
            menu_open: false,
        };
        BAR.set(Some(bar));
        EXPLORER_STARTED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        SHELL_HOOK.set(RegisterWindowMessageW(w!("SHELLHOOK")));
        let _ = RegisterShellHookWindow(hwnd); // without it nothing asks for attention
        Ok(hwnd)
    }
}

/// Shows the bar and runs until the user exits.
pub fn run(hwnd: HWND) {
    unsafe {
        for (first, last) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ] {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            SetWinEventHook(first, last, None, Some(on_window_event), 0, 0, flags);
        }
        with_bar(Bar::tick);
        SetTimer(Some(hwnd), TICK_TIMER, TICK_MS, None);
        SetTimer(Some(hwnd), AIM_TIMER, AIM_MS, None);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        // Release graphics objects before COM goes away with the thread.
        BAR.take();
    }
}

unsafe extern "system" fn on_window_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 || child != 0 {
        return;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if !root.is_invalid() && root != hwnd {
        return; // a control inside a window
    }
    WINDOWS_CHANGED.set(true);
    // Explorer brings its taskbar back now and then; hide it again right away.
    if event == EVENT_OBJECT_SHOW && !USING_WINDOWS_TASKBAR.get() {
        taskbar::hide();
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    note_touch(msg);
    match msg {
        WM_TIMER if wp.0 == FRAME_TIMER => {
            with_bar(|bar| bar.animate(hwnd));
        }
        WM_TIMER => {
            with_bar(match wp.0 {
                AIM_TIMER => |bar: &mut Bar| {
                    bar.watch_win_key();
                    bar.watch_aim();
                },
                TICK_TIMER => Bar::tick,
                SLIDE_TIMER => Bar::slide,
                _ => |_: &mut Bar| {},
            });
        }
        WM_HOTKEY => switch_taskbar(),
        WM_RELOAD => {
            with_bar(Bar::reload);
        }
        WM_SET_HOTKEY => {
            let hotkey = Hotkey::new(wp.0 as u32, lp.0 as u32);
            let worked = hotkey.and_then(|hotkey| with_bar(|bar| bar.set_hotkey(hotkey)));
            return LRESULT(worked.unwrap_or(false) as isize);
        }
        WM_SETTINGCHANGE => {
            with_bar(|bar| {
                let on = settings::transparency_effects();
                if bar.transparency != on {
                    bar.transparency = on;
                    bar.redraw_all();
                }
            });
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // Position and scale are both handled when drawing.
        WM_DPICHANGED => {}
        WM_MOUSEMOVE => {
            let held = wp.0 & MK_LBUTTON != 0;
            with_bar(|bar| {
                if !held {
                    bar.end_drag();
                }
                if !bar.drag_to(at) {
                    bar.mouse_moved(hwnd, at);
                }
            });
        }
        MOUSE_LEFT => {
            with_bar(|bar| {
                if !bar.is_moving_task() {
                    bar.dock(hwnd).pressed = None;
                    bar.dock(hwnd).set_hover(None);
                }
            });
        }
        WM_LBUTTONDOWN => {
            with_bar(|bar| {
                bar.dock(hwnd).pressed = bar.item_at(hwnd, at);
                bar.start_drag(hwnd, at);
            });
        }
        WM_LBUTTONUP => {
            with_bar(|bar| {
                if bar.end_drag() {
                    bar.mouse_moved(hwnd, at); // it may not be on a button any more
                } else {
                    bar.clicked(hwnd, at);
                }
                if touch::is_touch() {
                    bar.dock(hwnd).set_hover(None); // a finger that's lifted isn't anywhere
                }
            });
        }
        WM_CAPTURECHANGED => {
            with_bar(Bar::end_drag);
        }
        WM_MBUTTONUP => {
            with_bar(|bar| {
                if let Some(Item::Task(index)) = bar.item_at(hwnd, at) {
                    bar.mute_preview();
                    launch(&bar.tasks[index]);
                }
            });
        }
        WM_RBUTTONUP => show_menu(hwnd, at),
        WM_GESTURE => {
            let Some(swipe) = touch::swipe(lp) else {
                return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            };
            with_bar(|bar| bar.swiped(hwnd, &swipe));
        }
        WM_DESTROY => {
            with_bar(|bar| bar.reservation.set(None));
            panel::close_settings();
            unsafe { PostQuitMessage(0) }
        }
        _ if msg == SHELL_HOOK.get() => {
            let window = HWND(lp.0 as _);
            with_bar(|bar| bar.window_flashed(wp.0 as u32, window));
        }
        _ if msg == EXPLORER_STARTED.get() => {
            with_bar(|bar| {
                bar.reservation.forget();
                bar.ticks = 0;
            });
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    thread_local! {
        /// A double click ends with another release, which isn't a click of its own.
        static AFTER_DOUBLE: Cell<bool> = const { Cell::new(false) };
    }
    note_touch(msg);
    let click = match msg {
        WM_LBUTTONUP if AFTER_DOUBLE.take() => return LRESULT(0),
        WM_LBUTTONUP => Click::Left,
        WM_LBUTTONDBLCLK => {
            AFTER_DOUBLE.set(true);
            Click::Double
        }
        WM_RBUTTONUP => Click::Right,
        WM_MBUTTONUP => Click::Middle,
        WM_MOUSEMOVE => {
            with_bar(|bar| bar.tray_hovered(at));
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    };
    // Outside `with_bar`, because the app may do something that calls us back.
    let icon = with_bar(|bar| {
        let index = bar.tray_icon_at(at)?;
        Some(bar.tray.icons.get(index)?.icon.clone())
    });
    let mut cursor = POINT::default();
    if let (Some(Some(icon)), Ok(())) = (icon, unsafe { GetCursorPos(&mut cursor) }) {
        icon.click(click, cursor);
    }
    LRESULT(0)
}

/// For the windows that make up a preview.
unsafe extern "system" fn preview_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    note_touch(msg);
    match msg {
        WM_MOUSEMOVE => {
            with_bar(|bar| {
                let mut cursor = POINT::default();
                if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                    bar.preview_mouse(cursor);
                }
            });
        }
        WM_LBUTTONUP => {
            with_bar(Bar::preview_clicked);
        }
        WM_MBUTTONUP => {
            with_bar(Bar::close_previewed);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// Remembers where a finger is, if this message is about one.
fn note_touch(msg: u32) {
    if (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&msg) && touch::is_touch() {
        let mut cursor = POINT::default();
        if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
            with_bar(|bar| bar.touched = Some((cursor, Instant::now() + TOUCH_LINGER)));
        }
    }
}

fn switch_taskbar() {
    let to_windows = !USING_WINDOWS_TASKBAR.get();
    USING_WINDOWS_TASKBAR.set(to_windows);
    start::set_enabled(!to_windows && settings::own_start_menu());
    if to_windows {
        let _ = unsafe { EndMenu() };
        with_bar(|bar| {
            bar.end_drag();
            bar.preview.hide();
            bar.tray.hide();
            for dock in &mut bar.docks {
                dock.reset();
                dock.set_visible(false);
            }
            bar.reservation.set(None);
            bar.ticks = 0; // take over fully when switching back
        });
        taskbar::show();
    } else {
        WINDOWS_CHANGED.set(true);
        with_bar(Bar::tick);
    }
}

/// Runs outside `with_bar`, because messages keep arriving while a menu is open.
fn show_menu(hwnd: HWND, at: (i32, i32)) {
    let opened = with_bar(|bar| {
        bar.menu_open = true;
        bar.mute_preview();
        let windows = bar.windows_at(hwnd, at);
        let task = match bar.item_at(hwnd, at) {
            Some(Item::Task(index)) => bar.tasks.get(index).map(|task| (task.app.clone(), task.pinned)),
            _ => None,
        };
        (windows, bar.hotkey, task)
    });
    let Some((windows, hotkey, task)) = opened else { return };

    let choice = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add = |flags, id: i32, text: &str| {
            let text = windows::core::HSTRING::from(text);
            let _ = AppendMenuW(menu, flags, id as usize, &text);
        };
        if !windows.is_empty() {
            let text = match windows.len() {
                1 => "Close window".to_string(),
                count => format!("Close all {count} windows"),
            };
            add(MF_STRING, MENU_CLOSE_WINDOW, &text);
            add(MF_SEPARATOR, 0, "");
        }
        if let Some((_, pinned)) = &task {
            add(MF_STRING, if *pinned { MENU_UNPIN } else { MENU_PIN },
                if *pinned { "Unpin from taskbar" } else { "Pin to taskbar" });
            add(MF_SEPARATOR, 0, "");
        }
        add(MF_STRING, MENU_SWITCH, &format!("Switch to Windows taskbar\t{hotkey}"));
        add(MF_STRING, MENU_SETTINGS, "Driftglass settings");
        add(MF_SEPARATOR, 0, "");
        add(MF_STRING, MENU_EXIT, "Exit");

        // A menu only closes on an outside click if its window has focus.
        let previous = GetForegroundWindow();
        let _ = SetForegroundWindow(hwnd);
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let flags = TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON;
        let choice = TrackPopupMenu(menu, flags, cursor.x, cursor.y, None, hwnd, None).0;
        let _ = DestroyMenu(menu);
        if GetForegroundWindow() == hwnd {
            let _ = SetForegroundWindow(previous);
        }
        choice
    };
    with_bar(|bar| bar.menu_open = false);

    match choice {
        MENU_CLOSE_WINDOW => windows.into_iter().for_each(app_windows::close),
        MENU_PIN | MENU_UNPIN => if let Some((app, _)) = task {
            with_bar(|bar| bar.set_pinned(&app, choice == MENU_PIN));
        },
        MENU_SWITCH => switch_taskbar(),
        MENU_SETTINGS => panel::open_settings(),
        MENU_EXIT => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        _ => {}
    }
}

impl Bar {
    fn tick(&mut self) {
        if USING_WINDOWS_TASKBAR.get() {
            return;
        }
        taskbar::hide();
        if self.menu_open {
            return; // don't move the bar out from under its menu
        }
        let full_refresh = self.ticks.is_multiple_of(FULL_REFRESH_TICKS);
        if self.ticks.is_multiple_of(WIDGET_TICKS) {
            self.widgets.refresh();
            if self.docks[WIDGETS].is_out() {
                self.docks[WIDGETS].needs_redraw = true;
            }
        }
        self.ticks = self.ticks.wrapping_add(1);
        if full_refresh {
            self.refresh_accent();
        }
        if WINDOWS_CHANGED.take() || full_refresh {
            self.refresh_tasks();
        }
        self.refresh_status();
        self.refresh_clock();
        self.follow_mouse();
        if full_refresh {
            // Last, because a busy Explorer can keep this waiting.
            taskbar::free_space();
        }
    }

    /// Puts the docks where they belong and shows, opens or hides them.
    fn follow_mouse(&mut self) {
        unsafe {
            let mut cursor = POINT::default();
            if GetCursorPos(&mut cursor).is_err() {
                return; // e.g. the lock screen is up
            }
            let under_mouse = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            // Wait until the mouse has settled, so that nothing flashes up or
            // resizes on a monitor it's only passing through.
            let settled = under_mouse == self.last_under_mouse;
            self.last_under_mouse = under_mouse;
            let handle = match &self.monitor {
                // A dock that was called up goes away before moving on.
                Some(current) if !settled || self.drag.is_some() || (self.any_out() && !self.pinned) => current.handle,
                _ => under_mouse,
            };
            let monitor = self.look_at(handle);
            if monitor != self.monitor {
                self.move_to(monitor);
            }
            let Some(monitor) = monitor else { return }; // unplugged

            self.reservation.set((self.style == Style::Bar).then_some(&monitor));
            let fullscreen = app_windows::has_fullscreen(
                &self.front_to_back,
                monitor.handle,
                &monitor.bounds,
            );
            self.pinned = self.style == Style::Dock
                && !fullscreen
                && !app_windows::has_maximized(&self.front_to_back, monitor.handle);
            if fullscreen != self.fullscreen {
                self.fullscreen = fullscreen;
                self.docks.iter_mut().for_each(Dock::reset);
                self.redraw_all();
                self.docks[MAIN].raise();
            }
            if self.touched.is_some_and(|(at, _)| at != cursor) {
                // Either a tap somewhere else, which means we're done, or the mouse is back.
                let under = WindowFromPoint(cursor);
                let is_ours = self.docks.iter().any(|dock| dock.hwnd == under)
                    || self.tray.contains(cursor)
                    || self.preview.contains(cursor);
                let linger = if is_ours { TOUCH_LINGER } else { Duration::ZERO };
                self.touched = touch::is_cursor_hidden().then(|| (cursor, Instant::now() + linger));
                self.docks.iter_mut().for_each(Dock::stop_waiting); // after a swipe
            }
            // As if the mouse has left, once it's only where a finger was a while ago.
            let is_done = |(at, until)| at == cursor && Instant::now() >= until;
            if self.touched.is_none_or(is_done) {
                self.picking = None;
            }
            let cursor = if self.touched.is_some_and(is_done) {
                if !self.pinned {
                    self.tray.hide(); // it would keep the docks out
                }
                POINT { x: cursor.x, y: i32::MIN / 2 }
            } else {
                cursor
            };
            let is_dock = self.style == Style::Dock;
            let show_main = !fullscreen || (is_dock && (self.fullscreen_time || self.any_out()));
            if show_main {
                if is_dock {
                    self.open_or_close(cursor, &monitor);
                }
                self.redraw_if_needed(); // before they appear, not after
            }
            self.docks[MAIN].set_visible(show_main);
            self.update_preview(cursor);
            self.update_tray(cursor);
            self.show_corners();
        }
    }

    fn dock(&mut self, hwnd: HWND) -> &mut Dock {
        &mut self.docks[index_of(&self.docks, hwnd)]
    }

    /// Over a fullscreen app the corner docks only show when they're out, without
    /// leaving a hint.
    fn show_corners(&self) {
        for corner in [CLOCK, WIDGETS] {
            let dock = &self.docks[corner];
            dock.set_visible(self.style == Style::Dock && (!self.fullscreen || dock.is_out()));
        }
        // The main one leaves the time behind, unless that's turned off.
        if self.fullscreen && self.style == Style::Dock {
            let main = &self.docks[MAIN];
            main.set_visible(self.fullscreen_time || main.is_out());
        }
    }

    fn animate(&mut self, hwnd: HWND) {
        self.dock(hwnd).animate();
        self.show_corners();
    }

    /// Brings out every dock, because the main one was called up.
    fn open_all(&mut self, arrival_time: Duration) {
        self.all_out = true;
        self.docks.iter_mut().for_each(|dock| dock.open_early(arrival_time));
        self.redraw_if_needed(); // before the corners appear, not after
        self.show_corners();
    }

    /// Up brings out the docks, and down tucks them away if there's no room for them.
    fn swiped(&mut self, hwnd: HWND, swipe: &touch::Swipe) {
        if swipe.is_new {
            self.swiped_from = Some(swipe.at.1);
        }
        let (Some(from), Some(monitor)) = (self.swiped_from, self.monitor) else { return };
        let up = monitor.to_dips(from - swipe.at.1);
        if self.style != Style::Dock || up.abs() < SWIPE {
            return;
        }
        self.swiped_from = None;
        let mut cursor = POINT::default();
        let _ = unsafe { GetCursorPos(&mut cursor) }; // which a swipe doesn't move
        if up > 0.0 && !self.dock(hwnd).is_out() {
            self.touched = Some((cursor, Instant::now() + TOUCH_LINGER));
            if self.fullscreen || index_of(&self.docks, hwnd) == MAIN {
                self.open_all(TOUCH_LINGER);
            } else {
                self.dock(hwnd).open_early(TOUCH_LINGER);
            }
        } else if up < 0.0 && !self.pinned {
            self.touched = Some((cursor, Instant::now()));
            if start::is_open() {
                start::toggle(); // it would bring them back
            }
            self.tray.hide();
            self.mute_preview();
            self.docks.iter_mut().for_each(Dock::tuck_away);
        }
    }

    fn toggle_tray(&mut self) {
        if self.tray.open {
            return self.tray.hide();
        }
        self.fill_tray();
        self.draw_tray();
        self.tray.reveal();
        self.docks[CLOCK].set_hover(None); // the panel covers where its name would be
    }

    /// Takes over the current icons, keeping the pictures of those that didn't change.
    fn fill_tray(&mut self) {
        self.tray.changes = tray::changes();
        let mut old = std::mem::take(&mut self.tray.icons);
        self.tray.icons = tray::icons()
            .into_iter()
            .map(|icon| {
                let same = old.iter().position(|old| {
                    let is_same_picture = match (&old.icon.icon, &icon.icon) {
                        (Some(old), Some(new)) => std::sync::Arc::ptr_eq(old, new),
                        _ => false,
                    };
                    is_same_picture && old.icon.is_same(&icon)
                });
                match same {
                    Some(place) => PanelIcon { icon, ..old.swap_remove(place) },
                    None => {
                        let image = icon.icon.as_ref().and_then(|i| self.icons.convert(i.handle()).ok());
                        PanelIcon { icon, image, bitmap: None }
                    }
                }
            })
            .collect();
        self.tray.hover = self.tray.hover.filter(|index| *index < self.tray.icons.len());
    }

    fn draw_tray(&mut self) {
        let Some(monitor) = self.monitor else { return };
        let dpi = monitor.dpi as f32;
        let mut dock = RECT::default();
        let index = if self.style == Style::Bar { MAIN } else { CLOCK };
        if unsafe { GetWindowRect(self.docks[index].hwnd, &mut dock) }.is_err() {
            return;
        }
        let layout = self.layout(index, &monitor);
        let pixels = |dips: f32| (dips * dpi / 96.0).round() as i32;
        let right = (dock.left + pixels(layout.panel.right)).min(monitor.bounds.right - pixels(10.0));
        self.tray.place(right, dock.top + pixels(layout.panel.top), dpi);
        tray::set_position(self.tray.area);

        let has_glass = self.transparency && self.tray.glass.is_some();
        let glass = has_glass.then_some(self.glass_tint);
        if self.renderer.draw_tray(&mut self.tray, dpi, glass).is_err() {
            // They belong to a drawing surface that may be gone.
            self.tray.icons.iter_mut().for_each(|icon| icon.bitmap = None);
            return;
        }
        let TrayPanel { surface: Some(surface), area, hwnd, glass, .. } = &mut self.tray else { return };
        let _ = surface.present(*hwnd, area.left, area.top, 1.0);
        if let (Some(under), true) = (glass, has_glass) {
            let _ = under.place(*area, DOCK_RADIUS * dpi / 96.0, 1.0);
        }
    }

    /// Keeps the open panel up to date, and closes it after a click elsewhere.
    fn update_tray(&mut self, cursor: POINT) {
        // Asking also resets whether it was pressed since the last time.
        let pressed = [VK_LBUTTON, VK_RBUTTON]
            .map(|button| unsafe { GetAsyncKeyState(button.0 as i32) } != 0)
            .contains(&true);
        if !self.tray.open {
            return;
        }
        let over = self.tray.contains(cursor);
        // The button that opens and closes it does its own thing.
        let under = unsafe { WindowFromPoint(cursor) };
        let over_dock = self.docks.iter().any(|dock| dock.hwnd == under);
        if pressed && !over && !over_dock {
            return self.tray.hide();
        }
        let changed = self.tray.changes != tray::changes();
        if changed {
            self.fill_tray();
        }
        let left = !over && self.tray.hover.take().is_some();
        if changed || left {
            self.draw_tray();
        }
    }

    fn tray_icon_at(&self, (x, y): (i32, i32)) -> Option<usize> {
        let monitor = self.monitor?;
        self.tray.icon_at(monitor.to_dips(x), monitor.to_dips(y))
    }

    fn tray_hovered(&mut self, at: (i32, i32)) {
        let hover = self.tray_icon_at(at);
        if let Some(icon) = hover.and_then(|index| self.tray.icons.get(index)) {
            let mut cursor = POINT::default();
            if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                icon.icon.hover(cursor); // some apps update their name when they hear this
            }
        }
        if self.tray.hover != hover {
            self.tray.hover = hover;
            self.draw_tray();
        }
    }

    /// Goes to the app's window. With several, that's the one that was used last, or the
    /// next one if the app is already in front.
    fn task_clicked(&mut self, index: usize) {
        let task = &self.tasks[index];
        if task.windows.is_empty() {
            return launch(task);
        }
        if let [window] = &task.windows[..] {
            let hwnd = window.hwnd;
            self.mute_preview();
            return app_windows::toggle(hwnd);
        }
        let active = app_windows::active();
        let place = task.windows.iter().position(|window| window.hwnd == active);
        let next = match place {
            Some(place) => task.windows[(place + 1) % task.windows.len()].hwnd,
            None => task.front,
        };
        app_windows::activate(next);
    }

    /// A finger can't hover, so tapping an app shows its windows. Tapping it again hides them.
    fn pick_window(&mut self, index: usize) {
        let app = self.tasks[index].app.clone();
        if self.picking.take().as_ref() == Some(&app) && self.preview.app() == Some(&app) {
            return self.mute_preview();
        }
        if let Some((_, until)) = &mut self.touched {
            *until = Instant::now() + PICK_LINGER;
        }
        self.tray.hide();
        self.show_preview(&app);
        self.picking = Some(app);
    }

    /// Shows, moves or hides the preview, depending on where the mouse is.
    fn update_preview(&mut self, cursor: POINT) {
        if self.is_moving_task() {
            return;
        }
        let hovered = match self.docks[MAIN].hover {
            Some(Item::Task(i)) => self.tasks.get(i).map(|task| task.app.clone()),
            _ => None,
        };
        if hovered.as_ref() != self.preview_for.as_ref().map(|(app, _)| app) {
            self.preview_for = hovered.clone().map(|app| (app, Instant::now()));
        }
        if hovered != self.preview_muted {
            self.preview_muted = None;
        }
        let showing = self.preview.app().map(str::to_string);
        match self.preview_for.clone() {
            Some((app, since)) if self.preview_muted.is_none() => {
                self.preview_wanted = Instant::now();
                let is_new = showing.as_ref() != Some(&app);
                if is_new && (showing.is_some() || since.elapsed() >= PREVIEW_DELAY) {
                    self.show_preview(&app);
                }
            }
            _ if self.preview.contains(cursor) || self.picking.is_some() => self.preview_wanted = Instant::now(),
            _ => {
                if showing.is_some() && self.preview_wanted.elapsed() >= PREVIEW_LINGER {
                    self.hide_preview();
                }
            }
        }

        self.preview_mouse(cursor);
        // Not where a finger has been, because it isn't there any more.
        if self.preview.contains(cursor) && self.touched.is_none() {
            let since = *self.in_preview.get_or_insert_with(Instant::now);
            // After the first one, moving to another window shows it at once.
            if self.preview.is_peeking() || since.elapsed() >= PEEK_DELAY {
                let window = self.preview.hovered();
                self.preview.peek(window);
            }
        } else {
            self.in_preview = None;
            self.preview.peek(None);
        }
    }

    fn hide_preview(&mut self) {
        if self.preview.app().is_none() {
            return; // asked on every tick while the mouse is on an app that isn't open
        }
        self.preview.hide();
        self.docks[MAIN].needs_redraw = true; // the name can be back
    }

    fn show_preview(&mut self, app: &str) {
        let Some(monitor) = self.monitor else { return };
        let layout = self.layout(MAIN, &monitor);
        let has_windows = |task: &Task| task.app == app && !task.windows.is_empty();
        let Some(index) = self.tasks.iter().position(has_windows) else {
            return self.hide_preview(); // just the name
        };
        let Some((_, cell)) = layout.items.iter().find(|(item, _)| *item == Item::Task(index)) else {
            return;
        };
        let mut dock = RECT::default();
        if unsafe { GetWindowRect(self.docks[MAIN].hwnd, &mut dock) }.is_err() {
            return;
        }
        let pixels = |dips: f32| (dips * monitor.dpi as f32 / 96.0).round() as i32;
        let center = dock.left + pixels(cell.center_x());
        let top = dock.top + pixels(layout.panel.top);
        let windows: Vec<HWND> = self.tasks[index].windows.iter().map(|window| window.hwnd).collect();
        self.preview.aim_at(app, &windows, center, top, &monitor.bounds, monitor.dpi);
        self.draw_preview(true);
        self.docks[MAIN].needs_redraw = true; // without the name above the button
    }

    /// Draws the card, and with `reveal` also puts the preview on screen.
    fn draw_preview(&mut self, reveal: bool) {
        let (Some(monitor), Some(app)) = (self.monitor, self.preview.app()) else { return };
        let Some(task) = self.tasks.iter_mut().find(|task| task.app == app) else { return };
        let dpi = monitor.dpi as f32;
        let preview = &mut self.preview;
        let glass = (self.transparency && preview.glass.is_some()).then_some(self.glass_tint);
        if self.renderer.draw_preview(preview, dpi, task, glass).is_err() {
            return;
        }
        let area = preview.area;
        if let Some(surface) = &preview.surface {
            let _ = surface.present(preview.card(), area.left, area.top, 1.0);
        }
        if let (Some(under), true) = (&mut preview.glass, glass.is_some()) {
            let _ = under.place(area, crate::preview::RADIUS * dpi / 96.0, 1.0);
        }
        if reveal {
            preview.reveal();
        }
    }

    fn preview_mouse(&mut self, cursor: POINT) {
        let Some(monitor) = self.monitor else { return };
        if self.preview.mouse_at(cursor, monitor.dpi) {
            self.draw_preview(false);
        }
    }

    fn preview_clicked(&mut self) {
        if self.preview.over_close {
            return self.close_previewed();
        }
        if let Some(hwnd) = self.preview.hovered() {
            // First, so that there's no moment without it when it was shown at full size.
            if let (true, Some((_, until))) = (touch::is_touch(), &mut self.touched) {
                *until = Instant::now();
                app_windows::activate(hwnd); // it was chosen, so never minimized
            } else {
                app_windows::toggle(hwnd);
            }
            self.preview.hide();
        }
    }

    fn close_previewed(&mut self) {
        if let Some(hwnd) = self.preview.hovered() {
            self.preview.peek(None);
            if self.preview.cells.len() == 1 {
                self.preview.hide(); // otherwise the others stay
            }
            app_windows::close(hwnd);
        }
    }

    /// Hides the preview until the mouse goes to another button.
    fn mute_preview(&mut self) {
        self.preview.hide();
        self.preview_muted = self.preview_for.as_ref().map(|(app, _)| app.clone());
        self.docks[MAIN].needs_redraw = true;
    }

    fn any_out(&self) -> bool {
        self.docks.iter().any(Dock::is_out)
    }

    /// The bar is as high as the Windows taskbar, so only the docks have a size of their own.
    fn look_at(&self, handle: HMONITOR) -> Option<Monitor> {
        let monitor = Monitor::get(handle)?;
        Some(if self.style == Style::Dock { monitor.for_docks(self.dock_size).for_fingers(self.touch_mode) } else { monitor })
    }

    fn move_to(&mut self, monitor: Option<Monitor>) {
        self.end_drag();
        self.preview.hide();
        self.tray.hide();
        self.docks.iter_mut().for_each(Dock::reset);
        self.monitor = monitor;
        self.redraw_all();
    }

    fn redraw_all(&mut self) {
        self.docks.iter_mut().for_each(|dock| dock.needs_redraw = true);
    }

    /// Keeps the docks out while there's room for them. Otherwise each opens when
    /// the mouse reaches what's left of it, and closes after the mouse leaves.
    fn open_or_close(&mut self, cursor: POINT, monitor: &Monitor) {
        // Everything between a dock and the edge of the screen counts as inside.
        const SLACK: f32 = 8.0;
        let at = from_bottom_center(cursor, monitor);
        let below = |height: f32| (0.0..=height).contains(&at.up);
        let dock_height = |dock: &Layout| dock.height - dock.panel.top + SLACK;

        self.all_out &= self.any_out() && !self.pinned;
        if self.all_out {
            // Anywhere along the bottom, to get from one dock to another.
            let over_preview = self.preview.contains(cursor) || self.tray.open;
            let along_bottom = self.win_held
                || self.is_moving_task()
                || start::is_open()
                || over_preview
                || at.x.abs() <= monitor.width() / 2.0 && below(dock_height(&Layout::clock_dock()));
            self.docks.iter_mut().for_each(|dock| dock.update(along_bottom));
            return;
        }

        if start::is_open() && !self.pinned && !self.fullscreen {
            return self.open_all(Duration::ZERO); // like the taskbar in Windows
        }

        let main = self.dock_layout(monitor);
        let main_wanted = if self.docks[MAIN].is_out() {
            self.preview.contains(cursor)
                || self.is_moving_task()
                || at.x.abs() <= main.panel.width() / 2.0 + SLACK && below(dock_height(&main))
        } else {
            let at_hint = at.x.abs() <= HINT_ZONE.0 / 2.0 && below(HINT_ZONE.1);
            let at_edge = at.x.abs() <= main.panel.width() / 2.0 && below(EDGE_ZONE_HEIGHT);
            // Over a fullscreen app it takes a click: video controls are often here.
            (at_hint || at_edge) && !is_dragging() && !self.fullscreen
        };

        if main_wanted && !self.pinned && !self.docks[MAIN].is_out() {
            return self.open_all(Duration::ZERO);
        }
        self.docks[MAIN].update(self.pinned || main_wanted);

        let half = monitor.width() / 2.0;
        for (index, from_side, dock) in [
            (CLOCK, half - at.x, Layout::clock_dock()),
            (WIDGETS, half + at.x, Layout::widgets_dock()),
        ] {
            let in_corner =
                |width: f32, height: f32| (0.0..=width).contains(&from_side) && below(height);
            let wanted = if self.docks[index].is_out() {
                in_corner(dock.width + SLACK, dock_height(&dock))
                    || index == CLOCK && self.tray.open
            } else {
                in_corner(CORNER_ZONE.0, CORNER_ZONE.1) && !is_dragging() && !self.fullscreen
            };
            self.docks[index].update(self.pinned || wanted);
        }
    }

    /// Brings out the docks while the Windows key is held on its own.
    fn watch_win_key(&mut self) {
        let is_down = |key: i32| unsafe { GetAsyncKeyState(key) } < 0;
        if !is_down(VK_LWIN.0 as i32) && !is_down(VK_RWIN.0 as i32) {
            self.win_since = None;
            self.win_shortcut = false;
            self.win_held = false;
            return;
        }
        let since = *self.win_since.get_or_insert_with(Instant::now);
        if self.win_held || self.win_shortcut {
            return;
        }
        // Everything after the mouse buttons.
        let is_other = |key: &i32| ![VK_LWIN.0 as i32, VK_RWIN.0 as i32].contains(key);
        if (VK_BACK.0 as i32..=0xFE).filter(is_other).any(is_down) {
            self.win_shortcut = true;
            return;
        }
        let can_open =
            self.style == Style::Dock && !self.menu_open && !USING_WINDOWS_TASKBAR.get();
        if can_open && since.elapsed() >= HOLD_TIME {
            self.win_held = true;
            press_keys(&[NO_KEY]); // no start menu when it's let go, even if the docks were out
            if !self.pinned {
                self.open_all(Duration::ZERO);
            }
        }
    }

    /// Opens the main dock early when the mouse is clearly on its way there.
    fn watch_aim(&mut self) {
        let watching = self.style == Style::Dock
            && !USING_WINDOWS_TASKBAR.get()
            && !self.menu_open
            && (!self.docks[MAIN].is_out() || self.pinned);
        let mut cursor = POINT::default();
        if !watching || unsafe { GetCursorPos(&mut cursor) }.is_err() {
            self.aim.reset();
            return;
        }
        if cursor == self.last_cursor {
            return;
        }
        self.last_cursor = cursor;
        let handle = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        let Some(monitor) = self.look_at(handle) else { return };
        if self.docks[MAIN].is_out() && self.monitor.is_some_and(|current| current.handle == handle) {
            return; // already where the mouse is
        }

        let width = self.dock_layout(&monitor).panel.width();
        let at = from_bottom_center(cursor, &monitor);
        if self.aim.update(Instant::now(), at, width)
            && !is_dragging()
            && !app_windows::has_fullscreen(&self.front_to_back, handle, &monitor.bounds)
        {
            if self.monitor != Some(monitor) {
                self.move_to(Some(monitor));
            }
            self.pinned = false; // until the next tick finds out
            self.fullscreen = false;
            self.open_all(ARRIVAL_TIME);
        }
    }

    /// Takes over what was changed in the settings window.
    fn reload(&mut self) {
        let style = settings::load_style();
        if style != self.style {
            self.style = style;
            self.docks.iter_mut().for_each(Dock::reset);
        }
        start::set_enabled(settings::own_start_menu() && !USING_WINDOWS_TASKBAR.get());
        self.fullscreen_time = settings::fullscreen_time();
        self.glass_tint = settings::glass_tint();
        self.dock_size = settings::dock_size();
        self.touch_mode = settings::touch_mode();
        // Already now, or the docks would close and open again as on another monitor.
        self.monitor = self.monitor.and_then(|monitor| self.look_at(monitor.handle));
        self.aim.min_speed = settings::aim_speed() as f32;
        self.redraw_all();
    }

    /// False if another app has it. The old one then stays.
    fn set_hotkey(&mut self, hotkey: Hotkey) -> bool {
        let hwnd = self.docks[MAIN].hwnd;
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), 1);
            if register(hwnd, hotkey).is_ok() {
                self.hotkey = hotkey;
                return true;
            }
            let _ = register(hwnd, self.hotkey);
        }
        false
    }

    fn refresh_tasks(&mut self) {
        let excluded = settings::unpinned_native_apps();
        let mut native_pins = start::native_taskbar_pins();
        native_pins.retain(|(app, _)| !excluded.contains(app));
        let windows = app_windows::list();
        self.front_to_back = windows.iter().map(|(hwnd, _)| *hwnd).collect();
        let mut changed = false;

        for task in &mut self.tasks {
            let before = task.windows.len();
            task.windows.retain(|window| self.front_to_back.contains(&window.hwnd));
            changed |= task.windows.len() != before;
        }
        self.tasks.retain(|task| task.pinned || !task.windows.is_empty());

        // Existing buttons keep their place; new apps go where they were put before, or
        // on the end.
        for (hwnd, title) in windows {
            let known = self.tasks.iter_mut().flat_map(|task| &mut task.windows);
            match known.into_iter().find(|window| window.hwnd == hwnd) {
                Some(window) if window.title == title => {}
                Some(window) => {
                    window.title = title;
                    changed = true;
                }
                None => {
                    let app = icons::app_of(hwnd);
                    let (program, _) = icons::shell_names(hwnd);
                    let program = program.map(|path| path.to_lowercase())
                        .filter(|path| !icons::is_web_app(&app) && !icons::is_hosted(&app, path));
                    let window = Window { hwnd, title };
                    match self.tasks.iter_mut().find(|task| task.app == app || program.as_ref().is_some_and(|path| task.app == *path || task.aliases.contains(path))) {
                        Some(task) => {
                            if let Some(path) = program { if !task.aliases.contains(&path) { task.aliases.push(path); } }
                            if let Some((_, title)) = native_pins.iter().find(|(id, _)| task.app == *id || task.aliases.contains(id)) {
                                task.pinned = true;
                                task.pinned_title = Some(title.clone());
                            }
                            task.windows.push(window);
                        }
                        None => {
                            let (icon, windows) = (self.icons.load(hwnd), vec![window]);
                            let native_title = native_pins.iter().find(|(id, _)| id == &app || program.as_ref() == Some(id)).map(|(_, title)| title.clone());
                            let pinned = settings::pinned_apps().iter().any(|id| id == &app)
                                || native_title.is_some();
                            self.add_task(Task { app, windows, front: hwnd, icon, bitmap: None, pinned, pinned_title: native_title, aliases: program.into_iter().collect(), status: Status::default(), offset: 0.0 });
                        }
                    }
                    changed = true;
                }
            }
        }
        // An app that was pinned while open needs a name for when its last window is gone.
        for task in self.tasks.iter_mut().filter(|task| task.pinned && task.pinned_title.is_none()) {
            task.pinned_title = pinned_name(&task.app);
        }
        for app in settings::pinned_apps() {
            if !self.tasks.iter().any(|task| task.app == app || task.aliases.contains(&app)) {
                let title = pinned_name(&app);
                let icon = self.icons.load_path(&app);
                self.add_task(Task { aliases: vec![app.clone()], app, windows: Vec::new(), front: HWND::default(), icon, bitmap: None, pinned: true, pinned_title: title, status: Status::default(), offset: 0.0 });
                changed = true;
            }
        }
        for (app, title) in native_pins {
            if let Some(task) = self.tasks.iter_mut().find(|task| task.app == app || task.aliases.contains(&app)) {
                if !task.pinned { changed = true; }
                task.pinned = true;
                if task.pinned_title.is_none() { task.pinned_title = Some(title); }
            } else {
                let icon = self.icons.load_path(&app);
                self.add_task(Task { aliases: vec![app.clone()], app, windows: Vec::new(), front: HWND::default(), icon, bitmap: None, pinned: true, pinned_title: Some(title), status: Status::default(), offset: 0.0 });
                changed = true;
            }
        }
        self.pins_first();
        for task in &mut self.tasks {
            let front = self.front_to_back.iter().find(|hwnd| task.has(**hwnd));
            if let Some(&front) = front.filter(|front| **front != task.front) {
                task.front = front;
                changed = true;
            }
        }

        let active = app_windows::active();
        changed |= active != self.active;
        self.active = active;
        if changed {
            self.docks[MAIN].needs_redraw = true;
            // The preview may have to show more or fewer windows.
            if let Some(app) = self.preview.app().map(str::to_string) {
                let task = self.tasks.iter().find(|task| task.app == app);
                let windows = task.into_iter().flat_map(|task| &task.windows);
                if self.preview.is_about(windows.map(|window| window.hwnd)) {
                    self.draw_preview(false);
                } else {
                    self.show_preview(&app);
                }
            }
        }
    }

    /// Takes note of a window that starts or stops flashing.
    fn window_flashed(&mut self, what: u32, hwnd: HWND) {
        // A dialog counts as the window it belongs to.
        let is_listed = self.tasks.iter().any(|task| task.has(hwnd));
        let hwnd = if is_listed { hwnd } else { unsafe { GetAncestor(hwnd, GA_ROOTOWNER) } };
        match what {
            HSHELL_FLASH => self.attention.on(hwnd, app_windows::title(hwnd)),
            HSHELL_REDRAW => self.attention.redraw(hwnd, app_windows::title(hwnd), Instant::now()),
            _ => {}
        }
    }

    /// Updates what's shown on top of the buttons.
    fn refresh_status(&mut self) {
        let exists = |hwnd| unsafe { IsWindow(Some(hwnd)) }.as_bool();
        self.attention.update(app_windows::active(), Instant::now(), exists);
        let (badges, flashing) = (settings::badges(), settings::flashing());
        let mut changed = false;
        for task in &mut self.tasks {
            // Preferably of the window that was used last.
            let mut windows = std::iter::once(task.front).chain(task.windows.iter().map(|w| w.hwnd));
            let source = windows.find_map(status::icon_of).filter(|_| badges && !task.windows.is_empty());
            let ids = std::iter::once(&task.app).chain(&task.aliases);
            let number = ids.filter(|_| badges).find_map(|id| status::number_of(&id.to_lowercase()));
            let attention = flashing && task.windows.iter().any(|w| self.attention.has(w.hwnd));

            let status = &mut task.status;
            if source.as_ref().map(Arc::as_ptr) != status.source.as_ref().map(Arc::as_ptr) {
                status.badge = source.as_ref().and_then(|icon| self.icons.convert(icon.handle()).ok());
                status.badge_bitmap = None;
                status.source = source;
                changed = true;
            }
            changed |= status.number != number || status.attention != attention;
            (status.number, status.attention) = (number, attention);
        }
        if changed {
            self.docks[MAIN].needs_redraw = true;
        }
    }

    /// Puts a new button where it was before. If that isn't known, pinned ones go after
    /// the other pinned ones, and the rest on the end.
    fn add_task(&mut self, task: Task) {
        let open: Vec<_> = self.tasks.iter().map(Task::ids).collect();
        let place = self.order.place_for(&task.ids(), &open).unwrap_or_else(|| match task.pinned {
            true => self.tasks.iter().rposition(|task| task.pinned).map_or(0, |last| last + 1),
            false => self.tasks.len(),
        });
        self.tasks.insert(place, task);
    }

    /// Until they've been arranged by hand, pinned apps come before the others.
    fn pins_first(&mut self) {
        if self.order.is_empty() {
            self.tasks.sort_by_key(|task| !task.pinned);
        }
    }

    /// Saves where an app is among the others.
    fn remember_place(&mut self, app: &str) {
        let Some(index) = self.tasks.iter().position(|task| task.app == app) else { return };
        let open: Vec<_> = self.tasks.iter().map(Task::ids).collect();
        self.order.moved(index, &open);
        self.order.save();
    }

    fn set_pinned(&mut self, app: &str, pinned: bool) {
        let Some(task) = self.tasks.iter_mut().find(|task| task.app == app) else { return };
        if task.pinned == pinned { return; }
        task.pinned = pinned;
        // Windows may have it pinned under another of its ids.
        let mut ids = task.aliases.clone();
        if !ids.iter().any(|id| id == app) { ids.push(app.to_string()); }
        let mut pins = settings::pinned_apps();
        pins.retain(|id| !ids.contains(id));
        if pinned {
            // The same id as Windows' pin, or it would get a second button after a restart.
            let native = start::native_taskbar_pins().into_iter().map(|(id, _)| id).find(|id| ids.contains(id));
            pins.push(native.unwrap_or_else(|| app.to_string()));
        }
        settings::save_pinned_apps(&pins);
        let mut excluded = settings::unpinned_native_apps();
        excluded.retain(|id| !ids.contains(id));
        if !pinned { excluded.extend(ids); }
        settings::save_unpinned_native_apps(&excluded);
        self.pins_first();
        if !self.order.is_empty() {
            self.remember_place(app); // it stays where it is
        }
        self.docks[MAIN].needs_redraw = true;
    }

    /// Windows doesn't reliably say when the new colour is ready, so this just looks.
    fn refresh_accent(&mut self) {
        let accent = Accent::load();
        if self.accent != accent {
            self.accent = accent;
            self.redraw_all();
        }
    }

    fn refresh_clock(&mut self) {
        let mut buffer = [0u16; 64];
        let text = |buffer: &[u16], length: i32| {
            String::from_utf16_lossy(&buffer[..(length - 1).max(0) as usize])
        };
        // Null locale name: the user's own regional format.
        let locale = PCWSTR::null();
        let length = unsafe {
            GetTimeFormatEx(locale, TIME_NOSECONDS, None, None, Some(&mut buffer))
        };
        let time = text(&buffer, length);
        if time == self.time {
            return;
        }
        let length = unsafe {
            GetDateFormatEx(locale, DATE_SHORTDATE, None, None, Some(&mut buffer), None)
        };
        self.date = text(&buffer, length);
        self.time = time;
        self.redraw_all();
    }

    fn redraw_if_needed(&mut self) {
        let Some(monitor) = self.monitor else { return };
        for index in [MAIN, CLOCK, WIDGETS] {
            if std::mem::take(&mut self.docks[index].needs_redraw) {
                self.redraw(index, &monitor);
            }
        }
    }

    fn redraw(&mut self, index: usize, monitor: &Monitor) {
        let layout = self.layout(index, monitor);
        let dragged = self.dragged().map(Item::Task);
        let dock = &mut self.docks[index];
        let view = View {
            layout: &layout,
            active: self.active,
            hover: dragged.or(dock.hover),
            dragged,
            time: &self.time,
            date: &self.date,
            widgets: &self.widgets,
            accent: self.accent.color(),
            on_accent: self.accent.text_color(),
            previewing: self.preview.app().is_some(),
            glass: (self.transparency && dock.glass.is_some()).then_some(self.glass_tint),
        };
        let (eased, hwnd) = (dock.eased(), dock.hwnd);
        let dpi = monitor.dpi as f32;
        // If this fails the window keeps its last image until something changes.
        let Ok(image) = self.renderer.draw(&mut dock.surface, dpi, &mut self.tasks, &view) else {
            return;
        };

        let screen = &monitor.bounds;
        let x = match index {
            CLOCK => screen.right - image.width,
            WIDGETS => screen.left,
            _ => (screen.left + screen.right - image.width) / 2,
        };
        let y = screen.bottom - image.height;
        let (slide, opacity) = match layout.kind {
            Kind::Dock => (((1.0 - eased) * SLIDE * dpi / 96.0) as i32, eased),
            Kind::Hint { .. } => (0, HINT_OPACITY),
            Kind::Bar => (0, 1.0),
        };
        let _ = image.present(hwnd, x, y + slide, opacity);

        let has_glass = view.glass.is_some() && layout.kind == Kind::Dock;
        if let Some(glass) = &mut dock.glass {
            let pixels = |dips: f32| (dips * dpi / 96.0).round() as i32;
            let panel = layout.panel;
            let area = RECT {
                left: x + pixels(panel.left),
                top: y + slide + pixels(panel.top),
                right: x + pixels(panel.right),
                bottom: y + slide + pixels(panel.bottom),
            };
            if has_glass && glass.place(area, DOCK_RADIUS * dpi / 96.0, opacity).is_ok() {
                glass.set_visible(unsafe { IsWindowVisible(hwnd) }.as_bool());
            } else {
                glass.remove();
            }
        }
    }

    fn layout(&self, index: usize, monitor: &Monitor) -> Layout {
        let is_out = self.docks[index].is_out();
        match (self.style, index) {
            (Style::Bar, _) => {
                Layout::bar(monitor.width(), monitor.to_dips(monitor.bar_height()), self.tasks.len())
            }
            (Style::Dock, CLOCK) if is_out => Layout::clock_dock(),
            (Style::Dock, WIDGETS) if is_out => Layout::widgets_dock(),
            (Style::Dock, CLOCK | WIDGETS) => Layout::corner_hint(index == WIDGETS, self.touch_mode),
            (Style::Dock, _) if is_out => self.dock_layout(monitor),
            (Style::Dock, _) => Layout::hint(&self.time, self.touch_mode),
        }
    }

    fn dock_layout(&self, monitor: &Monitor) -> Layout {
        Layout::dock(monitor.width(), self.tasks.len())
    }

    fn item_at(&self, hwnd: HWND, (x, y): (i32, i32)) -> Option<Item> {
        let monitor = self.monitor.as_ref()?;
        let layout = self.layout(index_of(&self.docks, hwnd), monitor);
        layout.hit(monitor.to_dips(x), monitor.to_dips(y))
    }

    /// The windows of the app whose button is there.
    fn windows_at(&self, hwnd: HWND, at: (i32, i32)) -> Vec<HWND> {
        match self.item_at(hwnd, at) {
            Some(Item::Task(i)) => self.tasks[i].windows.iter().map(|window| window.hwnd).collect(),
            _ => Vec::new(),
        }
    }

    fn mouse_moved(&mut self, hwnd: HWND, at: (i32, i32)) {
        // This also arrives when a dock changes under a mouse at rest, where a tap left it.
        let mut cursor = POINT::default();
        let _ = unsafe { GetCursorPos(&mut cursor) };
        if !touch::is_touch() && self.touched.is_some_and(|(at, _)| at == cursor) {
            return;
        }
        if self.style == Style::Dock && !self.fullscreen && !self.dock(hwnd).is_out() {
            // Touched the hint itself.
            if index_of(&self.docks, hwnd) == MAIN {
                self.open_all(Duration::ZERO);
            } else {
                self.dock(hwnd).update(true);
            }
        }
        let item = self.item_at(hwnd, at);
        let dock = self.dock(hwnd);
        dock.watch_for_leave();
        dock.set_hover(item);
    }

    /// Gets ready to drag the app whose button is there, once the mouse moves.
    fn start_drag(&mut self, hwnd: HWND, at: (i32, i32)) {
        let Some(Item::Task(index)) = self.item_at(hwnd, at) else { return };
        let Some(monitor) = self.monitor else { return };
        let Some((first, count)) = self.layout(MAIN, &monitor).tasks() else { return };
        if count < 2 {
            return; // nowhere to go
        }
        let from = monitor.to_dips(at.0);
        let grab = from - first.left - index as f32 * first.width();
        self.drag = Some(Drag { app: self.tasks[index].app.clone(), grab, from, moving: false });
        unsafe { SetCapture(hwnd) }; // to keep hearing about the mouse outside the dock
    }

    fn is_moving_task(&self) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.moving)
    }

    /// The task that's being moved.
    fn dragged(&self) -> Option<usize> {
        let drag = self.drag.as_ref().filter(|drag| drag.moving)?;
        self.tasks.iter().position(|task| task.app == drag.app)
    }

    /// Moves the dragged button along with the mouse, and the others out of its way.
    /// False if nothing is being dragged.
    fn drag_to(&mut self, at: (i32, i32)) -> bool {
        let (Some(monitor), Some(drag)) = (self.monitor, &mut self.drag) else { return false };
        let x = monitor.to_dips(at.0);
        if !drag.moving {
            if (x - drag.from).abs() < DRAG_START {
                return false;
            }
            drag.moving = true;
            let app = drag.app.clone();
            self.docks[MAIN].pressed = None;
            self.preview.hide();
            // Not right after dropping it either.
            self.preview_for = Some((app.clone(), Instant::now()));
            self.preview_muted = Some(app);
        }
        let left = x - drag.grab;
        let tasks = self.layout(MAIN, &monitor).tasks();
        let (Some(index), Some((first, count))) = (self.dragged(), tasks) else {
            self.end_drag(); // its last window closed, or the dock is gone
            return false;
        };
        let (place, offset) = drop_place(left - first.left, first.width(), count);
        if place != index {
            let task = self.tasks.remove(index);
            self.tasks.insert(place, task);
            // The ones it passed start from where they were.
            let (passed, by) = if place > index {
                (index..place, first.width())
            } else {
                (place + 1..index + 1, -first.width())
            };
            self.tasks[passed].iter_mut().for_each(|task| task.offset += by);
            self.start_sliding();
        }
        self.tasks[place].offset = offset;
        self.docks[MAIN].hover = Some(Item::Task(place));
        self.docks[MAIN].needs_redraw = true;
        true
    }

    /// Lets go of the button. True if it was being moved, so that it's not a click.
    fn end_drag(&mut self) -> bool {
        let dropped = self.dragged();
        let Some(drag) = self.drag.take() else { return false };
        let _ = unsafe { ReleaseCapture() };
        if !drag.moving {
            return false;
        }
        if dropped.is_some() {
            self.remember_place(&drag.app);
        }
        self.docks[MAIN].set_hover(None);
        self.start_sliding();
        true
    }

    fn start_sliding(&mut self) {
        self.last_slide = Instant::now();
        unsafe { SetTimer(Some(self.docks[MAIN].hwnd), SLIDE_TIMER, SLIDE_MS, None) };
    }

    /// Brings the buttons that aren't in their place a bit closer to it.
    fn slide(&mut self) {
        let left = (-self.last_slide.elapsed().as_secs_f32() / SLIDE_TIME).exp();
        self.last_slide = Instant::now();
        let dragged = self.dragged();
        let mut busy = false;
        for (index, task) in self.tasks.iter_mut().enumerate() {
            if Some(index) != dragged && task.offset != 0.0 {
                task.offset *= left;
                if task.offset.abs() < 0.5 {
                    task.offset = 0.0;
                }
                busy = true;
            }
        }
        if busy {
            self.docks[MAIN].needs_redraw = true;
        } else {
            let _ = unsafe { KillTimer(Some(self.docks[MAIN].hwnd), SLIDE_TIMER) };
        }
    }

    fn clicked(&mut self, hwnd: HWND, at: (i32, i32)) {
        if self.fullscreen && !self.dock(hwnd).is_out() {
            self.open_all(Duration::ZERO);
            return;
        }
        let item = self.item_at(hwnd, at);
        if self.dock(hwnd).pressed.take() != item {
            return; // pressed on one item, released on another
        }
        if !matches!(item, Some(Item::Task(_))) {
            self.picking = None;
        }
        match item {
            Some(Item::Start) if settings::own_start_menu() => start::toggle(),
            Some(Item::Start) => press_win(None),
            Some(Item::Tray) => self.toggle_tray(),
            Some(Item::QuickSettings) => panel::toggle("quick"),
            Some(Item::Clock) => panel::toggle("notifications"),
            Some(Item::Cpu | Item::Memory) => open(w!("taskmgr.exe")),
            Some(Item::Weather) if self.widgets.weather == Weather::NoLocation => {
                open(w!("ms-settings:privacy-location"))
            }
            Some(Item::Weather) => panel::toggle("weather"),
            Some(Item::Widgets) => panel::toggle("widgets"),
            Some(Item::Task(i)) if touch::is_touch() && self.tasks[i].windows.len() > 1 => self.pick_window(i),
            Some(Item::Task(i)) => {
                if let (true, Some((_, until))) = (touch::is_touch(), &mut self.touched) {
                    *until = Instant::now(); // the app is what's wanted now
                }
                self.task_clicked(i);
            }
            None => {}
        }
    }
}

/// Which place a dragged button belongs in, and how far it is from there. `left` is how
/// far it is from the first place.
fn drop_place(left: f32, width: f32, count: usize) -> (usize, f32) {
    let left = left.clamp(0.0, width * (count - 1) as f32);
    let place = ((left / width).round() as usize).min(count - 1);
    (place, left - place as f32 * width)
}

fn index_of(docks: &[Dock], hwnd: HWND) -> usize {
    docks.iter().position(|dock| dock.hwnd == hwnd).unwrap_or(MAIN)
}

/// Starts the app, also when it's already open. Most then open another window.
fn launch(task: &Task) {
    let app = &task.app;
    if std::path::Path::new(app).is_absolute() {
        return start::open_app(app.clone());
    }
    if app.contains('!') || icons::is_web_app(app) || icons::name_of_app(app).is_some() {
        return start::open_app(format!("shell:AppsFolder\\{app}"));
    }
    // An id that Windows can't start, such as that of a browser profile.
    if !task.windows.is_empty() {
        if let Some(command) = icons::relaunch_command(task.front) {
            return start::run_command(&command);
        }
        if let (Some(program), _) = icons::shell_names(task.front) {
            return start::open_app(program);
        }
    }
    start::open_app(app.clone());
}

/// Opens a program or settings page.
fn open(target: PCWSTR) {
    let none = PCWSTR::null();
    unsafe { ShellExecuteW(None, w!("open"), target, none, none, SW_SHOWNORMAL) };
}

fn from_bottom_center(cursor: POINT, monitor: &Monitor) -> Point {
    let screen = &monitor.bounds;
    Point {
        x: monitor.to_dips(cursor.x - (screen.left + screen.right) / 2),
        up: monitor.to_dips(screen.bottom - cursor.y),
    }
}

/// True while the left button is held, e.g. moving a window past the dock.
fn is_dragging() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 }
}

/// Presses Win, or Win+key, to open the matching Windows panel.
fn press_win(key: Option<VIRTUAL_KEY>) {
    press_keys(&[Some(VK_LWIN), key].into_iter().flatten().collect::<Vec<_>>());
}

/// Presses these together, and lets go in the opposite order.
pub fn press_keys(keys: &[VIRTUAL_KEY]) {
    let input = |key: VIRTUAL_KEY, up: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: if key == VK_LWIN { up | KEYEVENTF_EXTENDEDKEY } else { up },
                ..Default::default()
            },
        },
    };
    let down = keys.iter().map(|key| input(*key, KEYBD_EVENT_FLAGS(0)));
    let up = keys.iter().rev().map(|key| input(*key, KEYEVENTF_KEYUP));
    let inputs: Vec<INPUT> = down.chain(up).collect();
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragged_buttons_take_the_nearest_place() {
        assert_eq!(drop_place(0.0, 50.0, 3), (0, 0.0));
        assert_eq!(drop_place(24.0, 50.0, 3), (0, 24.0));
        assert_eq!(drop_place(26.0, 50.0, 3), (1, -24.0));
        assert_eq!(drop_place(-80.0, 50.0, 3), (0, 0.0), "not off the start");
        assert_eq!(drop_place(900.0, 50.0, 3), (2, 0.0), "not off the end");
    }
}
