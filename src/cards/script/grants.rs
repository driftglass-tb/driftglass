//! What a widget can do with its needs, in words, and whether that's more than before.

use super::super::value::Value;
use super::web::{Address, Request};

/// On one page. With everything around it, that fits on a small screen.
const LONGEST_DETAIL: usize = 200;

/// Something that people have to agree to.
struct Grant<'a> {
    kind: &'a str,
    /// The address or path, with everything that decides what's asked for.
    target: String,
    /// More of them are more of someone's files.
    days: f64,
    shape: &'a Value,
}

fn grants(needs: &Value) -> Vec<Grant<'_>> {
    let Value::Object(all) = needs else { return Vec::new() };
    let mut grants = Vec::new();
    for (_, need) in all {
        let (kind, shape) = (need.get("type").text(), need.get("shape"));
        let target = match kind {
            "http.get" | "http.image" => format!("{} {}", need.get("address").text(), need.get("headers").json()),
            "files.json" | "files.newest" => need.get("path").text().into(),
            "link" => need.get("address").text().into(),
            "links" => need.get("site").text().into(),
            "system.cpu" | "system.memory" | "system.disks" | "copy" => String::new(),
            // Shown as settings, or only about the widget itself.
            _ => continue,
        };
        if kind == "http.get" {
            images(shape, &mut |address| {
                grants.push(Grant { kind: "image", target: address.into(), days: 1.0, shape: &Value::Null });
            });
        }
        let days = need.get("days").number().unwrap_or(1.0).floor();
        for hole in Request::read(need).map(|request| request.holes()).unwrap_or_default() {
            if needs.get(&hole).get("type").text() == "setting.secret" {
                let target = format!("{target} {hole}");
                grants.push(Grant { kind: "secret", target, days: 1.0, shape: &Value::Null });
            }
        }
        grants.push(Grant { kind, target, days, shape });
    }
    grants
}

/// Where the images are that a shape has the addresses of.
fn images<'a>(shape: &'a Value, found: &mut impl FnMut(&'a str)) {
    let Value::Object(parts) = shape else { return };
    for (kind, inside) in parts {
        match (kind.as_str(), inside) {
            ("image", Value::Text(address)) => found(address),
            ("literal", _) => {}
            ("object", Value::Object(fields)) => fields.iter().for_each(|(_, shape)| images(shape, found)),
            ("either", Value::List(two)) => two.iter().for_each(|shape| images(shape, found)),
            (_, inside) => images(inside, found),
        }
    }
}

impl Grant<'_> {
    fn is_covered(&self, old: &[Grant]) -> bool {
        old.iter().any(|old| {
            let is_same = old.kind == self.kind && old.target == self.target;
            is_same && self.days <= old.days && shape_covers(old.shape, self.shape)
        })
    }
}

/// Whether it only takes some records, by what's in them.
fn chooses(shape: &Value) -> bool {
    let Value::Object(parts) = shape else { return false };
    parts.iter().any(|(kind, inside)| match (kind.as_str(), inside) {
        ("literal" | "either", _) => true,
        ("object", Value::Object(fields)) => fields.iter().any(|(_, shape)| chooses(shape)),
        (_, inside) => chooses(inside),
    })
}

/// Whether everything that fits `new` was already given by `old`.
fn shape_covers(old: &Value, new: &Value) -> bool {
    let part = |shape: &'_ Value, kind: &str| match shape {
        Value::Object(parts) if parts.len() == 1 && parts[0].0 == kind => Some(parts[0].1.clone()),
        _ => None,
    };
    if old == new {
        return true;
    }
    if let Some(two) = part(new, "either") {
        return two.list().iter().all(|new| shape_covers(old, new));
    }
    // Which of the two someone's data matched first can't be told from here.
    if part(old, "either").is_some() {
        return false;
    }
    // Knowing that something is missing isn't something to ask about.
    if let Some(new) = part(new, "maybe") {
        // Unless it had to be there, to choose which records it's about.
        return shape_covers(old, &new) && (part(old, "maybe").is_some() || !chooses(old));
    }
    if let Some(old) = part(old, "maybe") {
        return shape_covers(&old, new);
    }
    if let (Some(old), Some(new)) = (part(old, "list"), part(new, "list")) {
        return shape_covers(&old, &new);
    }
    if let (Some(old), Some(Value::Object(new))) = (part(old, "object"), part(new, "object")) {
        let has = |name: &str| matches!(&old, Value::Object(old) if old.iter().any(|(other, _)| other == name));
        // Leaving out what chose the records gives fields of others.
        let is_left_out = |name: &str| !new.iter().any(|(other, _)| other == name);
        let Value::Object(fields) = &old else { return false };
        return new.iter().all(|(name, new)| has(name) && shape_covers(old.get(name), new))
            && !fields.iter().any(|(name, shape)| is_left_out(name) && chooses(shape));
    }
    match (old.text(), part(new, "literal")) {
        ("text", Some(Value::Text(_))) | ("number", Some(Value::Number(_))) | ("boolean", Some(Value::Bool(_))) => true,
        ("number", None) => new.text() == "percent",
        _ => false,
    }
}

