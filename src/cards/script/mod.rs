//! Widgets with a script, which get exactly what they say they need.
//! See docs/widget-platform.md for the plan. So far they only run in debug builds.
//!
//! A widget is a folder with a `widget.json`, which says what it needs, and a `widget.js`.
//! The script runs in a locked-down process. This one gets the data for it, and draws.

pub mod files;
pub mod sandbox;
pub mod shape;
pub mod worker;

use super::value::Value;
use files::{Newest, Pattern};
use shape::Shape;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

pub const MANIFEST: &str = "widget.json";
pub const SCRIPT: &str = "widget.js";
const FORMAT: f64 = 1.0;
const LARGEST_MANIFEST: usize = 256 << 10;
pub const MOST_NEEDS: usize = 32;

/// Something that a widget needs.
pub enum Need {
    Clock,
    Cpu,
    Memory,
    Disks,
    Json(Pattern, Shape),
    Newest(Box<Newest>),
}

impl Need {
    /// Also says how often to get it.
    pub fn read(json: &Value) -> Result<(Self, Duration), String> {
        let path = |one_file| Pattern::read(json.get("path").text(), one_file);
        let shape = || Shape::read(json.get("shape"));
        let (need, fastest) = match json.get("type").text() {
            "clock" => (Self::Clock, 1.0),
            "system.cpu" => (Self::Cpu, 1.0),
            "system.memory" => (Self::Memory, 1.0),
            "system.disks" => (Self::Disks, 1.0),
            "files.json" => (Self::Json(path(true)?, shape()?), 5.0),
            "files.newest" => {
                let days = json.get("days").number().unwrap_or(1.0);
                let newest = Newest::new(path(false)?, shape()?, json.get("by").text(), days)?;
                (Self::Newest(newest.into()), 5.0)
            }
            other => return Err(format!("This version of Driftglass doesn’t have “{other}”.")),
        };
        let every = json.get("every").number().unwrap_or(60.0).clamp(fastest, 86_400.0);
        Ok((need, Duration::from_secs_f64(every)))
    }

    /// Whether the script gets it with a `state`, because it can take a while or fail.
    pub fn can_fail(json: &Value) -> bool {
        json.get("type").text().starts_with("files.")
    }
}

/// What the script gets for something that can fail.
pub fn state(data: Result<Value, String>) -> Value {
    let text = |text: &str| Value::Text(text.into());
    match data {
        Ok(value) => Value::object([("state", text("ready")), ("value", value)]),
        Err(error) => Value::object([("state", text("failed")), ("error", text(&error))]),
    }
}

pub fn loading() -> Value {
    Value::object([("state", Value::Text("loading".into()))])
}

pub struct Package {
    pub manifest: Value,
    pub script: String,
}

impl Package {
    pub fn read(folder: &Path) -> Result<Self, String> {
        let read = |name: &str, largest: usize| {
            let mut text = String::new();
            let read = File::open(folder.join(name));
            let read = read.and_then(|file| file.take(largest as u64 + 1).read_to_string(&mut text));
            match read {
                Ok(length) if length > largest => Err(format!("{name} is too large.")),
                Ok(_) => Ok(text),
                Err(error) => Err(format!("{name} can’t be read: {error}")),
            }
        };
        let manifest = Value::parse(&read(MANIFEST, LARGEST_MANIFEST)?).ok_or(format!("{MANIFEST} isn’t valid JSON."))?;
        if manifest.get("format").number() != Some(FORMAT) {
            return Err("This widget needs another version of Driftglass.".into());
        }
        let script = read(SCRIPT, worker::LONGEST_SCRIPT)?;
        Ok(Self { manifest, script })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::{card, sources};

    fn usage() -> Package {
        Package::read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("widgets/usage")).unwrap()
    }

    /// Until there's a compiler that takes them from the script.
    #[test]
    fn the_usage_widget_says_what_it_needs() {
        let Package { manifest, script } = usage();
        assert!(sources::read_needs(manifest.get("needs")).is_ok());
        let script = script.replace("export default widget(", "const it = widget(")
            + "export default { view: () => ({ type: 'needs', needs: it.needs }) };";
        let needs = worker::tests::answers(&script, &["{}"]).unwrap().remove(0);
        assert_eq!(needs.get("view").list()[0].get("needs"), manifest.get("needs"));
    }

    #[test]
    fn the_usage_widget_shows_every_state() {
        let limit = |used: u32, resets: u32, minutes: &str| {
            format!(r#"{{"used_percent":{used},"resets_at":{resets},"window_minutes":{minutes}}}"#)
        };
        let codex = |limits: String| {
            format!(r#""codex":{{"state":"ready","value":{{"timestamp":900,"payload":{{"rate_limits":{limits}}}}}}}"#)
        };
        let failed = r#""claude":{"state":"failed","error":"x"}"#;
        for (data, has, has_not) in [
            (r#""claude":{"state":"loading"},"codex":{"state":"loading"}"#.to_string(), "Loading…", "%"),
            (format!(r#"{failed},"codex":{{"state":"failed","error":"x"}}"#), "status line", "%"),
            // The order doesn't matter when they say how long they last.
            (
                format!("{failed},{}", codex(format!(r#"{{"primary":{},"secondary":null}}"#, limit(42, 5000, "10080")))),
                "Weekly limit",
                "5-hour limit",
            ),
            (
                format!("{failed},{}", codex(format!(r#"{{"primary":{},"secondary":null}}"#, limit(42, 5000, "null")))),
                "42%",
                "Weekly limit",
            ),
            // It has reset.
            (
                format!("{failed},{}", codex(format!(r#"{{"primary":{},"secondary":null}}"#, limit(42, 1000, "300")))),
                "No usage found",
                "42%",
            ),
        ] {
            let request = format!(r#"{{"now":1000,{data}}}"#);
            let view = worker::tests::answers(&usage().script, &[&request]).unwrap().remove(0);
            assert!(card::from_view(&view).is_ok(), "{}", view.json());
            assert!(view.json().contains(has) && !view.json().contains(has_not), "{has}: {}", view.json());
        }
    }

    #[test]
    fn unknown_needs_are_refused() {
        for need in [
            r#"{"type":"files.write","path":"{home}/a.json"}"#,
            r#"{"type":"files.json","path":"C:/a.json","shape":"text"}"#,
            r#"{"type":"files.json","path":"{home}/a.json"}"#,
            r#"{"type":"files.newest","path":"{home}/a/*.json","shape":{"object":{"at":"text"}},"by":"at"}"#,
            "null",
        ] {
            assert!(Need::read(&Value::parse(need).unwrap()).is_err(), "{need}");
        }
        assert!(sources::read_needs(&Value::Null).is_err());
    }
}
