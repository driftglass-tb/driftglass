//! The widgets panel, the quick settings and the settings window: web pages in WebView2.
//!
//! Each runs in its own process, so all of its memory is freed when it closes.
//! The page asks for things by posting `{id, call, ...}` messages, and gets
//! `{id, ok, value}` back. Only the page itself can do that: widgets written by
//! users run in sandboxed frames.

use crate::accent::Accent;
use crate::glass::{Glass, GlassMaker};
use crate::monitor::Monitor;
use crate::render::DOCK_RADIUS;
use crate::settings::{self, Hotkey, Style};
use crate::widgets::{self, Widgets};
use crate::bar::press_keys;
use crate::start::extensions::{self, Extension};
use crate::cards::script::installed;
use crate::start::catalog;
use crate::{AnyResult, app_windows, autostart, bar, cards, http, quick, timer, update, weather};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    WebMessageReceivedEventHandler,
};
use windows::Data::Json::{JsonObject, JsonValue};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_K, VK_L, VK_LWIN, VK_N};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};

/// One of the windows this can be.
struct Kind {
    class: PCWSTR,
    title: PCWSTR,
    mutex: PCWSTR,
    page: &'static str,
    views: &'static [&'static str],
    /// In DIPs.
    width: f32,
    height: f32,
    place: Place,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Panes above the docks, that close when something else is clicked.
    Left,
    Right,
    /// An ordinary window, with a title bar and a button on the taskbar.
    Window,
}

static WIDGETS: Kind = Kind {
    class: w!("DriftglassPanel"),
    title: w!("Widgets"),
    mutex: w!("Local\\DriftglassPanel"),
    page: include_str!("pages/widgets.html"),
    views: &["widgets", "weather"],
    width: 764.0,
    height: 740.0,
    place: Place::Left,
};
static QUICK: Kind = Kind {
    class: w!("DriftglassQuick"),
    title: w!("Quick settings"),
    mutex: w!("Local\\DriftglassQuick"),
    page: include_str!("pages/quick.html"),
    views: &["quick", "notifications"],
    width: 364.0,
    height: 470.0, // the page then asks for what it needs
    place: Place::Right,
};
static SETTINGS: Kind = Kind {
    class: w!("DriftglassSettings"),
    title: w!("Driftglass settings"),
    mutex: w!("Local\\DriftglassSettings"),
    page: include_str!("pages/settings.html"),
    views: &["settings"],
    width: 980.0,
    height: 720.0,
    place: Place::Window,
};
// `PCWSTR` is a plain pointer to text that never changes.
unsafe impl Sync for Kind {}

/// In DIPs.
const SIDE_GAP: f32 = 10.0;
/// Leaves room for the docks.
const BOTTOM_GAP: f32 = 80.0;
/// The smallest that the settings window can be made.
const MIN_SIZE: (f32, f32) = (720.0, 420.0);

/// Background, as 0x00BBGGRR. Matches the page, so there's no flash.
const BACKGROUND: COLORREF = COLORREF(0x001C1C1C);

/// From the dock: show the view with this index, or close if it's showing.
const WM_SHOW_VIEW: u32 = WM_APP + 1;
/// From a background thread: `lparam` is a `Box<Reply>`.
const WM_REPLY: u32 = WM_APP + 2;
/// From a background thread: `lparam` is a `Box<String>` of JSON for the page.
const WM_EVENT: u32 = WM_APP + 3;
const CLOSE_TIMER: usize = 1;
/// Time for the page's last save to reach us.
const CLOSE_DELAY_MS: u32 = 300;

struct Reply {
    id: f64,
    result: Result<String, String>,
}

thread_local! {
    static KIND: Cell<&'static Kind> = const { Cell::new(&WIDGETS) };
    static CONTROLLER: RefCell<Option<ICoreWebView2Controller>> = const { RefCell::new(None) };
    /// Kept for as long as the window is.
    static GLASS: RefCell<Option<(GlassMaker, Glass)>> = const { RefCell::new(None) };
    static STATS: RefCell<Option<Widgets>> = const { RefCell::new(None) };
    /// The page is loaded, and we're not closing.
    static READY: Cell<bool> = const { Cell::new(false) };
    /// Something is being edited, so clicking elsewhere shouldn't close us.
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static VIEW: Cell<usize> = const { Cell::new(0) };
}