/// Whether `new` asks for nothing that isn't in `old`.
pub fn covers(old: &Value, new: &Value) -> bool {
    let old = grants(old);
    grants(new).iter().all(|new| new.is_covered(&old))
}

/// The names in a shape, for people.
fn fields(shape: &Value, path: &str, all: &mut Vec<String>) {
    let mut add = |name: String| {
        if !all.contains(&name) {
            all.push(name);
        }
    };
    let Value::Object(parts) = shape else {
        return if *shape != Value::Null { add(if path.is_empty() { "all of it".into() } else { path.into() }) };
    };
    for (kind, inside) in parts {
        match (kind.as_str(), inside) {
            ("object", Value::Object(inside)) => {
                for (name, shape) in inside {
                    fields(shape, &if path.is_empty() { name.clone() } else { format!("{path}.{name}") }, all);
                }
            }
            ("either", Value::List(two)) => two.iter().for_each(|shape| fields(shape, path, all)),
            ("literal", _) => fields(&Value::Text(String::new()), path, all),
            (_, inside) => fields(inside, path, all),
        }
    }
}

/// Something that a widget can do, for people to read.
#[derive(Debug, PartialEq)]
pub struct Line {
    pub what: String,
    /// Exactly which part, and which fields of that.
    pub detail: String,
    /// It's more than what was agreed to before.
    pub is_new: bool,
}

/// Characters that take no room, or that change the order of others.
const UNSEEN: [std::ops::RangeInclusive<char>; 14] = [
    '\u{AD}'..='\u{AD}',
    '\u{34F}'..='\u{34F}',
    '\u{61C}'..='\u{61C}',
    '\u{115F}'..='\u{1160}',
    '\u{17B4}'..='\u{17B5}',
    '\u{180B}'..='\u{180F}',
    '\u{200B}'..='\u{200F}',
    '\u{2028}'..='\u{202E}',
    '\u{2060}'..='\u{206F}',
    '\u{3164}'..='\u{3164}',
    '\u{FE00}'..='\u{FE0F}',
    '\u{FEFF}'..='\u{FEFF}',
    '\u{FFA0}'..='\u{FFA0}',
    '\u{E0000}'..='\u{E0FFF}',
];

/// Without characters that could hide something, or change what's around it.
pub fn plain(text: &str) -> String {
    let is_shown = |c: char| !c.is_control() && !UNSEEN.iter().any(|unseen| unseen.contains(&c));
    text.chars().map(|c| if is_shown(c) { c } else { '\u{FFFD}' }).collect()
}

