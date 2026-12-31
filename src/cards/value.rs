//! JSON, as data that cards can work with.

use crate::panel::quote;

const DEEPEST: usize = 64;
/// For our own files. HTML widgets of before could keep anything in there.
const DEEPEST_OWN: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Also what anything that's missing is.
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    /// Not if it's nested so deeply that going through it could take too much memory.
    /// Fields stay in their order, which Windows' own reader doesn't do.
    pub fn parse(json: &str) -> Option<Self> {
        Self::parse_to(json, DEEPEST)
    }

    /// The same for a file of our own, where more is fine.
    pub fn parse_own(json: &str) -> Option<Self> {
        Self::parse_to(json, DEEPEST_OWN)
    }

    fn parse_to(json: &str, deepest: usize) -> Option<Self> {
        // Some editors put a mark at the start of the file.
        let mut reader = Reader { rest: json.trim_start_matches('\u{FEFF}'), deepest };
        let value = reader.value(0)?;
        reader.skip_space();
        reader.rest.is_empty().then_some(value)
    }

    pub fn object<const N: usize>(fields: [(&str, Value); N]) -> Self {
        Self::Object(fields.into_iter().map(|(name, value)| (name.to_string(), value)).collect())
    }

    pub fn get(&self, name: &str) -> &Value {
        let Self::Object(fields) = self else { return &Self::Null };
        fields.iter().find(|(field, _)| field == name).map_or(&Self::Null, |(_, value)| value)
    }

    pub fn list(&self) -> &[Value] {
        if let Self::List(items) = self { items } else { &[] }
    }

    pub fn text(&self) -> &str {
        if let Self::Text(text) = self { text } else { "" }
    }

    pub fn number(&self) -> Option<f64> {
        if let Self::Number(number) = self { Some(*number) } else { None }
    }

    /// As in Adaptive Expressions, where 0 and empty text count as true.
    pub fn is_true(&self) -> bool {
        !matches!(self, Self::Null | Self::Bool(false))
    }

    pub fn json(&self) -> String {
        let mut json = String::new();
        self.write(&mut json);
        json
    }

    fn write(&self, json: &mut String) {
        match self {
            Self::Null => *json += "null",
            Self::Number(value) if !value.is_finite() => *json += "null",
            Self::Bool(_) | Self::Number(_) => *json += &self.show(),
            Self::Text(text) => *json += &quote(text),
            Self::List(items) => {
                *json += "[";
                for (index, item) in items.iter().enumerate() {
                    *json += if index > 0 { "," } else { "" };
                    item.write(json);
                }
                *json += "]";
            }
            Self::Object(fields) => {
                *json += "{";
                for (index, (name, value)) in fields.iter().enumerate() {
                    *json += if index > 0 { "," } else { "" };
                    *json += &quote(name);
                    *json += ":";
                    value.write(json);
                }
                *json += "}";
            }
        }
    }

    /// As part of a text.
    pub fn show(&self) -> String {
        match self {
            Self::Bool(value) => value.to_string(),
            Self::Number(value) => value.to_string(),
            Self::Text(text) => text.clone(),
            Self::Null | Self::List(_) | Self::Object(_) => String::new(),
        }
    }
}

struct Reader<'a> {
    rest: &'a str,
    deepest: usize,
}

