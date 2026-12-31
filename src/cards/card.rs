//! From the JSON of an Adaptive Card, with data filled in, to what has to be drawn.

use super::drawing;
use super::expression::{Scope, fill};
use super::value::Value;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::*;
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
};
use windows::core::{PCWSTR, w};

/// So that a lot of data can't make a card that takes forever to draw.
const MOST_ITEMS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    Default,
    Accent,
    Good,
    Warning,
    Attention,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    /// As wide as what's in it.
    Auto,
    /// A share of what's left.
    Share(f32),
    /// In DIPs.
    Fixed(f32),
}

#[derive(Debug, PartialEq)]
pub struct Text {
    pub text: String,
    /// In DIPs.
    pub size: f32,
    pub bold: bool,
    pub subtle: bool,
    pub color: Color,
    pub align: Align,
    pub wrap: bool,
}

#[derive(Debug, PartialEq)]
pub enum Kind {
    Text(Text),
    Container { items: Vec<Element>, emphasis: bool },
    Columns(Vec<(Width, Vec<Element>)>),
    /// From 0 to 1.
    Progress(f32, Color),
    /// Each from 0 to 1, the newest last.
    Graph(Vec<f32>, Color),
    // The rest is only for widgets with a script.
    Button { text: String, does: Action, primary: bool, wide: bool },
    Input(Input),
    Canvas(Canvas),
    /// Its name in the package, and how wide it's shown.
    Image { name: String, width: Option<f32>, align: Align },
    /// At most this high. The name is to remember how far it was scrolled.
    Scroll { name: String, height: f32, items: Vec<Element> },
}

/// What a click does. Nothing happens without one.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Calls the function with this number in the script.
    Script(f64),
    /// Opens what this need is for. With an address if that's not in the need itself.
    Open(String, Option<String>),
    /// Copies the text, if this is a need for that.
    Copy(String, String),
    /// In our own settings of the widget.
    Set(String, Value),
    Done,
    /// The answers when we ask whether a widget may run, and the rest of the question.
    More,
    Allow,
    Refuse,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    /// To tell it from others, so that what's typed stays when there's a new view.
    pub name: String,
    pub value: String,
    pub hint: String,
    pub is_secret: bool,
    /// The functions in the script for when it changes, and for Enter.
    pub change: Option<f64>,
    pub enter: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    /// Of what the script draws on. It's shown as wide as there's room for.
    pub width: f32,
    pub height: f32,
    pub shapes: Vec<drawing::Shape>,
    pub press: Option<f64>,
    pub moves: Option<f64>,
    pub key: Option<f64>,
}

#[derive(Debug, PartialEq)]
pub struct Element {
    /// Above it, in DIPs.
    pub spacing: f32,
    pub kind: Kind,
}

/// What a card shows with this data.
pub fn build(card: &Value, root: &Value) -> Result<Vec<Element>, String> {
    if card.get("type").text() != "AdaptiveCard" {
        return Err("This isn’t an Adaptive Card.".into());
    }
    let scope = Scope { root, data: root, index: 0 };
    let body = Value::object([("body", expand(card.get("body"), scope, &mut 0)?)]);
    let elements = elements(&body, "body")?;
    // There's nothing that they could do.
    if has_controls(&elements) {
        return Err("Only widgets with a script can have buttons, inputs, images and such.".into());
    }
    Ok(elements)
}

fn has_controls(elements: &[Element]) -> bool {
    elements.iter().any(|element| match &element.kind {
        Kind::Button { .. } | Kind::Input(_) | Kind::Canvas(_) | Kind::Image { .. } | Kind::Scroll { .. } => true,
        Kind::Container { items, .. } => has_controls(items),
        Kind::Columns(columns) => columns.iter().any(|(_, items)| has_controls(items)),
        _ => false,
    })
}

fn has_scroll(elements: &[Element]) -> bool {
    elements.iter().any(|element| match &element.kind {
        Kind::Scroll { .. } => true,
        Kind::Container { items, .. } => has_scroll(items),
        Kind::Columns(columns) => columns.iter().any(|(_, items)| has_scroll(items)),
        _ => false,
    })
}