fn kind_of(view: &str) -> &'static Kind {
    [&QUICK, &SETTINGS].into_iter().find(|kind| kind.views.contains(&view)).unwrap_or(&WIDGETS)
}

fn is_window() -> bool {
    KIND.get().place == Place::Window
}

/// Opens the settings window, or brings it to the front.
pub fn open_settings() {
    match unsafe { FindWindowW(SETTINGS.class, None) } {
        Ok(hwnd) => app_windows::activate(hwnd),
        Err(_) => toggle(SETTINGS.views[0]),
    }
}

pub fn are_settings_open() -> bool {
    unsafe { FindWindowW(SETTINGS.class, None) }.is_ok()
}

/// When the docks exit, because there's nothing left to set.
pub fn close_settings() {
    if let Ok(hwnd) = unsafe { FindWindowW(SETTINGS.class, None) } {
        app_windows::close(hwnd);
    }
}

/// Called by the dock. Opens the pane with `view`, switches to it, or closes it.
pub fn toggle(view: &str) {
    unsafe {
        let kind = kind_of(view);
        if let Ok(hwnd) = FindWindowW(kind.class, None) {
            let index = WPARAM(view_index(kind, view));
            let _ = PostMessageW(Some(hwnd), WM_SHOW_VIEW, index, LPARAM(0));
        } else if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe).args(["--panel", view]).spawn();
            // We got the click, so we're the one who can let it take focus.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
    }
}

fn view_index(kind: &Kind, view: &str) -> usize {
    kind.views.iter().position(|name| *name == view).unwrap_or(0)
}

pub fn run(view: &str) -> AnyResult<()> {
    unsafe {
        let kind = kind_of(view);
        KIND.set(kind);
        let _mutex = CreateMutexW(None, true, kind.mutex)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(()); // a double click; the first one is still starting
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        VIEW.set(view_index(kind, view));
        let hwnd = create_window(kind)?;
        // Shown before there's anything in it, because the web engine slows down
        // pages that aren't visible. Its background is already the right colour.
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        create_webview(hwnd)?;

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        Ok(())
    }
}

unsafe fn create_window(kind: &Kind) -> AnyResult<HWND> {
    unsafe {
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor)?;
        let monitor = Monitor::get(MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST))
            .ok_or("Could not find the monitor.")?;
        let pixels = |dips: f32| (dips * monitor.dpi as f32 / 96.0) as i32;
        let screen = monitor.bounds;
        let is_window = kind.place == Place::Window;
        let room = screen.bottom - screen.top - pixels(BOTTOM_GAP + SIDE_GAP);
        let width = pixels(kind.width).min(screen.right - screen.left - 2 * pixels(SIDE_GAP));
        let height = pixels(kind.height).min(room);

        let left = match kind.place {
            Place::Left => screen.left + pixels(SIDE_GAP),
            Place::Right => screen.right - pixels(SIDE_GAP) - width,
            Place::Window => (screen.left + screen.right - width) / 2,
        };
        let lowest = screen.bottom - pixels(BOTTOM_GAP) - height;
        let top = if is_window { (screen.top + pixels(SIDE_GAP) + lowest) / 2 } else { lowest };

        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: if is_window { icon() } else { HICON::default() },
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: CreateSolidBrush(BACKGROUND),
            lpszClassName: kind.class,
            ..Default::default()
        });
        if !is_window
            && settings::transparency_effects()
            && let Ok(maker) = GlassMaker::new()
            && let Ok(glass) = maker.make()
        {
            GLASS.set(Some((maker, glass)));
        }
        let glass_hwnd = GLASS.with_borrow(|glass| glass.as_ref().map(|(_, glass)| glass.hwnd()));
        // Without a background of its own, so that the glass shows through.
        let glass_style =
            if has_glass() { WS_EX_NOREDIRECTIONBITMAP } else { WINDOW_EX_STYLE(0) };
        let (style, more_style) = if is_window {
            (WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0))
        } else {
            (WS_POPUP, WS_EX_TOPMOST | WS_EX_TOOLWINDOW | glass_style)
        };
        let hwnd = CreateWindowExW(
            more_style,
            kind.class,
            kind.title,
            style | WS_CLIPCHILDREN,
            left,
            top,
            width,
            height,
            glass_hwnd,
            None,
            Some(instance),
            None,
        )?;
        GLASS.with_borrow_mut(|glass| -> AnyResult<()> {
            if let Some((_, glass)) = glass {
                let mut area = RECT::default();
                GetWindowRect(hwnd, &mut area)?;
                glass.place(area, DOCK_RADIUS * monitor.dpi as f32 / 96.0, 1.0)?;
                glass.set_visible(true);
            }
            Ok(())
        })?;
        if is_window {
            // The title bar in the colour of the page, so that they're one surface.
            let color = BACKGROUND;
            let value = (&raw const color).cast();
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, value, 4);
        }
        // With glass, the page and the glass do the rounding, to match the docks.
        let corners = if has_glass() { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
        let size = size_of_val(&corners) as u32;
        let value = (&raw const corners).cast();
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, value, size);
        let dark = BOOL(1);
        let value = (&raw const dark).cast();
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, value, 4);
        Ok(hwnd)
    }
}

