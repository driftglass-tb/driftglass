//! What a widget can do with its needs, in words, and whether that's more than before.

use super::super::value::Value;
use super::web::{Address, Request};

/// Something that people have to agree to.
#[derive(Debug, PartialEq)]
struct Grant {
    kind: String,
    /// The address or path, with everything that decides what's asked for.
    target: String,
    /// The fields that it gets.
    fields: Vec<String>,
}

fn fields(shape: &Value, path: &str, all: &mut Vec<String>) {
    let Value::Object(parts) = shape else {
        all.push(if path.is_empty() { "all of it".into() } else { path.into() });
        return;
    };
    for (kind, inside) in parts {
        match (kind.as_str(), inside) {
            ("object", Value::Object(inside)) => {
                for (name, shape) in inside {
                    let path = if path.is_empty() { name.clone() } else { format!("{path}.{name}") };
                    fields(shape, &path, all);
                }
            }
            ("either", Value::List(two)) => two.iter().for_each(|shape| fields(shape, path, all)),
            ("literal", _) => all.push(path.into()),
            (_, inside) => fields(inside, path, all),
        }
    }
}

fn grants(needs: &Value) -> Vec<Grant> {
    let Value::Object(needs) = needs else { return Vec::new() };
    let mut all = Vec::new();
    for (name, need) in needs {
        let kind = need.get("type").text();
        let target = match kind {
            "http.get" => format!("{} {}", need.get("address").text(), need.get("headers").json()),
            "files.json" | "files.newest" => need.get("path").text().into(),
            "link" => need.get("address").text().into(),
            "links" => need.get("site").text().into(),
            "system.cpu" | "system.memory" | "system.disks" | "copy" => String::new(),
            // Shown as settings, or only about the widget itself.
            _ => continue,
        };
        let mut names = Vec::new();
        if *need.get("shape") != Value::Null {
            fields(need.get("shape"), "", &mut names);
        }
        // More days are more of someone's files.
        let days = need.get("days").number().unwrap_or(1.0);
        names.extend((2..=days as usize).map(|day| format!("day {day}")));
        all.push(Grant { kind: kind.into(), target: target.clone(), fields: names });
        for hole in Request::read(need).map(|request| request.holes()).unwrap_or_default() {
            if needs.iter().any(|(other, need)| *other == hole && need.get("type").text() == "setting.secret") {
                all.push(Grant { kind: "secret".into(), target: format!("{target} {hole}"), fields: Vec::new() });
            }
        }
        let _ = name;
    }
    all
}

/// Whether `new` asks for nothing that isn't in `old`.
pub fn covers(old: &Value, new: &Value) -> bool {
    let old = grants(old);
    grants(new).iter().all(|new| {
        let same = old.iter().filter(|old| old.kind == new.kind && old.target == new.target);
        let mut same = same.peekable();
        same.peek().is_some() && {
            let known: Vec<&String> = same.flat_map(|old| &old.fields).collect();
            new.fields.iter().all(|field| known.contains(&field))
        }
    })
}

/// A line for everything that it asks for, and which fields that gets.
pub fn describe(needs: &Value) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = Vec::new();
    for Grant { kind, target, fields } in grants(needs) {
        let host = |text: &str| {
            let address = text.split([' ', '?', '#', '{']).next().unwrap_or_default();
            Address::read(address).map(|address| address.host).unwrap_or_default()
        };
        let place = |path: &str| {
            // What differs per file or day isn't part of the folder.
            let fixed: Vec<&str> = path.split('/').take_while(|part| !part.contains('*') && !["{year}", "{month}", "{day}"].contains(part)).collect();
            let (base, rest) = (fixed.first().copied().unwrap_or_default(), fixed[1.min(fixed.len())..].join("\\"));
            match base {
                "{home}" => format!("{rest} in your user folder"),
                _ => format!("{rest} in the data of your apps"),
            }
        };
        let line = match kind.as_str() {
            "http.get" => format!("Gets data from {}", host(&target)),
            "secret" => format!("Sends the key that you fill in to {}", host(&target)),
            "files.json" => format!("Reads {}", place(&target)),
            "files.newest" => format!("Reads files in {}", place(&target)),
            "link" => format!("Opens {} when you click", host(&target)),
            "links" => format!("Opens pages on {} when you click", host(&target)),
            "copy" => "Copies text when you click".into(),
            _ => "Sees how busy your PC is".into(),
        };
        let mut fields: Vec<String> = fields.into_iter().filter(|field| !field.starts_with("day ")).collect();
        let mut seen = Vec::new();
        fields.retain(|field| !seen.contains(field) && { seen.push(field.clone()); true });
        let fields = fields.join(", ");
        if !all.contains(&(line.clone(), fields.clone())) {
            all.push((line, fields));
        }
    }
    all
}

