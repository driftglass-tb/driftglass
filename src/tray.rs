//! The icons of the system tray.
//!
//! Apps announce their icons by sending a message to the first window with the class
//! `Shell_TrayWnd`, which is normally the Windows taskbar. We put an invisible one in
//! front of it, take note of what's announced, and pass everything on, so that the
//! Windows taskbar has the same icons whenever it's used.
//!
//! It has its own thread, because apps wait for the answer.

use crate::{status, taskbar};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, w};

/// In `COPYDATASTRUCT::dwData`: what the message is about.
const ABOUT_ICON: usize = 1;
const ASKS_POSITION: usize = 3;
const FORWARD_TIMEOUT_MS: u32 = 3000;
const CHECK_MS: u32 = 500;

/// `NOTIFYICONDATAW` as it's sent: handles are always 32 bits.
#[repr(C)]
#[derive(Clone, Copy)]
struct SentIcon {
    size: u32,
    window: u32,
    id: u32,
    flags: u32,
    callback: u32,
    icon: u32,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: GUID,
    balloon_icon: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct IconMessage {
    signature: u32,
    message: u32,
    icon: SentIcon,
}

/// An icon we own a copy of.
pub struct OwnedIcon(isize);
impl OwnedIcon {
    pub fn copy(icon: HICON) -> Option<Arc<Self>> {
        let icon = unsafe { CopyIcon(icon) }.ok()?;
        Some(Arc::new(Self(icon.0 as isize)))
    }
    pub fn handle(&self) -> HICON {
        HICON(self.0 as _)
    }
}
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        let _ = unsafe { DestroyIcon(self.handle()) };
    }
}

#[derive(Clone)]
pub struct TrayIcon {
    window: isize,
    id: u32,
    guid: Option<GUID>,
    callback: u32,
    version: u32,
    hidden: bool,
    pub icon: Option<Arc<OwnedIcon>>,
    pub tip: String,
}

static ICONS: Mutex<Vec<TrayIcon>> = Mutex::new(Vec::new());
/// Goes up with every change.
static CHANGES: AtomicU64 = AtomicU64::new(0);
/// Where apps are told their icon is, in pixels: left, top, right and bottom.
static POSITION: Mutex<(i32, i32, i32, i32)> = Mutex::new((0, 0, 0, 0));

/// Our window that looks like the taskbar.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static ASIDE: AtomicBool = AtomicBool::new(false);

/// Runs `work` with the real taskbar in front. Requests to reserve space on the screen
/// refer to memory that only the window they're sent to can read, so they can't be
/// passed on.
pub fn step_aside<R>(work: impl FnOnce() -> R) -> R {
    let window = HWND(WINDOW.load(Ordering::Relaxed) as _);
    if window.is_invalid() {
        return work();
    }
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    ASIDE.store(true, Ordering::Relaxed);
    let _ = unsafe { SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, flags) };
    let result = work();
    ASIDE.store(false, Ordering::Relaxed);
    go_first(window);
    result
}

pub fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

/// The visible icons, in the order they arrived.
pub fn icons() -> Vec<TrayIcon> {
    let Ok(mut icons) = ICONS.lock() else { return Vec::new() };
    // Apps that crashed don't take their icons with them.
    icons.retain(|icon| unsafe { IsWindow(Some(HWND(icon.window as _))) }.as_bool());
    icons.iter().filter(|icon| !icon.hidden && icon.icon.is_some()).cloned().collect()
}

/// Apps put their menus and pop-ups next to this.
pub fn set_position(area: RECT) {
    if let Ok(mut position) = POSITION.lock() {
        *position = (area.left, area.top, area.right, area.bottom);
    }
}

// ---------------------------------------------------------------- clicks

#[derive(Clone, Copy, PartialEq)]
pub enum Click {
    Left,
    Double,
    Right,
    Middle,
}