/// The app's icon, for the title bar and the taskbar. Nothing if that fails.
fn icon() -> HICON {
    let png = include_bytes!("../assets/icon.png");
    let version = 0x0003_0000; // the only one there is
    unsafe { CreateIconFromResourceEx(png, true, version, 64, 64, LR_DEFAULTCOLOR) }.unwrap_or_default()
}

/// Changes the height, in DIPs, keeping the bottom where it is.
fn resize(hwnd: HWND, height: f32) {
    let mut area = RECT::default();
    let monitor = unsafe {
        if GetWindowRect(hwnd, &mut area).is_err() {
            return;
        }
        Monitor::get(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))
    };
    let Some(monitor) = monitor else { return };
    let scale = monitor.dpi as f32 / 96.0;
    let highest = monitor.bounds.top + (SIDE_GAP * scale) as i32;
    area.top = (area.bottom - (height.max(80.0) * scale).round() as i32).max(highest);
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    unsafe {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(hwnd, None, area.left, area.top, width, height, flags);
    }
    GLASS.with_borrow_mut(|glass| {
        if let Some((_, glass)) = glass {
            let _ = glass.place(area, DOCK_RADIUS * scale, 1.0);
        }
    });
}

/// Makes the page as large as the window.
fn fit_page(hwnd: HWND) {
    CONTROLLER.with_borrow(|controller| {
        let mut inside = RECT::default();
        if let Some(controller) = controller
            && unsafe { GetClientRect(hwnd, &mut inside) }.is_ok()
        {
            let _ = unsafe { controller.SetBounds(inside) };
        }
    });
}

fn has_glass() -> bool {
    GLASS.with_borrow(Option::is_some)
}