/// What the script of a widget wants to show. Nothing is filled in, other than dates.
pub fn from_view(view: &Value) -> Result<Vec<Element>, String> {
    fn count(value: &Value) -> usize {
        match value {
            Value::List(items) => items.len() + items.iter().map(count).sum::<usize>(),
            Value::Object(fields) => {
                fields.iter().filter(|(name, _)| name != "values" && name != "shapes").map(|(_, value)| count(value)).sum()
            }
            _ => 0,
        }
    }
    if count(view.get("view")) > MOST_ITEMS {
        return Err("This widget has too much in it.".into());
    }
    elements(view, "view")
}

/// Finds mistakes in any `${...}`, also where there's no data for it yet.
pub fn check(value: &Value) -> Result<(), String> {
    match value {
        Value::Text(text) => fill(text, Scope { root: &Value::Null, data: &Value::Null, index: 0 }).map(|_| ()),
        Value::List(items) => items.iter().try_for_each(check),
        Value::Object(fields) => fields.iter().try_for_each(|(_, value)| check(value)),
        _ => Ok(()),
    }
}

/// Fills in the data, repeats what has `$data` with a list, and leaves out what has a
/// `$when` that isn't true.
fn expand(value: &Value, scope: Scope, count: &mut usize) -> Result<Value, String> {
    Ok(match value {
        Value::Text(text) => fill(text, scope)?,
        Value::Object(fields) => {
            let fields = fields.iter().filter(|(name, _)| name != "$data" && name != "$when");
            let filled = fields.map(|(name, value)| Ok((name.clone(), expand(value, scope, count)?)));
            Value::Object(filled.collect::<Result<_, String>>()?)
        }
        Value::List(items) => {
            let mut all = Vec::new();
            for item in items {
                let data = match item.get("$data") {
                    Value::Null => scope.data.clone(),
                    data => match expand(data, scope, count)? {
                        Value::Null => continue,
                        data => data,
                    },
                };
                let is_repeated = *item.get("$data") != Value::Null && matches!(data, Value::List(_));
                let each = if is_repeated { data.list() } else { std::slice::from_ref(&data) };
                for (index, data) in each.iter().enumerate() {
                    let index = if is_repeated { index } else { scope.index };
                    let scope = Scope { data, index, ..scope };
                    let when = item.get("$when");
                    if *when != Value::Null && !expand(when, scope, count)?.is_true() {
                        continue;
                    }
                    *count += 1;
                    if *count > MOST_ITEMS {
                        return Err("This card has too much in it.".into());
                    }
                    all.push(expand(item, scope, count)?);
                }
            }
            Value::List(all)
        }
        other => other.clone(),
    })
}

/// The list called `name` in `item`. It can be left out, but not be something else.
fn list<'a>(item: &'a Value, name: &str) -> Result<&'a [Value], String> {
    match item.get(name) {
        Value::List(items) => Ok(items),
        Value::Null => Ok(&[]),
        _ => Err(format!("“{name}” has to be a list.")),
    }
}

fn elements(item: &Value, name: &str) -> Result<Vec<Element>, String> {
    list(item, name)?.iter().map(element).collect()
}

