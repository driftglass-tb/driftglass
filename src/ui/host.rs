//! The window around an app's elements: what's clicked and typed, what's waiting, and
//! putting the picture on the screen.

use super::edit::{Editor, Move};
use super::layout::{BAR_WIDTH, Layout, Node};
use super::paint::{Painter, Use, is_within};
use super::reader::{self, Reader};
use super::*;
use crate::AnyResult;
use crate::canvas::rect;
use crate::cards::script::images::Picture;
use crate::glass::{Glass, GlassMaker};
use crate::monitor::Monitor;
use crate::render::DOCK_RADIUS;
use crate::start::act;
use crate::surface::Surface;
use crate::touch::{self, Keyboard, Swipe};
use crate::{peek, settings};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR};

/// A window that an app can be in.
pub struct Spec {
    pub class: PCWSTR,
    pub title: PCWSTR,
    pub mutex: PCWSTR,
    pub width: f32,
    pub height: f32,
    pub place: Place,
}
// `PCWSTR` is a plain pointer to text that never changes.
unsafe impl Sync for Spec {}

#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    /// Panes above the docks, that close when something else is clicked.
    Left,
    /// This one is as high as what's in it.
    Right,
    /// An ordinary window, with a title bar and a button on the taskbar.
    Window,
}

const SIDE_GAP: f32 = 10.0;
/// The smallest that a window can be made.
const MIN_SIZE: (f32, f32) = (720.0, 420.0);
/// As 0x00BBGGRR, the same as `Theme::back` without glass.
const BACKGROUND: COLORREF = COLORREF(0x001C1C1C);

/// From the dock: show the view with this index, or close if it's showing.
pub const WM_SHOW_VIEW: u32 = WM_APP + 1;
/// From another thread: there's something in `arrivals`.
const WM_ARRIVED: u32 = WM_APP + 2;
/// The on-screen keyboard came or went.
const WM_KEYBOARD: u32 = WM_APP + 3;
const WAKE: usize = 1;
const CLOSE: usize = 2;
/// Time for what was just changed, such as the volume, to arrive.
const CLOSE_DELAY_MS: u32 = 300;

const FRAME: Duration = Duration::from_millis(10);
const TIP_DELAY: Duration = Duration::from_millis(600);
/// How far the mouse has to go for it to be a drag.
const DRAG_START: f32 = 5.0;
/// How far a notch of the wheel goes.
const NOTCH: f32 = 60.0;
/// How much of its width something has to be pushed aside to go away.
const ASIDE: f32 = 0.4;
/// How quickly it goes back otherwise: the time to get about two thirds there, in seconds.
const BACK_TIME: f32 = 0.05;

// ---------------------------------------------------------------- what an app is

pub trait App: 'static {
    type Message: Clone + Send + 'static;
    fn view(&mut self, ui: &Ui<Self::Message>) -> Element<Self::Message>;
    fn update(&mut self, message: Self::Message, ui: &mut Ui<Self::Message>);
    /// The dock asks for another view. Whether it's one that isn't showing yet.
    fn show(&mut self, _view: usize, _ui: &mut Ui<Self::Message>) -> bool {
        false
    }
    /// Someone came back to the window.
    fn returned(&mut self, _ui: &mut Ui<Self::Message>) {}
    fn closing(&mut self) {}
}

enum Arrival<M> {
    Message(M),
    /// The last job with this name is done.
    Done(String, M),
    Action(accesskit::ActionRequest),
}

/// Sends messages to the app from any thread.
pub struct Mailer<M> {
    window: isize,
    sender: Sender<Arrival<M>>,
}

impl<M> Clone for Mailer<M> {
    fn clone(&self) -> Self {
        Self { window: self.window, sender: self.sender.clone() }
    }
}

impl<M> Mailer<M> {
    pub fn send(&self, message: M) {
        self.put(Arrival::Message(message));
    }
    fn put(&self, arrival: Arrival<M>) {
        let _ = self.sender.send(arrival);
        // Fails if the window has closed, which is fine.
        let _ = unsafe { PostMessageW(Some(HWND(self.window as _)), WM_ARRIVED, WPARAM(0), LPARAM(0)) };
    }
}

struct Timer<M> {
    due: Instant,
    every: Option<Duration>,
    message: M,
}

struct Toast<M> {
    text: String,
    action: Option<(String, M)>,
    until: Instant,
}

type Job<M> = Box<dyn FnOnce() -> M + Send>;

/// What an app can ask of its window.
pub struct Ui<M> {
    pub now: Instant,
    /// Of the window.
    pub size: (f32, f32),
    /// For what's in front of everything.
    pub hwnd: HWND,
    has_touch: bool,
    mailer: Mailer<M>,
    timers: Vec<Timer<M>>,
    /// Those that are running, with what comes after.
    jobs: HashMap<String, Option<Job<M>>>,
    is_moving: Cell<bool>,
    is_busy: bool,
    wants_close: bool,
    wants_focus: Option<Id>,
    wants_scroll: Vec<(Id, f32)>,
    toast: Option<Toast<M>>,
    pictures: Vec<Picture>,
    /// With their size.
    known_pictures: HashMap<String, (u32, u32)>,
    /// How far each part is scrolled, and how far it can be.
    offsets: HashMap<Id, (f32, f32)>,
}

impl<M: Clone + Send + 'static> Ui<M> {
    fn new(hwnd: HWND, sender: Sender<Arrival<M>>) -> Self {
        Self {
            now: Instant::now(),
            size: (0.0, 0.0),
            hwnd,
            has_touch: false,
            mailer: Mailer { window: hwnd.0 as isize, sender },
            timers: Vec::new(),
            jobs: HashMap::new(),
            is_moving: Cell::new(false),
            is_busy: false,
            wants_close: false,
            wants_focus: None,
            wants_scroll: Vec::new(),
            toast: None,
            pictures: Vec::new(),
            known_pictures: HashMap::new(),
            offsets: HashMap::new(),
        }
    }

    /// A finger can't hover, so with a touchscreen what needs that is always there.
    pub fn has_touch(&self) -> bool {
        self.has_touch
    }

    pub fn mailer(&self) -> Mailer<M> {
        self.mailer.clone()
    }

    /// Does something slow on another thread, which ends with a message.
    pub fn run(&self, work: impl FnOnce() -> M + Send + 'static) {
        let mailer = self.mailer();
        std::thread::spawn(move || mailer.send(work()));
    }

    /// The same, one at a time for each name. Only the last one that's waiting is done.
    pub fn run_last(&mut self, name: &str, work: impl FnOnce() -> M + Send + 'static) {
        if let Some(next) = self.jobs.get_mut(name) {
            *next = Some(Box::new(work));
        } else {
            self.jobs.insert(name.into(), None);
            self.start_job(name.into(), Box::new(work));
        }
    }

    fn start_job(&self, name: String, work: Job<M>) {
        let mailer = self.mailer();
        std::thread::spawn(move || {
            let message = work();
            mailer.put(Arrival::Done(name, message));
        });
    }

    /// Whether something with that name is still running, so what's read now can be old.
    pub fn is_running(&self, name: &str) -> bool {
        self.jobs.contains_key(name)
    }

    pub fn after(&mut self, time: Duration, message: M) {
        self.timers.push(Timer { due: Instant::now() + time, every: None, message });
    }

    /// Now, and then again and again.
    pub fn every(&mut self, time: Duration, message: M) {
        self.timers.push(Timer { due: Instant::now(), every: Some(time), message });
    }

    pub fn stop_timers(&mut self) {
        self.timers.clear();
    }

    /// From `view`: something moves, so it has to be made again right away.
    pub fn keeps_moving(&self) {
        self.is_moving.set(true);
    }

    /// Clicking elsewhere doesn't close it meanwhile.
    pub fn set_busy(&mut self, is_busy: bool) {
        self.is_busy = is_busy;
    }

    pub fn close(&mut self) {
        self.wants_close = true;
    }

    pub fn focus(&mut self, key: &str) {
        self.wants_focus = Some(Id::of(key));
    }

    /// As far as it goes, if that's less.
    pub fn scroll_to(&mut self, key: &str, offset: f32) {
        self.wants_scroll.push((Id::of(key), offset));
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast { text: text.into(), action: None, until: Instant::now() + Duration::from_millis(2600) });
    }

    /// With a button, such as Undo.
    pub fn toast_with(&mut self, text: impl Into<String>, action: &str, message: M) {
        let action = Some((action.to_string(), message));
        self.toast = Some(Toast { text: text.into(), action, until: Instant::now() + Duration::from_secs(8) });
    }

    pub fn hide_toast(&mut self) {
        self.toast = None;
    }

    /// Says what's wrong, if something is.
    pub fn check<T>(&mut self, result: Result<T, String>) -> Option<T> {
        result.map_err(|error| self.toast(error)).ok()
    }

    pub fn add_picture(&mut self, picture: Picture) {
        self.known_pictures.insert(picture.name.clone(), (picture.width, picture.height));
        self.pictures.push(picture);
    }

    /// Of one that was added.
    pub fn picture_size(&self, name: &str) -> Option<(u32, u32)> {
        self.known_pictures.get(name).copied()
    }

    /// How far that part is scrolled, and how far it can be.
    pub fn offset(&self, key: &str) -> (f32, f32) {
        self.offsets.get(&Id::of(key)).copied().unwrap_or_default()
    }
}

