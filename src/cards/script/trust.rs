//! Whether a widget may run here: who signed it, whether it's blocked, and what the user
//! agreed to. All of that is kept outside the folder of the widget.

use super::super::value::Value;
use super::sign::{self, Signer};
use super::{Package, grants};
pub use grants::{can_leak, describe};
use crate::http;
use crate::start::catalog::sha256;
use std::path::PathBuf;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::w;
use std::time::{Duration, SystemTime};

const LIST: &str = "https://raw.githubusercontent.com/driftglass-tb/driftglass/main/extensions/blocked.json";
pub const NOTHING: &str = "It can’t see or do anything outside its own window.";
pub const LEAK: &str = "It could put what it reads in a link that you click.";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    /// Built on this PC.
    Own,
    /// Someone at Driftglass looked at exactly this one.
    Catalog,
    /// Built by our workflow, and nobody looked at it.
    Signed,
}

pub struct Origin {
    pub level: Level,
    /// Stays the same between versions, and nobody else can have it.
    pub identity: String,
    /// The name of whoever made it.
    pub publisher: String,
    key: String,
    publisher_id: f64,
    package: String,
}

impl Origin {
    /// For what's kept about it, and its container. It says nothing by itself.
    pub fn private_name(&self) -> String {
        private_name(&self.identity)
    }
}

pub fn private_name(identity: &str) -> String {
    sha256(identity.as_bytes()).map(|hash| hash[..32].to_string()).unwrap_or_default()
}

/// Where a package is from. An error if it can't be used here at all.
pub fn origin(package: &Package, signature: &str, remembered: &Remembered) -> Result<Origin, String> {
    from_signer(package, sign::check(package.manifest_text.as_bytes(), signature)?, remembered)
}

pub fn from_signer(package: &Package, signer: Signer, remembered: &Remembered) -> Result<Origin, String> {
    let manifest = &package.manifest;
    let is_fine = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    let id = manifest.get("id").text();
    if id.is_empty() || id.len() > 40 || !id.chars().all(is_fine) {
        return Err("The id of this widget isn’t right.".into());
    }
    let hash = sha256(package.manifest_text.as_bytes()).map_err(|error| error.message())?;
    let (publisher, name) = (manifest.get("publisher").get("id").number(), manifest.get("publisher").get("name").text());
    Ok(match (signer, publisher) {
        // Whatever publisher it says, it isn't theirs.
        (Signer::Own, _) => Origin {
            level: Level::Own,
            identity: format!("own/{id}"),
            publisher: "you".into(),
            key: String::new(),
            publisher_id: 0.0,
            package: hash,
        },
        (Signer::Us(key), Some(publisher)) if publisher > 0.0 && !name.is_empty() => Origin {
            level: if remembered.catalog.contains(&hash) { Level::Catalog } else { Level::Signed },
            identity: format!("github/{publisher}/{id}"),
            publisher: name.into(),
            key,
            publisher_id: publisher,
            package: hash,
        },
        _ => return Err("This widget doesn’t say who made it.".into()),
    })
}

/// What was agreed to and what came from the catalog, in `widgets.json`.
#[derive(Default)]
pub struct Remembered {
    file: PathBuf,
    /// The widget, whether it was reviewed then, and its needs.
    agreed: Vec<(String, bool, Value)>,
    /// Packages, by the checksum of their `widget.json`.
    catalog: Vec<String>,
    /// Which widget is in a folder, for when that can't be read anymore.
    folders: Vec<(String, String)>,
}

/// So that two programs don't change it at the same time, and lose what the other did.
pub struct Lock(HANDLE);

