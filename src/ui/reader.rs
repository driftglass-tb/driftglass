//! Tells screen readers and other tools what's in the window. AccessKit does the talking.

use super::edit::Editor;
use super::host::After;
use super::layout::Node;
use super::{Id, Kind, Role};
use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, Live, NodeId, Rect, Toggled, TreeId, TreeInfo, TreeUpdate};
use accesskit_windows::{Adapter, QueuedEvents};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};

const ROOT: NodeId = NodeId(1);

pub struct Reader(Adapter);

struct Handler<F>(F);
impl<F: FnMut(ActionRequest)> ActionHandler for Handler<F> {
    fn do_action(&mut self, request: ActionRequest) {
        self.0(request);
    }
}
struct Start(Option<TreeUpdate>);
impl ActivationHandler for Start {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.take()
    }
}

impl Reader {
    /// `act` can be called on any thread.
    pub fn new(hwnd: HWND, act: impl FnMut(ActionRequest) + Send + 'static) -> Self {
        Self(Adapter::new(hwnd, false, Handler(act)))
    }

    /// Does nothing if nobody is reading.
    pub fn update(&mut self, describe: impl FnOnce() -> TreeUpdate) -> Option<QueuedEvents> {
        self.0.update_if_active(describe)
    }

    pub fn focused(&mut self, is_focused: bool) -> Option<QueuedEvents> {
        self.0.update_window_focus_state(is_focused)
    }

    pub fn object(&mut self, wp: WPARAM, lp: LPARAM, first: TreeUpdate) -> Option<After> {
        let result = self.0.handle_wm_getobject(wp, lp, &mut Start(Some(first)))?;
        Some(Box::new(move || Some(result.into())))
    }
}

thread_local! {
    static WAITING: RefCell<Vec<QueuedEvents>> = const { RefCell::new(Vec::new()) };
}

/// Raising them can call the window again, so not while it's in use.
pub fn raise_later(events: QueuedEvents) {
    WAITING.with_borrow_mut(|waiting| waiting.push(events));
}

pub fn raise_waiting() {
    for events in WAITING.take() {
        events.raise();
    }
}

/// Everything that can be used now, with text and what it's in.
pub fn describe<M>(
    nodes: &[Node<M>],
    from: usize,
    focus: Option<Id>,
    editors: &HashMap<Id, Editor>,
    scale: f32,
    title: &str,
) -> TreeUpdate {
    let mut root = accesskit::Node::new(accesskit::Role::Window);
    root.set_label(title);
    let mut all: Vec<(NodeId, accesskit::Node)> = vec![(ROOT, root)];
    // For each node: the place in `all` of what it's in, and whether that already says its text.
    let mut places: Vec<(usize, bool)> = Vec::new();
    let mut known = HashSet::from([ROOT]);
    for (index, node) in nodes.iter().enumerate() {
        let (parent, is_said) = node.parent.map_or((0, false), |parent| places[parent]);
        let id = NodeId(node.id.0);
        // A button says its text itself, but there can be others in it.
        let is_left_out = is_said && !super::host::is_control(node);
        let made = (index >= from && node.fade > 0.0 && !is_left_out).then(|| describe_one(nodes, index, editors)).flatten();
        let Some(mut made) = made.filter(|_| known.insert(id)) else {
            places.push((parent, is_said));
            continue;
        };
        let area = node.area;
        let size = |length: f32| (length * scale) as f64;
        made.set_bounds(Rect { x0: size(area.left), y0: size(area.top), x1: size(area.right), y1: size(area.bottom) });
        if !node.is_usable {
            made.set_disabled();
        }
        let says_text = matches!(made.role(), accesskit::Role::Button | accesskit::Role::Switch | accesskit::Role::CheckBox | accesskit::Role::RadioButton);
        places.push((all.len(), says_text));
        all[parent].1.push_child(id);
        all.push((id, made));
    }
    let focus = focus.map(|id| NodeId(id.0)).filter(|id| known.contains(id)).unwrap_or(ROOT);
    TreeUpdate { nodes: all, tree: Some(TreeInfo::new(ROOT)), tree_id: TreeId::ROOT, focus }
}

