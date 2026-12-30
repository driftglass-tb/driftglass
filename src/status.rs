//! What apps want to say through their buttons: small icons and numbers on top of them,
//! and that a window needs attention.
//!
//! - **Badges** that are pictures come from `ITaskbarList3::SetOverlayIcon`. It looks for
//!   the first window with the class `Shell_TrayWnd`, which is the one in `tray`, and
//!   sends a message to the window that its `TaskbandHWND` property names. We have one of
//!   those too, and pass everything on, so that the Windows taskbar knows the same.
//! - **Numbers** come from Store apps, and are kept with the notifications.
//! - **Attention** is what `FlashWindowEx` asks for. Windows tells every shell about it.

use crate::quick;
use crate::tray::OwnedIcon;
use crate::{app_windows, taskbar};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

const TASKBAND: PCWSTR = w!("TaskbandHWND");
/// The window is in `wParam` and the icon, if any, in `lParam`.
const SET_OVERLAY_ICON: u32 = WM_USER + 79;
/// The range that `ITaskbarList` and its successors use.
const TASKBAND_MESSAGES: std::ops::RangeInclusive<u32> = WM_USER + 50..=WM_USER + 90;

const NUMBERS_INTERVAL: Duration = Duration::from_secs(3);
/// A flashing button goes on and off about twice a second. If it stays off for longer
/// than this, the app has stopped it.
const FLASH_GAP: Duration = Duration::from_millis(1500);

/// By window.
static ICONS: Mutex<Option<HashMap<isize, Arc<OwnedIcon>>>> = Mutex::new(None);
/// By app id, in lower case.
static NUMBERS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// The badge that an app put on this window's button.
pub fn icon_of(hwnd: HWND) -> Option<Arc<OwnedIcon>> {
    ICONS.lock().ok()?.as_ref()?.get(&(hwnd.0 as isize)).cloned()
}

/// What an app's badge says. Empty for one that's only a dot.
pub fn number_of(app: &str) -> Option<String> {
    NUMBERS.lock().ok()?.as_ref()?.get(app).cloned()
}

/// Makes `tray` the place where apps send their badges. To be called on its thread.
pub fn listen(tray: HWND) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: w!("DriftglassTaskband"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (name, style) = (w!("Driftglass taskband"), WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE);
        let band = CreateWindowExW(
            style, class.lpszClassName, name, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None,
        )?;
        for message in TASKBAND_MESSAGES {
            // From apps with fewer rights, such as those from the Store.
            let _ = ChangeWindowMessageFilterEx(band, message, MSGFLT_ALLOW, None);
        }
        SetPropW(tray, TASKBAND, Some(HANDLE(band.0)))?;

        // Apps that were there first have already told Explorer. This is what they hear
        // when they get a button, which is when they're supposed to set their badge.
        let created = RegisterWindowMessageW(w!("TaskbarButtonCreated"));
        for (hwnd, _) in app_windows::list() {
            let _ = PostMessageW(Some(hwnd), created, WPARAM(0), LPARAM(0));
        }
    }
    std::thread::spawn(|| loop {
        let numbers = quick::badges().into_iter().filter_map(|(app, xml)| {
            Some((app.to_lowercase(), text_of_badge(&xml)?))
        });
        let numbers = numbers.collect();
        if let Ok(mut known) = NUMBERS.lock() {
            *known = Some(numbers);
        }
        std::thread::sleep(NUMBERS_INTERVAL);
    });
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if !TASKBAND_MESSAGES.contains(&msg) {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if msg == SET_OVERLAY_ICON {
        // Before passing it on, because the icon may not outlive that.
        let icon = (lp.0 != 0).then(|| OwnedIcon::copy(HICON(lp.0 as _))).flatten();
        if let Ok(mut icons) = ICONS.lock() {
            let icons = icons.get_or_insert_with(HashMap::new);
            icons.retain(|hwnd, _| unsafe { IsWindow(Some(HWND(*hwnd as _))) }.as_bool());
            match icon {
                Some(icon) => icons.insert(wp.0 as isize, icon),
                None => icons.remove(&(wp.0 as isize)),
            };
        }
    }
    let real = taskbar::main_window().map(|tray| unsafe { GetPropW(tray, TASKBAND) });
    if let Some(real) = real.filter(|real| !real.is_invalid()) {
        // The app doesn't wait for an answer either.
        let _ = unsafe { SendNotifyMessageW(HWND(real.0), msg, wp, lp) };
    }
    LRESULT(0)
}