fn element(item: &Value) -> Result<Element, String> {
    let color = match item.get("color").text().to_ascii_lowercase().as_str() {
        "accent" => Color::Accent,
        "good" => Color::Good,
        "warning" => Color::Warning,
        "attention" => Color::Attention,
        _ => Color::Default,
    };
    let number = |name: &str| item.get(name).number();
    let kind = match item.get("type").text() {
        "TextBlock" => Kind::Text(Text {
            text: with_dates(&item.get("text").show()),
            size: match item.get("size").text().to_ascii_lowercase().as_str() {
                "small" => 11.5,
                "medium" => 15.0,
                "large" => 20.0,
                "extralarge" => 28.0,
                _ => 13.0,
            },
            bold: item.get("weight").text().eq_ignore_ascii_case("bolder"),
            subtle: item.get("isSubtle").is_true(),
            color,
            align: align(item.get("horizontalAlignment")),
            wrap: item.get("wrap").is_true(),
        }),
        "Container" => Kind::Container {
            items: elements(item, "items")?,
            emphasis: item.get("style").text().eq_ignore_ascii_case("emphasis"),
        },
        "ColumnSet" => {
            let column = |column: &Value| Ok((width(column.get("width")), elements(column, "items")?));
            Kind::Columns(list(item, "columns")?.iter().map(column).collect::<Result<_, String>>()?)
        }
        "ProgressBar" => {
            let most = item.get("max").number().unwrap_or(100.0);
            Kind::Progress(part(item.get("value").number().unwrap_or(0.0) / most), color)
        }
        "Driftglass.Graph" => {
            let values = item.get("values").list().iter().filter_map(Value::number);
            Kind::Graph(values.map(part).collect(), color)
        }
        "Driftglass.Button" => {
            let text = |name: &str| item.get(name).text().to_string();
            let does = match (item.get("open"), item.get("copy"), number("does")) {
                (Value::Text(need), ..) => {
                    let address = item.get("address");
                    Action::Open(need.clone(), (*address != Value::Null).then(|| address.text().to_string()))
                }
                (_, Value::Text(need), _) => Action::Copy(need.clone(), text("content")),
                (.., Some(function)) => Action::Script(function),
                _ => return Err("A button doesn’t do anything.".into()),
            };
            let (primary, wide) = (item.get("primary").is_true(), item.get("wide").is_true());
            Kind::Button { text: text("text"), does, primary, wide }
        }
        "Driftglass.Input" => {
            let text = |name: &str| item.get(name).show();
            if text("name").is_empty() {
                return Err("An input needs a name.".into());
            }
            let (name, value, hint) = (text("name"), text("value"), text("hint"));
            Kind::Input(Input { name, value, hint, is_secret: false, change: number("change"), enter: number("enter") })
        }
        "Driftglass.Canvas" => {
            let side = |name: &str| number(name).filter(|side| (1.0..=4000.0).contains(side)).map(|side| side as f32);
            let (Some(width), Some(height)) = (side("width"), side("height")) else {
                return Err("A canvas needs a width and a height.".into());
            };
            let shapes = drawing::read(item.get("shapes"))?;
            let (press, moves, key) = (number("press"), number("move"), number("key"));
            Kind::Canvas(Canvas { width, height, shapes, press, moves, key })
        }
        "Driftglass.Image" => Kind::Image {
            name: item.get("source").text().into(),
            width: number("width").map(|width| width.clamp(1.0, 4000.0) as f32),
            align: align(item.get("horizontalAlignment")),
        },
        "Driftglass.Scroll" => {
            let (name, items) = (item.get("name").text().to_string(), elements(item, "items")?);
            let Some(height) = number("height").filter(|height| (20.0..=2000.0).contains(height)) else {
                return Err("What scrolls needs a height, from 20 to 2000.".into());
            };
            if name.is_empty() || has_scroll(&items) {
                return Err("What scrolls needs a name, and can’t be in something else that does.".into());
            }
            Kind::Scroll { name, height: height as f32, items }
        }
        other => return Err(format!("“{other}” isn’t supported in cards.")),
    };
    let spacing = match item.get("spacing").text().to_ascii_lowercase().as_str() {
        "none" => 0.0,
        "small" => 4.0,
        "medium" => 14.0,
        "large" => 20.0,
        _ => 8.0,
    };
    Ok(Element { spacing, kind })
}

pub fn align(value: &Value) -> Align {
    match value.text().to_ascii_lowercase().as_str() {
        "center" => Align::Center,
        "right" => Align::Right,
        _ => Align::Left,
    }
}

fn part(value: f64) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) as f32 } else { 0.0 }
}