// ---------------------------------------------------------------- the window's side

/// What the mouse holds.
enum Held {
    Click(Id),
    Slider(Id),
    /// With where on the bar.
    Bar(Id, f32),
    Text(Id),
    Drag { id: Id, from: (f32, f32), is_moving: bool },
}

/// Something that a finger may be pushing aside.
struct Slip {
    id: Id,
    /// Where the finger began, on the screen in pixels.
    from: (i32, i32),
    /// How far it is from its place. `None` until the finger has clearly gone sideways.
    by: Option<f32>,
    /// Since when it's on its way back.
    back: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Need {
    Nothing,
    Paint,
    View,
}

pub struct Host<A: App> {
    pub app: A,
    pub ui: Ui<A::Message>,
    arrivals: Receiver<Arrival<A::Message>>,
    place: Place,
    painter: Painter,
    pub nodes: Vec<Node<A::Message>>,
    /// The first that can be used, because of a dialog in front of the rest.
    from: usize,
    has_dialog: bool,
    /// What was used before the dialog.
    focus_before: Option<Id>,
    mouse: Option<(f32, f32)>,
    held: Option<Held>,
    slider: Option<(Id, f32)>,
    focus: Option<Id>,
    shows_focus: bool,
    editors: HashMap<Id, Editor>,
    /// What the app last said is in them.
    given: HashMap<Id, String>,
    scrolled: HashMap<Id, f32>,
    /// What the mouse is resting on.
    tip: Option<(Id, Instant)>,
    /// The first half of a character that's being typed.
    half: Option<u16>,
    /// Where the finger was last, unless it isn't scrolling.
    swiped_to: Option<i32>,
    slip: Option<Slip>,
    need: Need,
    is_closing: bool,
    keyboard: Option<Keyboard>,
    /// How far the window is moved up for the on-screen keyboard, in pixels.
    raised: i32,
    /// To look at that again after everything has its place.
    wants_rise: bool,
    glass: Option<(GlassMaker, Glass)>,
    surface: Option<Surface>,
    reader: Option<Reader>,
    /// In pixels.
    area: RECT,
    scale: f32,
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

/// Whether the mouse does something with it.
pub fn is_control<M>(node: &Node<M>) -> bool {
    let element = &node.element;
    element.click.is_some() || element.drag.is_some() || matches!(element.kind, Kind::Slider { .. } | Kind::Input(_))
}

impl<A: App> Host<A> {
    fn new(hwnd: HWND, place: Place, area: RECT, scale: f32, make: impl FnOnce(&mut Ui<A::Message>) -> A) -> AnyResult<Self> {
        let (sender, arrivals) = channel();
        let mut ui = Ui::new(hwnd, sender);
        Ok(Self {
            app: make(&mut ui),
            ui,
            arrivals,
            place,
            painter: Painter::new()?,
            nodes: Vec::new(),
            from: 0,
            has_dialog: false,
            focus_before: None,
            mouse: None,
            held: None,
            slider: None,
            focus: None,
            shows_focus: false,
            editors: HashMap::new(),
            given: HashMap::new(),
            scrolled: HashMap::new(),
            tip: None,
            half: None,
            swiped_to: None,
            slip: None,
            need: Need::View,
            is_closing: false,
            keyboard: None,
            raised: 0,
            wants_rise: false,
            glass: None,
            surface: None,
            reader: None,
            area,
            scale,
        })
    }

    fn need(&mut self, need: Need) {
        if need > self.need {
            self.need = need;
        }
    }

    fn send(&mut self, message: A::Message) {
        self.app.update(message, &mut self.ui);
        self.need(Need::View);
    }

    fn index_of(&self, id: Id) -> Option<usize> {
        self.nodes.iter().position(|node| node.id == id)
    }

    // ------------------------------------------------------------ making the picture

    /// The window in DIPs.
    fn whole(&self) -> Area {
        let size = |from: i32, to: i32| (to - from) as f32 / self.scale;
        rect(0.0, 0.0, size(self.area.left, self.area.right), size(self.area.top, self.area.bottom))
    }

    fn root(&mut self) -> Element<A::Message> {
        let root = self.app.view(&self.ui);
        if self.ui.toast.as_ref().is_some_and(|toast| toast.until <= self.ui.now) {
            self.ui.toast = None;
        }
        let Some(toast) = &self.ui.toast else { return stack([root]) };
        let action = toast.action.as_ref().map(|(label, message)| button(label, message.clone()));
        let words = words(&toast.text).role(Role::Status);
        let row = row(some([Some(words), action])).gap(12.0).pad(14.0, 8.0).round(8.0);
        let toast = column([row.back(rgb(0x44, 0x44, 0x44))]);
        stack([root, toast.align(Align::Center).justify(Justify::End).pad(16.0, 18.0)])
    }

    fn make(&mut self) {
        self.ui.now = Instant::now();
        self.ui.is_moving.set(self.slip.as_ref().is_some_and(|slip| slip.back.is_some()));
        if self.place == Place::Window && !self.ui.hwnd.is_invalid() {
            self.scale = scale_of(self.ui.hwnd); // Touch mode can be turned on right here
        }
        let whole = self.whole();
        self.ui.size = (whole.right, whole.bottom);
        for picture in std::mem::take(&mut self.ui.pictures) {
            self.painter.add_image(&picture);
        }
        self.painter.begin();
        let root = self.root();
        if self.place == Place::Right {
            let height = Layout::new(&self.painter, &self.scrolled).height(&root, whole.right);
            self.set_height(height);
        }
        let whole = self.whole();
        self.nodes = Layout::new(&self.painter, &self.scrolled).run(root, whole);
        self.push_aside();
        let parts = self.nodes.iter().filter(|node| node.element.scrolls);
        self.ui.offsets = parts.map(|node| (node.id, (node.offset, node.hidden))).collect();
        self.check_dialog();
        self.fill_editors();
        if self.focus.is_some_and(|id| self.index_of(id).is_none_or(|index| !self.can_focus(index))) {
            self.focus = None;
        }
    }

    /// Moves what's being swiped away along with the finger, or back once that let go.
    fn push_aside(&mut self) {
        let Some(Slip { id, by: Some(by), back, .. }) = self.slip else { return };
        let left = back.map_or(1.0, |since| (-since.elapsed().as_secs_f32() / BACK_TIME).exp());
        let by = by * left;
        let Some(index) = self.index_of(id).filter(|_| back.is_none() || by.abs() > 0.5) else {
            self.slip = None;
            return;
        };
        let area = self.nodes[index].area;
        let fade = 1.0 - (by / (area.right - area.left)).abs().min(1.0);
        for other in index..self.nodes.len() {
            if is_within(&self.nodes, other, index) {
                let node = &mut self.nodes[other];
                node.area.left += by;
                node.area.right += by;
                node.fade *= fade;
            }
        }
    }

    /// Changes the height, keeping the bottom where it is.
    fn set_height(&mut self, height: f32) {
        let monitor = Monitor::get(unsafe { MonitorFromWindow(self.ui.hwnd, MONITOR_DEFAULTTONEAREST) });
        let highest = monitor.map_or(i32::MIN, |monitor| monitor.bounds.top + (SIDE_GAP * self.scale) as i32);
        let highest = if self.ui.hwnd.is_invalid() { i32::MIN } else { highest };
        self.area.top = (self.area.bottom - (height.max(80.0) * self.scale).round() as i32).max(highest);
    }

    fn check_dialog(&mut self) {
        let front = self.nodes.iter().rposition(|node| node.element.is_modal);
        self.from = front.unwrap_or(0);
        if front.is_some() == self.has_dialog {
            return;
        }
        self.has_dialog = front.is_some();
        if self.has_dialog {
            self.focus_before = self.focus.take();
        } else if self.ui.wants_focus.is_none() {
            self.ui.wants_focus = self.focus_before.take();
        }
    }

    /// Gives new inputs their value, and forgets those that are gone.
    fn fill_editors(&mut self) {
        let mut kept = Vec::new();
        for node in &self.nodes {
            let Kind::Input(input) = &node.element.kind else { continue };
            kept.push(node.id);
            if self.given.get(&node.id) != Some(&input.value) {
                if self.editors.get(&node.id).is_none_or(|editor| editor.text != input.value) {
                    let mut editor = Editor::new(&input.value);
                    if input.digits_only && self.focus == Some(node.id) {
                        editor.select_all();
                    }
                    self.editors.insert(node.id, editor);
                }
                self.given.insert(node.id, input.value.clone());
            }
        }
        self.editors.retain(|id, _| kept.contains(id));
        self.given.retain(|id, _| kept.contains(id));
    }

