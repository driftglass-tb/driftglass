//! A small toolkit for our own windows: what's in one is described as a tree of elements,
//! which is made again after everything that happens. An element says which message its app
//! gets when it's used.
//!
//! `layout` gives everything a place, `paint` draws it, `host` is the window with its input,
//! and `reader` tells screen readers about it. Lengths are in DIPs.

pub mod edit;
pub mod host;
pub mod layout;
pub mod paint;
mod reader;

use crate::accent::Accent;
use crate::canvas::{self, grey};
use std::cell::Cell;
use std::hash::{DefaultHasher, Hash, Hasher};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

pub type Color = D2D1_COLOR_F;
pub type Area = D2D_RECT_F;

// ---------------------------------------------------------------- colours

#[derive(Clone, Copy)]
pub struct Theme {
    pub accent: Color,
    pub on_accent: Color,
    /// Behind everything.
    pub back: Color,
    /// Of a part that's set apart.
    pub card: Color,
    pub line: Color,
    pub dim: Color,
}

pub const TEXT: Color = canvas::TEXT;
pub const BAD: Color = rgb(0xFF, 0x73, 0x59);
pub const SOFT: Color = grey(1.0, 0.08);
const NONE: Color = grey(0.0, 0.0);

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    D2D1_COLOR_F { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
}

pub fn with_alpha(color: Color, a: f32) -> Color {
    Color { a, ..color }
}

/// Some of the way to white.
fn lighter(color: Color, by: f32) -> Color {
    let part = |value: f32| value + (1.0 - value) * by;
    Color { r: part(color.r), g: part(color.g), b: part(color.b), a: color.a }
}

impl Theme {
    pub fn load(tint: Option<u32>) -> Self {
        let accent = Accent::load();
        let (accent, on_accent) = (accent.color(), accent.text_color());
        match tint {
            Some(tint) => Self {
                accent,
                on_accent,
                back: canvas::glass_tint(tint),
                // Darker, for reading.
                card: grey(0.0, 0.24),
                line: grey(1.0, 0.16),
                dim: grey(1.0, 0.77),
            },
            None => Self {
                accent,
                on_accent,
                back: rgb(0x1C, 0x1C, 0x1C),
                card: rgb(0x29, 0x29, 0x29),
                line: grey(1.0, 0.12),
                dim: grey(1.0, 0.65),
            },
        }
    }
}

thread_local! {
    static THEME: Cell<Theme> = Cell::new(Theme::load(None));
}

pub fn theme() -> Theme {
    THEME.get()
}

pub fn set_theme(theme: Theme) {
    THEME.set(theme);
}

// ---------------------------------------------------------------- elements

/// Stays the same when the tree is made again.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Id(pub u64);

