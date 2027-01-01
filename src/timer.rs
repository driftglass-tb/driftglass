//! Timers: small round windows that stay on top and can be dragged anywhere.
//!
//! Each runs in its own process, so it carries on when the widgets panel that
//! started it is closed. The panel finds it again by its id.

use crate::accent::Accent;
use crate::canvas::*;
use crate::glass::{Glass, GlassMaker};
use crate::monitor::Monitor;
use crate::pomodoro::{Clock, Millis, Phase, Plan, ROUNDS};
use crate::surface::Surface;
use crate::{AnyResult, peek, settings};
use std::cell::RefCell;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::ID2D1Factory;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};
use windows_numerics::Vector2;

const CLASS: PCWSTR = w!("DriftglassTimer");

/// Across, in DIPs.
const SIZE: f32 = 180.0;
const MIDDLE: f32 = SIZE / 2.0;
const RING_RADIUS: f32 = 80.0;
const RING_WIDTH: f32 = 6.0;
const BUTTON: f32 = 32.0;
const BUTTONS_TOP: f32 = 117.0;
/// The big button when something has finished, and the small ones under it.
const MAIN: (f32, f32, f32, f32) = (MIDDLE - 54.0, 86.0, MIDDLE + 54.0, 120.0);
const LOW_BUTTONS_TOP: f32 = 127.0;
/// From the first timer to the side of the screen. It appears just above the clock dock.
const FIRST_GAP: f32 = 10.0;

const TICK_MS: u32 = 200;
/// How long it draws attention to itself after a part ends.
const FLASH: Duration = Duration::from_secs(12);

const FOCUS: D2D1_COLOR_F = D2D1_COLOR_F { r: 1.0, g: 0.45, b: 0.35, a: 1.0 };
const BREAK: D2D1_COLOR_F = D2D1_COLOR_F { r: 0.42, g: 0.85, b: 0.55, a: 1.0 };
const TRACK: D2D1_COLOR_F = grey(1.0, 0.13);
const DIM: D2D1_COLOR_F = grey(1.0, 0.75);
/// On the focus and break colours.
const ON_COLOR: D2D1_COLOR_F = grey(0.07, 1.0);
const HOVER: D2D1_COLOR_F = grey(1.0, 0.16);

const WM_QUERY: u32 = WM_APP + 1;
/// `wparam` is an index in `COMMANDS`.
const WM_DO: u32 = WM_APP + 2;
const COMMANDS: [(&str, Button); 4] = [
    ("toggle", Button::Toggle),
    ("skip", Button::Skip),
    ("restart", Button::Restart),
    ("close", Button::Close),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Button {
    /// The big one when something has finished: dismisses, or starts what's next.
    Main,
    Restart,
    Toggle,
    Skip,
    Close,
}

// ---------------------------------------------------------------- used by the panel

fn title(id: &str) -> HSTRING {
    HSTRING::from(format!("Timer {id}"))
}
fn find(id: &str) -> Option<HWND> {
    unsafe { FindWindowW(CLASS, &title(id)) }.ok()
}

/// Opens a timer window. `plan` is as for `Plan::parse`.
pub fn start(id: &str, plan: &str) -> bool {
    let plan: Vec<&str> = plan.split(' ').collect();
    let is_id = !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric());
    if !is_id || Plan::parse(&plan).is_none() {
        return false;
    }
    command(id, "close");
    std::env::current_exe()
        .and_then(|exe| Command::new(exe).args(["--timer", id]).args(plan).spawn())
        .is_ok()
}