    /// Does what the app asked for. Whether that changes the picture.
    fn grant(&mut self) -> bool {
        let mut is_changed = false;
        if let Some(id) = self.ui.wants_focus.take()
            && let Some(index) = self.index_of(id)
        {
            self.set_focus(Some(index), self.shows_focus);
            is_changed = true;
        }
        for (id, offset) in std::mem::take(&mut self.ui.wants_scroll) {
            if let Some(index) = self.index_of(id) {
                self.scrolled.insert(id, offset.clamp(0.0, self.nodes[index].hidden));
                is_changed = true;
            }
        }
        is_changed
    }

    fn usage(&self) -> Use<'_> {
        Use {
            mouse: self.mouse,
            from: self.from,
            pressed: match &self.held {
                Some(Held::Click(id) | Held::Slider(id) | Held::Bar(id, _)) => Some(*id),
                _ => None,
            },
            focus: self.focus,
            shows_focus: self.shows_focus,
            slider: self.slider,
            editors: &self.editors,
            has_touch: self.ui.has_touch,
        }
    }

    fn paint(&self) {
        self.painter.paint(&self.nodes, &self.usage());
        if let Some((id, since)) = self.tip
            && since.elapsed() >= TIP_DELAY
            && let (Some(at), Some(index)) = (self.mouse, self.index_of(id))
            && let Some(tip) = &self.nodes[index].element.tip
        {
            self.painter.tip(tip, at, self.whole());
        }
    }

    /// On `surface`, which is made anew if it doesn't fit.
    fn draw(&mut self) -> windows::core::Result<()> {
        let (width, height) = ((self.area.right - self.area.left).max(1), (self.area.bottom - self.area.top).max(1));
        let surface = match self.surface.take() {
            Some(surface) if (surface.width, surface.height) == (width, height) => surface,
            _ => Surface::new(width, height)?,
        };
        self.painter.target.paint(&surface, self.scale * 96.0, |_| self.paint())?;
        self.surface = Some(surface);
        Ok(())
    }

    fn present(&mut self) {
        let hwnd = self.ui.hwnd;
        let Some(surface) = &self.surface else { return };
        if self.place == Place::Window {
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            return;
        }
        let area = RECT { top: self.area.top - self.raised, bottom: self.area.bottom - self.raised, ..self.area };
        let _ = surface.present(hwnd, area.left, area.top, 1.0);
        if let Some((_, glass)) = &mut self.glass {
            let _ = glass.place(area, DOCK_RADIUS * self.scale, 1.0);
        }
    }

    /// After everything that happens. What's returned is for screen readers, and can call us
    /// again.
    fn finish(&mut self) -> Option<accesskit_windows::QueuedEvents> {
        if self.ui.wants_close && !self.is_closing {
            self.close();
        }
        if self.is_closing {
            return None;
        }
        let mut events = None;
        if self.need == Need::View {
            self.make();
            if self.grant() {
                self.make();
            }
            if std::mem::take(&mut self.wants_rise) {
                self.rise();
            }
            let (nodes, from, focus, scale) = (&self.nodes, self.from, self.focus, self.scale);
            let (usage, title) = (&self.editors, &self.title());
            events = self.reader.as_mut().and_then(|reader| {
                reader.update(|| reader::describe(nodes, from, focus, usage, scale, title))
            });
        }
        if self.need != Need::Nothing {
            self.need = Need::Nothing;
            if self.draw().is_ok() {
                self.present();
            }
        }
        self.wait();
        events
    }

    fn title(&self) -> String {
        crate::app_windows::title(self.ui.hwnd)
    }

    /// Until the next thing that's due.
    fn wait(&self) {
        let mut next = self.ui.timers.iter().map(|timer| timer.due).min();
        let mut add = |due: Instant| next = Some(next.map_or(due, |next| next.min(due)));
        if let Some(toast) = &self.ui.toast {
            add(toast.until);
        }
        if let Some((_, since)) = self.tip.filter(|(_, since)| since.elapsed() < TIP_DELAY) {
            add(since + TIP_DELAY);
        }
        if self.ui.is_moving.get() {
            add(Instant::now() + FRAME);
        }
        if self.ui.hwnd.is_invalid() {
            return;
        }
        unsafe {
            match next {
                Some(due) => {
                    let left = due.saturating_duration_since(Instant::now()).as_millis() as u32;
                    SetTimer(Some(self.ui.hwnd), WAKE, left.max(10), None);
                }
                None => {
                    let _ = KillTimer(Some(self.ui.hwnd), WAKE);
                }
            }
        }
    }

    fn woke(&mut self) {
        let now = Instant::now();
        let mut due = Vec::new();
        self.ui.timers.retain_mut(|timer| {
            if timer.due > now {
                return true;
            }
            due.push(timer.message.clone());
            timer.every.map(|time| timer.due = now + time).is_some()
        });
        for message in due {
            self.send(message);
        }
        if self.ui.toast.as_ref().is_some_and(|toast| toast.until <= now) || self.ui.is_moving.get() {
            self.need(Need::View);
        }
        if self.tip.is_some_and(|(_, since)| since.elapsed() >= TIP_DELAY) {
            self.need(Need::Paint);
        }
    }

    fn arrived(&mut self) {
        while let Ok(arrival) = self.arrivals.try_recv() {
            match arrival {
                Arrival::Message(message) => self.send(message),
                Arrival::Done(name, message) => {
                    match self.ui.jobs.remove(&name).flatten() {
                        Some(next) => {
                            self.ui.jobs.insert(name.clone(), None);
                            self.ui.start_job(name, next);
                        }
                        None => self.send(message),
                    }
                }
                Arrival::Action(request) => self.act(request),
            }
        }
    }