/// `before` is what was agreed to for an earlier version, if there was one.
pub fn describe(needs: &Value, before: Option<&Value>) -> Vec<Line> {
    let old = before.map(grants);
    let mut whole: Vec<(String, String, bool)> = Vec::new();
    for grant in grants(needs) {
        let target = grant.target.as_str();
        let host = || {
            let address = target.split([' ', '?', '#', '{']).next().unwrap_or_default();
            Address::read(address).map(|address| address.host).unwrap_or_default()
        };
        // What differs per file or day isn't part of the folder.
        let is_open = |part: &&str| part.contains('*') || ["{year}", "{month}", "{day}"].contains(part);
        let parts: Vec<&str> = target.split('/').collect();
        let fixed = parts.iter().position(is_open).unwrap_or(parts.len());
        let place = || {
            let rest = parts[1.min(fixed)..fixed].join("\\");
            let base = if parts[0] == "{home}" { "your user folder" } else { "the data of your apps" };
            format!("{rest} in {base}")
        };
        let what = match grant.kind {
            "http.get" => format!("Gets data from {}", host()),
            "http.image" => format!("Shows an image from {}", host()),
            "image" => format!("Shows images from {}", host()),
            "secret" => format!("Sends the key that you fill in to {}", host()),
            "files.json" => format!("Reads {}", place()),
            "files.newest" => format!("Reads files in {}", place()),
            "link" => format!("Opens {} when you click", host()),
            "links" => format!("Opens pages on {} when you click", host()),
            "copy" => "Copies text when you click".into(),
            _ => "Sees how busy your PC is".into(),
        };
        let mut names = Vec::new();
        fields(grant.shape, "", &mut names);
        let scope = match grant.kind {
            "files.newest" if parts[fixed..].iter().any(|part| part.starts_with('{')) => {
                format!("{} of the last {} days", parts[fixed..].join("\\"), grant.days)
            }
            "files.newest" => parts[fixed..].join("\\"),
            // Without the site, and without the headers.
            "http.get" | "http.image" | "image" => {
                let address = target.split(' ').next().unwrap_or_default();
                address.splitn(4, '/').nth(3).map(|path| format!("/{path}")).unwrap_or_default()
            }
            _ => String::new(),
        };
        // A name can have anything in it, also what would look like something else here.
        let what = plain(&what);
        let mut detail = [scope, names.join(", ")].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(": ");
        detail = plain(&detail);
        let is_new = old.as_ref().is_some_and(|old| !grant.is_covered(old));
        if let Some((.., was_new)) = whole.iter_mut().find(|(other, old, _)| *other == what && *old == detail) {
            *was_new |= is_new;
        } else {
            whole.push((what, detail, is_new));
        }
    }
    let mut all = Vec::new();
    for (what, detail, is_new) in whole {
        // In parts that fit on a page. Leaving some out would be a way to hide them.
        let characters: Vec<char> = detail.chars().collect();
        let mut parts: Vec<String> = characters.chunks(LONGEST_DETAIL).map(|part| part.iter().collect()).collect();
        parts.resize(parts.len().max(1), String::new());
        for (index, detail) in parts.into_iter().enumerate() {
            let what = if index == 0 { what.clone() } else { format!("{what}, and also") };
            all.push(Line { what, detail, is_new });
        }
    }
    all
}

