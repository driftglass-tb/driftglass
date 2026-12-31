//! Web requests for widgets, to exactly the addresses that they were approved for.

use super::super::value::Value;
use super::saved::Saved;
use super::shape::Shape;
use crate::http;

const MOST_PICKED: usize = 2 << 20;

/// `https://`, a host and what's after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    pub host: String,
    /// With holes, such as `/forecast?city={city}`.
    path: String,
}

impl Address {
    pub fn read(text: &str) -> Result<Self, String> {
        let wrong = || format!("The address “{text}” isn’t allowed.");
        let rest = text.strip_prefix("https://").ok_or_else(wrong)?;
        let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        let is_plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-';
        // Browsers and we could see something else in those.
        let is_odd = |c: char| c.is_control() || c.is_whitespace() || !c.is_ascii() || "\\\"<>^`|".contains(c);
        if !host.contains('.') || host.starts_with('.') || !host.chars().all(is_plain) || path.contains(is_odd) {
            return Err(wrong());
        }
        Ok(Self { host: host.into(), path: path.into() })
    }

    pub fn text(&self) -> String {
        format!("https://{}{}", self.host, self.path)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    address: Address,
    headers: Vec<(String, String)>,
    shape: Shape,
}

impl Request {
    pub fn read(json: &Value) -> Result<Self, String> {
        let address = Address::read(json.get("address").text())?;
        let mut headers = Vec::new();
        if let Value::Object(fields) = json.get("headers") {
            for (name, value) in fields {
                let is_fine = |c: char| c.is_ascii_alphanumeric() || c == '-';
                // These would change where it goes, or how the reply is read.
                let is_ours = ["host", "connection", "cookie", "content-length", "transfer-encoding", "upgrade"]
                    .contains(&name.to_lowercase().as_str());
                if name.is_empty() || !name.chars().all(is_fine) || is_ours || !is_header(value.text()) {
                    return Err(format!("The header “{name}” isn’t allowed."));
                }
                headers.push((name.clone(), value.text().to_string()));
            }
        }
        Ok(Self { address, headers, shape: Shape::read(json.get("shape"))? })
    }

    /// The settings that it's filled in with.
    pub fn holes(&self) -> Vec<String> {
        let texts = std::iter::once(&self.address.path).chain(self.headers.iter().map(|(_, value)| value));
        let mut all = Vec::new();
        for text in texts {
            let _ = fill(text, |name| {
                all.push(name.to_string());
                Some(String::new())
            });
        }
        all
    }

    /// Fails without asking anything if a setting is still empty.
    pub fn filled(&self, saved: &Saved) -> Result<Filled, String> {
        let missing = |name: String| format!("Right-click this widget, and fill in “{name}” in the settings.");
        let value = |name: &str| saved.fill(name).filter(|value| !value.is_empty());
        let title = |name: String| missing(saved.title(&name));
        let path = fill(&self.address.path, |name| value(name).map(|value| escape(&value))).map_err(title)?;
        let mut headers = String::new();
        for (name, text) in &self.headers {
            let text = fill(text, value).map_err(|name| missing(saved.title(&name)))?;
            if !is_header(&text) {
                return Err("A setting has something in it that can’t be sent.".into());
            }
            headers += &format!("{name}: {text}\r\n");
        }
        Ok(Filled { host: self.address.host.clone(), path, headers, shape: self.shape.clone() })
    }
}

/// Ready to send. Without `Debug`, because it can have a secret in it.
pub struct Filled {
    host: String,
    path: String,
    headers: String,
    shape: Shape,
}

impl Filled {
    pub fn get(&self) -> Result<Value, String> {
        let path = self.path.split('#').next().unwrap_or_default();
        let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
        let reply = http::get_strict(&self.host, &path, &self.headers).map_err(|error| error.message())?;
        let json = std::str::from_utf8(&reply).ok().and_then(Value::parse).ok_or("The reply isn’t JSON.")?;
        self.shape.pick(&json, MOST_PICKED).ok_or("The reply doesn’t have what this widget needs.".into())
    }
}

fn is_header(text: &str) -> bool {
    text.chars().all(|c| c == ' ' || c.is_ascii_graphic())
}

/// Replaces every `{name}`. The error is the first name without a value.
fn fill(text: &str, mut value: impl FnMut(&str) -> Option<String>) -> Result<String, String> {
    let mut filled = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        let Some((name, after)) = after.split_once('}') else { break };
        filled += before;
        filled += &value(name).ok_or(name)?;
        rest = after;
    }
    Ok(filled + rest)
}

/// So that a value can't become another part of the address.
fn escape(text: &str) -> String {
    let escape = |byte: u8| match byte {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'~' => (byte as char).to_string(),
        // `..` would go to another folder.
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(escape).collect()
}

/// Where a click may lead: `site` with anything after it.
pub fn is_on(site: &Address, address: &str) -> bool {
    address.len() <= 2000 && Address::read(address).is_ok_and(|address| address.host == site.host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_plain() {
        for text in ["https://example.com", "https://api.example.com/a?b={c}#d", "https://1.2.3.4/"] {
            assert_eq!(Address::read(text).unwrap().text(), text);
        }
        for text in [
            "http://example.com",
            "https://",
            "https://localhost/",
            "https://user@example.com/",
            "https://example.com:8080/",
            "https://{host}.com/",
            "https://example.com\\@evil.com/",
            "https://example.com/a b",
            "https://example.com/\n",
            "https://Example.com/",
            "javascript:alert(1)",
        ] {
            assert!(Address::read(text).is_err(), "{text}");
        }
    }

    #[test]
    fn links_stay_on_their_site() {
        let site = Address::read("https://example.com").unwrap();
        assert!(is_on(&site, "https://example.com/a?b=c"));
        for address in ["https://example.com.evil.com/", "https://evil.com/example.com", "file:///c:/", "https://example.com@evil.com"] {
            assert!(!is_on(&site, address), "{address}");
        }
    }

    #[test]
    fn settings_are_escaped() {
        let json = r#"{"address":"https://example.com/{city}?q={city}","headers":{"X-Key":"Bearer {key}"},"shape":"text"}"#;
        let request = Request::read(&Value::parse(json).unwrap()).unwrap();
        assert_eq!(request.holes(), ["city", "city", "key"]);
        let mut saved = Saved::for_test(r#"{"city":{"type":"setting.text","title":"City"},"key":{"type":"setting.secret","title":"Key"}}"#);
        assert!(request.filled(&saved).err().unwrap().contains("“City”"));
        saved.set("city", Value::Text("../a&b=ü".into())).unwrap();
        assert!(request.filled(&saved).err().unwrap().contains("“Key”"));
        saved.set("key", Value::Text("s3cret".into())).unwrap();
        let filled = request.filled(&saved).unwrap();
        assert_eq!(filled.path, "/%2E%2E%2Fa%26b%3D%C3%BC?q=%2E%2E%2Fa%26b%3D%C3%BC");
        assert_eq!(filled.headers, "X-Key: Bearer s3cret\r\n");
        saved.set("key", Value::Text("a\r\nHost: b".into())).unwrap();
        assert!(request.filled(&saved).is_err());
        for header in [r#"{"Host":"a"}"#, r#"{"A: b":"c"}"#, r#"{"A":"b\r\nC: d"}"#] {
            let json = format!(r#"{{"address":"https://example.com","headers":{header},"shape":"text"}}"#);
            assert!(Request::read(&Value::parse(&json).unwrap()).is_err(), "{header}");
        }
    }
}