/// The text of everything in it.
fn text_in<M>(nodes: &[Node<M>], index: usize) -> String {
    let inside = nodes[index + 1..].iter().take_while(|node| node.parent.is_some_and(|parent| parent >= index));
    let texts = inside.filter_map(|node| match &node.element.kind {
        Kind::Text { text, style, .. } if style.font == super::Font::Text => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join(", ")
}

/// Nothing for what's only there for its place or its looks.
fn describe_one<M>(nodes: &[Node<M>], index: usize, editors: &HashMap<Id, Editor>) -> Option<accesskit::Node> {
    let element = &nodes[index].element;
    let mut role = element.role;
    if role.is_none() && element.click.is_some() {
        role = Some(Role::Button);
    }
    let mut node = accesskit::Node::new(match (&element.kind, role) {
        (Kind::Input(input), _) if input.is_secret => accesskit::Role::PasswordInput,
        (Kind::Input(input), _) if input.lines.is_some() => accesskit::Role::MultilineTextInput,
        (Kind::Input(_), _) => accesskit::Role::TextInput,
        (Kind::Slider { .. }, _) => accesskit::Role::Slider,
        (_, Some(Role::Button | Role::Expander(_))) => accesskit::Role::Button,
        (_, Some(Role::Switch(_))) => accesskit::Role::Switch,
        (_, Some(Role::Check(_))) => accesskit::Role::CheckBox,
        (_, Some(Role::Radio(_))) => accesskit::Role::RadioButton,
        (_, Some(Role::Heading)) => accesskit::Role::Heading,
        (_, Some(Role::Group)) => accesskit::Role::Group,
        (_, Some(Role::Dialog)) => accesskit::Role::Dialog,
        (_, Some(Role::Status)) => accesskit::Role::Status,
        (Kind::Text { style, .. }, None) if style.font == super::Font::Text => accesskit::Role::Label,
        (Kind::Drawing(_), None) if element.label.is_some() => accesskit::Role::Image,
        _ => return None,
    });
    match &element.kind {
        Kind::Text { text, .. } if role.is_none() => node.set_value(text.as_str()),
        Kind::Text { text, .. } => node.set_label(text.as_str()),
        Kind::Input(input) => {
            node.set_label(element.label.as_deref().unwrap_or(&input.hint));
            let typed = editors.get(&nodes[index].id).map_or(input.value.as_str(), |editor| editor.text.as_str());
            if !input.is_secret {
                node.set_value(typed);
            }
            node.add_action(Action::SetValue);
        }
        Kind::Slider { value, least, most, .. } => {
            node.set_numeric_value(*value as f64);
            node.set_min_numeric_value(*least as f64);
            node.set_max_numeric_value(*most as f64);
            for action in [Action::SetValue, Action::Increment, Action::Decrement] {
                node.add_action(action);
            }
        }
        _ => {}
    }
    match (&element.label, role) {
        (Some(label), _) => node.set_label(label.as_str()),
        (None, Some(Role::Button | Role::Switch(_) | Role::Check(_) | Role::Radio(_) | Role::Expander(_))) => {
            node.set_label(text_in(nodes, index));
        }
        _ => {}
    }
    if let Some(tip) = element.about.as_deref().or(element.tip.as_deref()).filter(|tip| Some(*tip) != element.label.as_deref()) {
        node.set_description(tip);
    }
    match role {
        Some(Role::Switch(is_on) | Role::Check(is_on) | Role::Radio(is_on)) => {
            node.set_toggled(if is_on { Toggled::True } else { Toggled::False });
        }
        Some(Role::Expander(is_open)) => node.set_expanded(is_open),
        Some(Role::Status) => node.set_live(Live::Polite),
        Some(Role::Dialog) => node.set_modal(),
        _ => {}
    }
    if element.click.is_some() {
        node.add_action(Action::Click);
    }
    if element.click.is_some() || matches!(element.kind, Kind::Slider { .. } | Kind::Input(_)) {
        node.add_action(Action::Focus);
    }
    Some(node)
}