    fn close(&mut self) {
        self.set_focus(None, false);
        self.app.closing();
        self.is_closing = true;
        if let Some((_, glass)) = &mut self.glass {
            glass.remove();
        }
        if let Some(keyboard) = &self.keyboard {
            keyboard.hide();
        }
        if !self.ui.hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.ui.hwnd, SW_HIDE);
                SetTimer(Some(self.ui.hwnd), CLOSE, CLOSE_DELAY_MS, None);
            }
        }
    }

    // ------------------------------------------------------------ focus

    fn can_focus(&self, index: usize) -> bool {
        let node = &self.nodes[index];
        let element = &node.element;
        let is_one = matches!(element.kind, Kind::Slider { .. } | Kind::Input(_))
            || (element.parent_keys() || element.click.is_some()) && !element.is_quiet;
        index >= self.from && node.is_usable && node.fade > 0.0 && is_one
    }

    fn set_focus(&mut self, index: Option<usize>, shows: bool) {
        let new = index.map(|index| self.nodes[index].id);
        self.shows_focus = shows;
        if new == self.focus {
            return;
        }
        self.need(Need::View);
        let old = std::mem::replace(&mut self.focus, new);
        let done = old.and_then(|id| self.index_of(id)).and_then(|index| self.nodes[index].element.done.clone());
        if let Some(index) = index
            && let Kind::Input(input) = &self.nodes[index].element.kind
            && let Some(editor) = self.editors.get_mut(&self.nodes[index].id)
            && (shows || input.digits_only)
        {
            editor.select_all();
        }
        if let Some(message) = done {
            self.send(message);
        }
    }

    fn step_focus(&mut self, is_back: bool) {
        let all: Vec<usize> = (0..self.nodes.len()).filter(|index| self.can_focus(*index)).collect();
        let now = self.focus.and_then(|id| all.iter().position(|index| self.nodes[*index].id == id));
        let next = match now {
            _ if all.is_empty() => return,
            None if is_back => all.len() - 1,
            None => 0,
            Some(now) if is_back => (now + all.len() - 1) % all.len(),
            Some(now) => (now + 1) % all.len(),
        };
        self.set_focus(Some(all[next]), true);
        self.reveal(all[next]);
        // The on-screen keyboard may be over this one too, once it's in its new place.
        self.wants_rise = true;
        self.need = Need::View;
    }

    /// Scrolls everything that it's in, so that it can be seen.
    fn reveal(&mut self, index: usize) {
        let area = self.nodes[index].area;
        let mut moved = 0.0;
        let mut inside = self.nodes[index].parent;
        while let Some(at) = inside {
            let part = &self.nodes[at];
            if part.hidden > 0.0 {
                let (top, bottom) = (area.top - moved - 6.0, area.bottom - moved + 6.0);
                let below = (bottom - part.area.bottom).max(0.0).min(top - part.area.top);
                let by = if top < part.area.top { top - part.area.top } else { below };
                let offset = (part.offset + by).clamp(0.0, part.hidden);
                moved += offset - part.offset;
                self.scrolled.insert(part.id, offset);
                self.need = Need::View;
            }
            inside = self.nodes[at].parent;
        }
    }

    // ------------------------------------------------------------ the mouse

    /// The last one there is on top.
    fn find(&self, at: (f32, f32), is_wanted: impl Fn(&Node<A::Message>) -> bool) -> Option<usize> {
        let usage = self.usage();
        (self.from..self.nodes.len()).rev().find(|index| {
            let node = &self.nodes[*index];
            node.contains(at) && is_wanted(node) && usage.is_seen(&self.nodes, *index)
        })
    }

    fn control_at(&self, at: (f32, f32)) -> Option<usize> {
        self.find(at, is_control).filter(|index| self.nodes[*index].is_usable)
    }

    fn bar_at(&self, at: (f32, f32)) -> Option<usize> {
        self.find(at, |node| node.hidden > 0.0 && at.0 >= node.area.right - BAR_WIDTH)
    }

    /// What looks different with the mouse over it.
    fn over(&self) -> Vec<usize> {
        let usage = self.usage();
        let matters = |node: &Node<A::Message>| {
            let element = &node.element;
            element.hover.is_some() || element.group || node.hidden > 0.0 || is_control(node)
        };
        (self.from..self.nodes.len()).filter(|at| matters(&self.nodes[*at]) && usage.is_over(&self.nodes, *at)).collect()
    }

    fn mouse_moved(&mut self, at: (f32, f32)) {
        let before = self.over();
        let is_new = self.mouse != Some(at);
        self.mouse = Some(at);
        let tip = self.find(at, |node| node.element.tip.is_some()).map(|index| self.nodes[index].id);
        let was_shown = self.tip.is_some_and(|(_, since)| since.elapsed() >= TIP_DELAY);
        if tip != self.tip.map(|(id, _)| id) {
            self.tip = tip.map(|id| (id, Instant::now()));
            if was_shown {
                self.need(Need::Paint);
            }
        } else if is_new && was_shown {
            self.need(Need::Paint);
        }
        let mut dragged = None;
        match &mut self.held {
            Some(Held::Slider(id)) => {
                let id = *id;
                self.slide_to(id, at.0);
            }
            Some(Held::Bar(id, grip)) => {
                let (id, grip) = (*id, *grip);
                self.pull_bar(id, at.1 - grip);
            }
            Some(Held::Text(id)) => {
                let id = *id;
                self.place_caret(id, at, true);
            }
            Some(Held::Drag { id, from, is_moving }) => {
                let far = (at.0 - from.0).hypot(at.1 - from.1) >= DRAG_START;
                if *is_moving || far {
                    let phase = if *is_moving { Phase::Move } else { Phase::Start };
                    *is_moving = true;
                    dragged = Some((*id, Drag { phase, at, from: *from }));
                }
            }
            _ => {}
        }
        if let Some((id, drag)) = dragged {
            self.dragged(id, drag);
        }
        if self.over() != before {
            self.need(Need::Paint);
        }
    }

    fn dragged(&mut self, id: Id, drag: Drag) {
        let message = self.index_of(id).and_then(|index| Some(self.nodes[index].element.drag.as_ref()?(drag)));
        if let Some(message) = message {
            self.send(message);
        }
    }

    fn mouse_left(&mut self) {
        self.mouse = None;
        self.tip = None;
        self.need(Need::Paint);
    }

    fn mouse_down(&mut self, at: (f32, f32), is_double: bool) {
        self.mouse = Some(at);
        self.tip = None;
        self.need(Need::Paint);
        if let Some(index) = self.bar_at(at) {
            let node = &self.nodes[index];
            let (id, (top, length), y) = (node.id, node.bar(), at.1 - node.area.top);
            // Next to it, its middle goes there.
            let grip = if (top..top + length).contains(&y) { y - top } else { length / 2.0 };
            self.held = Some(Held::Bar(id, grip));
            self.pull_bar(id, at.1 - grip);
            return;
        }
        let Some(index) = self.control_at(at) else { return self.set_focus(None, false) };
        let id = self.nodes[index].id;
        let can_focus = self.can_focus(index);
        self.set_focus(can_focus.then_some(index), false);
        let Some(index) = self.index_of(id) else { return };
        let element = &self.nodes[index].element;
        match &element.kind {
            Kind::Slider { .. } => {
                self.held = Some(Held::Slider(id));
                self.slide_to(id, at.0);
            }
            Kind::Input(input) => {
                if !input.digits_only {
                    self.place_caret(id, at, is_down(VK_SHIFT));
                    if is_double && let Some(editor) = self.editors.get_mut(&id) {
                        editor.select_word();
                    } else {
                        self.held = Some(Held::Text(id));
                    }
                }
                if touch::is_touch() && let Some(keyboard) = &self.keyboard {
                    keyboard.show();
                    self.rise(); // if it was already there, for another one
                }
            }
            _ if element.drag.is_some() => self.held = Some(Held::Drag { id, from: at, is_moving: false }),
            _ => self.held = Some(Held::Click(id)),
        }
    }

    /// Moves the window up while what's typed in is behind the on-screen keyboard.
    fn rise(&mut self) {
        let hwnd = self.ui.hwnd;
        let mut window = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut window) }.is_err() {
            return;
        }
        let covered = self.keyboard.as_ref().and_then(Keyboard::area).filter(|covered| {
            covered.left < window.right && window.left < covered.right
        });
        let field = self.focus.and_then(|id| self.index_of(id)).map(|index| self.nodes[index].area);
        let raised = covered.zip(field).map_or(0, |(covered, field)| {
            let mut at = POINT { x: 0, y: (field.bottom * self.scale) as i32 };
            let _ = unsafe { ClientToScreen(hwnd, &mut at) };
            (at.y + self.raised + (8.0 * self.scale) as i32 - covered.top).max(0)
        });
        let by = raised - std::mem::replace(&mut self.raised, raised);
        if by != 0 && self.place == Place::Window && !unsafe { IsZoomed(hwnd) }.as_bool() {
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE;
            let _ = unsafe { SetWindowPos(hwnd, None, window.left, window.top - by, 0, 0, flags) };
        }
        self.need(Need::Paint);
    }

    fn mouse_up(&mut self, at: (f32, f32)) {
        self.need(Need::Paint);
        let under = self.control_at(at).map(|index| self.nodes[index].id);
        match self.held.take() {
            Some(Held::Slider(_)) => {
                self.slider = None;
                self.need(Need::View);
            }
            Some(Held::Drag { id, from, is_moving: true }) => {
                self.dragged(id, Drag { phase: Phase::End, at, from });
            }
            Some(Held::Click(id) | Held::Drag { id, .. }) if under == Some(id) => self.click(id),
            _ => {}
        }
    }

    fn click(&mut self, id: Id) {
        if let Some(message) = self.index_of(id).and_then(|index| self.nodes[index].element.click.clone()) {
            self.send(message);
        }
    }

    /// Something else took the mouse, or Escape was pressed. Whether there was something.
    fn let_go(&mut self) -> bool {
        self.slider = None;
        self.need(Need::View);
        match self.held.take() {
            Some(Held::Drag { id, from, is_moving: true }) => {
                self.dragged(id, Drag { phase: Phase::Cancel, at: from, from });
                true
            }
            held => held.is_some(),
        }
    }

    fn slide_to(&mut self, id: Id, x: f32) {
        let Some(index) = self.index_of(id) else { return };
        let (area, element) = (self.nodes[index].area, &self.nodes[index].element);
        let Kind::Slider { least, most, .. } = &element.kind else { return };
        let part = ((x - area.left - 8.0) / (area.right - area.left - 16.0)).clamp(0.0, 1.0);
        self.slide(index, (least + part * (most - least)).round());
    }

    fn slide(&mut self, index: usize, value: f32) {
        let Kind::Slider { least, most, change, value: now, .. } = &self.nodes[index].element.kind else { return };
        let (id, value) = (self.nodes[index].id, value.clamp(*least, *most));
        let now = self.slider.filter(|(other, _)| *other == id).map_or(*now, |(_, now)| now);
        if matches!(&self.held, Some(Held::Slider(held)) if *held == id) {
            self.slider = Some((id, value));
        }
        if value != now {
            let message = change(value);
            self.send(message);
        }
    }

    fn step_slider(&mut self, index: usize, steps: f32) {
        if let Kind::Slider { value, least, most, .. } = &self.nodes[index].element.kind {
            let step = ((most - least) / 50.0).round().max(1.0);
            self.slide(index, value + steps * step);
        }
    }

    fn pull_bar(&mut self, id: Id, top: f32) {
        let Some(index) = self.index_of(id) else { return };
        let node = &self.nodes[index];
        let room = node.area.bottom - node.area.top - node.bar().1;
        if room > 0.0 {
            let offset = (top - node.area.top) * node.hidden / room;
            self.scroll(index, offset);
        }
    }

    fn scroll(&mut self, index: usize, offset: f32) {
        let node = &self.nodes[index];
        self.scrolled.insert(node.id, offset.clamp(0.0, node.hidden));
        self.need(Need::View);
    }

    fn wheel(&mut self, at: (f32, f32), notches: f32) {
        self.mouse = Some(at);
        let found = self.find(at, |node| {
            let takes = matches!(node.element.kind, Kind::Slider { turns: true, .. }) || node.element.wheel.is_some();
            node.hidden > 0.0 || takes && node.is_usable
        });
        let Some(index) = found else { return };
        let node = &self.nodes[index];
        if let Some(turned) = &node.element.wheel {
            let message = turned(if notches > 0.0 { 1 } else { -1 });
            self.send(message);
        } else if let Kind::Slider { .. } = node.element.kind {
            self.step_slider(index, notches.signum());
        } else {
            self.scroll(index, node.offset - notches * NOTCH);
        }
    }

    /// Scrolls, or pushes something aside.
    fn swiped(&mut self, swipe: &Swipe) {
        let y = swipe.at.1;
        if swipe.is_new {
            self.swiped_to = Some(y);
            let pushed = self.mouse.and_then(|at| self.find(at, |node| node.element.aside.is_some() && node.is_usable));
            self.slip = pushed.map(|index| Slip { id: self.nodes[index].id, from: swipe.at, by: None, back: None });
            return;
        }
        if self.slips(swipe) {
            return;
        }
        let Some(last) = self.swiped_to else { return };
        let by = (last - y) as f32 / self.scale;
        self.swiped_to = Some(y);
        if let Some(index) = self.mouse.and_then(|at| self.find(at, |node| node.hidden > 0.0)) {
            self.scroll(index, self.nodes[index].offset + by);
        }
    }

    /// Whether the finger is pushing something aside, and not scrolling.
    fn slips(&mut self, swipe: &Swipe) -> bool {
        let Some(slip) = &mut self.slip else { return false };
        let dips = |from: i32, to: i32| (to - from) as f32 / self.scale;
        let (x, y) = (dips(slip.from.0, swipe.at.0), dips(slip.from.1, swipe.at.1));
        if slip.by.is_none() && x.abs().max(y.abs()) >= DRAG_START && x.abs() <= y.abs() || slip.back.is_some() {
            self.slip = None;
            return false;
        }
        if slip.by.is_none() && x.abs() < DRAG_START {
            return true; // could still be either
        }
        slip.by = Some(x);
        self.swiped_to = None;
        if swipe.is_over {
            slip.back = Some(Instant::now());
        }
        let node = self.nodes.iter().find(|node| node.id == slip.id);
        let gone = node.filter(|node| swipe.is_let_go && x.abs() >= ASIDE * (node.area.right - node.area.left));
        if let Some(message) = gone.and_then(|node| node.element.aside.clone()) {
            self.slip = None;
            self.send(message);
        }
        self.need(Need::View);
        true
    }

    // ------------------------------------------------------------ typing

    fn with_input<R>(&mut self, id: Id, work: impl FnOnce(&Painter, &Input<A::Message>, &mut Editor, Area) -> R) -> Option<R> {
        let node = self.nodes.iter().find(|node| node.id == id)?;
        let Kind::Input(input) = &node.element.kind else { return None };
        Some(work(&self.painter, input, self.editors.get_mut(&id)?, node.area))
    }

    fn place_caret(&mut self, id: Id, at: (f32, f32), is_selecting: bool) {
        self.with_input(id, |painter, input, editor, area| {
            if let Some(place) = painter.place_at(input, editor, area, at) {
                editor.go(Move::To(place), is_selecting);
            }
        });
        self.need(Need::Paint);
    }

    /// Tells the app what's in it now.
    fn edited(&mut self, id: Id) {
        if let Some(message) = self.with_input(id, |_, input, editor, _| (input.change)(editor.text.clone())) {
            self.send(message);
        }
        self.need(Need::View);
    }

    fn insert(&mut self, id: Id, text: &str) {
        let is_changed = self.with_input(id, |_, input, editor, _| {
            let has_lines = input.lines.is_some();
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            let clean = |c: char| match c {
                '\n' if has_lines => Some(c),
                '\t' => Some(' '),
                c if c.is_control() => (c == '\n').then_some(' '),
                c if input.digits_only => c.is_ascii_digit().then_some(c),
                c => Some(c),
            };
            let text: String = text.chars().filter_map(clean).collect();
            editor.insert(&text, input.longest)
        });
        if is_changed == Some(true) {
            self.edited(id);
        }
    }

    fn typed(&mut self, unit: u16) {
        // Two of these can be one character.
        if (0xD800..0xDC00).contains(&unit) {
            self.half = Some(unit);
            return;
        }
        let units: Vec<u16> = self.half.take().into_iter().chain([unit]).collect();
        let text = String::from_utf16_lossy(&units);
        let is_enter = text == "\r";
        if let Some(id) = self.focus
            && (is_enter || !text.contains(char::is_control))
        {
            let has_lines = self.with_input(id, |_, input, _, _| input.lines.is_some()).unwrap_or(false);
            if !is_enter || has_lines {
                self.insert(id, &text);
            }
        }
    }

    /// Whether the input did something with it.
    fn edit(&mut self, id: Id, key: VIRTUAL_KEY) -> bool {
        let (control, shift) = (is_down(VK_CONTROL) && !is_down(VK_MENU), is_down(VK_SHIFT));
        let hwnd = self.ui.hwnd;
        if key == VK_V && control || key == VK_INSERT && shift {
            if let Some(text) = act::pasted(hwnd) {
                self.insert(id, &text);
            }
            return true;
        }
        if key == VK_RETURN {
            let enter = self.with_input(id, |_, input, _, _| input.enter.clone()).flatten();
            let is_used = enter.is_some();
            if let Some(message) = enter {
                self.send(message);
            }
            return is_used;
        }
        #[derive(PartialEq)]
        enum Did {
            Nothing,
            Moved,
            Changed,
        }
        let changed = |is_changed: bool| if is_changed { Did::Changed } else { Did::Moved };
        let did = self.with_input(id, |painter, input, editor, area| {
            let mut go = |to: Move| {
                editor.go(to, shift);
                Did::Moved
            };
            match key {
                VK_LEFT => go(if control { Move::WordLeft } else { Move::Left }),
                VK_RIGHT => go(if control { Move::WordRight } else { Move::Right }),
                VK_HOME => go(if control { Move::Start } else { Move::LineStart }),
                VK_END => go(if control { Move::End } else { Move::LineEnd }),
                VK_UP | VK_DOWN if input.lines.is_some() => {
                    let Some(caret) = painter.caret(input, editor, area) else { return Did::Nothing };
                    let middle = (caret.top + caret.bottom) / 2.0;
                    let by = if key == VK_UP { caret.top - caret.bottom } else { caret.bottom - caret.top };
                    if let Some(place) = painter.place_at(input, editor, area, (caret.left, middle + by)) {
                        editor.go(Move::To(place), shift);
                    }
                    Did::Moved
                }
                VK_BACK => changed(editor.delete(if control { Move::WordLeft } else { Move::Left })),
                VK_DELETE => changed(editor.delete(if control { Move::WordRight } else { Move::Right })),
                VK_A if control => {
                    editor.select_all();
                    Did::Moved
                }
                VK_C | VK_X if control => {
                    // A password stays in here.
                    if input.is_secret || editor.selection().is_empty() {
                        return Did::Moved;
                    }
                    act::copy(hwnd, editor.selected());
                    changed(key == VK_X && editor.delete(Move::Left))
                }
                VK_Z if control && shift => changed(editor.redo()),
                VK_Z if control => changed(editor.undo()),
                VK_Y if control => changed(editor.redo()),
                _ => Did::Nothing,
            }
        });
        match did {
            Some(Did::Changed) => self.edited(id),
            Some(Did::Moved) => self.need(Need::Paint),
            _ => {}
        }
        did.is_some_and(|did| did != Did::Nothing)
    }

    /// What an element, or one that it's in, does with a key itself.
    fn own_key(&self, from: usize, key: VIRTUAL_KEY, is_first: bool) -> Option<A::Message> {
        let mut at = if is_first { Some(from) } else { self.nodes[from].parent };
        while let Some(index) = at {
            let node = &self.nodes[index];
            if index >= self.from && let Some(message) = node.element.keys.as_ref().and_then(|keys| keys(key)) {
                return Some(message);
            }
            if is_first {
                break;
            }
            at = node.parent;
        }
        None
    }

    fn key(&mut self, key: VIRTUAL_KEY) -> bool {
        if key == VK_ESCAPE && self.let_go() {
            return true;
        }
        let focus = self.focus.and_then(|id| self.index_of(id));
        if let Some(message) = focus.and_then(|index| self.own_key(index, key, true)) {
            self.send(message);
            return true;
        }
        if let Some(index) = focus {
            let id = self.nodes[index].id;
            let is_input = matches!(self.nodes[index].element.kind, Kind::Input(_));
            if is_input && self.edit(id, key) {
                return true;
            }
            match self.nodes[index].element.kind {
                Kind::Slider { least, most, .. } => {
                    match key {
                        VK_LEFT | VK_DOWN => self.step_slider(index, -1.0),
                        VK_RIGHT | VK_UP => self.step_slider(index, 1.0),
                        VK_PRIOR => self.step_slider(index, 5.0),
                        VK_NEXT => self.step_slider(index, -5.0),
                        VK_HOME => self.slide(index, least),
                        VK_END => self.slide(index, most),
                        _ => return self.common_key(Some(index), key),
                    }
                    return true;
                }
                Kind::Input(_) => {}
                _ if matches!(key, VK_RETURN | VK_SPACE) => {
                    self.click(id);
                    return true;
                }
                _ => {}
            }
        }
        self.common_key(focus, key)
    }

    fn common_key(&mut self, focus: Option<usize>, key: VIRTUAL_KEY) -> bool {
        if key == VK_TAB {
            self.step_focus(is_down(VK_SHIFT));
            return true;
        }
        if key == VK_ESCAPE {
            let escape = self.nodes.iter().skip(self.from).rev().find_map(|node| node.element.escape.clone());
            if let Some(message) = escape {
                self.send(message);
            }
            return true;
        }
        // The first one there is, unless something is being used.
        let first = self.nodes.get(self.from).map(|_| self.from + if self.has_dialog { 0 } else { 1 });
        let start = focus.or(first.filter(|index| *index < self.nodes.len()));
        if let Some(start) = start {
            let own = self.own_key(start, key, true).or_else(|| self.own_key(start, key, false));
            if let Some(message) = own {
                self.send(message);
                return true;
            }
        }
        let is_in = |index: usize| focus.is_some_and(|focus| is_within(&self.nodes, focus, index));
        let parts: Vec<usize> = (self.from..self.nodes.len()).filter(|index| self.nodes[*index].hidden > 0.0).collect();
        let Some(part) = parts.iter().rev().find(|index| is_in(**index)).or(parts.first()).copied() else { return false };
        let node = &self.nodes[part];
        let page = (node.area.bottom - node.area.top) * 0.85;
        let to = match key {
            VK_UP => node.offset - NOTCH,
            VK_DOWN => node.offset + NOTCH,
            VK_PRIOR => node.offset - page,
            VK_NEXT => node.offset + page,
            VK_HOME => 0.0,
            VK_END => node.hidden,
            _ => return false,
        };
        self.scroll(part, to);
        true
    }

    /// So that Alt goes to a control that takes every key.
    fn takes_keys(&self) -> bool {
        self.focus.and_then(|id| self.index_of(id)).is_some_and(|index| self.nodes[index].element.keys.is_some())
    }

    // ------------------------------------------------------------ screen readers

    fn act(&mut self, request: accesskit::ActionRequest) {
        use accesskit::{Action, ActionData};
        let Some(index) = self.index_of(Id(request.target_node.0)).filter(|index| self.nodes[*index].is_usable) else { return };
        let id = self.nodes[index].id;
        match (request.action, request.data) {
            (Action::Click | Action::Expand | Action::Collapse, _) => self.click(id),
            (Action::Focus, _) if self.can_focus(index) => {
                self.set_focus(Some(index), true);
                self.reveal(index);
            }
            (Action::ScrollIntoView, _) => self.reveal(index),
            (Action::Increment, _) => self.step_slider(index, 1.0),
            (Action::Decrement, _) => self.step_slider(index, -1.0),
            (Action::SetValue, Some(ActionData::NumericValue(value))) => self.slide(index, value as f32),
            (Action::SetValue, Some(ActionData::Value(text))) => {
                if let Some(editor) = self.editors.get_mut(&id) {
                    editor.select_all();
                    if text.is_empty() {
                        editor.delete(Move::Left);
                        self.edited(id);
                    } else {
                        self.insert(id, &text);
                    }
                }
            }
            _ => {}
        }
    }
}

