//! Fingers. Windows turns taps into mouse messages and a long press into a right click,
//! so most code doesn't have to know. This is for what a mouse does differently.

use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{InputPane, InputPaneVisibilityEventArgs};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::WinRT::IInputPaneInterop;
use windows::Win32::UI::Input::Touch::*;
use windows::Win32::UI::Shell::{FrameworkInputPane, IFrameworkInputPane};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SUPPRESSED, CURSORINFO, GetCursorInfo, GetMessageExtraInfo, PostMessageW,
};
use windows::core::{Result, factory};

// These are missing from the bindings.
const PAN: u32 = 0x1;
const PAN_VERTICALLY: u32 = 0x2;
const PAN_HORIZONTALLY: u32 = 0x4;
const PAN_WITH_GUTTER: u32 = 0x8;
const PAN_WITH_INERTIA: u32 = 0x10;
const GF_BEGIN: u32 = 0x1;

/// Whether the mouse message that's being handled was made from a finger.
pub fn is_touch() -> bool {
    // Windows marks those of pens and fingers, and the last bit here is for fingers.
    (unsafe { GetMessageExtraInfo() }.0 as u32 & 0xFFFF_FF80) == 0xFF51_5780
}

/// Whether Windows hides the mouse because a finger or pen was used last, in any app.
pub fn is_cursor_hidden() -> bool {
    let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    unsafe { GetCursorInfo(&mut info) }.is_ok() && info.flags == CURSOR_SUPPRESSED
}

/// Asks for `WM_GESTURE` when a finger swipes over this window, instead of a click where
/// it's lifted.
pub fn watch_swipes(hwnd: HWND) -> Result<()> {
    let config = GESTURECONFIG {
        dwID: GID_PAN,
        dwWant: PAN | PAN_VERTICALLY | PAN_HORIZONTALLY | PAN_WITH_INERTIA,
        dwBlock: PAN_WITH_GUTTER,
    };
    unsafe { SetGestureConfig(hwnd, 0, &[config], size_of::<GESTURECONFIG>() as u32) }
}

/// Makes a finger work like the mouse again, for what can be dragged.
pub fn ignore_swipes(hwnd: HWND) -> Result<()> {
    let config = GESTURECONFIG { dwID: GID_PAN, dwWant: 0, dwBlock: PAN };
    unsafe { SetGestureConfig(hwnd, 0, &[config], size_of::<GESTURECONFIG>() as u32) }
}

/// Where a swipe is, and whether it just began. `None` for other gestures, which are for
/// Windows to handle.
pub fn swipe(lp: LPARAM) -> Option<(i32, bool)> {
    let handle = HGESTUREINFO(lp.0 as _);
    let mut info = GESTUREINFO { cbSize: size_of::<GESTUREINFO>() as u32, ..Default::default() };
    unsafe { GetGestureInfo(handle, &mut info) }.ok()?;
    if info.dwID != GID_PAN.0 {
        return None;
    }
    let _ = unsafe { CloseGestureInfoHandle(handle) };
    Some((info.ptsLocation.y as i32, info.dwFlags & GF_BEGIN != 0))
}

/// The on-screen keyboard, for a window that draws its own text field.
pub struct Keyboard {
    pane: InputPane,
    place: IFrameworkInputPane,
}

impl Keyboard {
    /// Sends `message` to the window when the keyboard comes or goes.
    pub fn new(hwnd: HWND, message: u32) -> Result<Self> {
        let interop = factory::<InputPane, IInputPaneInterop>()?;
        let pane: InputPane = unsafe { interop.GetForWindow(hwnd) }?;
        let window = hwnd.0 as isize;
        let tell = move || {
            TypedEventHandler::<InputPane, InputPaneVisibilityEventArgs>::new(move |_, _| unsafe {
                PostMessageW(Some(HWND(window as _)), message, WPARAM(0), LPARAM(0))
            })
        };
        pane.Showing(&tell())?;
        pane.Hiding(&tell())?;
        let place = unsafe { CoCreateInstance(&FrameworkInputPane, None, CLSCTX_INPROC_SERVER) }?;
        Ok(Self { pane, place })
    }

    /// Windows decides whether it's needed, by its own touch keyboard setting.
    pub fn show(&self) {
        let _ = self.pane.TryShow();
    }

    pub fn hide(&self) {
        let _ = self.pane.TryHide();
    }

    /// The part of the screen that it covers, in pixels.
    pub fn area(&self) -> Option<RECT> {
        let area = unsafe { self.place.Location() }.ok()?;
        (area.bottom > area.top).then_some(area)
    }
}