pub fn command(id: &str, name: &str) {
    let index = COMMANDS.iter().position(|(command, _)| *command == name);
    if let (Some(hwnd), Some(index)) = (find(id), index) {
        let _ = unsafe { PostMessageW(Some(hwnd), WM_DO, WPARAM(index), LPARAM(0)) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    /// In seconds.
    pub left: u32,
    pub length: u32,
    pub phase: Phase,
    pub is_running: bool,
    pub round: u32,
}

/// What a timer is doing. Nothing if it isn't open.
pub fn state(id: &str) -> Option<State> {
    let mut packed = 0usize;
    let asked = find(id).map(|hwnd| unsafe {
        let result = Some(&raw mut packed);
        SendMessageTimeoutW(hwnd, WM_QUERY, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 200, result)
    });
    if asked.is_none_or(|result| result.0 == 0) || packed == 0 {
        return None;
    }
    let phase = [Phase::Countdown, Phase::Focus, Phase::ShortBreak, Phase::LongBreak][packed >> 2 & 3];
    Some(State {
        left: (packed >> 8 & 0xFF_FFFF) as u32,
        length: (packed >> 32) as u32,
        phase,
        is_running: packed & 2 != 0,
        round: (packed >> 4 & 7) as u32,
    })
}

/// The other half of `state`. Never 0.
fn pack(clock: &Clock, now: Millis) -> isize {
    (seconds(clock.length()) << 32 | seconds(clock.left(now)) << 8) as isize
        | (clock.round() as isize) << 4
        | (clock.phase() as isize) << 2
        | (clock.is_running() as isize) << 1
        | 1
}

/// Rounded up, so that it starts on the full time and 0 means finished.
fn seconds(left: Millis) -> u64 {
    left.div_ceil(1000)
}

// ---------------------------------------------------------------- the window

struct Timer {
    hwnd: HWND,
    clock: Clock,
    glass: Option<(GlassMaker, Glass)>,
    tint: u32,
    accent: Accent,
    factory: ID2D1Factory,
    label: IDWriteTextFormat,
    heading: IDWriteTextFormat,
    main: IDWriteTextFormat,
    time: IDWriteTextFormat,
    long_time: IDWriteTextFormat,
    symbol: IDWriteTextFormat,
    target: Option<Target>,
    surface: Option<Surface>,
    /// Top left corner, in pixels.
    position: POINT,
    /// Where in the window it's being dragged from.
    dragging: Option<POINT>,
    mouse_over: bool,
    hover: Option<Button>,
    pressed: Option<Button>,
    flash_until: Option<Instant>,
    /// Something finished, and the user hasn't reacted yet.
    finished: bool,
    /// What the last picture showed, to avoid drawing the same thing again.
    drawn: Option<(u64, bool)>,
}

thread_local! {
    static TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

fn with_timer<R>(f: impl FnOnce(&mut Timer) -> R) -> Option<R> {
    TIMER.with(|timer| timer.try_borrow_mut().ok()?.as_mut().map(f))
}

fn now() -> Millis {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as Millis)
}

pub fn run(id: &str, plan: &[&str]) -> AnyResult<()> {
    let plan = Plan::parse(plan).ok_or("That isn't a timer.")?;
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let glass = settings::transparency_effects()
            .then(|| GlassMaker::new().and_then(|maker| maker.make().map(|glass| (maker, glass))))
            .and_then(Result::ok);

        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let position = first_position()?;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            CLASS,
            &title(id),
            WS_POPUP,
            position.x,
            position.y,
            0,
            0,
            glass.as_ref().map(|(_, glass)| glass.hwnd()),
            None,
            Some(instance),
            None,
        )?;
        peek::exempt(hwnd);
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = |font, size| text_format(&write, font, size, DWRITE_TEXT_ALIGNMENT_CENTER);
        let mut timer = Timer {
            hwnd,
            clock: Clock::new(plan, now()),
            glass,
            tint: settings::glass_tint(),
            accent: Accent::load(),
            factory: create_factory()?,
            label: format(w!("Segoe UI"), 13.0)?,
            heading: format(w!("Segoe UI"), 23.0)?,
            main: format(w!("Segoe UI Semibold"), 14.0)?,
            time: format(w!("Segoe UI Light"), 44.0)?,
            long_time: format(w!("Segoe UI Light"), 33.0)?,
            symbol: format(w!("Segoe Fluent Icons"), 15.0)?,
            target: None,
            surface: None,
            position,
            dragging: None,
            mouse_over: false,
            hover: None,
            pressed: None,
            flash_until: None,
            finished: false,
            drawn: None,
        };
        timer.draw()?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if let Some((_, glass)) = &timer.glass {
            glass.set_visible(true);
        }
        TIMER.set(Some(timer));
        SetTimer(Some(hwnd), 1, TICK_MS, None);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        TIMER.take();
        Ok(())
    }
}

/// Where the last timer was left, or above the clock. Not on top of another one.
fn first_position() -> AnyResult<POINT> {
    let mut place = settings::timer_position().map(|(x, y)| POINT { x, y });
    if place.is_none() {
        let mut cursor = POINT::default();
        unsafe { GetCursorPos(&mut cursor) }?;
        let monitor = monitor_at(cursor).ok_or("Could not find the monitor.")?;
        let pixels = |dips: f32| (dips * monitor.dpi as f32 / 96.0) as i32;
        place = Some(POINT {
            x: monitor.bounds.right - pixels(SIZE + FIRST_GAP),
            y: monitor.bounds.bottom - pixels(SIZE) - monitor.above_docks(),
        });
    }
    let mut place = place.unwrap_or_default();
    let mut other = None;
    let mut taken = Vec::new();
    while let Ok(hwnd) = unsafe { FindWindowExW(None, other, CLASS, PCWSTR::null()) } {
        let mut area = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut area) }.is_ok() {
            taken.push(area);
        }
        other = Some(hwnd);
    }
    // At most once per timer, so this always ends.
    for _ in 0..taken.len() {
        let is_close = |a: &&RECT| (a.left - place.x).abs() < 40 && (a.top - place.y).abs() < 40;
        let Some(area) = taken.iter().find(is_close) else { break };
        place.x -= area.right - area.left + 10;
    }
    Ok(place)
}