impl<M> Element<M> {
    /// Whether it's for the keyboard without being a button.
    fn parent_keys(&self) -> bool {
        self.keys.is_some() && self.drag.is_some()
    }
}

// ---------------------------------------------------------------- messages from Windows

/// What to do once the app isn't in use anymore, because it can call us again.
pub type After = Box<dyn FnOnce() -> Option<LRESULT>>;

trait Hosted {
    /// Nothing if Windows should handle it.
    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT>;
    fn finish(&mut self) -> Option<accesskit_windows::QueuedEvents>;
    fn object(&mut self, wp: WPARAM, lp: LPARAM) -> Option<After>;
}

thread_local! {
    static HOST: RefCell<Option<Box<dyn Hosted>>> = const { RefCell::new(None) };
}

fn point(lp: LPARAM) -> (i32, i32) {
    (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32)
}

impl<A: App> Host<A> {
    fn dips(&self, (x, y): (i32, i32)) -> (f32, f32) {
        (x as f32 / self.scale, y as f32 / self.scale)
    }

    /// From a place on the screen.
    fn on_screen(&self, (x, y): (i32, i32)) -> (f32, f32) {
        let mut at = POINT { x, y };
        let _ = unsafe { ScreenToClient(self.ui.hwnd, &mut at) };
        self.dips((at.x, at.y))
    }
}

