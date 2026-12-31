//! Web requests for widgets, to exactly the addresses that they were approved for.

use super::super::value::Value;
use super::saved::Saved;
use super::images::{self, Picture};
use super::shape::{Shape, WebImage};
use crate::http;
use std::time::{Duration, Instant};

const MOST_PICKED: usize = 2 << 20;
/// For the images of one reply.
const AT_ONCE: usize = 5;
const LONGEST_IMAGES: Duration = Duration::from_secs(30);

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

    /// Without anything after that.
    pub fn is_site(&self) -> bool {
        self.path.is_empty() || self.path == "/"
    }

    /// Of an image that a reply calls `text`. That's all of its address, or what goes in the
    /// hole. Nothing if it's somewhere else.
    pub fn of_image(&self, text: &str) -> Option<Self> {
        if self.is_site() {
            return is_on(self, text).then(|| Self::read(text).ok())?;
        }
        // The site can be sure of what it gets, and names often have folders in them.
        let part = |text: &str| text.split(['/']).map(|part| part.split('.').map(escape).collect::<Vec<_>>().join(".")).collect::<Vec<_>>().join("/");
        let path = fill(&self.path, |_| Some(part(text))).ok()?;
        (!text.is_empty() && path.len() <= 2000).then(|| Self { host: self.host.clone(), path })
    }

    pub fn get(&self, headers: &str) -> Result<Vec<u8>, String> {
        let path = self.path.split('#').next().unwrap_or_default();
        let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
        http::get_strict(&self.host, &path, headers).map_err(|error| error.message())
    }

    pub fn text(&self) -> String {
        format!("https://{}{}", self.host, self.path)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    address: Address,
    headers: Vec<(String, String)>,
    what: What,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    Json(Shape),
    /// With the name that the script gets.
    Image(String),
}

/// What a request gives, in parts.
pub enum Got {
    Data(Result<Value, String>),
    Images(Images),
}

/// Every image that's now there from this request, with its longest side, and those that are new.
pub struct Images {
    pub known: Vec<(String, u32)>,
    pub new: Vec<Picture>,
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
        let what = match json.get("type").text() {
            // Not with what's filled in, because that can be a secret.
            "http.image" => What::Image(images::web_name(&format!("{} {}", address.text(), json.get("headers").json()))),
            _ => What::Json(Shape::read_for_web(json.get("shape"))?),
        };
        Ok(Self { address, headers, what })
    }

    pub fn has_images(&self) -> bool {
        match &self.what {
            What::Json(shape) => shape.has_images(),
            What::Image(_) => true,
        }
    }

    /// Whether they come after the data, because that says which ones.
    pub fn images_after(&self) -> bool {
        matches!(self.what, What::Json(_)) && self.has_images()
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
        Ok(Filled { address: Address { host: self.address.host.clone(), path }, headers, what: self.what.clone() })
    }
}

/// Ready to send. Without `Debug`, because it can have a secret in it.
pub struct Filled {
    address: Address,
    headers: String,
    what: What,
}

impl Filled {
    /// Always gives the data. The images of a reply come after it, and that of an address
    /// before it. `known` is what's still there from the last time.
    pub fn get(&self, known: &[(String, u32)], mut give: impl FnMut(Got)) {
        let reply = self.address.get(&self.headers);
        let shape = match &self.what {
            What::Json(shape) => shape,
            What::Image(name) => {
                let picture = reply.and_then(|reply| {
                    images::from_web(name, &reply, images::side_for(1)).ok_or("The reply isn’t an image that can be shown.".into())
                });
                let data = picture.map(|picture| {
                    let known = vec![(name.clone(), picture.width.max(picture.height))];
                    give(Got::Images(Images { known, new: vec![picture] }));
                    images::for_script(name)
                });
                return give(Got::Data(data));
            }
        };
        let picked = reply.and_then(|reply| {
            let json = std::str::from_utf8(&reply).ok().and_then(Value::parse).ok_or("The reply isn’t JSON.")?;
            shape.pick_with_images(&json, MOST_PICKED).ok_or("The reply doesn’t have what this widget needs.".into())
        });
        let (data, wanted) = match picked {
            Ok((data, wanted)) => (Ok(data), wanted),
            Err(error) => (Err(error), Vec::new()),
        };
        let is_ready = data.is_ok();
        give(Got::Data(data));
        // All of them, also those that aren't shown. Otherwise a script could tell the site
        // something by what it shows.
        if is_ready && shape.has_images() {
            give(Got::Images(get_images(&wanted, known)));
        }
    }
}

