//! Which fields of some JSON a widget gets. Everything else is left out.

use super::super::value::Value;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::SystemTimeToFileTime;

const DEEPEST: usize = 16;

/// What picking may still take. The steps are for shapes with a lot of `Either`.
struct Budget {
    bytes: usize,
    steps: usize,
}
const MOST_STEPS: usize = 20_000_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Number,
    /// From 0 to 100.
    Percent,
    Text,
    Boolean,
    /// Seconds or milliseconds since 1970, or text such as `2026-12-31T10:00:00Z`. The
    /// widget always gets milliseconds.
    Time,
    Literal(Value),
    Maybe(Box<Shape>),
    List(Box<Shape>),
    Object(Vec<(String, Shape)>),
    Either(Box<Shape>, Box<Shape>),
}

impl Shape {
    pub fn read(json: &Value) -> Result<Self, String> {
        Self::read_at(json, 0)
    }

    fn read_at(json: &Value, depth: usize) -> Result<Self, String> {
        if depth > DEEPEST {
            return Err("A shape is nested too deeply.".into());
        }
        let read = |json: &Value| Self::read_at(json, depth + 1);
        let unknown = || Err("There’s a shape that this version doesn’t know.".to_string());
        if let Value::Text(name) = json {
            return match name.as_str() {
                "number" => Ok(Self::Number),
                "percent" => Ok(Self::Percent),
                "text" => Ok(Self::Text),
                "boolean" => Ok(Self::Boolean),
                "time" => Ok(Self::Time),
                _ => unknown(),
            };
        }
        let Value::Object(fields) = json else { return unknown() };
        let [(kind, inside)] = fields.as_slice() else { return unknown() };
        match (kind.as_str(), inside) {
            ("literal", Value::Text(_) | Value::Number(_) | Value::Bool(_)) => Ok(Self::Literal(inside.clone())),
            ("maybe", inside) => Ok(Self::Maybe(read(inside)?.into())),
            ("list", inside) => Ok(Self::List(read(inside)?.into())),
            ("object", Value::Object(fields)) => {
                let fields = fields.iter().map(|(name, shape)| Ok((name.clone(), read(shape)?)));
                Ok(Self::Object(fields.collect::<Result<_, String>>()?))
            }
            ("either", Value::List(two)) if two.len() == 2 => {
                Ok(Self::Either(read(&two[0])?.into(), read(&two[1])?.into()))
            }
            _ => unknown(),
        }
    }

    /// The part of `value` that has this shape. Nothing if it doesn't have it, or if that
    /// would take more than about `most` bytes.
    pub fn pick(&self, value: &Value, most: usize) -> Option<Value> {
        self.pick_within(value, &mut Budget { bytes: most, steps: MOST_STEPS })
    }

    fn pick_within(&self, value: &Value, left: &mut Budget) -> Option<Value> {
        // Also counts what's missing in the value, because that's filled in for every item.
        let is_kept = matches!(self, Self::Text | Self::Literal(_));
        let size = if is_kept { value.text().len() } else { 0 };
        left.bytes = left.bytes.checked_sub(size + size_of::<Value>())?;
        left.steps = left.steps.checked_sub(1)?;
        let mut pick = |shape: &Self, value: &Value| shape.pick_within(value, left);
        match (self, value) {
            (Self::Number, Value::Number(_)) | (Self::Text, Value::Text(_)) | (Self::Boolean, Value::Bool(_)) => {
                Some(value.clone())
            }
            (Self::Percent, Value::Number(number)) => (0.0..=100.0).contains(number).then(|| value.clone()),
            (Self::Time, _) => time(value).map(Value::Number),
            (Self::Literal(only), _) => (only == value).then(|| value.clone()),
            (Self::Maybe(_), Value::Null) => Some(Value::Null),
            (Self::Maybe(shape), _) => pick(shape, value),
            (Self::List(shape), Value::List(items)) => {
                items.iter().map(|item| pick(shape, item)).collect::<Option<_>>().map(Value::List)
            }
            (Self::Object(fields), Value::Object(all)) => {
                // Every field is looked for among all of them.
                left.steps = left.steps.checked_sub(fields.len() * all.len())?;
                let fields = fields.iter().map(|(name, shape)| {
                    left.bytes = left.bytes.checked_sub(name.len())?;
                    Some((name.clone(), shape.pick_within(value.get(name), left)?))
                });
                fields.collect::<Option<_>>().map(Value::Object)
            }
            (Self::Either(one, other), _) => {
                let bytes = left.bytes;
                one.pick_within(value, left).or_else(|| {
                    left.bytes = bytes; // nothing of the first one is kept
                    other.pick_within(value, left)
                })
            }
            _ => None,
        }
    }

    /// Texts that are in any JSON with this shape, for skipping lines without reading them.
    pub fn always_has(&self, found: &mut Vec<String>) {
        if let Self::Literal(Value::Text(text)) = self
            && text.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
        {
            found.push(format!("\"{text}\""));
        }
        if let Self::Object(fields) = self {
            for (name, shape) in fields {
                if shape.pick(&Value::Null, 1000).is_none() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    found.push(format!("\"{name}\""));
                    shape.always_has(found);
                }
            }
        }
    }
}

/// In milliseconds since 1970.
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_millis() as f64
}

