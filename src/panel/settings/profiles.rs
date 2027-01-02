//! Setups that are saved under a name, and settings as a file.

use super::{Message as Outer, Options, Part, boxed, name_row, set_hotkey, setting};
use crate::cards::value::Value;
use crate::panel::{files, load_json, save_json, set_option};
use crate::ui::host::Ui;
use crate::ui::*;

const FILE: &str = "profiles.json";
const FORMAT: &str = "driftglass-settings";

#[derive(Clone)]
pub enum Message {
    Name(String),
    Save,
    Apply(String),
    Delete(String),
    /// Puts one back that was deleted.
    Restore(String, Value),
    Export,
    Exported(Option<Result<(), String>>),
    Import,
    Imported(Option<Result<String, String>>),
}

impl From<Message> for Outer {
    fn from(message: Message) -> Self {
        Outer::Profiles(message)
    }
}

pub struct Profiles {
    /// By name.
    all: Vec<(String, Value)>,
    name: String,
}

/// As in a profile and in a file.
fn capture() -> Value {
    let now = Options::load();
    Value::object([
        ("fullWidth", Value::Bool(now.is_full_width)),
        ("login", Value::Bool(now.login)),
        ("fullscreenTime", Value::Bool(now.fullscreen_time)),
        ("timerSound", Value::Bool(now.timer_sound)),
        ("startMenu", Value::Bool(now.start_menu)),
        ("touchMode", Value::Bool(now.touch_mode)),
        ("aimSpeed", Value::Number(now.aim_speed as f64)),
        ("dockSize", Value::Number(now.dock_size as f64)),
        ("glassTint", Value::Number(now.glass_tint as f64)),
        ("calendarFolded", Value::Bool(now.calendar_folded)),
        (
            "hotkey",
            Value::object([
                ("modifiers", Value::Number(now.hotkey.modifiers.0 as f64)),
                ("key", Value::Number(now.hotkey.key as f64)),
            ]),
        ),
    ])
}

#[derive(Debug, PartialEq)]
struct Changes {
    options: Vec<(&'static str, f64)>,
    /// Modifiers and key.
    hotkey: Option<(u32, u32)>,
}

const NAMES: [&str; 10] = [
    "fullWidth", "login", "fullscreenTime", "timerSound", "startMenu", "aimSpeed", "dockSize", "glassTint",
    "calendarFolded", "touchMode",
];

/// Everything is checked before anything is changed.
fn read(data: &Value) -> Result<Changes, String> {
    let Value::Object(fields) = data else { return Err("Settings file must contain an object.".into()) };
    let mut changes = Changes { options: Vec::new(), hotkey: None };
    for (name, value) in fields {
        if name == "hotkey" {
            let whole = |name: &str| value.get(name).number().filter(|number| number.fract() == 0.0 && *number >= 0.0);
            let keys = whole("modifiers").zip(whole("key")).ok_or("Invalid hotkey in settings file.")?;
            changes.hotkey = Some((keys.0 as u32, keys.1 as u32));
        } else if let Some(name) = NAMES.iter().find(|known| *known == name) {
            changes.options.push((name, match value {
                Value::Bool(is_on) => *is_on as u8 as f64,
                Value::Number(number) => *number,
                _ => return Err(format!("Invalid value for {name}.")),
            }));
        }
    }
    Ok(changes)
}

fn apply(data: &Value) -> Result<(), String> {
    let changes = read(data)?;
    for (name, value) in changes.options {
        set_option(name, value)?;
    }
    changes.hotkey.map_or(Ok(()), |(modifiers, key)| set_hotkey(modifiers, key))
}

fn from_file(text: &str) -> Result<Value, String> {
    let file = Value::parse(text).ok_or("That isn’t a settings file.")?;
    if file.get("format").text() != FORMAT || file.get("version").number() != Some(1.0) {
        return Err("This settings file format is not supported.".into());
    }
    Ok(file.get("settings").clone())
}

impl Profiles {
    pub fn load() -> Self {
        let all = match load_json(FILE) {
            Some(Value::Object(all)) => all,
            _ => Vec::new(),
        };
        Self { all, name: String::new() }
    }

    fn save(&mut self, ui: &mut Ui<Outer>) {
        self.all.sort_by_key(|(name, _)| name.to_lowercase());
        ui.check(save_json(FILE, &Value::Object(self.all.clone())));
    }

