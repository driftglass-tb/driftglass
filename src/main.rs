#![windows_subsystem = "windows"]

mod accent;
mod aim;
mod app_windows;
mod autostart;
mod bar;
mod canvas;
mod cards;
mod dock;
mod glass;
mod http;
mod icons;
mod layout;
mod monitor;
mod order;
mod panel;
mod peek;
mod pomodoro;
mod preview;
mod quick;
mod renamed;
mod render;
mod settings;
mod start;
mod status;
mod surface;
mod taskbar;
mod timer;
mod toolkit;
mod touch;
mod tray;
mod tray_panel;
mod ui;
mod update;
mod watchdog;
mod weather;
mod widgets;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, w};

type AnyResult<T> = Result<T, Box<dyn std::error::Error>>;

fn main() {
    // Every mode needs real pixel coordinates.
    let _ = unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        // Manual rescue if the Windows taskbar is ever left hidden.
        ["--restore"] => restore(),
        // VlyGet runs this before it removes the app.
        ["--before-uninstall"] => {
            restore();
            autostart::turn_off_for_this_copy();
        }
        ["--watchdog", pid] => watchdog::run(pid.parse().unwrap_or(0)),
        // The panes and the settings window, opened by the dock.
        ["--panel", view] => {
            if let Err(error) = panel::run(view) {
                show_error(&error.to_string());
            }
        }
        // A timer window, opened by the panel.
        ["--timer", id, ref plan @ ..] => {
            if let Err(error) = timer::run(id, plan) {
                show_error(&error.to_string());
            }
        }
        // A card in a window of its own.
        ["--card", card] => {
            if let Err(error) = cards::run(card) {
                show_error(&error.to_string());
            }
        }
        ["--card", card, cards::AGAIN] => cards::run_again(card),
        // The script of a widget, which `--card` starts in a sandbox.
        ["--script"] => cards::script::worker::run(),
        // Signs what was built, for this PC only. The extension that the toolkit was up to 0.10.0 needs it.
        ["--sign-widget", folder] => {
            if let Err(error) = cards::script::sign_own(std::path::Path::new(folder)) {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        // For making and checking widgets.
        ["--widget", ref rest @ ..] => toolkit::run(rest),
        // A new version, started by the one that it replaces.
        [update::REPLACE] => {
            if update::close_running() {
                run_docks(true);
            } else {
                show_error("The update is ready, but the old version is still running. Right-click a dock and choose Exit, then start Driftglass again.");
            }
        }
        _ => run_docks(false),
    }
}

fn restore() {
    if !renamed::is_old_running() {
        renamed::take_over(); // it knows how the taskbar was
    }
    taskbar::show();
}

/// The docks, with the settings on top after an update.
fn run_docks(updated: bool) {
    let result = run(updated);
    taskbar::show();
    if let Err(error) = result {
        show_error(&format!("{error}\n\nThe Windows taskbar has been restored."));
    }
}

fn show_error(text: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Driftglass"), MB_ICONERROR) };
}

fn run(updated: bool) -> AnyResult<()> {
    unsafe {
        // The handle is kept until the process exits.
        let _mutex = CreateMutexW(None, true, w!("Local\\Driftglass"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            std::process::exit(0); // leave the running copy alone
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    if renamed::is_old_running() {
        show_error("The old version, taskbar-app, is still running. Right-click a dock and choose Exit, then start Driftglass again.");
        std::process::exit(0); // without touching the taskbar, which that one has hidden
    }
    renamed::take_over();
    std::thread::spawn(renamed::forget_web_engine); // it can have thousands of files
    update::clean_up();
    let hwnd = bar::create()?;

    // Nothing is hidden until this is running.
    watchdog::start()?;

    tray::start();
    weather::start();
    start::start();
    if let Ok(exe) = std::env::current_exe() {
        cards::reopen(&exe);
    }
    if updated {
        panel::open_settings(); // where it was started, and which now shows the new version
    }
    bar::run(hwnd);
    Ok(())
}
