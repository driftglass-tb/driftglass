//! The docks (or the full-width bar): follow the mouse, track open windows,
//! handle clicks.

use crate::aim::{Aim, Point};
use crate::dock::{Dock, FRAME_TIMER, MOUSE_LEFT};
use crate::glass::{Glass, GlassMaker};
use crate::icons::IconLoader;
use crate::layout::{CORNER_ZONE, EDGE_ZONE_HEIGHT, HINT_ZONE, Item, Kind, Layout};
use crate::monitor::{Monitor, Reservation};
use crate::render::{DOCK_RADIUS, Renderer, View};
use crate::settings::{self, Style};
use crate::weather::Weather;
use crate::widgets::Widgets;
use crate::{AnyResult, app_windows, autostart, panel, taskbar};
use std::cell::{Cell, RefCell};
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

// To change the shortcut, edit these. HOTKEY_TEXT is only what the menu shows.
const HOTKEY_TEXT: &str = "Ctrl+Alt+B";
const HOTKEY_MODIFIERS: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0);
const HOTKEY_KEY: VIRTUAL_KEY = VK_B;

const TICK_MS: u32 = 100;
/// Windows tells us when windows change; this catches anything it misses.
const FULL_REFRESH_TICKS: u32 = 20;
const WIDGET_TICKS: u32 = 10;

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

const TICK_TIMER: usize = 1;
// 2 is `dock::FRAME_TIMER`.
const AIM_TIMER: usize = 3;

const MENU_CLOSE_WINDOW: i32 = 1;
const MENU_SWITCH: i32 = 2;
const MENU_AUTOSTART: i32 = 3;
const MENU_EXIT: i32 = 4;
const MENU_STYLE: i32 = 5;
const MENU_FULLSCREEN_TIME: i32 = 6;

pub struct Task {
    pub hwnd: HWND,
    pub title: String,
    pub icon: Option<IWICBitmapSource>,
    pub bitmap: Option<ID2D1Bitmap>,
}

