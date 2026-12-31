//! JSON, as data that cards can work with.

use windows::Data::Json::{IJsonValue, JsonArray, JsonObject, JsonValue, JsonValueType};
use windows::core::{HSTRING, Interface, Result};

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
    pub fn parse(json: &str) -> Option<Self> {
        // Some editors put a mark at the start of the file.
        let json = HSTRING::from(json.trim_start_matches('\u{FEFF}'));
        JsonValue::Parse(&json).and_then(|value| Self::read(&value.cast()?)).ok()
    }

    fn read(value: &IJsonValue) -> Result<Self> {
        Ok(match value.ValueType()? {
            JsonValueType::Boolean => Self::Bool(value.GetBoolean()?),
            JsonValueType::Number => Self::Number(value.GetNumber()?),
            JsonValueType::String => Self::Text(value.GetString()?.to_string()),
            JsonValueType::Array => {
                let list: JsonArray = value.GetArray()?;
                Self::List(list.into_iter().map(|item| Self::read(&item)).collect::<Result<_>>()?)
            }
            JsonValueType::Object => {
                let object: JsonObject = value.GetObject()?;
                let read = |pair: windows_collections::IKeyValuePair<HSTRING, IJsonValue>| {
                    Ok((pair.Key()?.to_string(), Self::read(&pair.Value()?)?))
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
        let json = include_str!("usage.json");
        assert!(Value::parse(&format!("\u{FEFF}{json}")).is_some());
        assert_eq!(Value::parse(&json[..700]), None);
    }
}