fn time(value: &Value) -> Option<f64> {
    let time = match value {
        // Until 2001 in milliseconds, which is far in the future in seconds.
        Value::Number(number) if *number < 1e12 => number * 1000.0,
        Value::Number(number) => *number,
        Value::Text(text) => written_time(text)?,
        _ => return None,
    };
    (time > 0.0 && time < 8e15).then_some(time)
}

/// Reads `2026-12-31T10:00:00.123Z`, or with an offset such as `+01:00` instead of the `Z`.
fn written_time(text: &str) -> Option<f64> {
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
    let rest = text.get(19..)?;
    let zone = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let part = &rest[..rest.len() - zone.len()];
    let part: f64 = if part.is_empty() { 0.0 } else { format!("0{part}").parse().ok()? };
    let offset = match zone.as_bytes().first()? {
        b'Z' if zone.len() == 1 => 0.0,
        sign @ (b'+' | b'-') => {
            let (hours, minutes) = zone[1..].split_once(':')?;
            let minutes = hours.parse::<u8>().ok()? as f64 * 60.0 + minutes.parse::<u8>().ok()? as f64;
            if *sign == b'+' { minutes } else { -minutes }
        }
        _ => return None,
    };
    let mut ticks = FILETIME::default();
    unsafe { SystemTimeToFileTime(&time, &mut ticks) }.ok()?;
    let ticks = (ticks.dwHighDateTime as u64) << 32 | ticks.dwLowDateTime as u64;
    // Windows counts from 1601.
    Some(ticks as f64 / 10_000.0 - 11_644_473_600_000.0 + (part * 1000.0).floor() - offset * 60_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(json: &str) -> Shape {
        Shape::read(&Value::parse(json).unwrap()).unwrap()
    }
    fn pick(shape_json: &str, json: &str) -> Option<String> {
        shape(shape_json).pick(&Value::parse(json).unwrap(), 1000).map(|value| value.json())
    }

    #[test]
    fn only_the_fields_in_the_shape_arrive() {
        let user = r#"{"object":{"used":"percent","name":{"maybe":"text"}}}"#;
        assert_eq!(pick(user, r#"{"used":5,"secret":"x"}"#).unwrap(), r#"{"used":5,"name":null}"#);
        assert_eq!(pick(user, r#"{"used":101}"#), None);
        assert_eq!(pick(user, r#"{"name":"a"}"#), None);
        assert_eq!(pick(user, r#"{"used":5,"name":{"secret":1}}"#), None);
        assert_eq!(pick(r#"{"list":{"literal":"a"}}"#, r#"["a","b"]"#), None);
        assert_eq!(pick(r#"{"either":["text",{"object":{"a":"number"}}]}"#, r#"{"a":1,"b":2}"#).unwrap(), r#"{"a":1}"#);
    }

    #[test]
    fn a_little_json_cannot_become_a_lot() {
        let fields = (0..20).map(|n| format!(r#""{n}":{{"maybe":"text"}}"#)).collect::<Vec<_>>().join(",");
        let many = format!("[{}]", vec!["{}"; 100].join(","));
        let shape = shape(&format!(r#"{{"list":{{"object":{{{fields}}}}}}}"#));
        assert!(shape.pick(&Value::parse(&many).unwrap(), 10_000).is_none());
        assert!(shape.pick(&Value::parse(&many).unwrap(), 1_000_000).is_some());
        let long = Shape::Object(vec![("x".repeat(500), Shape::Maybe(Shape::Text.into()))]);
        assert!(long.pick(&Value::Object(Vec::new()), 400).is_none());
        let wide = Value::Object((0..30_000).map(|n| (n.to_string(), Value::Null)).collect());
        let fields = (0..1000).map(|n| (format!("x{n}"), Shape::Maybe(Shape::Text.into())));
        assert!(Shape::Object(fields.collect()).pick(&wide, 1_000_000).is_none());
        // One that doesn't match costs nothing.
        let either = Shape::Either(Shape::Number.into(), Shape::Text.into());
        assert!(either.pick(&Value::Text("x".repeat(600)), 1000).is_some());
    }

    #[test]
    fn reads_times() {
        for text in ["1798711200", "1798711200000", r#""2026-12-31T10:00:00Z""#, r#""2026-12-31T11:00:00.000+01:00""#] {
            assert_eq!(pick(r#""time""#, text).unwrap(), "1798711200000", "{text}");
        }
        assert_eq!(pick(r#""time""#, r#""2026-12-31T10:00:00.123Z""#).unwrap(), "1798711200123");
        for text in ["0", "-5", r#""yesterday""#, "null", r#""2026-13-31T10:00:00Z""#] {
            assert_eq!(pick(r#""time""#, text), None, "{text}");
        }
    }

    #[test]
    fn unknown_shapes_are_refused() {
        for json in [r#""anything""#, "{}", r#"{"object":[]}"#, r#"{"either":["text"]}"#, r#"{"literal":null}"#, "5"] {
            assert!(Shape::read(&Value::parse(json).unwrap()).is_err(), "{json}");
        }
        let deep = format!("{}\"text\"{}", r#"{"list":"#.repeat(20), "}".repeat(20));
        assert!(Shape::read(&Value::parse(&deep).unwrap()).is_err());
    }

    #[test]
    fn knows_what_is_always_there() {
        let mut found = Vec::new();
        shape(r#"{"object":{"a":{"literal":"token_count"},"b":{"maybe":"text"}}}"#).always_has(&mut found);
        assert_eq!(found, [r#""a""#, r#""token_count""#]);
    }
}