impl TrayIcon {
    pub fn is_same(&self, other: &Self) -> bool {
        self.window == other.window && self.id == other.id && self.guid == other.guid
    }

    /// Tells the app that its icon was clicked at `at`, in pixels.
    pub fn click(&self, click: Click, at: POINT) {
        let window = HWND(self.window as _);
        unsafe {
            // So that the app can bring its menu or window to the front.
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            let _ = AllowSetForegroundWindow(process);
        }
        let messages: &[u32] = match click {
            Click::Left => &[WM_LBUTTONDOWN, WM_LBUTTONUP],
            Click::Double => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP],
            Click::Right => &[WM_RBUTTONDOWN, WM_RBUTTONUP],
            Click::Middle => &[WM_MBUTTONDOWN, WM_MBUTTONUP],
        };
        for message in messages {
            self.notify(*message, at);
        }
        // Apps written for Windows 2000 and later wait for these instead.
        if self.version >= NOTIFYICON_VERSION {
            match click {
                Click::Left => self.notify(NIN_SELECT, at),
                Click::Right => self.notify(WM_CONTEXTMENU, at),
                _ => {}
            }
        }
    }

    pub fn hover(&self, at: POINT) {
        self.notify(WM_MOUSEMOVE, at);
    }

    fn notify(&self, message: u32, at: POINT) {
        let pack = |low: i32, high: i32| (low as u16 as u32 | (high as u16 as u32) << 16) as usize;
        let (first, second) = if self.version >= NOTIFYICON_VERSION_4 {
            (pack(at.x, at.y), pack(message as i32, self.id as i32))
        } else {
            (self.id as usize, message as usize)
        };
        let window = HWND(self.window as _);
        let _ = unsafe {
            SendNotifyMessageW(window, self.callback, WPARAM(first), LPARAM(second as isize))
        };
    }
}

// ---------------------------------------------------------------- listening

/// Starts listening, and asks every app to announce its icons again.
pub fn start() {
    std::thread::spawn(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let created = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("Driftglass tray"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        );
        let Ok(hwnd) = created else { return };
        // From apps with fewer rights, such as those from the Store.
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
        let _ = status::listen(hwnd); // without it there are just no badges
        go_first(hwnd);
        SetTimer(Some(hwnd), 1, CHECK_MS, None);

        // What Explorer says when its taskbar has restarted.
        let announce = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = SendNotifyMessageW(HWND_BROADCAST, announce, WPARAM(0), LPARAM(0));

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    });
}