impl Id {
    pub fn of(key: &str) -> Self {
        Self::hash(("key", key))
    }
    fn child(self, index: usize) -> Self {
        Self::hash((self.0, index))
    }
    fn hash(what: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        what.hash(&mut hasher);
        Self(hasher.finish())
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Font {
    Text,
    Icons,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Align {
    Start,
    Center,
    End,
    /// As large as there's room for.
    #[default]
    Stretch,
}

/// Where the room goes that nothing needs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    Between,
    /// Also around the first and last.
    Evenly,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Style {
    /// In tenths, because it has to be compared exactly.
    pub size: u32,
    pub weight: i32,
    pub font: Font,
    pub align: Align,
    /// How many lines at most. With one, it ends in dots instead of going on.
    pub lines: u32,
    pub is_struck: bool,
}

pub struct Input<M> {
    pub value: String,
    pub hint: String,
    pub is_secret: bool,
    /// How many lines it shows, if it can have more than one.
    pub lines: Option<u32>,
    pub longest: usize,
    pub digits_only: bool,
    /// Without a background.
    pub is_plain: bool,
    pub style: Style,
    pub change: Box<dyn Fn(String) -> M>,
    pub enter: Option<M>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// The mouse went far enough to not be a click.
    Start,
    Move,
    End,
    /// With Escape, for example.
    Cancel,
}

#[derive(Clone, Copy, Debug)]
pub struct Drag {
    pub phase: Phase,
    /// In the window.
    pub at: (f32, f32),
    pub from: (f32, f32),
}

pub type Drawing = Box<dyn Fn(&paint::Painter, Area)>;

pub enum Kind<M> {
    Row(Vec<Element<M>>),
    Column(Vec<Element<M>>),
    /// So many columns of the same width.
    Grid(usize, Vec<Element<M>>),
    /// On top of each other. Those without a place get all of it.
    Stack(Vec<Element<M>>),
    Text { text: String, style: Style, color: Color },
    Slider { value: f32, least: f32, most: f32, change: Box<dyn Fn(f32) -> M>, turns: bool },
    Switch(bool),
    Check(bool),
    Input(Input<M>),
    /// By its name. It's cut to fill its place.
    Image(String),
    Drawing(Drawing),
}

/// For screen readers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    Button,
    Switch(bool),
    Check(bool),
    Radio(bool),
    /// Opens and closes something.
    Expander(bool),
    Heading,
    Group,
    Dialog,
    /// Read out when it changes.
    Status,
}

pub struct Element<M> {
    pub kind: Kind<M>,
    pub key: Option<String>,
    /// Its share of what's left.
    grow: f32,
    width: Option<f32>,
    height: Option<f32>,
    /// Of the height.
    most: f32,
    least: f32,
    /// Left, top, right and bottom.
    pad: [f32; 4],
    gap: f32,
    align: Align,
    justify: Justify,
    /// In a stack.
    at: Option<(f32, f32)>,
    back: Option<Color>,
    hover: Option<Color>,
    line: Option<Color>,
    radius: f32,
    /// Only the lower corners are round, as those of the window.
    is_foot: bool,
    fade: f32,
    scrolls: bool,
    /// Only seen while the mouse is over what it's in, or it's chosen with the keyboard.
    on_hover: bool,
    /// The other way around.
    off_hover: bool,
    group: bool,
    is_disabled: bool,
    /// Can't be chosen with the keyboard.
    is_quiet: bool,
    /// Nothing behind it can be used.
    is_modal: bool,
    /// Nothing in it can be used.
    is_inert: bool,
    role: Option<Role>,
    label: Option<String>,
    tip: Option<String>,
    about: Option<String>,
    click: Option<M>,
    escape: Option<M>,
    /// When it's no longer the one that the keyboard is for.
    done: Option<M>,
    keys: Option<Box<dyn Fn(VIRTUAL_KEY) -> Option<M>>>,
    wheel: Option<Box<dyn Fn(i32) -> M>>,
    drag: Option<Box<dyn Fn(Drag) -> M>>,
    /// A finger can push it aside, which does this.
    aside: Option<M>,
}

impl<M> Element<M> {
    fn new(kind: Kind<M>) -> Self {
        Self {
            kind,
            key: None,
            grow: 0.0,
            width: None,
            height: None,
            most: f32::MAX,
            least: 0.0,
            pad: [0.0; 4],
            gap: 0.0,
            align: Align::default(),
            justify: Justify::default(),
            at: None,
            back: None,
            hover: None,
            line: None,
            radius: 0.0,
            is_foot: false,
            fade: 1.0,
            scrolls: false,
            on_hover: false,
            off_hover: false,
            group: false,
            is_disabled: false,
            is_quiet: false,
            is_modal: false,
            is_inert: false,
            role: None,
            label: None,
            tip: None,
            about: None,
            click: None,
            escape: None,
            done: None,
            keys: None,
            wheel: None,
            drag: None,
            aside: None,
        }
    }

    fn style(&mut self) -> Option<&mut Style> {
        match &mut self.kind {
            Kind::Text { style, .. } => Some(style),
            Kind::Input(input) => Some(&mut input.style),
            _ => None,
        }
    }

    fn input(&mut self) -> Option<&mut Input<M>> {
        if let Kind::Input(input) = &mut self.kind { Some(input) } else { None }
    }

    pub fn children(&self) -> &[Element<M>] {
        match &self.kind {
            Kind::Row(all) | Kind::Column(all) | Kind::Grid(_, all) | Kind::Stack(all) => all,
            _ => &[],
        }
    }

    // Its place.

    pub fn grow(self) -> Self {
        Self { grow: 1.0, ..self }
    }
    pub fn width(self, width: f32) -> Self {
        Self { width: Some(width), ..self }
    }
    pub fn height(self, height: f32) -> Self {
        Self { height: Some(height), ..self }
    }
    pub fn size(self, side: f32) -> Self {
        self.width(side).height(side)
    }
    pub fn at_most(self, height: f32) -> Self {
        Self { most: height, ..self }
    }
    pub fn at_least(self, height: f32) -> Self {
        Self { least: height, ..self }
    }
    pub fn pad(self, x: f32, y: f32) -> Self {
        Self { pad: [x, y, x, y], ..self }
    }
    pub fn pads(self, pad: [f32; 4]) -> Self {
        Self { pad, ..self }
    }
    pub fn gap(self, gap: f32) -> Self {
        Self { gap, ..self }
    }
    pub fn align(self, align: Align) -> Self {
        Self { align, ..self }
    }
    pub fn justify(self, justify: Justify) -> Self {
        Self { justify, ..self }
    }
    pub fn at(self, x: f32, y: f32) -> Self {
        Self { at: Some((x, y)), ..self }
    }
    /// With a bar if it doesn't fit. Needs a key, to remember how far.
    pub fn scrolls(self, key: &str) -> Self {
        Self { scrolls: true, ..self.key(key) }
    }

    // Its look.

    pub fn back(self, color: Color) -> Self {
        Self { back: Some(color), ..self }
    }
    pub fn hover(self, color: Color) -> Self {
        Self { hover: Some(color), ..self }
    }
    pub fn line(self, color: Color) -> Self {
        Self { line: Some(color), ..self }
    }
    pub fn round(self, radius: f32) -> Self {
        Self { radius, ..self }
    }
    pub fn foot(self) -> Self {
        Self { is_foot: true, ..self }
    }
    pub fn fade(self, fade: f32) -> Self {
        Self { fade, ..self }
    }
    pub fn on_hover(self) -> Self {
        Self { on_hover: true, ..self }
    }
    pub fn off_hover(self) -> Self {
        Self { off_hover: true, ..self }
    }
    /// What `on_hover` is about.
    pub fn group(self) -> Self {
        Self { group: true, ..self }
    }
    pub fn color(mut self, new: Color) -> Self {
        if let Kind::Text { color, .. } = &mut self.kind {
            *color = new;
        }
        // The text of a button.
        if let Kind::Row(children) = &mut self.kind {
            for child in children {
                if let Kind::Text { color, .. } = &mut child.kind {
                    *color = new;
                }
            }
        }
        self
    }
    pub fn dim(self) -> Self {
        self.color(theme().dim)
    }
    pub fn font_size(mut self, size: f32) -> Self {
        if let Some(style) = self.style() {
            style.size = (size * 10.0) as u32;
        }
        if let Kind::Row(children) = &mut self.kind {
            for child in children {
                if let Some(style) = child.style() {
                    style.size = (size * 10.0) as u32;
                }
            }
        }
        self
    }
    pub fn weight(mut self, weight: i32) -> Self {
        if let Some(style) = self.style() {
            style.weight = weight;
        }
        self
    }
    pub fn bold(self) -> Self {
        self.weight(600)
    }
    pub fn struck(mut self) -> Self {
        if let Some(style) = self.style() {
            style.is_struck = true;
        }
        self
    }
    /// Of the text in its own place.
    pub fn text_align(mut self, align: Align) -> Self {
        if let Some(style) = self.style() {
            style.align = align;
        }
        self
    }
    pub fn lines(mut self, lines: u32) -> Self {
        if let Some(style) = self.style() {
            style.lines = lines;
        }
        self
    }

    // Its use.

    pub fn key(self, key: &str) -> Self {
        Self { key: Some(key.into()), ..self }
    }
    pub fn click(self, message: M) -> Self {
        Self { click: Some(message), ..self }
    }
    /// The last one that has this gets Escape.
    pub fn escape(self, message: M) -> Self {
        Self { escape: Some(message), ..self }
    }
    pub fn done(self, message: M) -> Self {
        Self { done: Some(message), ..self }
    }
    pub fn keys(self, keys: impl Fn(VIRTUAL_KEY) -> Option<M> + 'static) -> Self {
        Self { keys: Some(Box::new(keys)), ..self }
    }
    /// Gets 1 for up and -1 for down.
    pub fn wheel(self, turned: impl Fn(i32) -> M + 'static) -> Self {
        Self { wheel: Some(Box::new(turned)), ..self }
    }
    pub fn drag(self, dragged: impl Fn(Drag) -> M + 'static) -> Self {
        Self { drag: Some(Box::new(dragged)), ..self }
    }
    /// When a finger swipes it to a side.
    pub fn aside(self, message: M) -> Self {
        Self { aside: Some(message), ..self }
    }
    pub fn disabled(self, is_disabled: bool) -> Self {
        Self { is_disabled, ..self }
    }
    pub fn quiet(self) -> Self {
        Self { is_quiet: true, ..self }
    }
    pub fn modal(self) -> Self {
        Self { is_modal: true, ..self }
    }
    pub fn inert(self, is_inert: bool) -> Self {
        Self { is_inert, ..self }
    }
    pub fn role(self, role: Role) -> Self {
        Self { role: Some(role), ..self }
    }
    pub fn label(self, label: impl Into<String>) -> Self {
        Self { label: Some(label.into()), ..self }
    }
    /// More about it, that's already there to see.
    pub fn about(self, about: impl Into<String>) -> Self {
        Self { about: Some(about.into()), ..self }
    }
    pub fn tip(self, tip: impl Into<String>) -> Self {
        Self { tip: Some(tip.into()), ..self }
    }

    // Of an input.

    pub fn enter(mut self, message: M) -> Self {
        if let Some(input) = self.input() {
            input.enter = Some(message);
        }
        self
    }
    pub fn secret(mut self) -> Self {
        if let Some(input) = self.input() {
            input.is_secret = true;
        }
        self
    }
    pub fn many_lines(mut self, lines: u32) -> Self {
        if let Some(input) = self.input() {
            (input.lines, input.longest) = (Some(lines), 100_000);
        }
        self
    }
    pub fn longest(mut self, longest: usize) -> Self {
        if let Some(input) = self.input() {
            input.longest = longest;
        }
        self
    }
    pub fn digits(mut self) -> Self {
        if let Some(input) = self.input() {
            input.digits_only = true;
        }
        self
    }
    pub fn plain_input(mut self) -> Self {
        if let Some(input) = self.input() {
            input.is_plain = true;
        }
        self
    }
}

/// Leaves out what's `None`, so that something can be there or not.
pub fn some<M>(children: impl IntoIterator<Item = Option<Element<M>>>) -> Vec<Element<M>> {
    children.into_iter().flatten().collect()
}

pub fn row<M>(children: impl Into<Vec<Element<M>>>) -> Element<M> {
    Element::new(Kind::Row(children.into())).gap(8.0).align(Align::Center)
}

pub fn column<M>(children: impl Into<Vec<Element<M>>>) -> Element<M> {
    Element::new(Kind::Column(children.into())).gap(8.0)
}

pub fn grid<M>(columns: usize, children: impl Into<Vec<Element<M>>>) -> Element<M> {
    Element::new(Kind::Grid(columns, children.into())).gap(8.0)
}

pub fn stack<M>(children: impl Into<Vec<Element<M>>>) -> Element<M> {
    Element::new(Kind::Stack(children.into()))
}

/// Takes the room that's left.
pub fn space<M>() -> Element<M> {
    column([]).grow()
}

const PLAIN: Style =
    Style { size: 130, weight: 400, font: Font::Text, align: Align::Start, lines: 1, is_struck: false };

/// One line, which ends in dots if there's no room.
pub fn text<M>(text: impl Into<String>) -> Element<M> {
    Element::new(Kind::Text { text: text.into(), style: PLAIN, color: TEXT })
}

/// As many lines as it needs.
pub fn words<M>(content: impl Into<String>) -> Element<M> {
    text(content).lines(0)
}

pub fn note<M>(text: impl Into<String>) -> Element<M> {
    words(text).font_size(12.0).dim()
}

pub fn heading<M>(content: impl Into<String>, size: f32) -> Element<M> {
    text(content).font_size(size).bold().role(Role::Heading)
}

/// From Segoe Fluent Icons.
pub fn icon<M>(icon: char, size: f32) -> Element<M> {
    let mut element = text(icon.to_string()).font_size(size);
    if let Some(style) = element.style() {
        (style.font, style.align) = (Font::Icons, Align::Center);
    }
    element
}

fn button_around<M>(children: Vec<Element<M>>, message: M) -> Element<M> {
    let button = row(children).justify(Justify::Center).round(6.0).pad(11.0, 6.0);
    button.back(SOFT).hover(grey(1.0, 0.15)).click(message).role(Role::Button)
}

pub fn button<M>(label: impl Into<String>, message: M) -> Element<M> {
    button_around(vec![text(label)], message)
}

/// The one that's most likely wanted.
pub fn main_button<M>(label: impl Into<String>, message: M) -> Element<M> {
    let theme = theme();
    let button = button_around(vec![text(label).bold()], message);
    button.back(theme.accent).hover(lighter(theme.accent, 0.25)).color(theme.on_accent)
}

/// Without a background.
pub fn plain_button<M>(label: impl Into<String>, message: M) -> Element<M> {
    button(label, message).back(NONE).hover(SOFT).pad(7.0, 5.0)
}

/// Its name is for its tip and for screen readers.
pub fn icon_button<M>(symbol: char, name: impl Into<String>, message: M) -> Element<M> {
    let name = name.into();
    let button = button_around(vec![icon(symbol, 16.0)], message).back(NONE).hover(SOFT);
    button.pad(0.0, 0.0).size(32.0).label(name.clone()).tip(name)
}

/// All of it can be clicked.
pub fn switch<M>(is_on: bool) -> Element<M> {
    Element::new(Kind::Switch(is_on))
}

pub fn check<M>(is_on: bool) -> Element<M> {
    Element::new(Kind::Check(is_on))
}

/// A box to tick, with what it's for.
pub fn check_row<M>(is_on: bool, label: &str, message: M) -> Element<M> {
    row([check(is_on), text(label).dim()]).click(message).role(Role::Check(is_on)).label(label)
}

pub fn slider<M>(
    (least, most): (f32, f32),
    value: f32,
    label: impl Into<String>,
    change: impl Fn(f32) -> M + 'static,
) -> Element<M> {
    let kind = Kind::Slider { value, least, most, change: Box::new(change), turns: true };
    Element::new(kind).grow().label(label)
}

impl<M> Element<M> {
    /// For a slider in something that scrolls.
    pub fn ignores_wheel(mut self) -> Self {
        if let Kind::Slider { turns, .. } = &mut self.kind {
            *turns = false;
        }
        self
    }
}

/// The hint is also its name for screen readers, unless it has a label.
pub fn input<M>(value: &str, hint: &str, change: impl Fn(String) -> M + 'static) -> Element<M> {
    Element::new(Kind::Input(Input {
        value: value.into(),
        hint: hint.into(),
        is_secret: false,
        lines: None,
        longest: 300,
        digits_only: false,
        is_plain: false,
        style: PLAIN,
        change: Box::new(change),
        enter: None,
    }))
}

pub fn image<M>(name: &str) -> Element<M> {
    Element::new(Kind::Image(name.into()))
}

pub fn drawing<M>(draw: impl Fn(&paint::Painter, Area) + 'static) -> Element<M> {
    Element::new(Kind::Drawing(Box::new(draw)))
}

pub fn card<M>(children: impl Into<Vec<Element<M>>>) -> Element<M> {
    let theme = theme();
    column(children).back(theme.card).line(theme.line).round(12.0).pad(13.0, 11.0)
}

/// In front of the rest of the window, which can't be used meanwhile.
pub fn dialog<M: Clone>(title: &str, width: f32, room: f32, close: M, children: Vec<Element<M>>) -> Element<M> {
    let head = row([
        heading(title, 15.0).grow(),
        plain_button("✕", close.clone()).label("Close").tip("Close"),
    ]);
    let all: Vec<_> = std::iter::once(head).chain(children).collect();
    let inside = column(all).gap(12.0).back(rgb(0x1F, 0x1F, 0x1F)).line(theme().line).round(12.0);
    let inside = inside.pad(20.0, 18.0).width(width).at_most(room).role(Role::Dialog).label(title);
    column([inside])
        .align(Align::Center)
        .justify(Justify::Center)
        .back(grey(0.0, 0.63))
        .round(crate::render::DOCK_RADIUS)
        .modal()
        .escape(close)
}