    pub fn update(&mut self, message: Message, ui: &mut Ui<Outer>) {
        match message {
            Message::Name(name) => self.name = name,
            Message::Save => {
                let name = self.name.trim().to_string();
                if name.is_empty() {
                    return ui.focus("profile");
                }
                self.all.retain(|(other, _)| *other != name);
                self.all.push((name, capture()));
                self.name.clear();
                self.save(ui);
            }
            Message::Apply(name) => {
                let Some((_, data)) = self.all.iter().find(|(other, _)| *other == name) else { return };
                if ui.check(apply(data)).is_some() {
                    ui.toast(format!("Applied {name}."));
                }
            }
            Message::Delete(name) => {
                let Some(index) = self.all.iter().position(|(other, _)| *other == name) else { return };
                let (_, data) = self.all.remove(index);
                self.save(ui);
                ui.toast_with(format!("Deleted {name}."), "Undo", Message::Restore(name, data).into());
            }
            Message::Restore(name, data) => {
                self.all.push((name, data));
                ui.hide_toast();
                self.save(ui);
            }
            Message::Export => {
                let file = Value::object([
                    ("format", Value::Text(FORMAT.into())),
                    ("version", Value::Number(1.0)),
                    ("settings", capture()),
                ]);
                let owner = ui.hwnd.0 as isize;
                ui.run(move || Message::Exported(files::save(owner, "driftglass-settings.json", &file.json())).into());
            }
            Message::Exported(done) => {
                if done.is_some_and(|done| ui.check(done).is_some()) {
                    ui.toast("Settings saved.");
                }
            }
            Message::Import => {
                let owner = ui.hwnd.0 as isize;
                ui.run(move || Message::Imported(files::open(owner)).into());
            }
            Message::Imported(None) => {}
            Message::Imported(Some(text)) => {
                let done = text.and_then(|text| from_file(&text)).and_then(|data| apply(&data));
                if ui.check(done).is_some() {
                    ui.toast("Settings imported.");
                }
            }
        }
    }

    pub fn parts(&self) -> Vec<Part> {
        let own = self.all.iter().map(|(name, _)| {
            let apply = button("Apply", Message::Apply(name.clone()).into()).label(format!("Apply {name}"));
            let delete = plain_button("Delete", Message::Delete(name.clone()).into()).color(BAD).label(format!("Delete {name}"));
            Part::Setting(boxed(vec![row([text(name).font_size(14.0).grow(), apply, delete]).at_least(32.0)]), "")
        });
        let save = name_row(
            ("Save as a profile", "Keeps the current settings under a name, to go back to"),
            ("profile", &self.name),
            "Save",
            |name| Message::Name(name).into(),
            Message::Save.into(),
        );
        let file = row([button("Export", Message::Export.into()), button("Import", Message::Import.into())]);
        let file = setting("Settings file", "To keep a copy, or to move your settings to another PC", file);
        own.chain([Part::Setting(save, ""), Part::Setting(file, "backup restore json")]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_files_of_before() {
        let file = r#"{"format":"driftglass-settings","version":1,"settings":{"fullWidth":false,"aimSpeed":2500,
            "unknown":"x","hotkey":{"modifiers":3,"key":66}}}"#;
        let changes = read(&from_file(file).unwrap()).unwrap();
        assert_eq!(changes, Changes { options: vec![("fullWidth", 0.0), ("aimSpeed", 2500.0)], hotkey: Some((3, 66)) });
        for (wrong, why) in [
            ("{", "isn’t a settings file"),
            (r#"{"format":"other","version":1}"#, "not supported"),
            (&file.replace("\"version\":1", "\"version\":2"), "not supported"),
        ] {
            assert!(from_file(wrong).unwrap_err().contains(why));
        }
        let wrong = |settings: &str| read(&Value::parse(settings).unwrap()).unwrap_err();
        assert_eq!(wrong(r#"{"login":"yes"}"#), "Invalid value for login.");
        assert_eq!(wrong(r#"{"hotkey":{"modifiers":3}}"#), "Invalid hotkey in settings file.");
        assert_eq!(wrong("[]"), "Settings file must contain an object.");
    }

    #[test]
    fn what_is_saved_can_be_read() {
        let changes = read(&capture()).unwrap();
        assert_eq!(changes.options.len(), NAMES.len());
        assert!(NAMES.iter().all(|name| crate::panel::saver(name).is_some()), "each can be set again");
        assert!(changes.hotkey.is_some());
    }
}