fn create_webview(hwnd: HWND) -> AnyResult<()> {
    let data = data_folder("LOCALAPPDATA")?.join("WebView2");
    let data = HSTRING::from(data.as_os_str());

    let (send, receive) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &data, None, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |result, environment| {
            result?;
            let _ = send.send(environment);
            Ok(())
        }),
    )
    .map_err(|error| format!("Could not start WebView2: {error:?}"))?;
    let environment: ICoreWebView2Environment =
        receive.recv()?.ok_or("WebView2 did not start.")?;

    let (send, receive) = mpsc::channel();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            environment
                .CreateCoreWebView2Controller(hwnd, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |result, controller| {
            result?;
            let _ = send.send(controller);
            Ok(())
        }),
    )
    .map_err(|error| format!("Could not open WebView2: {error:?}"))?;
    let controller: ICoreWebView2Controller = receive.recv()?.ok_or("WebView2 did not open.")?;

    unsafe {
        if let Ok(controller) = controller.cast::<ICoreWebView2Controller2>() {
            let opacity = if has_glass() { 0 } else { 255 };
            let color = COREWEBVIEW2_COLOR { A: opacity, R: 28, G: 28, B: 28 };
            controller.SetDefaultBackgroundColor(color)?;
        }
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area)?;
        controller.SetBounds(area)?;

        let webview = controller.CoreWebView2()?;
        let settings = webview.Settings()?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }

        let mut token = 0;
        // Only the top page's messages arrive here, not those from frames in it.
        let on_message = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut json = PWSTR::null();
                args.WebMessageAsJson(&mut json)?;
                let text = json.to_hstring();
                CoTaskMemFree(Some(json.0.cast()));
                if let Ok(message) = JsonObject::Parse(&text) {
                    handle(hwnd, &message);
                }
            }
            Ok(())
        }));
        webview.add_WebMessageReceived(&on_message, &mut token)?;

        // Once our page is up, nothing may replace it (say, a dropped file).
        let on_navigate = NavigationStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args.filter(|_| READY.get()) {
                args.SetCancel(true)?;
            }
            Ok(())
        }));
        webview.add_NavigationStarting(&on_navigate, &mut token)?;

        let on_new_window = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                args.SetHandled(true)?;
            }
            Ok(())
        }));
        webview.add_NewWindowRequested(&on_new_window, &mut token)?;

        // Camera, microphone, location and so on.
        let on_permission = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
            }
            Ok(())
        }));
        webview.add_PermissionRequested(&on_permission, &mut token)?;

        let page = KIND.get().page;
        let mut page = page
            .replacen("/* common.css */", include_str!("pages/common.css"), 1)
            .replacen("/* common.js */", include_str!("pages/common.js"), 1)
            .replacen("/* controls.css */", include_str!("pages/controls.css"), 1)
            .replacen("/* controls.js */", include_str!("pages/controls.js"), 1);
        let class = if has_glass() { "glass" } else { "" };
        let (tint, accent) = (settings::glass_tint(), Accent::load().css());
        let html = format!("<html class=\"{class}\" style=\"--tint: {tint}%; {accent}\">");
        page = page.replacen("<html>", &html, 1);
        webview.NavigateToString(&HSTRING::from(page))?;
    }
    CONTROLLER.set(Some(controller));
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE if !is_window() => {
            let losing_focus = wp.0 & 0xFFFF == WA_INACTIVE as usize;
            if losing_focus && READY.get() && !BUSY.get() {
                close(hwnd);
            }
        }
        WM_SETFOCUS => focus_page(),
        WM_SIZE if wp.0 != SIZE_MINIMIZED as usize => fit_page(hwnd),
        WM_GETMINMAXINFO if is_window() => unsafe {
            let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
            let limits = &mut *(lp.0 as *mut MINMAXINFO);
            limits.ptMinTrackSize =
                POINT { x: (MIN_SIZE.0 * scale) as i32, y: (MIN_SIZE.1 * scale) as i32 };
        },
        // Moved to a monitor with another scale: Windows says which size fits there.
        WM_DPICHANGED if is_window() => unsafe {
            let RECT { left, top, right, bottom } = *(lp.0 as *const RECT);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(hwnd, None, left, top, right - left, bottom - top, flags);
        },
        WM_SHOW_VIEW => {
            if VIEW.get() == wp.0 && !BUSY.get() {
                close(hwnd);
            } else if let Some(view) = KIND.get().views.get(wp.0) {
                VIEW.set(wp.0);
                post(&format!("{{\"event\":\"view\",\"view\":\"{view}\"}}"));
                let _ = unsafe { SetForegroundWindow(hwnd) };
            }
        }
        WM_REPLY => {
            let reply = unsafe { Box::from_raw(lp.0 as *mut Reply) };
            respond(reply.id, reply.result);
        }
        WM_EVENT => post(&unsafe { Box::from_raw(lp.0 as *mut String) }),
        WM_TIMER if wp.0 == CLOSE_TIMER => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        WM_CLOSE => close(hwnd),
        WM_DESTROY => {
            if let Some(controller) = CONTROLLER.take() {
                let _ = unsafe { controller.Close() };
            }
            unsafe { PostQuitMessage(0) }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// Hides at once, and ends after the page's last save has arrived.
fn close(hwnd: HWND) {
    READY.set(false);
    GLASS.with_borrow_mut(|glass| {
        if let Some((_, glass)) = glass {
            glass.remove();
        }
    });
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        SetTimer(Some(hwnd), CLOSE_TIMER, CLOSE_DELAY_MS, None);
    }
}

