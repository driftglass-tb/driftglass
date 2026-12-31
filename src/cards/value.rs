//! JSON, as data that cards can work with.

use crate::panel::quote;
use windows::Data::Json::{IJsonValue, JsonArray, JsonObject, JsonValue, JsonValueType};
use windows::Win32::Foundation::E_FAIL;
use windows::core::{HSTRING, Interface, Result};

const DEEPEST: usize = 64;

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
    pub fn parse(json: &str) -> Option<Self> {
        // Some editors put a mark at the start of the file.
        let json = HSTRING::from(json.trim_start_matches('\u{FEFF}'));
        JsonValue::Parse(&json).and_then(|value| Self::read(&value.cast()?, 0)).ok()
    }

    fn read(value: &IJsonValue, depth: usize) -> Result<Self> {
        if depth > DEEPEST {
            return Err(E_FAIL.into());
        }
        Ok(match value.ValueType()? {
            JsonValueType::Boolean => Self::Bool(value.GetBoolean()?),
            JsonValueType::Number => Self::Number(value.GetNumber()?),
            JsonValueType::String => Self::Text(value.GetString()?.to_string()),
            JsonValueType::Array => {
                let list: JsonArray = value.GetArray()?;
                Self::List(list.into_iter().map(|item| Self::read(&item, depth + 1)).collect::<Result<_>>()?)
            }
            JsonValueType::Object => {
                let object: JsonObject = value.GetObject()?;
                let read = |pair: windows_collections::IKeyValuePair<HSTRING, IJsonValue>| {
                    Ok((pair.Key()?.to_string(), Self::read(&pair.Value()?, depth + 1)?))
                };
                Self::Object(object.into_iter().map(read).collect::<Result<_>>()?)
            }
            _ => Self::Null,
        })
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
    }
}