/// Those that can't be had are left out, and tried again the next time.
fn get_images(wanted: &[WebImage], known: &[(String, u32)]) -> Images {
    let side = images::side_for(wanted.len());
    let still = |image: &&WebImage| known.iter().find(|(name, longest)| *name == image.name && *longest <= side);
    let mut all = Images { known: wanted.iter().filter_map(|image| still(&image).cloned()).collect(), new: Vec::new() };
    let missing: Vec<&WebImage> = wanted.iter().filter(|image| still(image).is_none()).collect();
    let until = Instant::now() + LONGEST_IMAGES;
    for some in missing.chunks(AT_ONCE) {
        if Instant::now() > until {
            break;
        }
        let replies: Vec<_> = std::thread::scope(|scope| {
            let started: Vec<_> = some.iter().map(|image| scope.spawn(|| image.address.get(""))).collect();
            started.into_iter().map(|one| one.join()).collect()
        });
        for (image, reply) in some.iter().zip(replies) {
            // One at a time, because a large one needs a lot of memory for a moment.
            if let Ok(Ok(reply)) = reply
                && let Some(picture) = images::from_web(&image.name, &reply, side)
            {
                all.known.push((image.name.clone(), picture.width.max(picture.height)));
                all.new.push(picture);
            }
        }
    }
    all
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
    fn images_stay_on_their_site() {
        let find = |site: &str, text: &str| Address::read(site).unwrap().of_image(text).map(|address| address.text());
        assert_eq!(find("https://a.com", "https://a.com/b.png?c").as_deref(), Some("https://a.com/b.png?c"));
        for text in ["https://b.com/b.png", "http://a.com/b.png", "/b.png", "", "https://a.com@b.com/"] {
            assert_eq!(find("https://a.com", text), None, "{text}");
        }
        assert_eq!(find("https://a.com/w200{}", "/x y/b.jpg").as_deref(), Some("https://a.com/w200/x%20y/b.jpg"));
        assert_eq!(find("https://a.com/{}@2x.png", "10d?a#b").as_deref(), Some("https://a.com/10d%3Fa%23b@2x.png"));
        assert_eq!(find("https://a.com/{}.png", ""), None);
    }

    #[test]
    #[ignore = "uses the web"]
    fn gets_every_image_of_a_reply() {
        let json = r#"{"type":"http.get","address":"https://api.github.com/orgs/rust-lang/repos?per_page=3","headers":{"User-Agent":"test"},
            "shape":{"list":{"object":{"owner":{"object":{"avatar_url":{"image":"https://avatars.githubusercontent.com"}}}}}}}"#;
        let request = Request::read(&Value::parse(json).unwrap()).unwrap();
        let (filled, mut data, mut found) = (request.filled(&Saved::for_test("{}")).ok().unwrap(), None, Vec::new());
        let mut get = |known: &[(String, u32)]| {
            filled.get(known, |got| match got {
                Got::Data(got) => data = Some(got.unwrap()),
                Got::Images(images) => found.push(images),
            });
        };
        get(&[]);
        let known = [("web:other".to_string(), 5)];
        get(&known);
        let first = &found[0];
        // It's the same one three times.
        assert_eq!((first.known.len(), first.new.len(), found[1].known.len()), (1, 1, 1));
        assert!(data.unwrap().json().contains(&format!(r#"{{"avatar_url":{{"image":"{}"}}}}"#, first.known[0].0)));
        let known = first.known.clone();
        filled.get(&known, |got| if let Got::Images(images) = got { assert!(images.new.is_empty() && images.known == known) });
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
        assert_eq!(filled.address.path, "/%2E%2E%2Fa%26b%3D%C3%BC?q=%2E%2E%2Fa%26b%3D%C3%BC");
        assert_eq!(filled.headers, "X-Key: Bearer s3cret\r\n");
        saved.set("key", Value::Text("a\r\nHost: b".into())).unwrap();
        assert!(request.filled(&saved).is_err());
        for header in [r#"{"Host":"a"}"#, r#"{"A: b":"c"}"#, r#"{"A":"b\r\nC: d"}"#] {
            let json = format!(r#"{{"address":"https://example.com","headers":{header},"shape":"text"}}"#);
            assert!(Request::read(&Value::parse(&json).unwrap()).is_err(), "{header}");
        }
    }
}