/// Whether it could put something private in the address of a link.
pub fn can_leak(needs: &Value) -> bool {
    let all = grants(needs);
    let has = |kinds: &[&str]| all.iter().any(|grant| kinds.contains(&grant.kind.as_str()));
    has(&["links"]) && has(&["files.json", "files.newest", "secret"])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn needs(json: &str) -> Value {
        Value::parse(json).unwrap()
    }

    const OLD: &str = r#"{
        "now": {"type":"clock"},
        "key": {"type":"setting.secret","title":"Key"},
        "city": {"type":"setting.text","title":"City"},
        "file": {"type":"files.newest","path":"{home}/.codex/sessions/{year}/a-*.jsonl","days":7,"by":"at",
            "shape":{"object":{"at":"time","used":{"maybe":{"object":{"percent":"percent"}}}}}},
        "web": {"type":"http.get","address":"https://api.example.com/{city}?k={key}","shape":{"list":"text"}},
        "site": {"type":"links","site":"https://example.com"}
    }"#;

    #[test]
    fn says_what_people_agree_to() {
        let lines = describe(&needs(OLD));
        let lines: Vec<String> = lines.iter().map(|(line, fields)| format!("{line}: {fields}")).collect();
        assert_eq!(lines, [
            "Reads files in .codex\\sessions in your user folder: at, used.percent",
            "Gets data from api.example.com: all of it",
            "Sends the key that you fill in to api.example.com: ",
            "Opens pages on example.com when you click: ",
        ]);
        assert!(can_leak(&needs(OLD)));
        assert!(!can_leak(&needs(r#"{"site":{"type":"links","site":"https://example.com"},"cpu":{"type":"system.cpu"}}"#)));
    }

    #[test]
    fn more_is_noticed_and_less_is_fine() {
        let old = needs(OLD);
        assert!(covers(&old, &old));
        for (from, to) in [
            (r#""days":7"#, r#""days":3"#),
            (r#""at":"time","used""#, r#""at":"time","used""#),
            (r#"{"maybe":{"object":{"percent":"percent"}}}"#, r#"{"object":{"percent":"number"}}"#),
            (r#""title":"City""#, r#""title":"Town""#),
            (r#""site": {"#, r#""renamed": {"#),
            (r#","site": {"type":"links","site":"https://example.com"}"#, ""),
        ] {
            assert!(covers(&old, &needs(&OLD.replace("\n        \"site\"", "\"site\"").replace(from, to))), "{to}");
        }
        for (from, to) in [
            (r#""days":7"#, r#""days":8"#),
            ("a-*.jsonl", "*.jsonl"),
            (r#""at":"time","used""#, r#""at":"time","text":"text","used""#),
            ("https://api.example.com/{city}", "https://api.example.com/other/{city}"),
            ("https://api.example.com/", "https://evil.com/"),
            (r#""city": {"type":"setting.text""#, r#""city": {"type":"setting.secret""#),
            (r#""site":"https://example.com""#, r#""site":"https://evil.com""#),
            (r#""now": {"type":"clock"}"#, r#""now": {"type":"system.cpu"}"#),
            (r#""now": {"type":"clock"}"#, r#""now": {"type":"copy"}"#),
        ] {
            assert!(OLD.contains(from), "{from}");
            assert!(!covers(&old, &needs(&OLD.replace(from, to))), "{to}");
        }
    }
}
