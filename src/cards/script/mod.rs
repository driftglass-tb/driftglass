//! Widgets with a script, which get exactly what they say they need.
//! See docs/widget-platform.md for the plan. So far they only run in debug builds.
//!
//! A widget is a folder with a `widget.json`, which says what it needs, and a `widget.js`.
//! The script runs in a locked-down process. This one gets the data for it, and draws.

pub mod files;
pub mod sandbox;
pub mod saved;
pub mod shape;
pub mod web;
pub mod worker;

use super::value::Value;
use files::{Newest, Pattern};
use shape::Shape;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Duration;
use web::{Address, Request};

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
    Web(Request),
}

/// The fastest that something can move.
const FRAME: f64 = 1.0 / 60.0;

impl Need {
    /// Also says how often to get it.
    pub fn read(json: &Value) -> Result<(Self, Duration), String> {
        let path = |one_file| Pattern::read(json.get("path").text(), one_file);
        let shape = || Shape::read(json.get("shape"));
        let (need, fastest) = match json.get("type").text() {
            "clock" => (Self::Clock, FRAME),
            "system.cpu" => (Self::Cpu, 1.0),
            "system.memory" => (Self::Memory, 1.0),
            "system.disks" => (Self::Disks, 1.0),
            "files.json" => (Self::Json(path(true)?, shape()?), 5.0),
            "files.newest" => {
                let days = json.get("days").number().unwrap_or(1.0);
                let newest = Newest::new(path(false)?, shape()?, json.get("by").text(), days)?;
                (Self::Newest(newest.into()), 5.0)
            }
            "http.get" => (Self::Web(Request::read(json)?), 5.0),
            other => return Err(format!("This version of Driftglass doesn’t have “{other}”.")),
        };
        let every = json.get("every").number().unwrap_or(60.0).clamp(fastest, 86_400.0);
        Ok((need, Duration::from_secs_f64(every)))
    }

    /// Whether the script gets it with a `state`, because it can take a while or fail.
    pub fn can_fail(json: &Value) -> bool {
        let kind = json.get("type").text();
        kind.starts_with("files.") || kind == "http.get"
    }

    /// Whether it's data that has to be fetched, and not a setting, storage or an action.
    pub fn is_fetched(json: &Value) -> bool {
        let kind = json.get("type").text();
        !(kind.starts_with("setting.") || ["storage", "link", "links", "copy"].contains(&kind))
    }
}