/// Messages go to the first one that's found, which is the one in front.
fn go_first(hwnd: HWND) {
    unsafe {
        if !ASIDE.load(Ordering::Relaxed) && FindWindowW(w!("Shell_TrayWnd"), None).ok() != Some(hwnd) {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            go_first(hwnd);
            LRESULT(0)
        }
        WM_COPYDATA => unsafe {
            let data = &*(lp.0 as *const COPYDATASTRUCT);
            let bytes = std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize);
            if data.dwData == ASKS_POSITION
                && let Some(answer) = position(bytes)
            {
                return LRESULT(answer);
            }
            let forwarded = forward(msg, wp, lp);
            // Windows refuses icons it already has, which is all of them when they're
            // announced again. Apps shouldn't take that as a failure.
            let ours = data.dwData == ABOUT_ICON && read(bytes).is_some_and(|message| apply(&message));
            LRESULT(if ours { 1 } else { forwarded })
        },
        // Some apps ask the taskbar for other things.
        _ if msg >= WM_USER => LRESULT(forward(msg, wp, lp)),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// To the real taskbar.
fn forward(msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let mut result = 0;
    if let Some(real) = taskbar::main_window() {
        let answer = Some(&raw mut result);
        unsafe { SendMessageTimeoutW(real, msg, wp, lp, SMTO_ABORTIFHUNG, FORWARD_TIMEOUT_MS, answer) };
    }
    result as isize
}

/// Older apps send less than the full structure; the rest is then zero.
fn read(bytes: &[u8]) -> Option<IconMessage> {
    const SIGNATURE: u32 = 0x3475_3423;
    const LEAST: usize = 8 + 24; // up to and including the icon
    if bytes.len() < LEAST {
        return None;
    }
    let mut message: IconMessage = unsafe { std::mem::zeroed() };
    let length = bytes.len().min(size_of::<IconMessage>());
    // Only plain numbers in there, so any bytes will do.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (&raw mut message).cast(), length) };
    (message.signature == SIGNATURE).then_some(message)
}

/// Updates our list. False if this isn't about something we keep.
fn apply(message: &IconMessage) -> bool {
    let sent = &message.icon;
    let has = |flag: NOTIFY_ICON_DATA_FLAGS| sent.flags & flag.0 != 0;
    let guid = has(NIF_GUID).then_some(sent.guid);
    let Ok(mut icons) = ICONS.lock() else { return false };
    let place = icons.iter().position(|icon| match guid {
        Some(guid) => icon.guid == Some(guid),
        None => icon.window == sent.window as isize && icon.id == sent.id,
    });
    CHANGES.fetch_add(1, Ordering::Relaxed);

    match (NOTIFY_ICON_MESSAGE(message.message), place) {
        // An app can change an icon that it announced before we were here.
        (NIM_ADD | NIM_MODIFY, _) => {
            let place = place.unwrap_or_else(|| {
                icons.push(TrayIcon {
                    window: sent.window as isize,
                    id: sent.id,
                    guid,
                    callback: 0,
                    version: 0,
                    hidden: false,
                    icon: None,
                    tip: String::new(),
                });
                icons.len() - 1
            });
            let icon = &mut icons[place];
            icon.window = sent.window as isize; // changes when an app with a GUID restarts
            if has(NIF_MESSAGE) {
                icon.callback = sent.callback;
            }
            if has(NIF_ICON) {
                icon.icon = OwnedIcon::copy(HICON(sent.icon as usize as _));
            }
            if has(NIF_TIP) {
                let end = sent.tip.iter().position(|&c| c == 0).unwrap_or(sent.tip.len());
                icon.tip = String::from_utf16_lossy(&sent.tip[..end]);
            }
            if has(NIF_STATE) && sent.state_mask & NIS_HIDDEN.0 != 0 {
                icon.hidden = sent.state & NIS_HIDDEN.0 != 0;
            }
            true
        }
        (NIM_DELETE, Some(place)) => {
            icons.remove(place);
            true
        }
        (NIM_SETVERSION, Some(place)) => {
            icons[place].version = sent.version;
            true
        }
        _ => false,
    }
}

/// Answers an app that asks where its icon is: first for the top left corner, then for
/// the bottom right one.
fn position(bytes: &[u8]) -> Option<isize> {
    let which = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?);
    let (left, top, right, bottom) = *POSITION.lock().ok()?;
    let pack = |x: i32, y: i32| (x as u16 as u32 | (y as u16 as u32) << 16) as isize;
    match which {
        _ if right <= left => None, // we've never been opened
        1 => Some(pack(left, top)),
        2 => Some(pack(right, bottom)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_have_the_layout_that_apps_send() {
        assert_eq!(size_of::<SentIcon>(), 956);
        assert_eq!(std::mem::offset_of!(SentIcon, guid), 936);
        assert_eq!(size_of::<IconMessage>(), 964);
    }

    #[test]
    fn reads_short_messages_and_refuses_others() {
        let mut bytes = vec![0u8; 40];
        bytes[..4].copy_from_slice(&0x3475_3423u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&77u32.to_le_bytes());
        assert_eq!(read(&bytes).map(|message| message.icon.window), Some(77));
        assert!(read(&bytes[..20]).is_none());
        assert!(read(&[0; 40]).is_none());
    }
}