impl Lock {
    /// The same thread can have more than one.
    pub fn wait() -> Result<Self, String> {
        unsafe {
            let mutex = CreateMutexW(None, false, w!("Local\\DriftglassWidgets")).map_err(|error| error.message())?;
            let result = WaitForSingleObject(mutex, 10_000);
            if result == WAIT_OBJECT_0 || result == WAIT_ABANDONED {
                return Ok(Self(mutex));
            }
            let _ = CloseHandle(mutex);
            Err("Something else is still busy with your widgets.".into())
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

fn folder() -> Result<PathBuf, String> {
    let folder = std::env::var_os("APPDATA").ok_or("There’s no folder for settings.")?;
    Ok(PathBuf::from(folder).join("Driftglass"))
}

impl Remembered {
    pub fn load() -> Result<Self, String> {
        Ok(Self::read(folder()?.join("widgets.json")))
    }

    fn read(file: PathBuf) -> Self {
        let json = std::fs::read_to_string(&file).ok().and_then(|text| Value::parse(&text)).unwrap_or(Value::Null);
        let agreed = json.get("agreed").list().iter();
        let agreed = agreed.map(|one| (one.get("widget").text().into(), one.get("reviewed").is_true(), one.get("needs").clone()));
        let catalog = json.get("catalog").list().iter().map(|hash| hash.text().to_string());
        let folders = json.get("folders").list().iter();
        let folders = folders.map(|one| (one.get("folder").text().into(), one.get("widget").text().into())).collect();
        Self { agreed: agreed.collect(), catalog: catalog.collect(), folders, file }
    }

    /// Changes what's in the file now, which can be more than what was read before.
    pub fn change(work: impl FnOnce(&mut Self)) -> Result<(), String> {
        let _lock = Lock::wait()?;
        let mut now = Self::load()?;
        work(&mut now);
        now.save()
    }

    pub fn put_in(&mut self, folder: &str, widget: &str) {
        self.folders.retain(|(other, _)| !other.eq_ignore_ascii_case(folder));
        self.folders.push((folder.into(), widget.into()));
    }

    pub fn is_in(&self, folder: &str) -> Option<&str> {
        let found = self.folders.iter().find(|(other, _)| other.eq_ignore_ascii_case(folder));
        found.map(|(_, widget)| widget.as_str())
    }

    /// What was agreed to before for this widget.
    pub fn before(&self, origin: &Origin) -> Option<&Value> {
        self.agreed.iter().rev().find(|(widget, ..)| *widget == origin.identity).map(|(.., needs)| needs)
    }

    /// Whether it can run without asking.
    pub fn allows(&self, origin: &Origin, needs: &Value) -> bool {
        let agreed = |(widget, reviewed, old): &(String, bool, Value)| {
            // Who agreed to a reviewed one didn't get the warning for one that isn't.
            *widget == origin.identity && (!reviewed || origin.level == Level::Catalog) && grants::covers(old, needs)
        };
        origin.level == Level::Own || self.agreed.iter().any(agreed)
    }

    pub fn agree(&mut self, origin: &Origin, needs: &Value) {
        let reviewed = origin.level == Level::Catalog;
        self.agreed.retain(|(widget, was_reviewed, _)| *widget != origin.identity || *was_reviewed != reviewed);
        self.agreed.push((origin.identity.clone(), reviewed, needs.clone()));
    }

    /// It came from the catalog.
    pub fn approve(&mut self, package: &str) {
        if !self.catalog.iter().any(|hash| hash == package) {
            self.catalog.push(package.into());
        }
    }

    /// `widget` is only given if it isn't in another folder too.
    pub fn forget(&mut self, folder: &str, widget: Option<&str>) {
        self.folders.retain(|(other, _)| !other.eq_ignore_ascii_case(folder));
        self.agreed.retain(|(other, ..)| Some(other.as_str()) != widget);
    }

    fn save(&self) -> Result<(), String> {
        let agreed = self.agreed.iter().map(|(widget, reviewed, needs)| {
            let widget = ("widget", Value::Text(widget.clone()));
            Value::object([widget, ("reviewed", Value::Bool(*reviewed)), ("needs", needs.clone())])
        });
        let catalog = self.catalog.iter().map(|hash| Value::Text(hash.clone()));
        let folders = self.folders.iter().map(|(folder, widget)| {
            Value::object([("folder", Value::Text(folder.clone())), ("widget", Value::Text(widget.clone()))])
        });
        let all = [
            ("agreed", Value::List(agreed.collect())),
            ("catalog", Value::List(catalog.collect())),
            ("folders", Value::List(folders.collect())),
        ];
        write(&self.file, &Value::object(all).json())
    }
}

/// Written next to it first, so that a crash can't leave half a file.
fn write(file: &std::path::Path, text: &str) -> Result<(), String> {
    let new = file.with_extension(format!("{}.new", std::process::id()));
    std::fs::create_dir_all(file.parent().unwrap_or(file))
        .and_then(|()| std::fs::write(&new, text))
        .and_then(|()| std::fs::rename(&new, file))
        .map_err(|error| format!("{} can’t be saved: {error}", file.display()))
}

// ---------------------------------------------------------------- the block list

/// Keys, publishers, widgets and packages that may not run anymore.
pub struct Blocked(Value);

impl Blocked {
    /// The last one that arrived, and whether it's time for a new one.
    pub fn saved() -> Option<(Self, bool)> {
        let file = folder().ok()?.join("blocked.json");
        let when = file.metadata().and_then(|data| data.modified()).ok()?;
        let list = Self::read(&std::fs::read_to_string(file).ok()?)?;
        let age = SystemTime::now().duration_since(when).unwrap_or(DAY);
        Some((list, age >= DAY))
    }

    pub fn fetch() -> Result<(), String> {
        #[cfg(debug_assertions)]
        let text = match std::env::var_os("DRIFTGLASS_BLOCKED") {
            Some(file) => std::fs::read_to_string(file).map_err(|error| error.to_string()),
            None => http::get_url(LIST).map_err(|error| error.message()),
        };
        #[cfg(not(debug_assertions))]
        let text = http::get_url(LIST).map_err(|error| error.message());
        let text = text.map_err(|error| format!("Driftglass can’t check if this widget is blocked: {error}"))?;
        Self::read(&text).ok_or("The list of blocked widgets can’t be read.")?;
        write(&folder()?.join("blocked.json"), &text)
    }

    /// Not if a part is missing, because then something else arrived.
    fn read(text: &str) -> Option<Self> {
        let json = Value::parse(text)?;
        let is_whole = ["keys", "publishers", "widgets", "packages"].iter().all(|name| matches!(json.get(name), Value::List(_)));
        is_whole.then_some(Self(json))
    }

    pub fn has(&self, origin: &Origin) -> bool {
        let has = |list: &str, value: Value| self.0.get(list).list().contains(&value);
        let text = |text: &str| Value::Text(text.into());
        origin.level != Level::Own
            && (has("keys", text(&origin.key))
                || has("publishers", Value::Number(origin.publisher_id))
                || has("widgets", text(&origin.identity))
                || has("packages", text(&origin.package)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::sign::tests::TestKey;
    use super::*;

    const NEEDS: &str = r#"{"cpu":{"type":"system.cpu"}}"#;
    const MORE: &str = r#"{"cpu":{"type":"system.cpu"},"copy":{"type":"copy"}}"#;

    fn package(version: &str, needs: &str) -> Package {
        let text = format!(
            r#"{{"format":1,"id":"a","version":"{version}","publisher":{{"id":7,"name":"someone"}},"needs":{needs}}}"#
        );
        Package { manifest: Value::parse(&text).unwrap(), manifest_text: text, script: String::new() }
    }
    fn signed(package: &Package, remembered: &Remembered) -> Origin {
        from_signer(package, Signer::Us("key".into()), remembered).unwrap()
    }
    fn hash(package: &Package) -> String {
        sha256(package.manifest_text.as_bytes()).unwrap()
    }

    /// Every row of the table in docs/widget-platform.md.
    #[test]
    fn trusts_who_it_should() {
        let mut remembered = Remembered { file: std::env::temp_dir().join(format!("driftglass-trust-{}.json", std::process::id())), ..Default::default() };
        let (one, two, more) = (package("1", NEEDS), package("2", NEEDS), package("3", MORE));

        // Your own build runs, and is something else than the one it says it is.
        let own = from_signer(&one, Signer::Own, &remembered).unwrap();
        assert_eq!((own.level, own.identity.as_str()), (Level::Own, "own/a"));
        assert!(remembered.allows(&own, &one.manifest.get("needs").clone()));

        // From the catalog, after showing what it needs.
        remembered.catalog.push(hash(&one));
        let origin = signed(&one, &remembered);
        assert_eq!((origin.level, origin.identity.as_str()), (Level::Catalog, "github/7/a"));
        assert!(!remembered.allows(&origin, one.manifest.get("needs")));
        remembered.agree(&origin, one.manifest.get("needs"));
        assert!(remembered.allows(&origin, one.manifest.get("needs")));

        // Another build of it isn't reviewed, so that gets the warning.
        let newer = signed(&two, &remembered);
        assert_eq!(newer.level, Level::Signed);
        assert!(!remembered.allows(&newer, two.manifest.get("needs")));
        remembered.agree(&newer, two.manifest.get("needs"));
        remembered.put_in("A-7", &origin.identity);
        remembered.save().unwrap();
        let remembered = Remembered::read(remembered.file.clone());
        assert!(remembered.allows(&newer, two.manifest.get("needs")));
        assert!(remembered.allows(&origin, one.manifest.get("needs")));
        assert_eq!(remembered.is_in("a-7"), Some("github/7/a"));

        // Asking for more is something new to agree to.
        assert!(!remembered.allows(&signed(&more, &remembered), more.manifest.get("needs")));
        let _ = std::fs::remove_file(&remembered.file);
    }

    /// A folder from someone else can say anything, also what only we should.
    #[test]
    fn a_folder_cannot_speak_for_itself() {
        let key = TestKey::new("folder");
        let package = package("1", NEEDS);
        let signature = key.sign(package.manifest_text.as_bytes());
        // The key of another PC, which isn't the one of this PC.
        assert!(origin(&package, &signature, &Remembered::default()).is_err());
        assert!(origin(&package, "", &Remembered::default()).is_err());
        let nobody = Package { manifest: Value::parse(r#"{"id":"a"}"#).unwrap(), manifest_text: String::new(), script: String::new() };
        assert!(from_signer(&nobody, Signer::Us("key".into()), &Remembered::default()).is_err());
    }

    #[test]
    fn blocks_what_is_on_the_list() {
        let (package, remembered) = (package("1", NEEDS), Remembered::default());
        let (origin, own) = (signed(&package, &remembered), from_signer(&package, Signer::Own, &remembered).unwrap());
        let list = |keys: &str, publishers: &str, widgets: &str, packages: &str| {
            Blocked::read(&format!(r#"{{"keys":[{keys}],"publishers":[{publishers}],"widgets":[{widgets}],"packages":[{packages}]}}"#)).unwrap()
        };
        assert!(!list("", "", "", "").has(&origin));
        assert!(!list(r#""other""#, "8", r#""github/7/b""#, "").has(&origin));
        for blocked in [
            list(r#""key""#, "", "", ""),
            list("", "7", "", ""),
            list("", "", r#""github/7/a""#, ""),
            list("", "", "", &format!("\"{}\"", hash(&package))),
        ] {
            assert!(blocked.has(&origin) && !blocked.has(&own));
        }
        assert!(Blocked::read("{}").is_none() && Blocked::read("404: Not Found").is_none());
        assert!(Blocked::read(include_str!("../../../extensions/blocked.json")).is_some());
    }
}