/// From `<badge value="3"/>`, where the value can also name a symbol.
fn text_of_badge(xml: &str) -> Option<String> {
    let value = xml.split_once("value=")?.1;
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let value = value[1..].split(quote).next()?;
    match value.parse::<u32>() {
        Ok(0) => None,
        Ok(number @ 1..=99) => Some(number.to_string()),
        Ok(_) => Some("99+".to_string()),
        Err(_) => match value {
            "" | "none" => None,
            "alert" | "attention" | "error" => Some("!".to_string()),
            _ => Some(String::new()),
        },
    }
}

// ---------------------------------------------------------------- attention

/// A window that asked for attention and hasn't had it yet.
struct Flashing {
    hwnd: HWND,
    title: String,
    /// Since when it's off, which may just be a part of the flashing.
    off_since: Option<Instant>,
}

#[derive(Default)]
pub struct Attention(Vec<Flashing>);

impl Attention {
    /// The flashing button of `hwnd` goes on.
    pub fn on(&mut self, hwnd: HWND, title: String) {
        match self.0.iter_mut().find(|flashing| flashing.hwnd == hwnd) {
            Some(flashing) => (flashing.title, flashing.off_since) = (title, None),
            None => self.0.push(Flashing { hwnd, title, off_since: None }),
        }
    }

    /// It goes off, or its title has changed: Windows says the same for both.
    pub fn redraw(&mut self, hwnd: HWND, title: String, now: Instant) {
        if let Some(flashing) = self.0.iter_mut().find(|flashing| flashing.hwnd == hwnd) {
            if flashing.title == title {
                flashing.off_since.get_or_insert(now);
            } else {
                flashing.title = title;
            }
        }
    }

    /// Forgets windows that got attention, are gone, or don't ask any more.
    pub fn update(&mut self, active: HWND, now: Instant, exists: impl Fn(HWND) -> bool) {
        self.0.retain(|flashing| {
            let is_over = flashing.off_since.is_some_and(|since| now - since >= FLASH_GAP);
            flashing.hwnd != active && !is_over && exists(flashing.hwnd)
        });
    }

    pub fn has(&self, hwnd: HWND) -> bool {
        self.0.iter().any(|flashing| flashing.hwnd == hwnd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_badges() {
        let text = |value: &str| text_of_badge(&format!("<badge value=\"{value}\"/>"));
        assert_eq!(text("3").as_deref(), Some("3"));
        assert_eq!(text("133").as_deref(), Some("99+"));
        assert_eq!(text("newMessage").as_deref(), Some(""));
        assert_eq!(text("attention").as_deref(), Some("!"));
        assert_eq!((text("0"), text("none"), text("")), (None, None, None));
        assert_eq!(text_of_badge("<badge version='1' value='7'/>").as_deref(), Some("7"));
        assert_eq!((text_of_badge("<badge/>"), text_of_badge("value=")), (None, None));
    }

    #[test]
    fn attention_lasts_until_the_window_is_used() {
        let (window, other) = (HWND(1 as _), HWND(2 as _));
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let title = |text: &str| text.to_string();
        let mut attention = Attention::default();

        attention.on(window, title("Chat"));
        attention.redraw(window, title("Chat"), later(500));
        attention.on(window, title("Chat"));
        attention.redraw(window, title("(1) Chat"), later(1500)); // only the title
        attention.update(other, later(60_000), |_| true);
        assert!(attention.has(window) && !attention.has(other));
        attention.update(window, later(60_000), |_| true);
        assert!(!attention.has(window));
    }

    #[test]
    fn attention_ends_when_the_app_stops_it() {
        let window = HWND(1 as _);
        let start = Instant::now();
        let mut attention = Attention::default();
        attention.on(window, String::new());
        attention.redraw(window, String::new(), start);
        attention.update(HWND::default(), start + Duration::from_millis(600), |_| true);
        assert!(attention.has(window), "it may be about to go on again");
        attention.update(HWND::default(), start + FLASH_GAP, |_| true);
        assert!(!attention.has(window));
    }
}