fn width(width: &Value) -> Width {
    let positive = |number: f64| if number > 0.0 { number as f32 } else { 1.0 };
    match width {
        Value::Number(share) => Width::Share(positive(*share)),
        Value::Text(text) if text == "auto" => Width::Auto,
        Value::Text(text) => match text.strip_suffix("px").and_then(|number| number.parse().ok()) {
            Some(number) => Width::Fixed(positive(number)),
            None => Width::Share(text.parse().map_or(1.0, positive)),
        },
        _ => Width::Share(1.0),
    }
}

/// Fills in Adaptive Cards' `{{DATE(...)}}` and `{{TIME(...)}}`, in the user's own
/// time zone and format.
fn with_dates(text: &str) -> String {
    let mut filled = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(length) = rest[start..].find(")}}") else { break };
        let inside = &rest[start + 2..start + length];
        let end = start + length + 3;
        filled += &rest[..start];
        filled += &date(inside).unwrap_or(rest[start..end].to_string());
        rest = &rest[end..];
    }
    filled + rest
}

/// For example of `DATE(2026-12-31T10:00:00Z, SHORT`.
fn date(text: &str) -> Option<String> {
    let (function, given) = text.split_once('(')?;
    let (time, style) = given.split_once(',').unwrap_or((given, ""));
    let time = local_time(time.trim())?;
    let mut buffer = [0u16; 128];
    let none = PCWSTR::null();
    let length = unsafe {
        match (function.trim(), style.trim()) {
            ("TIME", _) => GetTimeFormatEx(none, TIME_NOSECONDS, Some(&time), None, Some(&mut buffer)),
            ("DATE", "SHORT") => {
                let format = w!("ddd d MMM");
                GetDateFormatEx(none, ENUM_DATE_FORMATS_FLAGS(0), Some(&time), format, Some(&mut buffer), None)
            }
            ("DATE", "LONG") => {
                GetDateFormatEx(none, DATE_LONGDATE, Some(&time), None, Some(&mut buffer), None)
            }
            ("DATE", _) => {
                GetDateFormatEx(none, DATE_SHORTDATE, Some(&time), None, Some(&mut buffer), None)
            }
            _ => return None,
        }
    };
    (length > 1).then(|| String::from_utf16_lossy(&buffer[..length as usize - 1]))
}