/// Whether it could put something private in the address of a link.
pub fn can_leak(needs: &Value) -> bool {
    let all = grants(needs);
    let has = |kinds: &[&str]| all.iter().any(|grant| kinds.contains(&grant.kind));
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
        let show = |lines: Vec<Line>| -> Vec<String> {
            let mark = |is_new: bool| if is_new { " (new)" } else { "" };
            lines.iter().map(|line| format!("{}{}: {}", line.what, mark(line.is_new), line.detail)).collect()
        };
        assert_eq!(show(describe(&needs(OLD), None)), [
            "Reads files in .codex\\sessions in your user folder: {year}\\a-*.jsonl of the last 7 days: at, used.percent",
            "Sends the key that you fill in to api.example.com: ",
            "Gets data from api.example.com: /{city}?k={key}: all of it",
            "Opens pages on example.com when you click: ",
        ]);
        // Each with what changed, also if the first part is the same.
        for (from, to, line) in [
            (r#""days":7"#, r#""days":9"#, "Reads files in .codex\\sessions in your user folder (new): {year}\\a-*.jsonl of the last 9 days: at, used.percent"),
            ("a-*.jsonl", "*.jsonl", "Reads files in .codex\\sessions in your user folder (new): {year}\\*.jsonl of the last 7 days: at, used.percent"),
            ("/{city}?k", "/all/{city}?k", "Gets data from api.example.com (new): /all/{city}?k={key}: all of it"),
        ] {
            let lines = show(describe(&needs(&OLD.replace(from, to)), Some(&needs(OLD))));
            assert!(lines.contains(&line.to_string()), "{lines:?}");
        }
        assert!(describe(&needs(OLD), Some(&needs(OLD))).iter().all(|line| !line.is_new));
        let names = (0..100).map(|n| format!(r#""name{n}":"text""#)).collect::<Vec<_>>().join(",");
        let many = format!(r#"{{"a":{{"type":"files.json","path":"{{home}}/a.json","shape":{{"object":{{{names}}}}}}}}}"#);
        let lines = describe(&needs(&many), None);
        assert!(lines.len() > 2 && lines.iter().map(|line| line.detail.as_str()).collect::<String>().ends_with("name99"));
        let long = format!(r#"{{"a":{{"type":"files.json","path":"{{home}}/a.json","shape":{{"object":{{"{}":"text"}}}}}}}}"#, "x".repeat(700));
        assert_eq!(describe(&needs(&long), None).iter().map(|line| line.detail.len()).sum::<usize>(), 700);
        let odd = needs(r#"{"a":{"type":"files.json","path":"{home}/a.json","shape":{"object":{"a\n\uFEFF\u202Eb":"text"}}}}"#);
        assert_eq!(describe(&odd, None)[0].detail, "a\u{FFFD}\u{FFFD}\u{FFFD}b");
        assert!(can_leak(&needs(OLD)));
        assert!(!can_leak(&needs(r#"{"site":{"type":"links","site":"https://example.com"},"cpu":{"type":"system.cpu"}}"#)));
    }

    #[test]
    fn says_where_images_are_from() {
        let old = r#"{"all":{"type":"http.get","address":"https://a.com/all","shape":{"list":{"object":{"icon":{"image":"https://b.com/{}.png"}}}}},
            "cam":{"type":"http.image","address":"https://c.com/cam"}}"#;
        let lines: Vec<String> = describe(&needs(old), None).iter().map(|line| format!("{}: {}", line.what, line.detail)).collect();
        assert_eq!(lines, ["Shows images from b.com: /{}.png", "Gets data from a.com: /all: icon", "Shows an image from c.com: /cam"]);
        assert!(covers(&needs(old), &needs(old)));
        assert!(!covers(&needs(old), &needs(&old.replace("b.com", "d.com"))));
        assert!(!covers(&needs(&old.replace(r#"{"image":"https://b.com/{}.png"}"#, r#""text""#)), &needs(old)));
    }

    #[test]
    fn more_is_noticed_and_less_is_fine() {
        let old = needs(OLD);
        assert!(covers(&old, &old));
        for (from, to) in [
            (r#""days":7"#, r#""days":3"#),
            (r#""days":7"#, r#""days":7.5"#),
            (r#""at":"time","used""#, r#""at":"time","used""#),
            (r#"{"maybe":{"object":{"percent":"percent"}}}"#, r#"{"object":{"percent":"percent"}}"#),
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

    #[test]
    fn a_shape_that_gives_more_is_noticed() {
        let covers = |old: &str, new: &str| shape_covers(&needs(old), &needs(new));
        for (old, new) in [
            (r#""number""#, r#""percent""#),
            (r#""text""#, r#"{"literal":"a"}"#),
            (r#"{"maybe":"text"}"#, r#""text""#),
            (r#""text""#, r#"{"either":["text",{"literal":"a"}]}"#),
            (r#"{"object":{"literal":"text","b":"text"}}"#, r#"{"object":{"b":"text"}}"#),
            (r#"{"list":{"object":{"a":"text","b":"text"}}}"#, r#"{"list":{"object":{"b":"text"}}}"#),
        ] {
            assert!(covers(old, new), "{old} {new}");
        }
        for (old, new) in [
            (r#"{"literal":"a"}"#, r#""text""#),
            (r#"{"literal":"a"}"#, r#"{"literal":"b"}"#),
            (r#""percent""#, r#""number""#),
            (r#"{"object":{"a.b":"text"}}"#, r#"{"object":{"a":{"object":{"b":"text"}}}}"#),
            (r#"{"object":{"a":"text"}}"#, r#"{"object":{"a":"text","b":{"maybe":"text"}}}"#),
            (r#"{"object":{"a":"text"}}"#, r#"{"list":{"object":{"a":"text"}}}"#),
            (
                r#"{"either":[{"object":{"kind":{"literal":"a"}}},{"object":{"secret":"text"}}]}"#,
                r#"{"object":{"secret":"text"}}"#,
            ),
            (r#""text""#, r#""boolean""#),
            (r#"{"object":{"kind":{"literal":"a"},"b":"text"}}"#, r#"{"object":{"b":"text"}}"#),
            (r#"{"object":{"kind":{"either":["text","boolean"]},"b":"text"}}"#, r#"{"object":{"b":"text"}}"#),
            (r#"{"object":{"kind":{"literal":"a"}}}"#, r#"{"object":{"kind":{"maybe":{"literal":"a"}}}}"#),
        ] {
            assert!(!covers(old, new), "{old} {new}");
        }
    }
}