fn focus_page() {
    CONTROLLER.with_borrow(|controller| {
        if let Some(controller) = controller {
            let _ = unsafe { controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
        }
    });
}

/// Handles one message from the page.
fn handle(hwnd: HWND, message: &JsonObject) {
    let text = |name: &str| {
        message.GetNamedString(&HSTRING::from(name)).map(|s| s.to_string()).unwrap_or_default()
    };
    let number = |name: &str| message.GetNamedNumber(&HSTRING::from(name)).unwrap_or(0.0);
    let id = number("id");
    let done = || Ok("null".to_string());

    let result = match text("call").as_str() {
        "load" => Ok(format!(
            "{{\"state\":{},\"locale\":{},\"view\":{}}}",
            load_json("widgets.json").unwrap_or("null".into()),
            quote(&weather::locale()),
            quote(KIND.get().views[VIEW.get()]),
        )),
        "ready" => {
            READY.set(true);
            focus_page();
            done()
        }
        "save" => save_json("widgets.json", &text("state")).map(|_| "null".into()).map_err(|e| e.to_string()),
        "view" => {
            VIEW.set(view_index(KIND.get(), &text("view")));
            done()
        }
        "busy" => {
            BUSY.set(number("on") != 0.0);
            done()
        }
        "stats" => Ok(stats()),
        "open" => open(&text("target")),
        "startTimer" => {
            if timer::start(&text("timer"), &text("plan")) {
                done()
            } else {
                Err("Could not start the timer.".into())
            }
        }
        "timerState" => Ok(timer::state(&text("timer"))),
        "timerCommand" => {
            timer::command(&text("timer"), &text("command"));
            done()
        }
        "close" => {
            close(hwnd);
            done()
        }
        "forecast" => return in_background(hwnd, id, weather::forecast),
        "fetch" => {
            let url = text("url");
            return in_background(hwnd, id, move || http::get_url(&url).map_err(|e| e.message()));
        }
        "extensionWidgets" => Ok(extension_widgets()),
        "widgets" => Ok(installed::list()),
        "widgetOffers" => return in_background(hwnd, id, installed::offers),
        "installWidget" => {
            let (key, agreed) = (text("key"), number("agreed") != 0.0);
            return in_background(hwnd, id, move || installed::install(&key, agreed));
        }
        "removeWidget" => installed::remove(&text("name")).map(|()| "null".into()),
        "openCard" => cards::open(&text("card")).map(|()| "null".into()),
        "openSettings" => {
            open_settings(); // which takes the focus, and so closes this
            done()
        }
        "checkUpdate" => return in_background(hwnd, id, update::check),
        "installUpdate" => return in_background(hwnd, id, update::install),
        "options" => Ok(options()),
        "setOption" => set_option(&text("name"), number("value")).map(|()| "null".into()),
        "profiles" => Ok(load_json("profiles.json").unwrap_or("{}".into())),
        "saveProfiles" => {
            save_json("profiles.json", &text("profiles")).map(|_| "null".into()).map_err(|e| e.to_string())
        }
        "extensions" => Ok(list_extensions()),
        "setExtension" => {
            extensions::set_enabled(&text("extension"), number("on") != 0.0).map(|()| "null".into())
        }
        "setExtensionSetting" => {
            let (extension, setting) = (text("extension"), text("setting"));
            extensions::set_setting(&extension, &setting, number("on") != 0.0).map(|()| "null".into())
        }
        "catalog" => return in_background(hwnd, id, catalog::list),
        "installExtension" => {
            let extension = text("extension");
            return in_background(hwnd, id, move || catalog::install(&extension).map(|()| String::new()));
        }
        "removeExtension" => catalog::remove(&text("extension")).map(|()| "null".into()),
        "newExtension" => extensions::create(&text("name"))
            .and_then(|id| extensions::show_folder(&id))
            .map(|()| "null".into()),
        "openExtension" => extensions::show_folder(&text("extension")).map(|()| "null".into()),
        "setHotkey" => match Hotkey::new(number("modifiers") as u32, number("key") as u32) {
            Some(hotkey) if bar::change_hotkey(hotkey) => {
                hotkey.save();
                Ok(quote(&hotkey.to_string()))
            }
            Some(hotkey) => Err(format!("{hotkey} is used by another app.")),
            None => Err("Use Ctrl or Alt with a letter, a number or F1 to F12.".into()),
        },
        "resize" => {
            resize(hwnd, number("height") as f32);
            done()
        }
        "project" => project(&text("mode")),
        "press" => press(&text("keys")),
        other => match quick::request(other, message, Notifier(hwnd.0 as isize)) {
            Some(work) => return in_background(hwnd, id, work),
            None => Err("Unknown request.".into()),
        },
    };
    respond(id, result);
}

/// Sends events to the page from any thread.
#[derive(Clone, Copy)]
pub struct Notifier(isize);

impl Notifier {
    pub fn send(self, json: &str) {
        let event = Box::into_raw(Box::new(json.to_string()));
        unsafe {
            if PostMessageW(Some(HWND(self.0 as _)), WM_EVENT, WPARAM(0), LPARAM(event as isize)).is_err() {
                drop(Box::from_raw(event)); // the window has closed
            }
        }
    }
}

/// Changes which screens are used, like Win+P.
fn project(mode: &str) -> Result<String, String> {
    if !["internal", "clone", "extend", "external"].contains(&mode) {
        return Err("Unknown mode.".into());
    }
    std::process::Command::new("DisplaySwitch.exe")
        .arg(format!("/{mode}"))
        .spawn()
        .map(|_| "null".into())
        .map_err(|error| error.to_string())
}

/// Presses the shortcut of a Windows tool that can't be opened in another way.
fn press(keys: &str) -> Result<String, String> {
    match keys {
        "cast" => press_keys(&[VK_LWIN, VK_K]),
        "captions" => press_keys(&[VK_LWIN, VK_CONTROL, VK_L]),
        "notifications" => press_keys(&[VK_LWIN, VK_N]),
        _ => return Err("Unknown shortcut.".into()),
    }
    Ok("null".into())
}

/// Runs `work` on another thread. The text it returns is sent as a JSON string.
fn in_background(hwnd: HWND, id: f64, work: impl FnOnce() -> Result<String, String> + Send + 'static) {
    let hwnd = hwnd.0 as isize;
    std::thread::spawn(move || {
        let result = work().map(|text| quote(&text));
        let reply = Box::into_raw(Box::new(Reply { id, result }));
        let hwnd = Some(HWND(hwnd as _));
        unsafe {
            if PostMessageW(hwnd, WM_REPLY, WPARAM(0), LPARAM(reply as isize)).is_err() {
                drop(Box::from_raw(reply)); // the panel has closed
            }
        }
    });
}

fn respond(id: f64, result: Result<String, String>) {
    let (ok, value) = match result {
        Ok(json) => (true, json),
        Err(error) => (false, quote(&error)),
    };
    post(&format!("{{\"id\":{id},\"ok\":{ok},\"value\":{value}}}"));
}

fn post(json: &str) {
    CONTROLLER.with_borrow(|controller| {
        if let Some(webview) = controller.as_ref().and_then(|c| unsafe { c.CoreWebView2() }.ok()) {
            let _ = unsafe { webview.PostWebMessageAsJson(&HSTRING::from(json)) };
        }
    });
}

/// As a JSON string, with quotes and escapes.
pub fn quote(text: &str) -> String {
    JsonValue::CreateStringValue(&HSTRING::from(text))
        .and_then(|value| value.Stringify())
        .map(|json| json.to_string())
        .unwrap_or("\"\"".into())
}

/// The app's own settings, for the settings window.
fn options() -> String {
    let hotkey = Hotkey::load();
    format!(
        "{{\"fullWidth\":{},\"login\":{},\"fullscreenTime\":{},\"timerSound\":{},\"startMenu\":{},\
         \"aimSpeed\":{},\"glassTint\":{},\"glass\":{},\"calendarFolded\":{},\"hotkey\":{},\
         \"hotkeyModifiers\":{},\"hotkeyKey\":{},\"version\":{}}}",
        settings::load_style() == Style::Bar,
        autostart::is_enabled(),
        settings::fullscreen_time(),
        settings::timer_sound(),
        settings::own_start_menu(),
        settings::aim_speed(),
        settings::glass_tint(),
        settings::transparency_effects(),
        settings::calendar_folded(),
        quote(&hotkey.to_string()),
        hotkey.modifiers.0,
        hotkey.key,
        quote(update::VERSION),
    )
}

fn set_option(name: &str, value: f64) -> Result<(), String> {
    let on = value != 0.0;
    match name {
        "fullWidth" => settings::save_style(if on { Style::Bar } else { Style::Dock }),
        "login" => {
            if autostart::is_enabled() != on {
                autostart::toggle();
            }
        }
        "fullscreenTime" => settings::save_fullscreen_time(on),
        "startMenu" => settings::save_own_start_menu(on),
        "timerSound" => settings::save_timer_sound(on),
        "calendarFolded" => settings::save_calendar_folded(on),
        "aimSpeed" => settings::save_aim_speed(value as u32),
        "glassTint" => settings::save_glass_tint(value as u32),
        _ => return Err("Unknown setting.".into()),
    }
    bar::reload();
    Ok(())
}

/// The start menu's extensions, for the settings window.
fn list_extensions() -> String {
    let list = |items: Vec<String>| format!("[{}]", items.join(","));
    let extensions = extensions::all().into_iter().map(|extension| {
        let commands = extension.commands.iter().map(|command| {
            format!("{{\"title\":{},\"keyword\":{}}}", quote(&command.title), quote(&command.keyword))
        });
        let settings = extension.settings.iter().map(|setting| {
            format!(
                "{{\"id\":{},\"title\":{},\"detail\":{},\"on\":{}}}",
                quote(&setting.id),
                quote(&setting.title),
                quote(&setting.detail),
                setting.on,
            )
        });
        format!(
            "{{\"id\":{},\"name\":{},\"description\":{},\"version\":{},\"author\":{},\"enabled\":{},\
             \"runsPrograms\":{},\"commands\":{},\"widgets\":{},\"settings\":{},\"errors\":{}}}",
            quote(&extension.id),
            quote(&extension.name),
            quote(&extension.description),
            quote(&extension.version),
            quote(&extension.author),
            extension.enabled,
            extension.runs_programs(),
            list(commands.collect()),
            list(extension.widgets.iter().map(|widget| format!("{{\"title\":{}}}", quote(&widget.title))).collect()),
            list(settings.collect()),
            list(extension.errors.iter().map(|error| quote(error)).collect()),
        )
    });
    list(extensions.collect())
}

/// Those of the extensions that are turned on, for the widgets panel.
fn extension_widgets() -> String {
    let extensions = extensions::all().into_iter().filter(|extension| extension.enabled);
    let widgets = extensions.flat_map(|extension| {
        let Extension { id, name, widgets, .. } = extension;
        widgets.into_iter().map(move |widget| {
            let detail = if widget.detail.is_empty() { &name } else { &widget.detail };
            let card = format!("{}{id}/{}", cards::EXTENSION, widget.id);
            format!(
                "{{\"card\":{},\"title\":{},\"detail\":{}}}",
                quote(&card),
                quote(&widget.title),
                quote(detail),
            )
        })
    });
    format!("[{}]", widgets.collect::<Vec<_>>().join(","))
}

fn stats() -> String {
    STATS.with_borrow_mut(|stats| {
        let stats = stats.get_or_insert_with(Widgets::new);
        stats.refresh();
        let disks: Vec<String> = widgets::disks()
            .into_iter()
            .map(|(name, used, total)| {
                format!("{{\"name\":{},\"used\":{used},\"total\":{total}}}", quote(&name))
            })
            .collect();
        format!(
            "{{\"cpu\":{},\"memory\":{},\"memoryText\":{},\"disks\":[{}]}}",
            stats.cpu,
            stats.memory,
            quote(&stats.memory_text),
            disks.join(",")
        )
    })
}

/// Opens one of a fixed set of Windows apps, or a web page. Never anything else,
/// because the address can come from a widget someone shared.
fn open(target: &str) -> Result<String, String> {
    let target = match target {
        "sticky-notes" => "shell:AppsFolder\\Microsoft.MicrosoftStickyNotes_8wekyb3d8bbwe!App",
        "to-do" => "shell:AppsFolder\\Microsoft.Todos_8wekyb3d8bbwe!App",
        "clock" => "shell:AppsFolder\\Microsoft.WindowsAlarms_8wekyb3d8bbwe!App",
        "calendar" => {
            "shell:AppsFolder\\Microsoft.OutlookForWindows_8wekyb3d8bbwe!Microsoft.OutlookforWindows"
        }
        "weather" => "shell:AppsFolder\\Microsoft.BingWeather_8wekyb3d8bbwe!App",
        "task-manager" => "taskmgr.exe",
        "location-settings" => "ms-settings:privacy-location",
        "wifi-settings" => "ms-settings:network-wifi",
        "bluetooth-settings" => "ms-settings:bluetooth",
        "microphone-settings" => "ms-settings:privacy-microphone",
        "dark-settings" => "ms-settings:colors",
        "accessibility" => "ms-settings:easeofaccess",
        "power-settings" => "ms-settings:powersleep",
        "hotspot-settings" => "ms-settings:network-mobilehotspot",
        "vpn-settings" => "ms-settings:network-vpn",
        "display-settings" => "ms-settings:display",
        "captions-settings" => "ms-settings:easeofaccess-closedcaptioning",
        "location-privacy" => "ms-settings:privacy-location",
        "notification-settings" => "ms-settings:notifications",
        "night-light" => "ms-settings:nightlight",
        "sound-settings" => "ms-settings:sound",
        "windows-settings" => "ms-settings:",
        // Battery, VPN and whatever else this PC has.
        "quick-settings" => "ms-actioncenter:controlcenter/&showFooter=true",
        url if url.starts_with("https://") || url.starts_with("http://") => url,
        _ => return Err("Only web addresses can be opened.".into()),
    };
    let none = PCWSTR::null();
    let target = HSTRING::from(target);
    let result = unsafe { ShellExecuteW(None, w!("open"), &target, none, none, SW_SHOWNORMAL) };
    // Values up to 32 are errors.
    if result.0 as usize > 32 { Ok("null".into()) } else { Err("That app isn't installed.".into()) }
}

fn data_folder(variable: &str) -> std::io::Result<PathBuf> {
    let base = std::env::var_os(variable).ok_or(std::io::ErrorKind::NotFound)?;
    let folder = PathBuf::from(base).join("Driftglass");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Reads what a page saved: the layout, notes and custom widgets of the panel, or the
/// profiles of the settings.
fn load_json(file: &str) -> Option<String> {
    let path = data_folder("APPDATA").ok()?.join(file);
    let text = std::fs::read_to_string(&path).ok()?;
    if JsonObject::Parse(&HSTRING::from(&text)).is_err() {
        // Keep it, in case someone can rescue what's inside.
        let _ = std::fs::rename(&path, path.with_extension("broken.json"));
        return None;
    }
    Some(text)
}

fn save_json(file: &str, text: &str) -> std::io::Result<()> {
    if JsonObject::Parse(&HSTRING::from(text)).is_err() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let path = data_folder("APPDATA")?.join(file);
    // Written in full before it replaces the old one, so a crash can't lose both.
    let new = path.with_extension("new.json");
    std::fs::write(&new, text)?;
    std::fs::rename(new, path)
}