/// Reads `2026-12-31T10:00:00Z`, or with an offset such as `+01:00` instead of the `Z`.
fn local_time(text: &str) -> Option<SYSTEMTIME> {
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<u16>().ok();
    let time = SYSTEMTIME {
        wYear: number(0, 4)?,
        wMonth: number(5, 7)?,
        wDay: number(8, 10)?,
        wHour: number(11, 13)?,
        wMinute: number(14, 16)?,
        wSecond: number(17, 19)?,
        ..Default::default()
    };
    // Parts of a second can come first.
    let zone = text.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let minutes = match zone.as_bytes().first()? {
        b'Z' => 0,
        sign @ (b'+' | b'-') => {
            let (hours, minutes) = zone[1..].split_once(':')?;
            let minutes = hours.parse::<u8>().ok()? as i64 * 60 + minutes.parse::<u8>().ok()? as i64;
            if *sign == b'+' { minutes } else { -minutes }
        }
        _ => return None,
    };
    unsafe {
        let mut file_time = FILETIME::default();
        SystemTimeToFileTime(&time, &mut file_time).ok()?;
        let ticks = (file_time.dwHighDateTime as i64) << 32 | file_time.dwLowDateTime as i64;
        let ticks = ticks.checked_sub(minutes.checked_mul(60 * 10_000_000)?)?;
        let file_time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let (mut utc, mut local) = Default::default();
        FileTimeToSystemTime(&file_time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
        Some(local)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(items: &[Element]) -> Vec<String> {
        items
            .iter()
            .flat_map(|item| match &item.kind {
                Kind::Text(text) => vec![text.text.clone()],
                Kind::Container { items, .. } => texts(items),
                Kind::Columns(columns) => columns.iter().flat_map(|(_, items)| texts(items)).collect(),
                Kind::Progress(part, _) => vec![format!("[{part}]")],
                Kind::Graph(values, _) => vec![format!("{values:?}")],
                _ => unreachable!(),
            })
            .collect()
    }
    #[test]
    fn scrolled_parts_are_not_in_each_other() {
        let view = |view: &str| from_view(&Value::parse(&format!(r#"{{"view":[{view}]}}"#)).unwrap());
        let scroll = |height: u32, items: &str| format!(r#"{{"type":"Driftglass.Scroll","name":"a","height":{height},"items":[{items}]}}"#);
        assert!(view(&scroll(50, r#"{"type":"TextBlock","text":"a"}"#)).is_ok());
        assert!(view(&scroll(5, "")).is_err());
        let inner = format!(r#"{{"type":"Container","items":[{}]}}"#, scroll(50, ""));
        assert!(view(&scroll(50, &inner)).is_err());
        let card = format!(r#"{{"type":"AdaptiveCard","body":[{}]}}"#, scroll(50, ""));
        assert!(build(&Value::parse(&card).unwrap(), &Value::Null).is_err(), "only with a script");
    }
    fn body(body: &str, data: &str) -> Result<Vec<Element>, String> {
        let card = Value::parse(&format!(r#"{{"type":"AdaptiveCard","body":{body}}}"#)).unwrap();
        build(&card, &Value::parse(data).unwrap())
    }

    #[test]
    fn repeats_and_leaves_out() {
        let card = r#"[{"type":"Container","$data":"${disks}","$when":"${free > 1}","items":[
            {"type":"TextBlock","text":"${$index} ${name} of ${$root.pc}"},
            {"type":"ProgressBar","value":"${free}","max":8}]},
            {"type":"TextBlock","$when":"${error}","text":"Failed"},
            {"type":"TextBlock","$data":"${missing}","text":"Missing"}]"#;
        let data = r#"{"pc":"X","disks":[{"name":"C","free":2},{"name":"D","free":1},{"name":"E","free":4}]}"#;
        assert_eq!(texts(&body(card, data).unwrap()), ["0 C of X", "[0.25]", "2 E of X", "[0.5]"]);
    }

    #[test]
    fn says_what_is_wrong() {
        assert!(body(r#"[{"type":"Media"}]"#, "{}").unwrap_err().contains("Media"));
        assert!(body(r#"[{"type":"TextBlock","text":"${a"}]"#, "{}").is_err());
        for wrong in ["{}", r#"[{"type":"Container","items":{}}]"#, r#"[{"type":"ColumnSet","columns":"a"}]"#] {
            assert!(body(wrong, "{}").unwrap_err().contains("list"), "{wrong}");
        }
        assert!(build(&Value::Null, &Value::Null).is_err());
        assert!(build(&Value::parse("{}").unwrap(), &Value::Null).is_err());
        let list = format!("[{}0]", "0,".repeat(MOST_ITEMS));
        assert!(body(r#"[{"type":"TextBlock","$data":"${$root}"}]"#, &list).is_err());
    }

    #[test]
    fn finds_mistakes_without_data() {
        let hidden = r#"[{"type":"TextBlock","$when":"${data}","text":"${rnd(data)}"}]"#;
        assert_eq!(body(hidden, "{}"), Ok(Vec::new()));
        assert!(check(&Value::parse(hidden).unwrap()).unwrap_err().contains("rnd"));
    }

    #[test]
    fn shows_dates() {
        let same = ["2026-06-30T22:15:00Z", "2026-06-30T22:15:00.123Z", "2026-07-01T00:15:00+02:00"];
        let times = same.map(|time| with_dates(&format!("At {{{{TIME({time})}}}}, {{{{DATE({time}, SHORT)}}}}.")));
        assert!(times[0].starts_with("At ") && !times[0].contains("{{"), "{}", times[0]);
        assert!(times.iter().all(|time| *time == times[0]), "{times:?}");
        for wrong in ["{{TIME(soon)}} {{", "{{TIME(2026-06-30T22:15:00+9223372036854775807:00)}}"] {
            assert_eq!(with_dates(wrong), wrong);
        }
    }
}
