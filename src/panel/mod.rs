//! The widgets panel, the quick settings and the settings window.
//!
//! Each runs in its own process, so all of its memory is freed when it closes.

mod calendar;
mod dates;
mod files;
mod notifications;
mod pictures;
mod quick;
mod settings;
mod widgets;

use crate::bar::press_keys;
use crate::cards::value::Value;
use crate::ui::host::{self, Place, Spec, WM_SHOW_VIEW};
use crate::{AnyResult, app_windows, autostart, bar};
use std::path::PathBuf;
use std::process::Command;
use windows::Data::Json::JsonValue;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_K, VK_L, VK_LWIN, VK_N};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, FindWindowW, PostMessageW, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, w};

/// One of the windows this can be, and what it can show.
struct Kind {
    spec: Spec,
    views: &'static [&'static str],
}

static WIDGETS: Kind = Kind {
    spec: Spec {
        class: w!("DriftglassPanel"),
        title: w!("Widgets"),
        mutex: w!("Local\\DriftglassPanel"),
        width: 764.0,
        height: 740.0,
        place: Place::Left,
    },
    views: &["widgets", "weather"],
};
static QUICK: Kind = Kind {
    spec: Spec {
        class: w!("DriftglassQuick"),
        title: w!("Quick settings"),
        mutex: w!("Local\\DriftglassQuick"),
        width: 364.0,
        height: 470.0,
        place: Place::Right,
    },
    views: &["quick", "notifications"],
};
static SETTINGS: Kind = Kind {
    spec: Spec {
        class: w!("DriftglassSettings"),
        title: w!("Driftglass settings"),
        mutex: w!("Local\\DriftglassSettings"),
        width: 980.0,
        height: 720.0,
        place: Place::Window,
    },
    views: &["settings"],
};

fn kind_of(view: &str) -> &'static Kind {
    [&QUICK, &SETTINGS].into_iter().find(|kind| kind.views.contains(&view)).unwrap_or(&WIDGETS)
}

/// Opens the settings window, or brings it to the front.
pub fn open_settings() {
    match unsafe { FindWindowW(SETTINGS.spec.class, None) } {
        Ok(hwnd) => app_windows::activate(hwnd),
        Err(_) => toggle(SETTINGS.views[0]),
    }
}

pub fn are_settings_open() -> bool {
    unsafe { FindWindowW(SETTINGS.spec.class, None) }.is_ok()
}

/// When the docks exit, because there's nothing left to set.
pub fn close_settings() {
    if let Ok(hwnd) = unsafe { FindWindowW(SETTINGS.spec.class, None) } {
        app_windows::close(hwnd);
    }
}

/// Called by the dock. Opens the pane with `view`, switches to it, or closes it.
pub fn toggle(view: &str) {
    unsafe {
        let kind = kind_of(view);
        if let Ok(hwnd) = FindWindowW(kind.spec.class, None) {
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
    let kind = kind_of(view);
    let index = view_index(kind, view);
    match kind.spec.place {
        Place::Left => host::run(&kind.spec, |ui| widgets::Panel::new(index, ui)),
        Place::Right => host::run(&kind.spec, |ui| quick::Quick::new(index, ui)),
        Place::Window => host::run(&kind.spec, settings::Settings::new),
    }
}

/// As a JSON string, with quotes and escapes.
pub fn quote(text: &str) -> String {
    JsonValue::CreateStringValue(&HSTRING::from(text))
        .and_then(|value| value.Stringify())
        .map(|json| json.to_string())
        .unwrap_or("\"\"".into())
}

fn set_option(name: &str, value: f64) -> Result<(), String> {
    saver(name).ok_or("Unknown setting.")?(value);
    bar::reload();
    Ok(())
}

/// What saves an option.
fn saver(name: &str) -> Option<fn(f64)> {
    use crate::settings::*;
    Some(match name {
        "fullWidth" => |value| save_style(if value != 0.0 { Style::Bar } else { Style::Dock }),
        "login" => |value| {
            if autostart::is_enabled() != (value != 0.0) {
                autostart::toggle();
            }
        },
        "fullscreenTime" => |value| save_fullscreen_time(value != 0.0),
        "startMenu" => |value| save_own_start_menu(value != 0.0),
        "timerSound" => |value| save_timer_sound(value != 0.0),
        "calendarFolded" => |value| save_calendar_folded(value != 0.0),
        "aimSpeed" => |value| save_aim_speed(value as u32),
        "touchMode" => |value| save_touch_mode(value != 0.0),
        "dockSize" => |value| save_dock_size(value as u32),
        "glassTint" => |value| save_glass_tint(value as u32),
        _ => return None,
    })
}

/// Changes which screens are used, like Win+P.
fn project(mode: &str) -> Result<(), String> {
    if !["internal", "clone", "extend", "external"].contains(&mode) {
        return Err("Unknown mode.".into());
    }
    std::process::Command::new("DisplaySwitch.exe")
        .arg(format!("/{mode}"))
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Presses the shortcut of a Windows tool that can't be opened in another way.
fn press(keys: &str) -> Result<(), String> {
    match keys {
        "cast" => press_keys(&[VK_LWIN, VK_K]),
        "captions" => press_keys(&[VK_LWIN, VK_CONTROL, VK_L]),
        "notifications" => press_keys(&[VK_LWIN, VK_N]),
        _ => return Err("Unknown shortcut.".into()),
    }
    Ok(())
}

/// Opens one of a fixed set of Windows apps, or a web page. Never anything else,
/// because the address can come from a widget someone shared.
pub fn open(target: &str) -> Result<(), String> {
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
    if result.0 as usize > 32 { Ok(()) } else { Err("That app isn't installed.".into()) }
}

fn data_folder() -> std::io::Result<PathBuf> {
    #[cfg(not(test))]
    let base = std::env::var_os("APPDATA").map(PathBuf::from).ok_or(std::io::ErrorKind::NotFound)?;
    // Not the files of who runs the tests.
    #[cfg(test)]
    let base = std::env::temp_dir().join(format!("driftglass-test-{}", std::process::id()));
    let folder = base.join("Driftglass");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Reads what was saved: the layout, notes and own widgets of the panel, or the profiles of
/// the settings.
fn load_json(file: &str) -> Option<Value> {
    let path = data_folder().ok()?.join(file);
    let text = std::fs::read_to_string(&path).ok()?;
    let value = Value::parse_own(&text).filter(|value| matches!(value, Value::Object(_)));
    if value.is_none() {
        // Keep it, in case someone can rescue what's inside.
        let _ = std::fs::rename(&path, path.with_extension("broken.json"));
    }
    value
}

fn save_json(file: &str, value: &Value) -> Result<(), String> {
    let save = || {
        let path = data_folder()?.join(file);
        // Written in full before it replaces the old one, so a crash can't lose both.
        let new = path.with_extension("new.json");
        std::fs::write(&new, value.json())?;
        std::fs::rename(new, path)
    };
    save().map_err(|error: std::io::Error| error.to_string())
}
