//! What's remembered for a widget: its settings, and what it stores itself.

use super::super::value::Value;
use super::shape::Shape;
use std::path::PathBuf;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::*;
use windows::core::{HSTRING, PCWSTR};

const MOST_STORED: usize = 100 << 10;
/// The same in memory takes more.
const PICKED: usize = 16 * MOST_STORED;
const LONGEST_SETTING: usize = 300;
/// Some keys are long. Encrypted they're more than twice that.
pub const LONGEST_SECRET: usize = 2000;

pub struct Saved {
    file: Option<PathBuf>,
    /// The settings and storage among the needs, by name.
    needs: Vec<(String, Value)>,
    values: Vec<(String, Value)>,
}

fn is_setting(need: &Value) -> bool {
    need.get("type").text().starts_with("setting.")
}

fn is_secret(need: &Value) -> bool {
    need.get("type").text() == "setting.secret"
}

fn file(widget: &str) -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("APPDATA")?);
    Some(folder.join("Driftglass\\widget-data").join(format!("{widget}.json")))
}

/// For a widget that's removed, with its keys.
pub fn forget(widget: &str) -> Result<(), String> {
    match file(widget).map(std::fs::remove_file) {
        Some(Err(error)) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("The widget is gone, but its settings can’t be removed: {error}"))
        }
        _ => Ok(()),
    }
}

impl Saved {
    /// `widget` is a name that only this widget has.
    pub fn load(widget: &str, needs: &Value) -> Result<Self, String> {
        let file = file(widget).ok_or("There’s no folder for settings.")?;
        let mut saved = Self::new(needs)?;
        if let Some(Value::Object(values)) = std::fs::read_to_string(&file).ok().and_then(|text| Value::parse(&text)) {
            // Maybe from a version with other needs.
            saved.values = values.into_iter().filter(|(name, value)| saved.check(name, value).is_ok()).collect();
        }
        saved.file = Some(file);
        Ok(saved)
    }

    /// Without what was saved, which also finds what's wrong in the needs.
    pub fn new(needs: &Value) -> Result<Self, String> {
        let Value::Object(needs) = needs else { return Err("The widget doesn’t say what it needs.".into()) };
        let is_ours = |need: &Value| is_setting(need) || need.get("type").text() == "storage";
        let needs: Vec<_> = needs.iter().filter(|(_, need)| is_ours(need)).cloned().collect();
        for (name, need) in &needs {
            let is_fine = match need.get("type").text() {
                "storage" => Shape::read(need.get("shape"))?.pick(need.get("default"), PICKED).is_some(),
                "setting.text" | "setting.number" | "setting.toggle" | "setting.secret" => true,
                "setting.choice" => {
                    let options = need.get("options").list();
                    !options.is_empty() && options.iter().all(|option| !option.text().is_empty())
                }
                _ => false,
            };
            let is_titled = !is_setting(need) || !need.get("title").text().trim().is_empty();
            let default = need.get("default");
            let is_default = *default == Value::Null || !is_setting(need) || check(need, default).is_ok();
            if !is_fine || !is_titled || !is_default || (is_secret(need) && *default != Value::Null) {
                return Err(format!("“{name}” isn’t a setting or storage that this version knows."));
            }
        }
        Ok(Self { file: None, needs, values: Vec::new() })
    }

    #[cfg(test)]
    pub fn for_test(needs: &str) -> Self {
        Self::new(&Value::parse(needs).unwrap()).unwrap()
    }

    fn need(&self, name: &str) -> &Value {
        self.needs.iter().find(|(other, _)| other == name).map_or(&Value::Null, |(_, need)| need)
    }

    pub fn settings(&self) -> impl Iterator<Item = &(String, Value)> {
        self.needs.iter().filter(|(_, need)| is_setting(need))
    }

    pub fn title(&self, name: &str) -> String {
        self.need(name).get("title").text().to_string()
    }

    /// Nothing for a secret, other than whether there is one.
    pub fn value(&self, name: &str) -> Value {
        let need = self.need(name);
        let saved = self.values.iter().find(|(other, _)| other == name).map(|(_, value)| value.clone());
        if is_secret(need) {
            return Value::Bool(saved.is_some());
        }
        saved.unwrap_or_else(|| match (need.get("type").text(), need.get("default")) {
            ("setting.toggle", Value::Null) => Value::Bool(false),
            ("setting.choice", Value::Null) => need.get("options").list()[0].clone(),
            ("setting.text", Value::Null) => Value::Text(String::new()),
            (_, default) => default.clone(),
        })
    }

