//! Using what's in a widget with a script: its buttons, inputs and canvases, and the
//! settings that we show for it.

use super::card::{Action, Align, Color, Element, Input, Kind, Text};
use super::script;
use super::script::saved::LONGEST_SECRET;
use super::script::trust::{self, Level, Remembered};
use super::value::Value;
use super::view::{Control, Placed, SCROLL_BAR};
use super::{Card, store};
use crate::monitor::Monitor;
use crate::start::act;
use crate::start::field::Field;
use crate::touch::{self, Keyboard};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, ClientToScreen, IntersectRect, MonitorFromWindow, ScreenToClient};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, PostMessageW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WHEEL_DELTA, WM_CLOSE,
};

/// Before the name of a setting, for its input.
const SETTING: &str = "setting/";
/// How far a notch of the wheel goes, in DIPs.
const NOTCH: f32 = 48.0;
/// More than anyone can do while a script is busy.
const MOST_EVENTS: usize = 100;
const LONGEST_COPY: usize = 100_000;

fn scale(hwnd: HWND) -> f32 {
    Monitor::get(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
        .map_or(1.0, |monitor| monitor.dpi as f32 / 96.0)
}

fn contains(area: &D2D_RECT_F, (x, y): (f32, f32)) -> bool {
    (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y)
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

/// What a script calls a key. Nothing for those that aren't for games and such.
fn key_name(key: VIRTUAL_KEY) -> Option<String> {
    Some(match key {
        VK_LEFT => "left".into(),
        VK_RIGHT => "right".into(),
        VK_UP => "up".into(),
        VK_DOWN => "down".into(),
        VK_SPACE => "space".into(),
        VK_RETURN => "enter".into(),
        VIRTUAL_KEY(code @ (0x30..=0x39 | 0x41..=0x5A)) => (code as u8 as char).to_ascii_lowercase().to_string(),
        _ => return None,
    })
}

/// Whether what someone pressed or chose is still there. Its function can have another number.
fn is_same(one: &Control, other: &Control) -> bool {
    match (one, other) {
        (Control::Button(Action::Script(_)), Control::Button(Action::Script(_))) => true,
        (Control::Input(one), Control::Input(other)) => one.name == other.name,
        (Control::Canvas { .. }, Control::Canvas { .. }) => true,
        (Control::Button(one), Control::Button(other)) => one == other,
        _ => false,
    }
}

impl Card {
    /// Something else in the same place isn't what was pressed or chosen.
    pub fn show_controls(&mut self, placed: Vec<Placed>) {
        let before = [self.usage.pressed, self.usage.focus].map(|index| self.control(index?).cloned());
        self.placed = placed;
        let still = |index: Option<usize>, before: &Option<Control>| {
            let before = before.as_ref()?;
            if self.control(index?).is_some_and(|now| is_same(before, now)) {
                return index;
            }
            // An input can move, and stays the one that's typed in.
            let mut all = self.placed.iter().filter_map(|placed| placed.control.as_ref());
            matches!(before, Control::Input(_)).then(|| all.position(|now| is_same(before, now))).flatten()
        };
        let (pressed, focus) = (still(self.usage.pressed, &before[0]), still(self.usage.focus, &before[1]));
        (self.usage.pressed, self.usage.focus) = (pressed, focus);
        self.fill_inputs();
    }

    fn control(&self, index: usize) -> Option<&Control> {
        self.placed.iter().filter_map(|placed| placed.control.as_ref()).nth(index)
    }

    fn focused(&self) -> Option<Control> {
        self.control(self.usage.focus?).cloned()
    }

    /// The one at a place in the window, and where in it that is.
    fn control_at(&self, (x, y): (i32, i32)) -> Option<(usize, (f32, f32))> {
        let scale = scale(self.hwnd);
        let (x, y) = (x as f32 / scale, y as f32 / scale);
        let controls = self.placed.iter().filter(|placed| placed.control.is_some());
        let found = controls.enumerate().find(|(_, placed)| {
            contains(&placed.area, (x, y)) && placed.within.is_none_or(|part| contains(&self.placed[part].area, (x, y)))
        });
        found.map(|(index, placed)| (index, (x - placed.area.left, y - placed.area.top)))
    }

    pub fn is_over_control(&self, (x, y): (i32, i32)) -> bool {
        let mut at = POINT { x, y };
        let is_here = unsafe { ScreenToClient(self.hwnd, &mut at) }.as_bool();
        is_here && (self.bar_at((at.x, at.y)).is_some() || self.control_at((at.x, at.y)).is_some())
    }

    /// The scrolled part with its bar there, in the list of what's placed, and how far down
    /// that is from its top.
    fn bar_at(&self, (x, y): (i32, i32)) -> Option<(usize, f32)> {
        let scale = scale(self.hwnd);
        let at = (x as f32 / scale, y as f32 / scale);
        let part = self.placed.iter().position(|placed| {
            let can_scroll = placed.scroll().is_some_and(|scroll| scroll.hidden > 0.0);
            can_scroll && contains(&placed.area, at) && at.0 >= placed.area.right - SCROLL_BAR
        })?;
        Some((part, at.1 - self.placed[part].area.top))
    }

    /// `y` is in the window, in pixels.
    fn drag_bar(&mut self, y: i32) {
        let Some((name, held)) = &self.dragged else { return };
        let is_it = |placed: &Placed| placed.scroll().is_some_and(|scroll| scroll.name == *name && scroll.hidden > 0.0);
        let Some(part) = self.placed.iter().position(is_it) else { return };
        let area = self.placed[part].area;
        let Some(scroll) = self.placed[part].scroll() else { return };
        let (top, length) = scroll.bar(&area);
        let moved = y as f32 / scale(self.hwnd) - area.top - held - top;
        let room = area.bottom - area.top - length;
        if room > 0.0 {
            self.scroll(part, moved * scroll.hidden / room);
        }
    }

    pub fn mouse_moved(&mut self, at: (i32, i32), is_down: bool) {
        if self.dragged.is_some() {
            return self.drag_bar(at.1);
        }
        unsafe {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                ..Default::default()
            };
            let _ = TrackMouseEvent(&mut track);
        }
        let found = self.control_at(at);
        let hover = found.map(|(index, _)| index);
        if let Some((index, (x, y))) = found
            && let Some(Control::Canvas { scale, moves: Some(function), .. }) = self.control(index)
        {
            let (function, scale) = (*function, *scale);
            let place = |length: f32| Value::Number((length / scale) as f64);
            // Only the last place matters.
            self.events.retain(|event| event.list().first() != Some(&Value::Number(function)));
            self.happened(function, [place(x), place(y), Value::Bool(is_down)]);
        } else if hover != self.usage.hover {
            self.usage.hover = hover;
            self.draw();
        }
        self.usage.hover = hover;
    }

    /// `at` is a place on the screen.
    pub fn wheel(&mut self, (x, y): (i32, i32), turned: i16) {
        let Some(part) = self.scrolls_at((x, y)) else { return };
        self.scroll(part, -turned as f32 / WHEEL_DELTA as f32 * NOTCH);
        let mut at = POINT { x, y };
        let _ = unsafe { ScreenToClient(self.hwnd, &mut at) };
        // Something else can be under it now.
        let hover = self.control_at((at.x, at.y)).map(|(index, _)| index);
        if hover != self.usage.hover {
            self.usage.hover = hover;
            self.draw();
        }
    }

    /// The part at a place on the screen, in `placed`, if there's more in it than is shown.
    pub fn scrolls_at(&self, (x, y): (i32, i32)) -> Option<usize> {
        let mut at = POINT { x, y };
        if !unsafe { ScreenToClient(self.hwnd, &mut at) }.as_bool() {
            return None;
        }
        let scale = scale(self.hwnd);
        let at = (at.x as f32 / scale, at.y as f32 / scale);
        let can_scroll = |placed: &Placed| placed.scroll().is_some_and(|scroll| scroll.hidden > 0.0);
        self.placed.iter().position(|placed| can_scroll(placed) && contains(&placed.area, at))
    }

    /// A finger is there on the screen. It scrolls, except on something that it can drag.
    pub fn touched(&mut self, (x, y): (i32, i32)) {
        let mut at = POINT { x, y };
        let _ = unsafe { ScreenToClient(self.hwnd, &mut at) };
        let at = (at.x, at.y);
        let control = self.control_at(at).and_then(|(index, _)| self.control(index));
        let is_dragged = self.bar_at(at).is_some() || matches!(control, Some(Control::Canvas { moves: Some(_), .. }));
        let part = self.scrolls_at((x, y)).filter(|_| !is_dragged);
        self.swiped = part.and_then(|part| self.placed[part].scroll()).map(|scroll| (scroll.name.clone(), y));
        let _ = if self.swiped.is_some() { touch::watch_swipes(self.hwnd) } else { touch::ignore_swipes(self.hwnd) };
    }

    /// `y` is on the screen.
    pub fn swipe(&mut self, y: i32, is_new: bool) {
        let Some((name, before)) = &mut self.swiped else { return };
        let by = *before - y;
        *before = y;
        let part = self.placed.iter().position(|placed| placed.scroll().is_some_and(|scroll| scroll.name == *name));
        if let Some(part) = part
            && !is_new
        {
            self.scroll(part, by as f32 / scale(self.hwnd));
        }
    }

    /// Moves the window up while what's typed in is behind the on-screen keyboard.
    pub fn rise(&mut self) {
        let mut window = RECT::default();
        if unsafe { GetWindowRect(self.hwnd, &mut window) }.is_err() {
            return;
        }
        let monitor = Monitor::get(unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) });
        // It can be on another screen, or next to this.
        let covered = self.keyboard.as_ref().and_then(Keyboard::area).filter(|covered| {
            let is_here = |screen: RECT| unsafe { IntersectRect(&mut RECT::default(), covered, &screen) }.as_bool();
            monitor.as_ref().is_some_and(|monitor| is_here(monitor.bounds))
                && covered.left < window.right
                && window.left < covered.right
        });
        let mut controls = self.placed.iter().filter(|placed| placed.control.is_some());
        let field = self.usage.focus.and_then(|focus| controls.nth(focus));
        let field = field.filter(|placed| matches!(placed.control, Some(Control::Input(_))));
        let raised = covered.zip(field).map_or(0, |(covered, field)| {
            let scale = scale(self.hwnd);
            let mut at = POINT { x: 0, y: ((field.area.bottom + 8.0) * scale) as i32 };
            let _ = unsafe { ClientToScreen(self.hwnd, &mut at) };
            (at.y + self.raised - covered.top).max(0)
        });
        let by = raised - std::mem::replace(&mut self.raised, raised);
        if by != 0 {
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE;
            let _ = unsafe { SetWindowPos(self.hwnd, None, window.left, window.top - by, 0, 0, flags) };
            self.place_glass(); // `WM_MOVE` can't, while this is used
        }
    }

    /// Moves what's in the part at this place in `placed`.
    fn scroll(&mut self, part: usize, by: f32) {
        if let Some(scroll) = self.placed[part].scroll() {
            let offset = (scroll.offset + by).clamp(0.0, scroll.hidden);
            self.scrolled.insert(scroll.name.clone(), offset);
            self.draw();
        }
    }

    /// Scrolls to a control that was chosen with the keyboard.
    fn reveal(&mut self, control: usize) {
        let mut controls = self.placed.iter().filter(|placed| placed.control.is_some());
        let Some((area, part)) = controls.nth(control).and_then(|placed| Some((placed.area, placed.within?))) else { return };
        let shown = self.placed[part].area;
        // Its top is what matters if it doesn't fit.
        let below = (area.bottom - shown.bottom + 4.0).max(0.0).min(area.top - shown.top);
        let by = if area.top < shown.top { area.top - shown.top - 4.0 } else { below };
        self.scroll(part, by);
    }

    /// Whether there's something to scroll. That's the one that's in use, or else the first one.
    fn scroll_with(&mut self, key: VIRTUAL_KEY) -> bool {
        let mut controls = self.placed.iter().filter(|placed| placed.control.is_some());
        let can_scroll = |placed: &Placed| placed.scroll().is_some_and(|scroll| scroll.hidden > 0.0);
        let used = self.usage.focus.and_then(|focus| controls.nth(focus)?.within).filter(|part| can_scroll(&self.placed[*part]));
        let Some(part) = used.or_else(|| self.placed.iter().position(can_scroll)) else { return false };
        let page = self.placed[part].area.bottom - self.placed[part].area.top;
        let page = page - (page / 4.0).min(NOTCH / 2.0); // some of it stays in sight
        let by = match key {
            VK_UP => -NOTCH,
            VK_DOWN => NOTCH,
            VK_PRIOR => -page,
            VK_NEXT => page,
            _ => return false,
        };
        self.scroll(part, by);
        true
    }

    pub fn mouse_left(&mut self) {
        if self.usage.hover.take().is_some() {
            self.draw();
        }
    }

    pub fn mouse_down(&mut self, at: (i32, i32)) {
        if let Some((part, y)) = self.bar_at(at)
            && let Some(scroll) = self.placed[part].scroll()
        {
            let (top, length) = scroll.bar(&self.placed[part].area);
            // Next to it, its middle goes there.
            let held = if (top..top + length).contains(&y) { y - top } else { length / 2.0 };
            self.dragged = Some((scroll.name.clone(), held));
            unsafe { SetCapture(self.hwnd) };
            return self.drag_bar(at.1);
        }
        let found = self.control_at(at);
        self.usage.pressed = found.map(|(index, _)| index);
        (self.usage.focus, self.usage.shows_focus) = (self.usage.pressed, false);
        unsafe { SetCapture(self.hwnd) };
        if let Some((index, (x, y))) = found
            && let Some(Control::Canvas { scale, press: Some(function), .. }) = self.control(index)
        {
            let (function, scale) = (*function, *scale);
            self.happened(function, [x, y].map(|length| Value::Number((length / scale) as f64)));
        }
        self.draw();
        if touch::is_touch()
            && let Some(Control::Input(_)) = self.focused()
            && let Some(keyboard) = &self.keyboard
        {
            keyboard.show();
            self.rise(); // if it was already there, for another one
        }
    }

    pub fn mouse_up(&mut self, at: (i32, i32)) {
        let _ = unsafe { ReleaseCapture() };
        if self.dragged.take().is_some() {
            return;
        }
        let pressed = self.usage.pressed.take();
        let is_same = pressed.is_some() && self.control_at(at).map(|(index, _)| index) == pressed;
        if is_same && let Some(Control::Button(action)) = pressed.and_then(|index| self.control(index)) {
            self.act(action.clone());
        }
        self.draw();
    }

    /// Tells the script to call one of its functions.
    fn happened(&mut self, function: f64, values: impl IntoIterator<Item = Value>) {
        if self.events.len() < MOST_EVENTS {
            self.events.push(Value::List(std::iter::once(Value::Number(function)).chain(values).collect()));
            self.update();
        }
    }

    /// Only after a click or a key, never because the script wants it.
    fn act(&mut self, action: Action) {
        match action {
            Action::Script(function) => self.happened(function, []),
            Action::Open(need, address) => match script::destination(&self.needs, &need, address.as_deref()) {
                Ok(address) => act::open(address, false),
                Err(error) => self.data_error = Some(error),
            },
            Action::Copy(need, text) => {
                if self.needs.get(&need).get("type").text() == "copy" && text.len() <= LONGEST_COPY {
                    act::copy(self.hwnd, &text);
                } else {
                    self.data_error = Some("The widget wanted to copy something that it can’t.".into());
                }
            }
            Action::Set(name, value) => {
                if let Some(saved) = &mut self.saved {
                    let before = saved.fills();
                    self.settings_error = saved.set(&name, value).err();
                    self.settings_changed(before);
                }
            }
            Action::Done => self.finish_settings(),
            Action::Allow => self.allow(),
            Action::More => self.ask_from += self.ask_count,
            Action::Refuse => {
                // Not right away, because this is still being used.
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
        }
    }

    /// Whether it was for something here.
    pub fn key(&mut self, key: VIRTUAL_KEY) -> bool {
        let focused = self.focused();
        match (key, &focused) {
            (VK_ESCAPE, _) if self.in_settings && self.saved.as_ref().is_some_and(|saved| !saved.is_incomplete()) => {
                self.close_settings();
            }
            (VK_TAB, _) => {
                let count = self.placed.iter().filter(|placed| placed.control.is_some()).count();
                if count > 0 {
                    let next = match self.usage.focus {
                        None if is_down(VK_SHIFT) => count - 1,
                        None => 0,
                        Some(focus) if is_down(VK_SHIFT) => (focus + count - 1) % count,
                        Some(focus) => (focus + 1) % count,
                    };
                    (self.usage.focus, self.usage.shows_focus) = (Some(next), true);
                    self.reveal(next);
                }
            }
            (VK_RETURN | VK_SPACE, Some(Control::Button(action))) => self.act(action.clone()),
            (_, Some(Control::Input(input))) => return self.edit(key, input) || self.scroll_with(key),
            _ => {
                let canvas = focused.or_else(|| self.only_canvas());
                let (Some(Control::Canvas { key: Some(function), .. }), Some(name)) = (canvas, key_name(key)) else {
                    return self.scroll_with(key);
                };
                self.happened(function, [Value::Text(name)]);
                return true;
            }
        }
        self.draw();
        true
    }

    /// So that a game doesn't need a click first.
    fn only_canvas(&self) -> Option<Control> {
        let mut all = self.placed.iter().filter_map(|placed| placed.control.as_ref());
        all.find(|control| matches!(control, Control::Canvas { key: Some(_), .. })).cloned()
    }

    fn edit(&mut self, key: VIRTUAL_KEY, input: &Input) -> bool {
        let hwnd = self.hwnd;
        let Some(field) = self.usage.fields.get_mut(&input.name) else { return false };
        let control = is_down(VK_CONTROL);
        let before = field.text.clone();
        match key {
            VK_LEFT => field.left(),
            VK_RIGHT => field.right(),
            VK_HOME => field.home(),
            VK_END => field.end(),
            VK_BACK if control => field.delete_word(),
            VK_BACK => field.backspace(),
            VK_DELETE => field.delete(),
            VK_V if control => {
                if let Some(text) = act::pasted(hwnd) {
                    insert(field, input, text.trim());
                }
            }
            VK_RETURN => {
                let text = field.text.clone();
                if let Some(function) = input.enter {
                    self.happened(function, [Value::Text(text)]);
                } else if self.in_settings {
                    self.finish_settings();
                }
                self.draw();
                return true;
            }
            _ => return false,
        }
        self.edited(input, &before);
        true
    }

    pub fn typed(&mut self, unit: u16) {
        // Two of these can be one character.
        if (0xD800..0xDC00).contains(&unit) {
            self.half = Some(unit);
            return;
        }
        let units: Vec<u16> = self.half.take().into_iter().chain([unit]).collect();
        let text = String::from_utf16_lossy(&units);
        if text.chars().any(char::is_control) {
            return;
        }
        let Some(Control::Input(input)) = self.focused() else { return };
        let Some(field) = self.usage.fields.get_mut(&input.name) else { return };
        let before = field.text.clone();
        insert(field, &input, &text);
        self.edited(&input, &before);
    }

    fn edited(&mut self, input: &Input, before: &str) {
        let text = self.usage.fields.get(&input.name).map(|field| field.text.clone()).unwrap_or_default();
        if let Some(function) = input.change
            && text != before
        {
            self.happened(function, [Value::Text(text)]);
        }
        self.draw();
    }

    /// Gives new inputs their value, and forgets those that are gone.
    fn fill_inputs(&mut self) {
        let mut names = Vec::new();
        for placed in &self.placed {
            let Some(Control::Input(input)) = &placed.control else { continue };
            names.push(&input.name);
            if self.given.get(&input.name) != Some(&input.value) {
                let mut field = Field::default();
                insert(&mut field, input, &input.value);
                self.usage.fields.insert(input.name.clone(), field);
                self.given.insert(input.name.clone(), input.value.clone());
            }
        }
        self.given.retain(|name, _| names.contains(&name));
        self.usage.fields.retain(|name, _| names.contains(&name));
    }

    // ------------------------------------------------------------ what's remembered

    /// What the script wants to keep.
    pub fn store(&mut self, values: &Value) -> Result<(), String> {
        let (Value::Object(values), Some(saved)) = (values, &mut self.saved) else { return Ok(()) };
        for (name, value) in values {
            saved.store(name, value)?;
            store(&mut self.data, name, saved.value(name));
            self.is_unsaved = true;
        }
        Ok(())
    }

    /// Only if there's something new, so that nothing comes back that was removed.
    pub fn save(&mut self) {
        if std::mem::take(&mut self.is_unsaved)
            && let Some(saved) = &self.saved
        {
            let _ = saved.save();
        }
    }

    pub fn has_settings(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| saved.settings().next().is_some())
    }

    pub fn open_settings(&mut self) {
        self.show_settings(true);
        self.draw();
    }

    fn close_settings(&mut self) {
        self.show_settings(false);
        self.draw();
    }

    /// Nothing that was typed goes from our settings to the inputs of the script, or back.
    pub fn show_settings(&mut self, show: bool) {
        (self.in_settings, self.settings_error) = (show, None);
        (self.usage.focus, self.usage.pressed, self.half) = (None, None, None);
        self.usage.fields.clear();
        self.given.clear();
        self.placed.clear();
    }

    /// Gives them to the script, and to the web requests that they're in.
    fn settings_changed(&mut self, before: Vec<(String, Option<String>)>) {
        let Some(saved) = &self.saved else { return };
        let after = saved.fills();
        let changed: Vec<String> = after.into_iter().filter(|one| !before.contains(one)).map(|(name, _)| name).collect();
        if let Err(error) = saved.save() {
            self.settings_error = Some(error);
        }
        for (name, value) in saved.for_script() {
            if self.data.iter().any(|(other, old)| *other == name && *old != value) {
                self.changes.push(name.clone());
                store(&mut self.data, &name, value);
            }
        }
        for source in &mut self.sources {
            if source.settings_changed(&changed) {
                self.changes.push(source.name.clone());
                store(&mut self.data, &source.name, script::loading());
            }
        }
        self.refresh_sources();
        self.update();
    }

    fn finish_settings(&mut self) {
        let Some(saved) = &mut self.saved else { return };
        let settings: Vec<(String, String)> =
            saved.settings().map(|(name, need)| (name.clone(), need.get("type").text().to_string())).collect();
        let mut all = Vec::new();
        for (name, kind) in settings {
            let Some(field) = self.usage.fields.get(&format!("{SETTING}{name}")) else { continue };
            let text = field.text.trim();
            let value = match kind.as_str() {
                "setting.secret" if text.is_empty() => continue, // it stays as it was
                // A comma is how much of the world writes it.
                "setting.number" => text.replace(',', ".").parse().map_or(Value::Null, Value::Number),
                _ => Value::Text(text.into()),
            };
            all.push((name, value));
        }
        let before = saved.fills();
        if let Err(error) = saved.set_all(all) {
            self.settings_error = Some(error);
            return;
        }
        self.settings_error = None;
        self.settings_changed(before);
        if self.settings_error.is_none() {
            self.close_settings();
        }
    }

    fn allow(&mut self) {
        let (Some(origin), true) = (&self.origin, self.is_asking) else { return };
        let agreed = Remembered::change(|now| now.agree(origin, self.card.get("needs")));
        match agreed {
            Ok(()) => self.changed = None, // so that it's read again, and starts
            Err(error) => self.file_error = Some(error),
        }
        self.tick();
    }

    /// Who made a widget and what it can do, before it runs.
    pub fn ask_view(&self) -> Vec<Element> {
        let Some(origin) = &self.origin else { return Vec::new() };
        let is_reviewed = origin.level == Level::Catalog;
        let text = |text: String, size: f32, bold: bool, subtle: bool, color: Color| {
            Kind::Text(Text { text, size, bold, subtle, color, align: Align::Left, wrap: true })
        };
        let line = |line: &str| text(line.into(), 13.0, false, false, Color::Default);
        let element = |spacing: f32, kind: Kind| Element { spacing, kind };
        let title = self.card.get("title").text();
        let mut all = Vec::new();
        if !is_reviewed {
            let warning = "Nobody at Driftglass has reviewed this widget";
            all.push(element(0.0, text(warning.into(), 13.0, true, false, Color::Attention)));
        }
        // In quotes, because they chose it.
        let who = format!("“{title}”, by {} on GitHub", origin.publisher);
        all.push(element(8.0, text(who, 13.0, is_reviewed, false, Color::Default)));
        let needs = self.card.get("needs");
        let remembered = Remembered::load().unwrap_or_default();
        let lines = trust::describe(needs, remembered.before(origin));
        if lines.is_empty() {
            all.push(element(8.0, line(trust::NOTHING)));
        }
        // A few at a time, and it can only be agreed to at the end.
        let is_last = self.ask_from + self.ask_count >= lines.len();
        for line in lines.into_iter().skip(self.ask_from).take(self.ask_count) {
            let what = format!("• {}{}", line.what, if line.is_new { " (new)" } else { "" });
            all.push(element(8.0, text(what, 13.0, line.is_new, false, Color::Default)));
            if !line.detail.is_empty() {
                all.push(element(1.0, text(format!("   {}", line.detail), 11.5, false, true, Color::Default)));
            }
        }
        if trust::can_leak(needs) {
            all.push(element(10.0, line(trust::LEAK)));
        }
        let button = |label: &str, does: Action, primary: bool| Kind::Button { text: label.into(), does, primary, wide: true };
        let yes = if is_reviewed { "Turn on" } else { "Turn on anyway" };
        if is_last {
            all.push(element(14.0, button(yes, Action::Allow, is_reviewed)));
        } else {
            all.push(element(14.0, button("See what else it can do", Action::More, is_reviewed)));
        }
        all.push(element(6.0, button("Not now", Action::Refuse, !is_reviewed)));
        all
    }

    pub fn settings_view(&self) -> Vec<Element> {
        let Some(saved) = &self.saved else { return Vec::new() };
        let text = |text: &str, bold: bool| {
            let (size, subtle) = if bold { (13.0, false) } else { (11.5, true) };
            let (color, align) = (Color::Default, Align::Left);
            Kind::Text(Text { text: text.into(), size, bold, subtle, color, align, wrap: true })
        };
        let element = |spacing: f32, kind: Kind| Element { spacing, kind };
        let mut all = vec![element(0.0, text("Settings", true))];
        for (name, need) in saved.settings() {
            let value = saved.value(name);
            let kind = need.get("type").text();
            all.push(element(10.0, text(need.get("title").text(), false)));
            let choices: Vec<(String, Value)> = match kind {
                "setting.toggle" => vec![("On".into(), Value::Bool(true)), ("Off".into(), Value::Bool(false))],
                "setting.choice" => need.get("options").list().iter().map(|one| (one.show(), one.clone())).collect(),
                _ => {
                    let is_secret = kind == "setting.secret";
                    let hint = if is_secret && value == Value::Bool(true) { "Saved. Type to replace it." } else { "" };
                    let shown = if is_secret { String::new() } else { value.show() };
                    let (name, hint) = (format!("{SETTING}{name}"), hint.to_string());
                    let input = Input { name, value: shown, hint, is_secret, ..Default::default() };
                    all.push(element(4.0, Kind::Input(input)));
                    continue;
                }
            };
            for (index, (text, choice)) in choices.into_iter().enumerate() {
                let (primary, does) = (choice == value, Action::Set(name.clone(), choice));
                all.push(element(if index == 0 { 4.0 } else { 3.0 }, Kind::Button { text, does, primary, wide: true }));
            }
        }
        all.push(element(14.0, Kind::Button { text: "Done".into(), does: Action::Done, primary: false, wide: true }));
        all
    }
}

fn insert(field: &mut Field, input: &Input, text: &str) {
    if input.is_secret { field.insert_within(text, LONGEST_SECRET) } else { field.insert(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_is_only_for_what_was_there() {
        let button = |does: Action| Control::Button(does);
        let open = |address: &str| button(Action::Open("site".into(), Some(address.into())));
        let input = |name: &str| Control::Input(Input { name: name.into(), ..Default::default() });
        // Every view gives functions another number.
        assert!(is_same(&button(Action::Script(1.0)), &button(Action::Script(2.0))));
        assert!(is_same(&open("https://a.com/"), &open("https://a.com/")));
        assert!(is_same(&input("a"), &input("a")));
        for (pressed, now) in [
            (button(Action::Script(1.0)), open("https://a.com/")),
            (open("https://a.com/"), open("https://b.com/")),
            (button(Action::Script(1.0)), button(Action::Copy("copy".into(), "x".into()))),
            (button(Action::Done), button(Action::Script(1.0))),
            (input("a"), input("b")),
        ] {
            assert!(!is_same(&pressed, &now), "{pressed:?} {now:?}");
        }
    }
}
