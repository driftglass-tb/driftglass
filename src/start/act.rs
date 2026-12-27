//! Doing what was chosen in the start menu.

use super::extensions::Launch;
use super::search::{Power, Runner};
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{EWX_LOGOFF, ExitWindowsEx, LockWorkStation, SHUTDOWN_REASON};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

/// Opens an app, file or settings page.
pub fn open(target: String, as_admin: bool) {
    open_with(target, String::new(), as_admin);
}

/// Runs what was typed, in the user's own folder.
pub fn run(runner: Runner, command: &str, as_admin: bool) {
    let (program, arguments) = match runner {
        // It takes off the outer quotes and leaves the rest alone.
        Runner::Cmd => ("cmd.exe".into(), format!("/s /k \"{command}\"")),
        Runner::PowerShell => ("powershell.exe".into(), format!("-NoExit -Command {}", quote(command))),
        Runner::Direct => split(&expand(command)),
    };
    open_with(program, arguments, as_admin);
}

/// Makes one argument of it, by the rules that most programs use.
fn quote(text: &str) -> String {
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for c in text.chars() {
        if c == '"' {
            // Only in front of a quote do backslashes mean something.
            quoted.push_str(&"\\".repeat(backslashes + 1));
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        quoted.push(c);
    }
    quoted + &"\\".repeat(backslashes) + "\""
}

/// The program, which can have quotes around it, and its arguments.
fn split(command: &str) -> (String, String) {
    let whole = (command.to_string(), String::new());
    if std::path::Path::new(command).exists() {
        return whole; // a path with spaces in it
    }
    let parts = match command.strip_prefix('"') {
        Some(rest) => rest.split_once('"'),
        None => command.split_once(' '),
    };
    parts.map_or(whole, |(program, rest)| (program.into(), rest.trim_start().into()))
}

/// Fills in variables such as %appdata%.
pub fn expand(text: &str) -> String {
    let mut expanded = [0u16; 4096];
    let length =
        unsafe { ExpandEnvironmentStringsW(&HSTRING::from(text), Some(&mut expanded)) } as usize;
    if (1..=expanded.len()).contains(&length) {
        String::from_utf16_lossy(&expanded[..length - 1])
    } else {
        text.to_string()
    }
}

/// In the background, because some take long.
fn open_with(target: String, arguments: String, as_admin: bool) {
    // Whatever opens may come to the front.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let verb = if as_admin { w!("runas") } else { PCWSTR::null() };
        let (target, arguments) = (HSTRING::from(target), HSTRING::from(arguments));
        let home = HSTRING::from(std::env::var("USERPROFILE").unwrap_or_default());
        ShellExecuteW(None, verb, &target, &arguments, &home, SW_SHOWNORMAL);
        CoUninitialize();
    });
}

/// Starts the program of an extension. Says so if that fails, because the menu has closed.
pub fn launch(launch: Launch) {
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    std::thread::spawn(move || {
        if let Err(error) = launch.start() {
            crate::show_error(&error);
        }
    });
}

/// Opens the folder that a file is in, with the file selected.
pub fn show_in_folder(path: &str) {
    let mut explorer = Command::new("explorer.exe");
    // Not as an ordinary argument: Explorer doesn't understand the usual quoting.
    let _ = explorer.raw_arg(format!("/select,\"{path}\"")).spawn();
}

/// Searches with the engine that's chosen in the browser, where it lets us.
pub fn search_web(query: &str) {
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let browser = default_browser().unwrap_or_default();
    let name = browser.rsplit('\\').next().unwrap_or_default().to_lowercase();
    let started = match name.as_str() {
        "firefox.exe" | "librewolf.exe" | "waterfox.exe" => {
            Command::new(&browser).args(["-search", query]).spawn().is_ok()
        }
        "chrome.exe" | "msedge.exe" | "brave.exe" | "vivaldi.exe" => {
            Command::new(&browser).arg(format!("? {query}")).spawn().is_ok()
        }
        _ => false,
    };
    if !started {
        open(format!("https://www.google.com/search?q={}", escape(query)), false);
    }
}

pub fn escape(text: &str) -> String {
    let escape = |byte: u8| match byte {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => (byte as char).to_string(),
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(escape).collect()
}

fn default_browser() -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    let into = Some(PWSTR(path.as_mut_ptr()));
    let kind = ASSOCSTR_EXECUTABLE;
    unsafe { AssocQueryStringW(ASSOCF_NONE, kind, w!("https"), w!("open"), into, &mut length) }
        .ok()
        .ok()?;
    Some(String::from_utf16_lossy(&path[..(length as usize).saturating_sub(1)]))
}

pub fn power(power: Power) {
    unsafe {
        match power {
            Power::Lock => drop(LockWorkStation()),
            Power::SignOut => drop(ExitWindowsEx(EWX_LOGOFF, SHUTDOWN_REASON(0))),
            // Off this thread, because it only returns after waking up.
            Power::Sleep => drop(std::thread::spawn(|| SetSuspendState(false, false, false))),
            // Without forcing, so apps with unsaved work can still object.
            Power::Restart => shut_down(&["/r", "/t", "0"]),
            Power::ShutDown => shut_down(&["/s", "/hybrid", "/t", "0"]),
        }
    }
}

fn shut_down(options: &[&str]) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let windows = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into());
    let mut command = Command::new(format!("{windows}\\System32\\shutdown.exe"));
    let _ = command.args(options).creation_flags(CREATE_NO_WINDOW).spawn();
}

const CF_UNICODETEXT: u32 = 13;

pub fn copy(owner: HWND, text: &str) {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2) {
            let into = GlobalLock(memory).cast::<u16>();
            if !into.is_null() {
                into.copy_from_nonoverlapping(text.as_ptr(), text.len());
                let _ = GlobalUnlock(memory);
            }
            // The clipboard owns it if this works.
            if SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0))).is_err() {
                let _ = GlobalFree(Some(memory));
            }
        }
        let _ = CloseClipboard();
    }
}

pub fn pasted(owner: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|data| {
            let memory = HGLOBAL(data.0);
            let length = GlobalSize(memory) / 2;
            let from = GlobalLock(memory).cast::<u16>();
            if from.is_null() {
                return None;
            }
            let text = std::slice::from_raw_parts(from, length);
            let end = text.iter().position(|&c| c == 0).unwrap_or(length);
            let text = String::from_utf16_lossy(&text[..end]);
            let _ = GlobalUnlock(memory);
            Some(text)
        });
        let _ = CloseClipboard();
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_searches() {
        assert_eq!(escape("a&b c+é"), "a%26b%20c%2B%C3%A9");
    }

    #[test]
    fn takes_commands_apart() {
        assert_eq!(quote(r#"echo "a b" C:\"#), r#""echo \"a b\" C:\\""#);
        let parts = |command| split(command);
        assert_eq!(parts("notepad a b.txt"), ("notepad".into(), "a b.txt".into()));
        assert_eq!(parts(r#""C:\x y.exe" -v"#), (r"C:\x y.exe".into(), "-v".into()));
        assert_eq!(parts(r"C:\Program Files"), (r"C:\Program Files".into(), String::new()));
        assert_eq!(parts("calc"), ("calc".into(), String::new()));
        assert!(!expand("%APPDATA%\\x").contains('%'));
    }

    #[test]
    fn knows_the_browser() {
        assert!(default_browser().is_some_and(|path| path.to_lowercase().ends_with(".exe")));
    }
}