struct Bar {
    docks: [Dock; 3],
    /// Windows' transparency effects are on.
    transparency: bool,
    _glass_maker: Option<GlassMaker>,
    widgets: Widgets,
    renderer: Renderer,
    icons: IconLoader,
    tasks: Vec<Task>,
    front_to_back: Vec<HWND>,
    active: HWND,
    time: String,
    date: String,
    style: Style,
    /// Nothing is maximized on this monitor, so the docks stay out.
    pinned: bool,
    /// A fullscreen app is showing on this monitor.
    fullscreen: bool,
    /// Whether to show the time over fullscreen apps.
    fullscreen_time: bool,
    aim: Aim,
    last_cursor: POINT,
    /// The monitor we're on.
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
            lpszClassName: w!("TaskbarAppBar"),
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
            new_dock(w!("Taskbar App"))?,
            new_dock(w!("Taskbar App clock"))?,
            new_dock(w!("Taskbar App widgets"))?,
        ];
        let hwnd = docks[MAIN].hwnd;
        RegisterHotKey(Some(hwnd), 1, HOTKEY_MODIFIERS | MOD_NOREPEAT, HOTKEY_KEY.0 as u32)
            .map_err(|_| format!("Could not register {HOTKEY_TEXT}; another app is using it."))?;

        let bar = Bar {
            docks,
            transparency: settings::transparency_effects(),
            _glass_maker: glass_maker,
            widgets: Widgets::new(),
            renderer: Renderer::new()?,
            icons: IconLoader::new()?,
            tasks: Vec::new(),
            front_to_back: Vec::new(),
            active: HWND::default(),
            time: String::new(),
            date: String::new(),
            style: settings::load_style(),
            pinned: false,
            fullscreen: false,
            fullscreen_time: settings::fullscreen_time(),
            aim: Aim::default(),
            last_cursor: POINT::default(),
            monitor: None,
            last_under_mouse: HMONITOR::default(),
            reservation: Reservation::new(hwnd),
            ticks: 0,
            menu_open: false,
        };
        BAR.set(Some(bar));
        EXPLORER_STARTED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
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
    match msg {
        WM_TIMER if wp.0 == FRAME_TIMER => {
            with_bar(|bar| bar.dock(hwnd).animate());
        }
        WM_TIMER => {
            with_bar(match wp.0 {
                AIM_TIMER => Bar::watch_aim,
                TICK_TIMER => Bar::tick,
                _ => |_: &mut Bar| {},
            });
        }
        WM_HOTKEY => switch_taskbar(),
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
            with_bar(|bar| bar.mouse_moved(hwnd, at));
        }
        MOUSE_LEFT => {
            with_bar(|bar| {
                bar.dock(hwnd).pressed = None;
                bar.dock(hwnd).set_hover(None);
            });
        }
        WM_LBUTTONDOWN => {
            with_bar(|bar| bar.dock(hwnd).pressed = bar.item_at(hwnd, at));
        }
        WM_LBUTTONUP => {
            with_bar(|bar| bar.clicked(hwnd, at));
        }
        WM_MBUTTONUP => {
            with_bar(|bar| {
                if let Some(task) = bar.task_at(hwnd, at) {
                    app_windows::close(task);
                }
            });
        }
        WM_RBUTTONUP => show_menu(hwnd, at),
        WM_DESTROY => {
            with_bar(|bar| bar.reservation.set(None));
            unsafe { PostQuitMessage(0) }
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

fn switch_taskbar() {
    let to_windows = !USING_WINDOWS_TASKBAR.get();
    USING_WINDOWS_TASKBAR.set(to_windows);
    if to_windows {
        let _ = unsafe { EndMenu() };
        with_bar(|bar| {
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
    let task = with_bar(|bar| {
        bar.menu_open = true;
        bar.task_at(hwnd, at)
    })
    .flatten();

    let choice = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add = |flags, id: i32, text: &str| {
            let text = windows::core::HSTRING::from(text);
            let _ = AppendMenuW(menu, flags, id as usize, &text);
        };
        if task.is_some() {
            add(MF_STRING, MENU_CLOSE_WINDOW, "Close window");
            add(MF_SEPARATOR, 0, "");
        }
        add(MF_STRING, MENU_SWITCH, &format!("Switch to Windows taskbar\t{HOTKEY_TEXT}"));
        let check = |on| if on { MF_CHECKED } else { MF_UNCHECKED };
        let is_bar = settings::load_style() == Style::Bar;
        add(MF_STRING | check(is_bar), MENU_STYLE, "Full-width bar");
        let time = check(settings::fullscreen_time());
        add(MF_STRING | time, MENU_FULLSCREEN_TIME, "Show time over fullscreen apps");
        add(MF_STRING | check(autostart::is_enabled()), MENU_AUTOSTART, "Start at login");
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

    match (choice, task) {
        (MENU_CLOSE_WINDOW, Some(task)) => app_windows::close(task),
        (MENU_SWITCH, _) => switch_taskbar(),
        (MENU_STYLE, _) => {
            with_bar(Bar::switch_style);
        }
        (MENU_FULLSCREEN_TIME, _) => {
            with_bar(|bar| {
                bar.fullscreen_time = !bar.fullscreen_time;
                settings::save_fullscreen_time(bar.fullscreen_time);
            });
        }
        (MENU_AUTOSTART, _) => autostart::toggle(),
        (MENU_EXIT, _) => {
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
        if WINDOWS_CHANGED.take() || full_refresh {
            self.refresh_tasks();
        }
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
                Some(current) if !settled || (self.any_out() && !self.pinned) => current.handle,
                _ => under_mouse,
            };
            let monitor = Monitor::get(handle);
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
            let is_dock = self.style == Style::Dock;
            let show_main = !fullscreen || (is_dock && self.fullscreen_time);
            if show_main {
                if is_dock {
                    self.open_or_close(cursor, &monitor);
                }
                self.redraw_if_needed(); // before they appear, not after
            }
            self.docks[MAIN].set_visible(show_main);
            for corner in [CLOCK, WIDGETS] {
                self.docks[corner].set_visible(is_dock && !fullscreen);
            }
        }
    }

    fn dock(&mut self, hwnd: HWND) -> &mut Dock {
        &mut self.docks[index_of(&self.docks, hwnd)]
    }

    fn any_out(&self) -> bool {
        self.docks.iter().any(Dock::is_out)
    }

    fn move_to(&mut self, monitor: Option<Monitor>) {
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

        let main = self.dock_layout(monitor);
        let main_wanted = if self.docks[MAIN].is_out() {
            at.x.abs() <= main.panel.width() / 2.0 + SLACK && below(dock_height(&main))
        } else {
            let at_hint = at.x.abs() <= HINT_ZONE.0 / 2.0 && below(HINT_ZONE.1);
            let at_edge = at.x.abs() <= main.panel.width() / 2.0 && below(EDGE_ZONE_HEIGHT);
            // Over a fullscreen app it takes a click: video controls are often here.
            (at_hint || at_edge) && !is_dragging() && !self.fullscreen
        };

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
            } else {
                in_corner(CORNER_ZONE.0, CORNER_ZONE.1) && !is_dragging() && !self.fullscreen
            };
            self.docks[index].update(self.pinned || wanted);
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
        let Some(monitor) = Monitor::get(handle) else { return };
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
            self.docks[MAIN].open_early(ARRIVAL_TIME);
        }
    }

    fn switch_style(&mut self) {
        self.style = match self.style {
            Style::Dock => Style::Bar,
            Style::Bar => Style::Dock,
        };
        settings::save_style(self.style);
        self.docks.iter_mut().for_each(Dock::reset);
        self.redraw_all();
    }

    fn refresh_tasks(&mut self) {
        let windows = app_windows::list();
        self.front_to_back = windows.iter().map(|(hwnd, _)| *hwnd).collect();
        let mut changed = false;

        let before = self.tasks.len();
        self.tasks.retain(|task| self.front_to_back.contains(&task.hwnd));
        changed |= self.tasks.len() != before;

        // Existing buttons keep their place; new windows go on the end.
        for (hwnd, title) in windows {
            match self.tasks.iter_mut().find(|task| task.hwnd == hwnd) {
                Some(task) if task.title == title => {}
                Some(task) => {
                    task.title = title;
                    changed = true;
                }
                None => {
                    let icon = self.icons.load(hwnd);
                    self.tasks.push(Task { hwnd, title, icon, bitmap: None });
                    changed = true;
                }
            }
        }

        let active = app_windows::active();
        changed |= active != self.active;
        self.active = active;
        if changed {
            self.docks[MAIN].needs_redraw = true;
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
        let dock = &mut self.docks[index];
        let view = View {
            layout: &layout,
            active: self.active,
            hover: dock.hover,
            time: &self.time,
            date: &self.date,
            widgets: &self.widgets,
            glass: self.transparency && dock.glass.is_some(),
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

        let has_glass = view.glass && layout.kind == Kind::Dock;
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
            (Style::Dock, CLOCK | WIDGETS) => Layout::corner_hint(index == WIDGETS),
            (Style::Dock, _) if is_out => self.dock_layout(monitor),
            (Style::Dock, _) => Layout::hint(&self.time),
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

    fn task_at(&self, hwnd: HWND, at: (i32, i32)) -> Option<HWND> {
        match self.item_at(hwnd, at)? {
            Item::Task(i) => Some(self.tasks[i].hwnd),
            _ => None,
        }
    }

    fn mouse_moved(&mut self, hwnd: HWND, at: (i32, i32)) {
        if self.style == Style::Dock && !self.fullscreen && !self.dock(hwnd).is_out() {
            self.dock(hwnd).update(true); // touched the hint itself
        }
        let item = self.item_at(hwnd, at);
        let dock = self.dock(hwnd);
        dock.watch_for_leave();
        dock.set_hover(item);
    }

    fn clicked(&mut self, hwnd: HWND, at: (i32, i32)) {
        if self.fullscreen && !self.dock(hwnd).is_out() {
            self.dock(hwnd).update(true);
            return;
        }
        let item = self.item_at(hwnd, at);
        if self.dock(hwnd).pressed.take() != item {
            return; // pressed on one item, released on another
        }
        match item {
            Some(Item::Start) => press_win(None),
            Some(Item::QuickSettings) => press_win(Some(VK_A)),
            Some(Item::Clock) => press_win(Some(VK_N)),
            Some(Item::Cpu | Item::Memory) => open(w!("taskmgr.exe")),
            Some(Item::Weather) if self.widgets.weather == Weather::NoLocation => {
                open(w!("ms-settings:privacy-location"))
            }
            Some(Item::Weather) => panel::toggle("weather"),
            Some(Item::Widgets) => panel::toggle("widgets"),
            Some(Item::Task(i)) => app_windows::toggle(self.tasks[i].hwnd),
            None => {}
        }
    }
}

fn index_of(docks: &[Dock], hwnd: HWND) -> usize {
    docks.iter().position(|dock| dock.hwnd == hwnd).unwrap_or(MAIN)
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
    let input = |key: VIRTUAL_KEY, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() },
        },
    };
    let mut inputs = vec![input(VK_LWIN, KEYEVENTF_EXTENDEDKEY)];
    if let Some(key) = key {
        inputs.push(input(key, KEYBD_EVENT_FLAGS(0)));
        inputs.push(input(key, KEYEVENTF_KEYUP));
    }
    inputs.push(input(VK_LWIN, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP));
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}
