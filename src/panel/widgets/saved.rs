//! What's in the panel, as it's kept in `widgets.json`. Anything in there that we don't know
//! stays as it is.

use crate::cards::value::Value;
use crate::panel::{load_json, save_json};

const FILE: &str = "widgets.json";

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Size {
    Small,
    Wide,
    Large,
}

impl Size {
    pub const ALL: [(Self, &str, &str); 3] =
        [(Self::Small, "small", "Small"), (Self::Wide, "wide", "Wide"), (Self::Large, "large", "Large")];

    pub fn read(text: &str) -> Option<Self> {
        Self::ALL.iter().find(|(_, id, _)| *id == text).map(|(size, ..)| *size)
    }
    fn id(self) -> &'static str {
        Self::ALL[self as usize].1
    }
    pub fn name(self) -> &'static str {
        Self::ALL[self as usize].2
    }
    /// In columns and rows.
    pub fn cells(self) -> (usize, usize) {
        [(1, 1), (2, 1), (2, 2)][self as usize]
    }
}

/// One in the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    pub id: String,
    /// `custom:` and the id of one of those, or a ready-made kind.
    pub kind: String,
    pub size: Size,
    pub data: Value,
}

impl Widget {
    pub fn new(kind: &str, size: Size) -> Self {
        Self { id: new_id(), kind: kind.into(), size, data: Value::Object(Vec::new()) }
    }

    pub fn number(&self, name: &str) -> f64 {
        self.data.get(name).number().unwrap_or(0.0)
    }
}

/// One that someone made with the form, or before that in HTML.
#[derive(Clone, Debug, PartialEq)]
pub struct Custom {
    pub id: String,
    pub name: String,
    pub size: Size,
    pub kind: String,
    pub config: Vec<(String, String)>,
    /// Of those from before. It's never run, but it's kept.
    pub html: Option<String>,
    /// Everything as it was, also what we don't know.
    pub json: Value,
}

impl Custom {
    pub fn get(&self, field: &str) -> &str {
        self.config.iter().find(|(name, _)| name == field).map_or("", |(_, value)| value)
    }
}

pub struct State {
    pub widgets: Vec<Widget>,
    pub custom: Vec<Custom>,
    /// Those that can't be read, and everything around them.
    odd: Vec<Value>,
    odd_custom: Vec<Value>,
    rest: Vec<(String, Value)>,
}

/// Never the same twice. A timer needs one with only letters and digits.
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("{time:x}{:x}", COUNT.fetch_add(1, Ordering::Relaxed))
}

/// Changes a field, or adds it.
pub fn set(value: &mut Value, name: &str, new: Value) {
    if !matches!(value, Value::Object(_)) {
        *value = Value::Object(Vec::new());
    }
    if let Value::Object(fields) = value {
        match fields.iter_mut().find(|(field, _)| field == name) {
            Some((_, old)) => *old = new,
            None => fields.push((name.into(), new)),
        }
    }
}

fn read_widget(value: &Value) -> Option<Widget> {
    let text = |name: &str| Some(value.get(name).text().to_string()).filter(|text| !text.is_empty());
    let size = Size::read(value.get("size").text())?;
    Some(Widget { id: text("id")?, kind: text("type")?, size, data: value.get("data").clone() })
}

fn write_widget(widget: &Widget) -> Value {
    let text = |text: &str| Value::Text(text.into());
    let (kind, size) = (text(&widget.kind), text(widget.size.id()));
    Value::object([("id", text(&widget.id)), ("type", kind), ("size", size), ("data", widget.data.clone())])
}

pub fn read_custom(value: &Value) -> Option<Custom> {
    let config = match value.get("config") {
        Value::Object(fields) => fields.iter().map(|(name, value)| (name.clone(), value.show())).collect(),
        _ => Vec::new(),
    };
    let html = matches!(value.get("html"), Value::Text(_)).then(|| value.get("html").text().to_string());
    let kind = value.get("kind").text();
    (!kind.is_empty()).then(|| Custom {
        id: value.get("id").text().into(),
        name: value.get("name").text().chars().take(60).collect(),
        size: Size::read(value.get("size").text()).unwrap_or(Size::Small),
        kind: kind.into(),
        config,
        html,
        json: value.clone(),
    })
}

pub fn write_custom(custom: &Custom) -> Value {
    let text = |text: &str| Value::Text(text.into());
    let mut json = custom.json.clone();
    for (name, value) in [("id", &*custom.id), ("name", &custom.name), ("size", custom.size.id()), ("kind", &custom.kind)] {
        set(&mut json, name, text(value));
    }
    // The code of one from before is still in there.
    if custom.html.is_none() {
        let mut config = json.get("config").clone();
        for (name, value) in &custom.config {
            // What didn't change stays as it was, also if it isn't text.
            if config.get(name).show() != *value {
                set(&mut config, name, text(value));
            }
        }
        set(&mut json, "config", config);
    }
    json
}