    /// What the script gets, which is never a secret.
    pub fn for_script(&self) -> Vec<(String, Value)> {
        let open = self.needs.iter().filter(|(_, need)| !is_secret(need));
        open.map(|(name, _)| (name.clone(), self.value(name))).collect()
    }

    /// For a hole in a web request.
    pub fn fill(&self, name: &str) -> Option<String> {
        let need = self.need(name);
        if !is_secret(need) {
            return is_setting(need).then(|| self.value(name).show());
        }
        let (_, secret) = self.values.iter().find(|(other, _)| other == name)?;
        unprotect(secret.text())
    }

    /// All that web requests could be filled in with, to see what changed.
    pub fn fills(&self) -> Vec<(String, Option<String>)> {
        self.settings().map(|(name, _)| (name.clone(), self.fill(name))).collect()
    }

    /// Whether there's a setting that has nothing yet, and no default.
    pub fn is_incomplete(&self) -> bool {
        self.settings().any(|(name, need)| match need.get("type").text() {
            "setting.secret" => self.value(name) == Value::Bool(false),
            "setting.text" | "setting.number" => {
                *need.get("default") == Value::Null && self.value(name).show().is_empty()
            }
            _ => false,
        })
    }

    fn check(&self, name: &str, value: &Value) -> Result<(), String> {
        check(self.need(name), value)
    }

    /// Changes a setting, or something that the widget stores. Not saved yet.
    pub fn set(&mut self, name: &str, value: Value) -> Result<(), String> {
        self.check(name, &value)?;
        let mut value = value;
        if is_secret(self.need(name)) {
            if value.text().len() > LONGEST_SECRET {
                return Err("That key is too long.".into());
            }
            value = Value::Text(protect(value.text()).ok_or("The key can’t be saved.")?);
        } else if self.need(name).get("type").text() == "storage" {
            // Only what's in the shape, as for anything else that a script can put somewhere.
            value = Shape::read(self.need(name).get("shape"))?.pick(&value, PICKED).ok_or("That can’t be stored.")?;
            self.check(name, &value)?; // it can be larger, with what was missing
        }
        self.values.retain(|(other, _)| other != name);
        self.values.push((name.into(), value));
        Ok(())
    }

    /// All of them, or none if one isn't right.
    pub fn set_all(&mut self, all: Vec<(String, Value)>) -> Result<(), String> {
        let before = self.values.clone();
        let result = all.into_iter().try_for_each(|(name, value)| self.set(&name, value));
        if result.is_err() {
            self.values = before;
        }
        result
    }

    /// Only storage. The script can't change settings.
    pub fn store(&mut self, name: &str, value: &Value) -> Result<(), String> {
        if self.need(name).get("type").text() != "storage" {
            return Err(format!("“{name}” isn’t storage."));
        }
        self.set(name, value.clone())
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(file) = &self.file else { return Ok(()) };
        // Written next to it first, so that a crash can't leave half a file.
        let new = file.with_extension("new");
        let folder = file.parent().unwrap_or(file);
        std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&new, Value::Object(self.values.clone()).json()))
            .and_then(|()| std::fs::rename(&new, file))
            .map_err(|error| format!("The settings can’t be saved: {error}"))
    }
}

fn check(need: &Value, value: &Value) -> Result<(), String> {
    let is_short = |text: &str| text.len() <= LONGEST_SETTING;
    let limit = |name: &str| need.get(name).number();
    let is_fine = match (need.get("type").text(), value) {
        ("setting.text", Value::Text(text)) => is_short(text),
        // Longer when it's encrypted.
        ("setting.secret", Value::Text(text)) => !text.is_empty() && text.len() <= 3 * LONGEST_SECRET,
        ("setting.toggle", Value::Bool(_)) => true,
        ("setting.choice", value) => need.get("options").list().contains(value),
        ("setting.number", Value::Number(number)) => {
            if limit("min").is_some_and(|least| *number < least) || limit("max").is_some_and(|most| *number > most) {
                let part = |name: &str, word: &str| limit(name).map(|limit| format!(" {word} {limit}")).unwrap_or_default();
                let (title, least, most) = (need.get("title").text(), part("min", "from"), part("max", "up to"));
                return Err(format!("“{title}” has to be a number{least}{most}."));
            }
            true
        }
        ("storage", value) => {
            if value.json().len() > MOST_STORED {
                return Err("The widget wants to store too much.".into());
            }
            Shape::read(need.get("shape"))?.pick(value, PICKED).is_some()
        }
        _ => false,
    };
    is_fine.then_some(()).ok_or(format!("“{}” can’t be that.", need.get("title").text()))
}

