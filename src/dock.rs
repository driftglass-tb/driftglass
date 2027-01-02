//! One of our windows, and whether it's fully out or tucked away.

use crate::glass::Glass;
use crate::layout::Item;
use crate::peek;
use crate::surface::Surface;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;

/// How long the mouse can be off a dock before it tucks away.
const CLOSE_DELAY: Duration = Duration::from_millis(300);
const ANIMATION: Duration = Duration::from_millis(90);
const FRAME_MS: u32 = 10;
pub const FRAME_TIMER: usize = 2;

pub const MOUSE_LEFT: u32 = WM_MOUSELEAVE;

pub struct Dock {
    pub hwnd: HWND,
    pub surface: Option<Surface>,
    /// Missing if this PC can't do it; the dock is then more opaque.
    pub glass: Option<Glass>,
    pub hover: Option<Item>,
    pub pressed: Option<Item>,
    pub needs_redraw: bool,
    /// Whether it's out, or on its way.
    open: bool,
    /// 0 when tucked away, 1 when fully out.
    progress: f32,
    last_frame: Instant,
    last_inside: Instant,
}

impl Dock {
    pub fn new(hwnd: HWND, glass: Option<Glass>) -> Self {
        peek::exempt(hwnd);
        Self {
            hwnd,
            surface: None,
            glass,
            hover: None,
            pressed: None,
            needs_redraw: true,
            open: false,
            progress: 0.0,
            last_frame: Instant::now(),
            last_inside: Instant::now(),
        }
    }

    pub fn is_out(&self) -> bool {
        self.open || self.progress > 0.0
    }

    /// `progress`, slowing down towards the end.
    pub fn eased(&self) -> f32 {
        1.0 - (1.0 - self.progress).powi(3)
    }

    /// Opens when `wanted`, and closes a moment after it stops being wanted.
    pub fn update(&mut self, wanted: bool) {
        if wanted {
            self.last_inside = Instant::now();
            self.set_open(true);
        } else if self.open && self.last_inside.elapsed() >= CLOSE_DELAY {
            self.set_open(false);
        }
    }

    /// Opens before the mouse is there, giving it some time to arrive.
    pub fn open_early(&mut self, arrival_time: Duration) {
        self.set_open(true);
        self.last_inside = Instant::now() + arrival_time;
    }

    /// Ends the time that `open_early` gave it.
    pub fn stop_waiting(&mut self) {
        self.last_inside = self.last_inside.min(Instant::now());
    }

    pub fn tuck_away(&mut self) {
        self.stop_waiting();
        self.set_open(false);
    }

    fn set_open(&mut self, open: bool) {
        if self.open == open {
            return;
        }
        self.open = open;
        self.last_frame = Instant::now();
        if open {
            self.raise();
        }
        unsafe { SetTimer(Some(self.hwnd), FRAME_TIMER, FRAME_MS, None) };
    }

    /// Goes in front of other always-on-top windows that have covered us.
    pub fn raise(&self) {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        let _ = unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
    }

    pub fn animate(&mut self) {
        let step = self.last_frame.elapsed().as_secs_f32() / ANIMATION.as_secs_f32();
        self.last_frame = Instant::now();
        let direction = if self.open { 1.0 } else { -1.0 };
        self.progress = (self.progress + direction * step).clamp(0.0, 1.0);
        self.needs_redraw = true;
        if self.progress == if self.open { 1.0 } else { 0.0 } {
            let _ = unsafe { KillTimer(Some(self.hwnd), FRAME_TIMER) };
        }
    }

    /// Tucks away at once, without an animation.
    pub fn reset(&mut self) {
        self.set_hover(None);
        if self.is_out() {
            self.open = false;
            self.progress = 0.0;
            self.needs_redraw = true;
            let _ = unsafe { KillTimer(Some(self.hwnd), FRAME_TIMER) };
        }
    }

    pub fn set_visible(&self, visible: bool) {
        if let Some(glass) = &self.glass {
            glass.set_visible(visible);
        }
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() != visible {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }

    pub fn set_hover(&mut self, hover: Option<Item>) {
        if self.hover != hover {
            self.hover = hover;
            self.needs_redraw = true;
        }
    }

    /// Asks Windows to send `MOUSE_LEFT`. Asking again is harmless.
    pub fn watch_for_leave(&self) {
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }
}