impl State {
    pub fn load() -> Self {
        load_json(FILE).as_ref().and_then(Self::read).unwrap_or_else(Self::first)
    }

    fn first() -> Self {
        let widgets = [
            ("weather", Size::Wide),
            ("calendar", Size::Large),
            ("todo", Size::Small),
            ("timer", Size::Small),
            ("system", Size::Wide),
            ("notes", Size::Wide),
        ];
        Self {
            widgets: widgets.map(|(kind, size)| Widget::new(kind, size)).to_vec(),
            custom: Vec::new(),
            odd: Vec::new(),
            odd_custom: Vec::new(),
            rest: vec![("version".into(), Value::Number(1.0))],
        }
    }

    pub fn read(json: &Value) -> Option<Self> {
        let (Value::List(widgets), Value::List(custom)) = (json.get("widgets"), json.get("custom")) else { return None };
        let Value::Object(fields) = json else { return None };
        let rest = fields.iter().filter(|(name, _)| !["widgets", "custom", "odd", "oddCustom"].contains(&name.as_str()));
        let odd = widgets.iter().filter(|value| read_widget(value).is_none());
        let odd_custom = custom.iter().filter(|value| read_custom(value).is_none());
        Some(Self {
            odd_custom: json.get("oddCustom").list().iter().chain(odd_custom).cloned().collect(),
            widgets: widgets.iter().filter_map(read_widget).collect(),
            custom: custom.iter().filter_map(read_custom).collect(),
            odd: json.get("odd").list().iter().chain(odd).cloned().collect(),
            rest: rest.cloned().collect(),
        })
    }

    fn write(&self) -> Value {
        let mut fields = self.rest.clone();
        fields.push(("widgets".into(), Value::List(self.widgets.iter().map(write_widget).collect())));
        fields.push(("custom".into(), Value::List(self.custom.iter().map(write_custom).collect())));
        if !self.odd.is_empty() {
            fields.push(("odd".into(), Value::List(self.odd.clone())));
        }
        if !self.odd_custom.is_empty() {
            fields.push(("oddCustom".into(), Value::List(self.odd_custom.clone())));
        }
        Value::Object(fields)
    }

    pub fn save(&self) -> Result<(), String> {
        save_json(FILE, &self.write())
    }

    pub fn custom_of(&self, widget: &Widget) -> Option<&Custom> {
        let id = widget.kind.strip_prefix("custom:")?;
        self.custom.iter().find(|custom| custom.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_saved_before() {
        // Written by the version with web pages.
        let before = r#"{"version":1,"widgets":[{"id":"a1","type":"todo","size":"small","data":{"items":[{"text":"Milk","done":true}]}},
            {"id":"b2","type":"custom:c3","size":"wide","data":{"saved":{"count":4}}},{"id":"odd","type":"x","size":"huge"}],
            "custom":[{"id":"c3","name":"Mine","size":"wide","kind":"code","html":"<b>hi</b>"},
            {"id":"d4","name":"Trip","size":"small","kind":"countdown","config":{"date":"2027-08-01","text":"Holiday","more":{"a":[1]}},"color":"red"},7]}"#;
        let state = State::read(&Value::parse(before).unwrap()).unwrap();
        assert_eq!(state.widgets.len(), 2);
        assert_eq!(state.custom_of(&state.widgets[1]).unwrap().html.as_deref(), Some("<b>hi</b>"));
        assert_eq!(state.custom[1].get("text"), "Holiday");
        let again = State::read(&Value::parse(&state.write().json()).unwrap()).unwrap();
        assert_eq!((&again.widgets, &again.custom), (&state.widgets, &state.custom));
        assert_eq!(again.odd, state.odd);
        assert_eq!((again.odd.len(), again.odd_custom.len()), (1, 1));
        assert_eq!(again.write().get("custom").list()[1].get("color").text(), "red");
        assert_eq!(again.write().get("version").number(), Some(1.0));
        let mut changed = again.custom[1].clone();
        changed.config.retain(|(name, _)| name == "text");
        changed.config[0].1.clear();
        let config = write_custom(&changed).get("config").json();
        assert_eq!(config, r#"{"date":"2027-08-01","text":"","more":{"a":[1]}}"#);
        assert!(State::read(&Value::parse("{}").unwrap()).is_none());
    }

    #[test]
    fn ids_are_for_timers_too() {
        let ids: std::collections::HashSet<String> = (0..100).map(|_| new_id()).collect();
        assert!(ids.len() == 100 && ids.iter().all(|id| id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric())));
    }
}