impl Reader<'_> {
    fn skip_space(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\n', '\r', '\t']);
    }

    /// Whether `text` was next.
    fn takes(&mut self, text: &str) -> bool {
        self.skip_space();
        let rest = self.rest.strip_prefix(text);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > self.deepest {
            return None;
        }
        self.skip_space();
        Some(match self.rest.bytes().next()? {
            b'"' => Value::Text(self.text()?),
            b'[' => {
                self.takes("[");
                let mut items = Vec::new();
                while !self.takes("]") {
                    if !items.is_empty() && !self.takes(",") {
                        return None;
                    }
                    items.push(self.value(depth + 1)?);
                }
                Value::List(items)
            }
            b'{' => {
                self.takes("{");
                let mut fields = Vec::new();
                while !self.takes("}") {
                    if !fields.is_empty() && !self.takes(",") {
                        return None;
                    }
                    self.skip_space();
                    let name = self.text()?;
                    if !self.takes(":") {
                        return None;
                    }
                    fields.push((name, self.value(depth + 1)?));
                }
                Value::Object(fields)
            }
            b't' => self.takes("true").then_some(Value::Bool(true))?,
            b'f' => self.takes("false").then_some(Value::Bool(false))?,
            b'n' => self.takes("null").then_some(Value::Null)?,
            _ => self.number()?,
        })
    }

    fn number(&mut self) -> Option<Value> {
        let is_part = |c: char| c.is_ascii_digit() || "+-.eE".contains(c);
        let length = self.rest.find(|c| !is_part(c)).unwrap_or(self.rest.len());
        let (number, rest) = self.rest.split_at(length);
        let digits = number.strip_prefix('-').unwrap_or(number);
        // Rust also reads these, but they aren't JSON.
        let is_odd = !digits.starts_with(|c: char| c.is_ascii_digit())
            || (digits.starts_with('0') && digits[1..].starts_with(|c: char| c.is_ascii_digit()))
            || number.ends_with('.')
            || number.contains(".e")
            || number.contains(".E");
        self.rest = rest;
        let number: f64 = number.parse().ok()?;
        (!is_odd && number.is_finite()).then_some(Value::Number(number))
    }

    fn text(&mut self) -> Option<String> {
        self.rest = self.rest.strip_prefix('"')?;
        let mut text = String::new();
        loop {
            let end = self.rest.find(|c: char| c == '"' || c == '\\' || c < ' ')?;
            text += &self.rest[..end];
            let mut after = self.rest[end..].chars();
            match after.next()? {
                '"' => {
                    self.rest = after.as_str();
                    return Some(text);
                }
                '\\' => {}
                _ => return None,
            }
            let escaped = after.next()?;
            self.rest = after.as_str();
            text.push(match escaped {
                '"' | '\\' | '/' => escaped,
                'b' => '\u{8}',
                'f' => '\u{C}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'u' => {
                    let first = self.unit()?;
                    let mut units = vec![first];
                    // Two of them can be one character.
                    if (0xD800..0xDC00).contains(&first) && self.rest.starts_with("\\u") {
                        let before = self.rest;
                        self.rest = &self.rest[2..];
                        match self.unit()? {
                            second @ 0xDC00..0xE000 => units.push(second),
                            _ => self.rest = before,
                        }
                    }
                    char::decode_utf16(units).next()?.unwrap_or(char::REPLACEMENT_CHARACTER)
                }
                _ => return None,
            });
        }
    }

    fn unit(&mut self) -> Option<u16> {
        let digits = self.rest.get(..4).filter(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
        self.rest = &self.rest[4..];
        u16::from_str_radix(digits, 16).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_a_file_is_not_json() {
        let json = include_str!("system.json");
        assert!(Value::parse(&format!("\u{FEFF}{json}")).is_some());
        assert_eq!(Value::parse(&json[..700]), None);
    }

    #[test]
    fn is_not_too_deep() {
        let nested = |depth| Value::parse(&("[".repeat(depth) + &"]".repeat(depth)));
        assert!(nested(DEEPEST).is_some());
        assert_eq!(nested(DEEPEST + 2), None);
        assert_eq!(nested(100_000), None);
        // As deep as Windows' own reader goes, which read our files before.
        use windows::Data::Json::JsonObject;
        let own = |depth| format!("{{\"a\":{}{}}}", "[".repeat(depth), "]".repeat(depth));
        for depth in [100, 500, 990, 5000] {
            let before = JsonObject::Parse(&windows::core::HSTRING::from(own(depth))).is_ok();
            assert!(!before || Value::parse_own(&own(depth)).is_some(), "{depth}");
        }
    }

    #[test]
    fn reads_and_writes_json() {
        let same = r#"{"b":[1,-2.5,1000,true,false,null,[],{}],"a":"é\"\\\n","":""}"#;
        assert_eq!(Value::parse(same).unwrap().json(), same);
        let text = |json: &str| Value::parse(json).map(|value| value.text().to_string());
        assert_eq!(text(r#" "\u00e9\ud83d\ude00\/\t" "#).as_deref(), Some("é😀/\t"));
        assert_eq!(text(r#""\ud83dx""#).as_deref(), Some("\u{FFFD}x"));
        assert_eq!(text(r#""\ud83d\u0041""#).as_deref(), Some("\u{FFFD}A"));
        for wrong in [
            "", "[1,]", "[,1]", "[1 2]", r#"{"a"}"#, r#"{"a":1,}"#, "{a:1}", "01", "-", "+1", ".5", "1.", "1.e5", "1e999",
            "NaN", "tru", "[1]]", "'a'", r#""\x""#, r#""\u12""#, r#""\u+123""#, "\"\n\"", "\"a",
        ] {
            assert_eq!(Value::parse(wrong), None, "{wrong}");
        }
    }
}