impl<A: App> Hosted for Host<A> {
    fn finish(&mut self) -> Option<accesskit_windows::QueuedEvents> {
        Host::finish(self)
    }

    fn object(&mut self, wp: WPARAM, lp: LPARAM) -> Option<After> {
        let title = self.title();
        let (nodes, editors) = (&self.nodes, &self.editors);
        let first = reader::describe(nodes, self.from, self.focus, editors, self.scale, &title);
        self.reader.as_mut()?.object(wp, lp, first)
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let hwnd = self.ui.hwnd;
        let is_window = self.place == Place::Window;
        match msg {
            WM_ACTIVATE => {
                let is_leaving = wp.0 & 0xFFFF == WA_INACTIVE as usize;
                if is_leaving && !is_window && !self.ui.is_busy && !self.is_closing {
                    self.close();
                } else if !is_leaving {
                    self.app.returned(&mut self.ui);
                    self.need(Need::View);
                }
                return None; // Windows then gives us the keyboard
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                if let Some(events) = self.reader.as_mut().and_then(|reader| reader.focused(msg == WM_SETFOCUS)) {
                    reader::raise_later(events);
                }
            }
            WM_SHOW_VIEW => {
                if self.app.show(wp.0, &mut self.ui) {
                    self.need(Need::View);
                    let _ = unsafe { SetForegroundWindow(hwnd) };
                } else if !self.ui.is_busy {
                    self.close();
                }
            }
            WM_ARRIVED => self.arrived(),
            WM_TIMER if wp.0 == WAKE => self.woke(),
            WM_TIMER if wp.0 == CLOSE => {
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            WM_CLOSE => self.close(),
            WM_SIZE if is_window && wp.0 != SIZE_MINIMIZED as usize => {
                let (width, height) = ((lp.0 & 0xFFFF) as i32, (lp.0 >> 16 & 0xFFFF) as i32);
                self.area = RECT { left: 0, top: 0, right: width, bottom: height };
                self.need(Need::View);
            }
            WM_GETMINMAXINFO if is_window => unsafe {
                let limits = &mut *(lp.0 as *mut MINMAXINFO);
                limits.ptMinTrackSize =
                    POINT { x: (MIN_SIZE.0 * self.scale) as i32, y: (MIN_SIZE.1 * self.scale) as i32 };
            },
            // Moved to a monitor with another scale: Windows says which size fits there.
            WM_DPICHANGED if is_window => unsafe {
                self.scale = scale_of(hwnd);
                let RECT { left, top, right, bottom } = *(lp.0 as *const RECT);
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, left, top, right - left, bottom - top, flags);
                let _ = GetClientRect(hwnd, &mut self.area);
                self.need(Need::View);
            },
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_PAINT if is_window => unsafe {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                if let Some(surface) = &self.surface {
                    let _ = BitBlt(dc, 0, 0, surface.width, surface.height, Some(surface.dc), 0, 0, SRCCOPY);
                }
                let _ = EndPaint(hwnd, &paint);
            },
            WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
                set_theme(Theme::load(self.glass.is_some().then(settings::glass_tint)));
                self.need(Need::View);
            }
            WM_SETCURSOR if lp.0 & 0xFFFF == HTCLIENT as isize => unsafe {
                let is_text = self.mouse.and_then(|at| self.control_at(at)).is_some_and(|index| {
                    matches!(self.nodes[index].element.kind, Kind::Input(_))
                });
                SetCursor(LoadCursorW(None, if is_text { IDC_IBEAM } else { IDC_ARROW }).ok());
                return Some(LRESULT(1));
            },
            WM_MOUSEMOVE => {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    ..Default::default()
                };
                let _ = unsafe { TrackMouseEvent(&mut track) };
                self.mouse_moved(self.dips(point(lp)));
            }
            WM_MOUSELEAVE => self.mouse_left(),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                unsafe { SetCapture(hwnd) };
                self.mouse_down(self.dips(point(lp)), msg == WM_LBUTTONDBLCLK);
            }
            WM_LBUTTONUP => {
                self.mouse_up(self.dips(point(lp)));
                let _ = unsafe { ReleaseCapture() };
            }
            WM_CAPTURECHANGED => {
                self.let_go();
            }
            // This one has a place on the screen, and not in the window.
            WM_MOUSEWHEEL => {
                let notches = (wp.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32;
                self.wheel(self.on_screen(point(lp)), notches);
            }
            // A finger scrolls, except on something that it can drag.
            WM_GESTURENOTIFY => {
                let place = unsafe { &*(lp.0 as *const windows::Win32::UI::Input::Touch::GESTURENOTIFYSTRUCT) };
                let at = self.on_screen((place.ptsLocation.x as i32, place.ptsLocation.y as i32));
                self.mouse = Some(at);
                let is_dragged = self.control_at(at).is_some_and(|index| {
                    let element = &self.nodes[index].element;
                    element.drag.is_some() || matches!(element.kind, Kind::Slider { .. })
                });
                let _ = if is_dragged { touch::ignore_swipes(hwnd) } else { touch::watch_swipes(hwnd) };
                return None;
            }
            WM_GESTURE => {
                self.swiped(&touch::swipe(lp)?);
            }
            WM_KEYBOARD => self.rise(),
            WM_CHAR => self.typed(wp.0 as u16),
            WM_SYSCHAR if self.takes_keys() => {}
            WM_SYSKEYDOWN if self.takes_keys() => {
                if !self.key(VIRTUAL_KEY(wp.0 as u16)) {
                    return None;
                }
            }
            WM_KEYDOWN => {
                self.key(VIRTUAL_KEY(wp.0 as u16));
            }
            // The window in which characters are put together goes next to the text.
            WM_IME_STARTCOMPOSITION => {
                let caret = self.focus.and_then(|id| self.with_input(id, |painter, input, editor, area| painter.caret(input, editor, area)));
                if let Some(caret) = caret.flatten() {
                    let place = POINT { x: (caret.left * self.scale) as i32, y: (caret.top * self.scale) as i32 };
                    let form = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: place, ..Default::default() };
                    unsafe {
                        let context = ImmGetContext(hwnd);
                        let _ = ImmSetCompositionWindow(context, &form);
                        let _ = ImmReleaseContext(hwnd, context);
                    }
                }
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let other = || unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    // Not while the app is already being used, because a lot can call us again.
    let with = |work: &mut dyn FnMut(&mut dyn Hosted)| {
        HOST.with(|host| {
            if let Ok(mut host) = host.try_borrow_mut()
                && let Some(host) = host.as_mut()
            {
                work(host.as_mut());
            }
        });
    };
    if msg == WM_GETOBJECT {
        let mut after = None;
        with(&mut |host| after = host.object(wp, lp));
        return after.and_then(|after| after()).unwrap_or_else(other);
    }
    let (mut result, mut events) = (None, None);
    with(&mut |host| {
        result = host.handle(msg, wp, lp);
        events = host.finish();
    });
    if let Some(events) = events {
        events.raise();
    }
    reader::raise_waiting();
    result.unwrap_or_else(other)
}

