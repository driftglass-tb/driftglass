#![windows_subsystem = "windows"]

mod aim;
mod app_windows;
mod autostart;
mod bar;
mod dock;
mod http;
mod icons;
mod layout;
mod monitor;
mod panel;
mod render;
mod settings;
mod surface;
mod taskbar;
mod timer;
mod weather;
mod widgets;

use std::process::Command;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{
    CreateMutexW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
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
        ["--restore"] => taskbar::show(),
        ["--watchdog", pid] => {
            wait_for_exit(pid.parse().unwrap_or(0));
            taskbar::show();
        }
        // The widgets panel, opened by the dock.
        ["--panel", view] => {
            if let Err(error) = panel::run(view) {
                show_error(&error.to_string());
            }
        }
        ["--timer", id, ends_at] => timer::wait(id, ends_at.parse().unwrap_or(0)),
        _ => {
            let result = run();
            taskbar::show();
            if let Err(error) = result {
                show_error(&format!("{error}\n\nThe Windows taskbar has been restored."));
            }
        }
    }
}

fn show_error(text: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Taskbar App"), MB_ICONERROR) };
}

fn run() -> AnyResult<()> {
    unsafe {
        // The handle is kept until the process exits.
        let _mutex = CreateMutexW(None, true, w!("Local\\TaskbarApp"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            std::process::exit(0); // leave the running copy alone
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let hwnd = bar::create()?;

    // A second process that brings the Windows taskbar back however we end,
    // including a crash or being killed. Nothing is hidden until it's running.
    Command::new(std::env::current_exe()?)
        .args(["--watchdog", &std::process::id().to_string()])
        .spawn()?;

    weather::start();
    bar::run(hwnd);
    Ok(())
}

fn wait_for_exit(pid: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(process, INFINITE);
            let _ = CloseHandle(process);
        }
    }
}