/// Finds mistakes in what `Need::read` and the settings don't look at.
pub fn check(needs: &Value) -> Result<(), String> {
    let Value::Object(needs) = needs else { return Err("The widget doesn’t say what it needs.".into()) };
    for (name, need) in needs {
        match need.get("type").text() {
            "link" => drop(Address::read(need.get("address").text())?),
            "links" => {
                let site = need.get("site").text();
                // Only the site, because a path would look like a limit that isn't there.
                if Address::read(site)?.text().matches('/').count() > 2 || site.contains(['?', '#']) {
                    return Err(format!("“{name}” has to be a site, such as https://example.com"));
                }
            }
            "http.get" => {
                let setting = |hole: &String| {
                    needs.iter().any(|(other, need)| other == hole && need.get("type").text().starts_with("setting."))
                };
                if let Some(hole) = Request::read(need)?.holes().iter().find(|hole| !setting(hole)) {
                    return Err(format!("“{name}” is filled in with “{hole}”, which isn’t a setting."));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Where a click on a button leads. An error if the widget didn't say that it needs that.
pub fn destination(needs: &Value, name: &str, address: Option<&str>) -> Result<String, String> {
    let need = needs.get(name);
    match (need.get("type").text(), address) {
        ("link", None) => Ok(need.get("address").text().into()),
        ("links", Some(address)) if web::is_on(&Address::read(need.get("site").text())?, address) => Ok(address.into()),
        _ => Err("The widget wanted to open something that it didn’t ask for.".into()),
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
    use std::path::PathBuf;

    const WIDGETS: [&str; 4] = ["usage", "clock", "weather", "snake"];
    fn folder(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("widgets").join(name)
    }
    fn usage() -> Package {
        Package::read(&folder("usage")).unwrap()
    }
    fn request(data: &str, events: &str) -> String {
        format!(r#"{{"data":{data},"events":{events}}}"#)
    }

    /// Until there's a compiler that takes them from the script. `UPDATE_WIDGETS=1` writes them.
    #[test]
    fn the_widgets_say_what_they_need() {
        for name in WIDGETS {
            let Package { mut manifest, script } = Package::read(&folder(name)).unwrap();
            let script = script.replace("export default widget(", "const it = widget(")
                + "export default { view: () => ({ type: 'needs', needs: it.needs }) };";
            let answer = worker::tests::answers(&script, &[&request("{}", "[]")]).unwrap().remove(0);
            let needs = answer.get("view").list()[0].get("needs");
            if std::env::var_os("UPDATE_WIDGETS").is_some()
                && let Value::Object(fields) = &mut manifest
            {
                fields.retain(|(name, _)| name != "needs");
                fields.push(("needs".into(), needs.clone()));
                std::fs::write(folder(name).join(MANIFEST), manifest.json()).unwrap();
            }
            assert_eq!(needs, manifest.get("needs"), "{name}");
            assert!(sources::read_needs(needs).is_ok(), "{name}");
            assert!(saved::Saved::load("test", needs).is_ok(), "{name}");
        }
    }

    #[test]
    fn clicks_and_keys_reach_the_script() {
        let script = std::fs::read_to_string(folder("snake").join(SCRIPT)).unwrap();
        // Up into the wall, and then the click on the button in that view.
        let mut requests = vec![request(r#"{"now":1000,"best":0}"#, "[]")];
        // The first view gives 1 to the function for keys.
        requests.push(request("{}", r#"[[1,"up"]]"#));
        requests.extend((0..12).map(|n| request(&format!(r#"{{"now":{}}}"#, 2000 + n * 200), "[]")));
        let requests: Vec<&str> = requests.iter().map(String::as_str).collect();
        let answers = worker::tests::answers(&script, &requests).unwrap();
        let last = answers.last().unwrap();
        assert!(last.json().contains("Game over"), "{}", last.json());
        assert!(answers.iter().all(|answer| card::from_view(answer).is_ok()));
        let again = last.get("view").list()[2].get("does").number().unwrap();
        let more = request("{}", &format!("[[{again}]]"));
        let requests: Vec<&str> = requests.iter().copied().chain([more.as_str()]).collect();
        let answers = worker::tests::answers(&script, &requests).unwrap();
        assert!(!answers.last().unwrap().json().contains("Game over"));
    }

    #[test]
    fn a_widget_gets_nothing_for_a_secret() {
        let script = "import { button, copy, link, links, setting, storage, number, text, widget } from 'driftglass';
            export default widget({
                needs: { key: setting.secret('Key'), city: setting.text('City'), site: links('https://example.com'),
                    page: link('https://example.com/a'), copy: copy(), best: storage(number, 0) },
                view: (all) => {
                    all.best.set(5);
                    return [text(Object.keys(all)), text(all.key), button('a', all.page), button('b', all.site('https://example.com/b')),
                        button('c', all.copy('text')), text(all.best.value)];
                },
            });";
        let answer = worker::tests::answers(script, &[&request(r#"{"city":"Delft","best":1}"#, "[]")]).unwrap().remove(0);
        let view = answer.get("view").list();
        assert_eq!(view[0].get("text").text(), "city,site,page,copy,best");
        assert_eq!(view[1].get("text").text(), "undefined");
        assert_eq!((view[5].get("text").text(), answer.get("saved").json().as_str()), ("5", r#"{"best":5}"#));
        let Ok(elements) = card::from_view(&answer) else { panic!("{}", answer.json()) };
        let does = |index: usize| match &elements[index].kind {
            card::Kind::Button { does, .. } => does.clone(),
            _ => panic!("not a button"),
        };
        assert_eq!(does(2), card::Action::Open("page".into(), None));
        assert_eq!(does(3), card::Action::Open("site".into(), Some("https://example.com/b".into())));
        assert_eq!(does(4), card::Action::Copy("copy".into(), "text".into()));
    }

    #[test]
    fn links_only_lead_where_they_may() {
        let needs = r#"{"page":{"type":"link","address":"https://example.com/a"},"site":{"type":"links","site":"https://example.com"},"copy":{"type":"copy"}}"#;
        let needs = Value::parse(needs).unwrap();
        assert!(check(&needs).is_ok());
        assert_eq!(destination(&needs, "page", None).as_deref(), Ok("https://example.com/a"));
        assert_eq!(destination(&needs, "site", Some("https://example.com/b?c")).as_deref(), Ok("https://example.com/b?c"));
        for (name, address) in [
            ("page", Some("https://example.com/b")),
            ("site", None),
            ("site", Some("https://evil.com/")),
            ("site", Some("file:///C:/a.exe")),
            ("copy", None),
            ("other", None),
        ] {
            assert!(destination(&needs, name, address).is_err(), "{name} {address:?}");
        }
        for wrong in [
            r#"{"a":{"type":"links","site":"https://example.com/a"}}"#,
            r#"{"a":{"type":"link","address":"http://example.com"}}"#,
            r#"{"a":{"type":"http.get","address":"https://example.com/{b}","shape":"text"},"b":{"type":"storage"}}"#,
        ] {
            assert!(check(&Value::parse(wrong).unwrap()).is_err(), "{wrong}");
        }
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
            let request = request(&format!(r#"{{"now":1000,{data}}}"#), "[]");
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