// ---------------------------------------------------------------- opening one

/// Shows the app in a window, until that closes. Nothing happens if there already is one.
pub fn run<A: App>(spec: &'static Spec, make: impl FnOnce(&mut Ui<A::Message>) -> A) -> AnyResult<()> {
    unsafe {
        let _mutex = CreateMutexW(None, true, spec.mutex)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(()); // a double click; the first one is still starting
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let is_window = spec.place == Place::Window;
        let glass = (!is_window && settings::transparency_effects())
            .then(|| GlassMaker::new().and_then(|maker| maker.make().map(|glass| (maker, glass))))
            .and_then(Result::ok);
        set_theme(Theme::load(glass.is_some().then(settings::glass_tint)));
        let (hwnd, scale) = create_window(spec, glass.as_ref().map(|(_, glass)| glass.hwnd()))?;
        let mut area = RECT::default();
        if is_window {
            GetClientRect(hwnd, &mut area)?;
        } else {
            GetWindowRect(hwnd, &mut area)?;
            peek::exempt(hwnd);
        }
        let mut host = Host::new(hwnd, spec.place, area, scale, make)?;
        host.glass = glass;
        host.ui.has_touch = GetSystemMetrics(SM_MAXIMUMTOUCHES) > 0 || settings::touch_mode();
        host.keyboard = Keyboard::new(hwnd, WM_KEYBOARD).ok();
        let mailer = host.ui.mailer();
        host.reader = Some(Reader::new(hwnd, move |request| mailer.put(Arrival::Action(request))));
        host.finish();
        if let Some((_, glass)) = &host.glass {
            glass.set_visible(true);
        }
        HOST.set(Some(Box::new(host)));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message); // for what's typed
            DispatchMessageW(&message);
        }
        HOST.set(None);
        Ok(())
    }
}

/// With its scale.
unsafe fn create_window(spec: &Spec, owner: Option<HWND>) -> AnyResult<(HWND, f32)> {
    unsafe {
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor)?;
        let monitor =
            Monitor::get(MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)).ok_or("Could not find the monitor.")?;
        let scale = monitor.for_fingers(settings::touch_mode()).dpi as f32 / 96.0;
        let pixels = |dips: f32| (dips * scale) as i32;
        let screen = monitor.bounds;
        let is_window = spec.place == Place::Window;
        let room = screen.bottom - screen.top - monitor.above_docks() - pixels(SIDE_GAP);
        let width = pixels(spec.width).min(screen.right - screen.left - 2 * pixels(SIDE_GAP));
        let height = pixels(spec.height).min(room);

        let left = match spec.place {
            Place::Left => screen.left + pixels(SIDE_GAP),
            Place::Right => screen.right - pixels(SIDE_GAP) - width,
            Place::Window => (screen.left + screen.right - width) / 2,
        };
        let lowest = screen.bottom - monitor.above_docks() - height;
        let top = if is_window { (screen.top + pixels(SIDE_GAP) + lowest) / 2 } else { lowest };

        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: if is_window { icon() } else { HICON::default() },
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: CreateSolidBrush(BACKGROUND),
            lpszClassName: spec.class,
            ..Default::default()
        });
        let (style, more_style) = if is_window {
            (WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0))
        } else {
            (WS_POPUP, WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED)
        };
        let hwnd = CreateWindowExW(
            more_style,
            spec.class,
            spec.title,
            style,
            left,
            top,
            width,
            height,
            owner,
            None,
            Some(instance),
            None,
        )?;
        if is_window {
            // The title bar in the colour of what's in it, so that they're one surface.
            let color = BACKGROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, (&raw const color).cast(), 4);
            let dark = BOOL(1);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
        }
        Ok((hwnd, scale_of(hwnd)))
    }
}

fn scale_of(hwnd: HWND) -> f32 {
    let monitor = Monitor::get(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) });
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    monitor.map_or(dpi, |monitor| Monitor { dpi, ..monitor }.for_fingers(settings::touch_mode()).dpi) as f32 / 96.0
}

/// The app's icon, for the title bar and the taskbar. Nothing if that fails.
fn icon() -> HICON {
    let png = include_bytes!("../../assets/icon.png");
    let version = 0x0003_0000; // the only one there is
    unsafe { CreateIconFromResourceEx(png, true, version, 64, 64, LR_DEFAULTCOLOR) }.unwrap_or_default()
}