fn monitor_at(point: POINT) -> Option<Monitor> {
    Monitor::get(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
    let mut close = false;
    match msg {
        WM_TIMER => {
            with_timer(Timer::tick);
        }
        WM_MOUSEMOVE => {
            with_timer(|timer| timer.mouse_moved(at));
        }
        WM_MOUSELEAVE => {
            with_timer(|timer| timer.set_hover(false, None));
        }
        WM_LBUTTONDOWN => {
            with_timer(|timer| timer.mouse_down(at));
        }
        WM_LBUTTONUP => {
            close = with_timer(|timer| timer.mouse_up(at)).unwrap_or(false);
            let _ = unsafe { ReleaseCapture() };
        }
        WM_CAPTURECHANGED => {
            with_timer(Timer::stop_dragging);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // A monitor may be gone, or have changed size.
        WM_DISPLAYCHANGE => {
            with_timer(|timer| timer.move_to(timer.position));
        }
        WM_DPICHANGED => {}
        WM_QUERY => return LRESULT(with_timer(|timer| pack(&timer.clock, now())).unwrap_or(0)),
        WM_DO => {
            if let Some((_, button)) = COMMANDS.get(wp.0) {
                close = with_timer(|timer| timer.act(*button)).unwrap_or(false);
            }
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    if close {
        let _ = unsafe { DestroyWindow(hwnd) };
    }
    LRESULT(0)
}

impl Timer {
    fn tick(&mut self) {
        if self.clock.tick(now()) {
            self.flash_until = Some(Instant::now() + FLASH);
            self.finished = !self.clock.is_running(); // not if it carries on by itself
            unsafe {
                // The user's own alarm sound, from Windows' sound settings.
                let sound = w!("Notification.Looping.Alarm");
                if settings::timer_sound() {
                    let _ = PlaySoundW(sound, None, SND_ALIAS | SND_ASYNC);
                }
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            }
        }
        if self.flash_until.is_some_and(|end| Instant::now() >= end) {
            self.flash_until = None;
        }
        if self.drawn != Some(self.shown()) {
            let _ = self.draw();
        }
    }

    /// What changes in the picture as time passes: the seconds, and the flashing.
    fn shown(&self) -> (u64, bool) {
        let blink = self.flash_until.is_some_and(|end| {
            end.saturating_duration_since(Instant::now()).as_millis() / 450 % 2 == 0
        });
        (seconds(self.clock.left(now())), blink)
    }

    fn dpi(&self) -> f32 {
        // By its middle, so that it changes over halfway between monitors.
        let half = self.surface.as_ref().map_or(0, |surface| surface.width / 2);
        let middle = POINT { x: self.position.x + half, y: self.position.y + half };
        monitor_at(middle).map_or(96, |monitor| monitor.dpi) as f32
    }

    /// Does what the button says. True if the timer should close.
    fn act(&mut self, button: Button) -> bool {
        self.flash_until = None;
        let was_finished = std::mem::take(&mut self.finished);
        if was_finished {
            let _ = unsafe { PlaySoundW(PCWSTR::null(), None, SND_ASYNC) }; // stops the alarm
        }
        match button {
            Button::Main if self.clock.is_done() => return true,
            Button::Main => self.clock.toggle(now()),
            Button::Restart if self.clock.is_done() => self.clock.toggle(now()), // runs again
            Button::Restart => self.clock.restart(now()),
            Button::Toggle => self.clock.toggle(now()),
            Button::Skip => self.clock.skip(now()),
            Button::Close => return true,
        }
        let _ = self.draw();
        false
    }

    fn mouse_moved(&mut self, at: POINT) {
        if let Some(grab) = self.dragging {
            let mut cursor = POINT::default();
            if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                self.move_to(POINT { x: cursor.x - grab.x, y: cursor.y - grab.y });
            }
            return;
        }
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        let _ = unsafe { TrackMouseEvent(&mut track) };
        self.set_hover(true, self.button_at(at));
    }

    fn mouse_down(&mut self, at: POINT) {
        self.flash_until = None;
        self.pressed = self.button_at(at);
        if self.pressed.is_none() {
            self.dragging = Some(at);
        }
        unsafe { SetCapture(self.hwnd) };
    }

    fn stop_dragging(&mut self) {
        if self.dragging.take().is_some() {
            settings::save_timer_position(self.position.x, self.position.y);
        }
    }

    /// True if the timer should close.
    fn mouse_up(&mut self, at: POINT) -> bool {
        self.stop_dragging();
        match self.pressed.take() {
            Some(button) if self.button_at(at) == Some(button) => self.act(button),
            _ => false,
        }
    }

    fn set_hover(&mut self, mouse_over: bool, hover: Option<Button>) {
        if (self.mouse_over, self.hover) != (mouse_over, hover) {
            (self.mouse_over, self.hover) = (mouse_over, hover);
            let _ = self.draw();
        }
    }

    /// Moves it, keeping all of it on a screen.
    fn move_to(&mut self, to: POINT) {
        let size = self.surface.as_ref().map_or(0, |surface| surface.width);
        let middle = POINT { x: to.x + size / 2, y: to.y + size / 2 };
        let Some(monitor) = monitor_at(middle) else { return };
        let screen = monitor.bounds;
        self.position = POINT {
            x: to.x.clamp(screen.left, (screen.right - size).max(screen.left)),
            y: to.y.clamp(screen.top, (screen.bottom - size).max(screen.top)),
        };
        let _ = self.draw();
    }

    /// The buttons are there when they could be wanted.
    fn buttons(&self) -> Vec<(Button, D2D_RECT_F)> {
        if self.finished {
            let (left, top, right, bottom) = MAIN;
            // What's next for a Pomodoro, or another go for a plain timer.
            let small = if self.clock.is_done() {
                [Button::Restart, Button::Skip]
            } else {
                [Button::Skip, Button::Close]
            };
            let small = small.into_iter().enumerate().map(|(i, button)| {
                let left = MIDDLE + (i as f32 - 1.0) * BUTTON;
                (button, rect(left, LOW_BUTTONS_TOP, left + BUTTON, LOW_BUTTONS_TOP + BUTTON))
            });
            return std::iter::once((Button::Main, rect(left, top, right, bottom))).chain(small).collect();
        }
        if !self.mouse_over && self.clock.is_running() {
            return Vec::new();
        }
        let row = [Button::Restart, Button::Toggle, Button::Skip].into_iter().enumerate();
        let mut buttons: Vec<_> = row
            .map(|(i, button)| {
                let left = MIDDLE + (i as f32 - 1.5) * BUTTON;
                (button, rect(left, BUTTONS_TOP, left + BUTTON, BUTTONS_TOP + BUTTON))
            })
            .collect();
        if self.mouse_over {
            let half = BUTTON / 2.0 - 3.0;
            buttons.push((Button::Close, rect(MIDDLE - half, 15.0, MIDDLE + half, 15.0 + 2.0 * half)));
        }
        buttons
    }

    fn button_at(&self, at: POINT) -> Option<Button> {
        let scale = 96.0 / self.dpi();
        let (x, y) = (at.x as f32 * scale, at.y as f32 * scale);
        self.buttons()
            .into_iter()
            .find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|(button, _)| button)
    }

    fn draw(&mut self) -> windows::core::Result<()> {
        let dpi = self.dpi();
        let pixels = (SIZE * dpi / 96.0).round() as i32;
        if self.surface.as_ref().is_none_or(|surface| surface.width != pixels) {
            self.surface = Some(Surface::new(pixels, pixels)?);
        }
        if self.target.is_none() {
            self.target = Some(Target::new(&self.factory)?);
        }
        let (Some(surface), Some(target)) = (&self.surface, &self.target) else {
            unreachable!("both created above");
        };
        let shown = self.shown();
        let painted = target.paint(surface, dpi, |target| self.paint(target, shown));
        if painted.is_err() {
            self.target = None; // made again next time
            return painted;
        }
        surface.present(self.hwnd, self.position.x, self.position.y, 1.0)?;
        self.drawn = Some(shown);

        if let Some((_, glass)) = &mut self.glass {
            let POINT { x, y } = self.position;
            let area = RECT { left: x, top: y, right: x + pixels, bottom: y + pixels };
            glass.place(area, pixels as f32 / 2.0, 1.0)?;
        }
        Ok(())
    }

    fn paint(&self, target: &Target, (left, blink): (u64, bool)) {
        let clock = &self.clock;
        let color = match clock.phase() {
            Phase::Countdown => self.accent.color(),
            Phase::Focus => FOCUS,
            Phase::ShortBreak | Phase::LongBreak => BREAK,
        };
        let whole = rect(0.0, 0.0, SIZE, SIZE);
        let tint = if self.glass.is_some() { glass_tint(self.tint) } else { SOLID_TINT };
        target.fill(whole, MIDDLE, &tint);
        if blink {
            target.fill(whole, MIDDLE, &D2D1_COLOR_F { a: 0.35, ..color });
        }
        target.outline(whole, MIDDLE, &EDGE_LINE);

        let center = Vector2 { X: MIDDLE, Y: MIDDLE };
        let arc = |part, color| {
            let _ = target.arc(&self.factory, center, RING_RADIUS, part, RING_WIDTH, color);
        };
        arc(1.0, &TRACK);
        if clock.is_done() {
            arc(1.0, &color);
        } else if left > 0 {
            arc(clock.part_left(now()), &color);
        }

        let buttons = self.buttons();
        if self.finished {
            self.paint_finished(target);
            self.paint_buttons(target, &buttons, &color);
            return;
        }
        let label = match clock.phase() {
            Phase::Countdown if clock.is_done() => "Time’s up",
            Phase::Countdown => "Timer",
            Phase::Focus => "Focus",
            Phase::ShortBreak => "Break",
            Phase::LongBreak => "Long break",
        };
        target.colored_text(label, &self.label, rect(30.0, 41.0, SIZE - 30.0, 61.0), &DIM);
        let (minutes, secs) = (left / 60, left % 60);
        let area = rect(12.0, 60.0, SIZE - 12.0, 114.0);
        if minutes >= 60 {
            let text = format!("{}:{:02}:{secs:02}", minutes / 60, minutes % 60);
            target.text(&text, &self.long_time, area);
        } else {
            target.text(&format!("{minutes:02}:{secs:02}"), &self.time, area);
        }

        self.paint_buttons(target, &buttons, &color);
        // One dot per round, filled in as they're finished.
        if buttons.is_empty() && clock.phase() != Phase::Countdown {
            let finished = match clock.phase() {
                Phase::Focus => clock.round() - 1,
                _ => clock.round(),
            };
            for i in 0..ROUNDS {
                let x = MIDDLE + (i as f32 - (ROUNDS as f32 - 1.0) / 2.0) * 14.0;
                let dot = rect(x - 3.5, 129.0, x + 3.5, 136.0);
                target.fill(dot, 3.5, if i < finished { &color } else { &TRACK });
            }
        }
    }

    /// In place of the time.
    fn paint_finished(&self, target: &Target) {
        let (small, large) = match self.clock.phase() {
            Phase::Countdown => ("Timer", "Time’s up"),
            Phase::Focus => ("Break’s over", "Ready?"),
            Phase::ShortBreak => ("Well done", "Take a break"),
            Phase::LongBreak => ("Four rounds done", "Long break"),
        };
        target.colored_text(small, &self.label, rect(24.0, 32.0, SIZE - 24.0, 50.0), &DIM);
        target.colored_text(large, &self.heading, rect(10.0, 50.0, SIZE - 10.0, 80.0), &TEXT);
    }

    fn paint_buttons(&self, target: &Target, buttons: &[(Button, D2D_RECT_F)], color: &D2D1_COLOR_F) {
        let clock = &self.clock;
        for &(button, area) in buttons {
            if button == Button::Main {
                let lit = if self.hover == Some(button) { 1.0 } else { 0.88 };
                target.fill(area, (area.bottom - area.top) / 2.0, &D2D1_COLOR_F { a: lit, ..*color });
                let text = match clock.phase() {
                    Phase::Countdown => "Dismiss",
                    Phase::Focus => "Start focus",
                    Phase::ShortBreak | Phase::LongBreak => "Start break",
                };
                let on_color = match clock.phase() {
                    Phase::Countdown => self.accent.text_color(),
                    _ => ON_COLOR,
                };
                target.colored_text(text, &self.main, area, &on_color);
                continue;
            }
            if self.hover == Some(button) {
                target.fill(area, BUTTON / 2.0, &HOVER);
            }
            let is_plain = clock.phase() == Phase::Countdown;
            let icon = match button {
                Button::Restart => "\u{E72C}",
                Button::Toggle if clock.is_running() => "\u{E769}",
                Button::Toggle => "\u{E768}",
                Button::Skip if is_plain => {
                    target.text("+1", &self.label, area);
                    continue;
                }
                Button::Skip => "\u{E893}",
                Button::Close | Button::Main => "\u{E711}",
            };
            target.text(icon, &self.symbol, area);
        }
    }
}