/// Encrypted by Windows, so that only this user can read it.
fn protect(text: &str) -> Option<String> {
    let input = CRYPT_INTEGER_BLOB { cbData: text.len() as u32, pbData: text.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe { CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output) }.ok()?;
    let bytes = take(output);
    let bytes = CryptographicBuffer::CreateFromByteArray(&bytes).ok()?;
    CryptographicBuffer::EncodeToHexString(&bytes).ok().map(|text| text.to_string())
}

fn unprotect(text: &str) -> Option<String> {
    let buffer = CryptographicBuffer::DecodeFromHexString(&HSTRING::from(text)).ok()?;
    let mut bytes = windows::core::Array::new();
    CryptographicBuffer::CopyToByteArray(&buffer, &mut bytes).ok()?;
    let input = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe { CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output) }.ok()?;
    String::from_utf8(take(output)).ok()
}

fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let bytes = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(blob.pbData.cast())));
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEEDS: &str = r#"{
        "city": {"type":"setting.text","title":"City","default":"Delft"},
        "days": {"type":"setting.number","title":"Days","min":1,"max":7},
        "unit": {"type":"setting.choice","title":"Unit","options":["C","F"]},
        "key": {"type":"setting.secret","title":"Key"},
        "best": {"type":"storage","shape":{"object":{"score":"number"}},"default":{"score":0}},
        "now": {"type":"clock"}
    }"#;
    fn text(text: &str) -> Value {
        Value::Text(text.into())
    }

    #[test]
    fn secrets_stay_out_of_the_script_and_the_file() {
        let mut saved = Saved::for_test(NEEDS);
        assert!(saved.is_incomplete());
        saved.set("key", text("s3cret")).unwrap();
        saved.set("days", Value::Number(3.0)).unwrap();
        assert!(!saved.is_incomplete());
        assert_eq!(saved.fill("key").as_deref(), Some("s3cret"));
        assert!(!Value::Object(saved.values.clone()).json().contains("s3cret"));
        let given = Value::Object(saved.for_script());
        assert_eq!(given.json(), r#"{"city":"Delft","days":3,"unit":"C","best":{"score":0}}"#);
        assert_eq!(saved.value("key"), Value::Bool(true));
    }

    #[test]
    fn only_storage_is_for_the_script() {
        let mut saved = Saved::for_test(NEEDS);
        let score = |json: &str| Value::parse(json).unwrap();
        saved.store("best", &score(r#"{"score":5,"more":"x"}"#)).unwrap();
        assert_eq!(saved.value("best").json(), r#"{"score":5}"#);
        assert!(saved.store("best", &text("x")).is_err());
        assert!(saved.store("city", &text("x")).is_err());
        assert!(saved.store("key", &text("x")).is_err());
        assert!(saved.store("new", &text("x")).is_err());
        // What's filled in counts too, or it would be gone the next time.
        let fields = (0..20).map(|n| format!(r#""{n}{}":{{"maybe":"text"}}"#, "x".repeat(50))).collect::<Vec<_>>().join(",");
        let needs = format!(r#"{{"a":{{"type":"storage","shape":{{"list":{{"object":{{{fields}}}}}}},"default":[]}}}}"#);
        let many = Value::parse(&format!("[{}]", vec!["{}"; 500].join(","))).unwrap();
        assert!(Saved::for_test(&needs).store("a", &many).is_err());
        assert!(saved.fill("best").is_none() && saved.fill("now").is_none());
    }

    #[test]
    fn settings_are_checked() {
        let mut saved = Saved::for_test(NEEDS);
        assert_eq!(saved.set("days", Value::Number(8.0)).unwrap_err(), "“Days” has to be a number from 1 up to 7.");
        assert!(saved.set_all(vec![("city".into(), text("Ede")), ("days".into(), Value::Number(8.0))]).is_err());
        assert_eq!(saved.value("city"), text("Delft"));
        assert!(saved.set("unit", text("K")).is_err());
        assert!(saved.set("city", text(&"x".repeat(301))).is_err());
        for need in [
            r#"{"a":{"type":"setting.text"}}"#,
            r#"{"a":{"type":"setting.choice","title":"A","options":[]}}"#,
            r#"{"a":{"type":"setting.secret","title":"A","default":"x"}}"#,
            r#"{"a":{"type":"setting.password","title":"A"}}"#,
            r#"{"a":{"type":"storage","shape":"number","default":"x"}}"#,
        ] {
            assert!(Saved::new(&Value::parse(need).unwrap()).is_err(), "{need}");
        }
    }
}