/// What a panel looks like behind everything: glass with round corners, or the plain window.
pub fn backdrop<M>(place: Place, content: Element<M>) -> Element<M> {
    let theme = theme();
    let content = content.back(theme.back);
    if place == Place::Window { content } else { content.round(DOCK_RADIUS).line(theme.line) }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An app without a window, to use and look at.
    impl<A: App> Host<A> {
        pub fn without_window(place: Place, size: (f32, f32), scale: f32, make: impl FnOnce(&mut Ui<A::Message>) -> A) -> Self {
            set_theme(Theme::load((place != Place::Window).then_some(80)));
            let area = RECT { left: 0, top: 0, right: (size.0 * scale) as i32, bottom: (size.1 * scale) as i32 };
            let mut host = Host::new(HWND::default(), place, area, scale, make).unwrap();
            host.finish();
            host
        }

        fn name(&self, index: usize) -> String {
            let element = &self.nodes[index].element;
            let mut name = element.label.clone().unwrap_or_default();
            if let (Kind::Input(input), true) = (&element.kind, name.is_empty()) {
                name.clone_from(&input.hint);
            }
            if name.is_empty() {
                for (other, node) in self.nodes.iter().enumerate() {
                    if let Kind::Text { text, style, .. } = &node.element.kind
                        && style.font == Font::Text
                        && is_within(&self.nodes, other, index)
                    {
                        name += text;
                    }
                }
            }
            name
        }

        pub fn text(&self) -> String {
            let texts = self.nodes.iter().filter_map(|node| match &node.element.kind {
                Kind::Text { text, style, .. } if style.font == Font::Text => Some(text.as_str()),
                _ => None,
            });
            texts.collect::<Vec<_>>().join("\n")
        }

        /// The middle of the last control with that name.
        pub fn middle_of(&self, name: &str) -> (f32, f32) {
            let found = (self.from..self.nodes.len()).rev().find(|index| is_control(&self.nodes[*index]) && self.name(*index) == name);
            let area = self.nodes[found.unwrap_or_else(|| panic!("no {name} in:\n{}", self.text()))].area;
            ((area.left + area.right) / 2.0, (area.top + area.bottom) / 2.0)
        }

        pub fn click_on(&mut self, name: &str) {
            // A test may have changed something itself.
            self.need = Need::View;
            self.finish();
            let at = self.middle_of(name);
            self.click_at(at);
        }

        pub fn click_at(&mut self, at: (f32, f32)) {
            self.mouse_moved(at);
            self.mouse_down(at, false);
            self.finish();
            self.mouse_up(at);
            self.finish();
        }

        pub fn tell(&mut self, message: A::Message) {
            self.send(message);
            self.finish();
        }

        /// Presses the mouse there, without letting go.
        pub fn hold(&mut self, at: (f32, f32)) {
            self.mouse_down(at, false);
            self.finish();
        }

        pub fn release(&mut self, at: (f32, f32)) {
            self.mouse_up(at);
            self.finish();
        }

        pub fn move_to(&mut self, at: (f32, f32)) {
            self.mouse_moved(at);
            self.finish();
        }

        pub fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
            self.mouse_moved(from);
            self.mouse_down(from, false);
            self.finish();
            for part in 1..=10 {
                let part = part as f32 / 10.0;
                self.mouse_moved((from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part));
                self.finish();
            }
            self.mouse_up(to);
            self.finish();
        }

        /// With Escape, before it's let go.
        pub fn drag_and_cancel(&mut self, from: (f32, f32), to: (f32, f32)) {
            self.mouse_down(from, false);
            self.mouse_moved(to);
            self.finish();
            self.mouse_moved(to);
            self.finish();
            self.press(VK_ESCAPE);
            self.mouse_up(to);
            self.finish();
        }

        /// A finger that goes along these places, and lets go at the last one.
        pub fn swipe(&mut self, path: &[(f32, f32)]) {
            self.mouse = Some(path[0]);
            for (index, at) in path.iter().enumerate() {
                let at = ((at.0 * self.scale) as i32, (at.1 * self.scale) as i32);
                self.swiped(&Swipe { at, is_new: index == 0, is_let_go: false, is_over: false });
                self.finish();
                if index == path.len() - 1 {
                    self.swiped(&Swipe { at, is_new: false, is_let_go: true, is_over: true });
                    self.finish();
                }
            }
        }

        pub fn turn(&mut self, at: (f32, f32), notches: f32) {
            self.wheel(at, notches);
            self.finish();
        }

        pub fn write(&mut self, text: &str) {
            for unit in text.encode_utf16() {
                self.typed(unit);
                self.finish();
            }
        }

        pub fn press(&mut self, key: VIRTUAL_KEY) {
            self.key(key);
            self.finish();
        }

        /// What has the keyboard.
        pub fn focused(&self) -> Option<String> {
            self.focus.and_then(|id| self.index_of(id)).map(|index| self.name(index))
        }

        /// Makes it again, and saves it to look at if there's a folder set for that.
        pub fn save_picture(&mut self, name: &str) {
            self.need = Need::View;
            self.finish();
            let Some(folder) = std::env::var_os("DRIFTGLASS_PICTURES") else { return };
            let surface = self.surface.as_ref().unwrap();
            // As it would be on something plain.
            let over = |part: u8, alpha: u8| (part as u32 + 60 * (255 - alpha as u32) / 255).min(255) as u8;
            let pixels: Vec<u8> = surface.pixels().as_chunks::<4>().0.iter().flat_map(|p| [over(p[2], p[3]), over(p[1], p[3]), over(p[0], p[3])]).collect();
            let file = std::fs::File::create(std::path::Path::new(&folder).join(format!("{name}.png"))).unwrap();
            let mut encoder = png::Encoder::new(file, surface.width as u32, surface.height as u32);
            encoder.set_color(png::ColorType::Rgb);
            encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        }

        /// What a screen reader gets: roles, names and values.
        pub fn read_out(&self) -> accesskit::TreeUpdate {
            reader::describe(&self.nodes, self.from, self.focus, &self.editors, self.scale, "Test")
        }
    }

    #[derive(Default)]
    struct Sample {
        clicks: usize,
        text: String,
        level: f32,
        has_dialog: bool,
        done: usize,
    }

    #[derive(Clone)]
    enum Message {
        Click,
        Text(String),
        Level(f32),
        Dialog(bool),
        Done,
    }

    impl App for Sample {
        type Message = Message;
        fn view(&mut self, _: &Ui<Message>) -> Element<Message> {
            let rows = (0..30).map(|index| button(format!("Row {index}"), Message::Click));
            let page = column([
                input(&self.text, "Name", Message::Text).key("name").enter(Message::Click).done(Message::Done),
                slider((0.0, 100.0), self.level, "Level", Message::Level),
                button("Open", Message::Dialog(true)),
                button("Off", Message::Click).disabled(true),
                column(rows.collect::<Vec<_>>()).grow().scrolls("rows"),
            ]);
            let front = self.has_dialog.then(|| {
                dialog("Sure?", 200.0, 300.0, Message::Dialog(false), vec![button("Yes", Message::Click)])
            });
            stack(some([Some(page.pad(10.0, 10.0)), front]))
        }
        fn update(&mut self, message: Message, _: &mut Ui<Message>) {
            match message {
                Message::Click => self.clicks += 1,
                Message::Text(text) => self.text = text,
                Message::Level(level) => self.level = level,
                Message::Dialog(is_open) => self.has_dialog = is_open,
                Message::Done => self.done += 1,
            }
        }
    }

    fn sample() -> Host<Sample> {
        Host::without_window(Place::Window, (300.0, 400.0), 1.5, |_| Sample::default())
    }

    #[test]
    fn clicks_and_slides() {
        let mut host = sample();
        host.click_on("Row 1");
        host.click_on("Off");
        assert_eq!(host.app.clicks, 1, "what's off does nothing");
        let (x, y) = host.middle_of("Level");
        host.click_at((x, y));
        assert_eq!(host.app.level, 50.0);
        host.drag((x, y), (290.0, y));
        assert_eq!(host.app.level, 100.0);
        host.turn((x, y), -1.0);
        assert_eq!(host.app.level, 98.0);
        host.press(VK_HOME);
        assert_eq!(host.app.level, 0.0);
    }

    #[test]
    fn types_and_goes_around_with_the_keyboard() {
        let mut host = sample();
        host.press(VK_TAB);
        host.write("hé😀");
        host.press(VK_BACK);
        host.press(VK_RETURN);
        assert_eq!((host.app.text.as_str(), host.app.clicks), ("hé", 1));
        host.press(VK_TAB);
        assert_eq!((host.focused().as_deref(), host.app.done), (Some("Level"), 1));
        host.press(VK_TAB);
        host.press(VK_TAB);
        assert_eq!(host.focused().as_deref(), Some("Row 0"), "skips what's off");
        for _ in 0..20 {
            host.press(VK_TAB);
        }
        let (_, y) = host.middle_of("Row 20");
        assert!((0.0..400.0).contains(&y), "scrolls along: {y}");
        host.press(VK_SPACE);
        assert_eq!(host.app.clicks, 2);
    }

    #[test]
    fn scrolls() {
        let mut host = sample();
        let before = host.middle_of("Row 5").1;
        host.turn((100.0, 300.0), -1.0);
        assert_eq!(host.middle_of("Row 5").1, before - NOTCH);
        // What's scrolled out of its part can't be clicked where it would be.
        host.turn((100.0, 300.0), -100.0);
        let hidden = host.middle_of("Row 5");
        host.click_at(hidden);
        assert_eq!(host.app.clicks, 0);
        let bar = (288.0, 380.0);
        host.drag(bar, (288.0, 0.0));
        assert_eq!(host.middle_of("Row 5").1, before);
    }

    #[test]
    fn a_dialog_is_in_front() {
        let mut host = sample();
        let row = host.middle_of("Row 1");
        host.press(VK_TAB);
        host.click_on("Open");
        assert_eq!(host.focused(), None);
        host.click_at((20.0, row.1));
        assert_eq!(host.app.clicks, 0);
        for _ in 0..4 {
            host.press(VK_TAB);
            assert!(["Close", "Yes"].contains(&host.focused().unwrap().as_str()));
        }
        host.press(VK_ESCAPE);
        assert!(!host.app.has_dialog);
        assert_eq!(host.focused().as_deref(), Some("Open"), "back to where it was");
    }

    #[test]
    fn tells_screen_readers_what_there_is() {
        let mut host = sample();
        host.press(VK_TAB);
        host.write("Me");
        let tree = host.read_out();
        let find = |name: &str| tree.nodes.iter().find(|(_, node)| node.label() == Some(name)).map(|(_, node)| node);
        assert_eq!(find("Row 1").unwrap().role(), accesskit::Role::Button);
        assert_eq!(find("Name").unwrap().value(), Some("Me"));
        assert_eq!(find("Level").unwrap().numeric_value(), Some(0.0));
        assert!(find("Off").unwrap().is_disabled());
        host.click_on("Open");
        let tree = host.read_out();
        assert!(tree.nodes.iter().all(|(_, node)| node.label() != Some("Row 1")), "only the dialog");
        assert!(tree.nodes.iter().any(|(_, node)| node.role() == accesskit::Role::Dialog));
    }
}
