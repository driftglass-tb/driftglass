//! The widgets that are here, and getting more of them from the catalog.

use super::super::value::Value;
use super::trust::{self, Level, Origin, Remembered};
use super::{MANIFEST, Package, SCRIPT, SIGNATURE, saved};
use crate::http;
use crate::start::catalog::{self, sha256};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Isolation::DeleteAppContainerProfile;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
use windows::core::{HSTRING, Owned};

/// Where our workflow puts what it signed.
const RELEASES: &str = "https://github.com/driftglass-tb/widget-builds/releases/download";

pub fn folder() -> Result<PathBuf, String> {
    let folder = std::env::var_os("APPDATA").ok_or("There’s no folder for widgets.")?;
    Ok(PathBuf::from(folder).join("Driftglass\\widgets"))
}

/// The folder of one, by its name.
pub fn find(name: &str) -> Result<PathBuf, String> {
    let folder = folder()?.join(name);
    if catalog::is_file_name(name) && folder.is_dir() { Ok(folder) } else { Err("That widget is gone.".into()) }
}

/// A folder in there, and what's wrong with it if it can't be used.
pub struct Installed {
    pub name: String,
    pub found: Result<(Package, Origin), String>,
}

pub fn all() -> Vec<Installed> {
    let remembered = Remembered::load().unwrap_or_default();
    let folders = folder().and_then(|folder| std::fs::read_dir(folder).map_err(|error| error.to_string()));
    let folders = folders.into_iter().flatten().flatten().filter(|entry| entry.path().is_dir());
    let names = folders.filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| catalog::is_file_name(name));
    let mut all: Vec<Installed> = names
        .map(|name| {
            let read = || {
                let folder = find(&name)?;
                let package = Package::read(&folder)?;
                let origin = trust::origin(&package, &super::signature(&folder)?, &remembered)?;
                Ok((package, origin))
            };
            let found = read();
            Installed { name, found }
        })
        .collect();
    all.sort_by_key(|widget| widget.name.to_lowercase());
    all
}

/// For the settings and the widgets panel.
pub fn list() -> String {
    let text = |text: &str| Value::Text(text.into());
    let all = all().into_iter().map(|Installed { name, found }| {
        let mut fields = vec![("name".to_string(), text(&name))];
        let mut add = |name: &str, value: Value| fields.push((name.into(), value));
        match found {
            Ok((Package { manifest, .. }, origin)) => {
                for name in ["title", "description", "version"] {
                    add(name, manifest.get(name).clone());
                }
                let level = match origin.level {
                    Level::Own => "own",
                    Level::Catalog => "catalog",
                    Level::Signed => "signed",
                };
                add("level", text(level));
                add("publisher", text(&origin.publisher));
                add("needs", describe(manifest.get("needs")));
            }
            Err(error) => add("error", text(&error)),
        }
        Value::Object(fields)
    });
    Value::List(all.collect()).json()
}

fn describe(needs: &Value) -> Value {
    let mut lines: Vec<String> = Vec::new();
    for line in trust::describe(needs, None) {
        // Without the fields, some are the same or only go on about the last one.
        if !lines.contains(&line.what) && !line.what.ends_with(", and also") {
            lines.push(line.what);
        }
    }
    Value::List(lines.into_iter().map(Value::Text).collect())
}

// ---------------------------------------------------------------- the catalog

/// One in the catalog. It says exactly which package was approved.
struct Item {
    /// As in `Origin`.
    identity: String,
    /// Of its release, such as `12345.clock.1.0`.
    tag: String,
    /// Its folder here, if it's new.
    name: String,
    hash: String,
    json: Value,
}

/// Skips what this version doesn't understand.
fn read(list: &[u8]) -> Result<Vec<Item>, String> {
    let list = std::str::from_utf8(list).ok().and_then(Value::parse).ok_or("The catalog can't be read.")?;
    Ok(list.get("widgets").list().iter().filter_map(read_item).collect())
}

fn read_item(json: &Value) -> Option<Item> {
    let publisher = json.get("publisher");
    let (id, owner, number) = (json.get("id").text(), publisher.get("name").text(), publisher.get("id").number()?);
    let hash = json.get("sha256").text();
    // As the workflow calls it. An id can't have dots, so this can only be one widget.
    let (tag, name) = (format!("{number}.{id}.{}", json.get("version").text()), format!("{id}-{number}"));
    let is_fine = number > 0.0 && number.fract() == 0.0 && !id.contains('.') && !id.is_empty() && !owner.is_empty() && hash.len() == 64;
    // These become part of an address and of a path.
    let is_fine = is_fine && catalog::is_file_name(&tag) && catalog::is_file_name(&name);
    is_fine.then(|| Item { identity: format!("github/{number}/{id}"), tag, name, hash: hash.into(), json: json.clone() })
}

/// Everything in it, each with a `state`: new, installed, update, or newer if what's here
/// is a later version. One that was put here by hand is new, because it isn't reviewed.
pub fn offers() -> Result<String, String> {
    let (installed, remembered) = (all(), Remembered::load()?);
    let offers = read(&catalog::fetch(catalog::LIST)?)?.into_iter().map(|item| {
        let mine = choose(&installed, &item.identity, &remembered).and_then(|widget| widget.found.as_ref().ok());
        let state = match mine {
            Some((package, origin)) if hash_of(package) == item.hash => {
                if origin.level == Level::Catalog { "installed" } else { "new" }
            }
            Some((package, _)) if version(&package.manifest) > version(&item.json) => "newer",
            Some(_) => "update",
            None => "new",
        };
        let Value::Object(mut fields) = item.json else { return Value::Null };
        fields.retain(|(name, _)| name != "state" && name != "key");
        fields.push(("state".into(), Value::Text(state.into())));
        fields.push(("key".into(), Value::Text(item.identity)));
        Value::Object(fields)
    });
    Ok(Value::List(offers.collect()).json())
}

fn hash_of(package: &Package) -> String {
    sha256(package.manifest_text.as_bytes()).unwrap_or_default()
}

fn version(json: &Value) -> Vec<u32> {
    json.get("version").text().split('.').map(|part| part.parse().unwrap_or(0)).collect()
}

/// Where a widget is: the latest one, and the reviewed one of those. Or else a folder that
/// it was in, if what's there now can't be used.
fn choose<'a>(all: &'a [Installed], identity: &str, remembered: &Remembered) -> Option<&'a Installed> {
    let whole = all.iter().filter_map(|widget| Some((widget, widget.found.as_ref().ok()?)));
    let whole = whole.filter(|(_, (_, origin))| origin.identity == identity);
    let best = whole.max_by_key(|(_, (package, origin))| (version(&package.manifest), origin.level == Level::Catalog));
    let damaged = || all.iter().find(|widget| widget.found.is_err() && remembered.is_in(&widget.name) == Some(identity));
    best.map(|(widget, _)| widget).or_else(damaged)
}

/// Installs or updates one. If it needs something that wasn't agreed to yet, nothing happens
/// other than saying what that is, unless `agreed` is the package that was asked about.
pub fn install(key: &str, agreed: &str) -> Result<String, String> {
    let fetch = |address: &str| {
        http::get_bytes(address).map_err(|error| format!("Could not get the widget: {}", error.message()))
    };
    let list = catalog::fetch(catalog::LIST)?;
    let ready = match prepare(key, agreed, &list, Remembered::load()?, fetch, super::sign::check)? {
        Ok(ready) => ready,
        Err(question) => return Ok(question),
    };
    // From here on, nothing else changes any of them.
    let _lock = trust::Lock::wait()?;
    let all = all();
    let old = choose(&all, &ready.origin.identity, &Remembered::load()?).map(|widget| widget.name.clone());
    let name = old.clone().unwrap_or(ready.name.clone());
    replace(&folder()?, &name, old.is_some(), &ready)?;
    Remembered::change(|now| {
        now.approve(&ready.hash);
        now.agree(&ready.origin, ready.package.manifest.get("needs"));
        now.put_in(&name, &ready.origin.identity);
    })?;
    Ok("{}".into())
}

/// Everything of a widget, checked and agreed to.
struct Ready {
    package: Package,
    signature: String,
    origin: Origin,
    hash: String,
    name: String,
}

/// The inner error is a question for the user.
fn prepare(
    key: &str,
    agreed: &str,
    list: &[u8],
    mut remembered: Remembered,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
    check: impl Fn(&[u8], &str) -> Result<super::sign::Signer, String>,
) -> Result<Result<Ready, String>, String> {
    let item = read(list)?.into_iter().find(|item| item.identity == key).ok_or("That's no longer in the catalog.")?;
    let get = |name: &str| {
        let bytes = fetch(&format!("{RELEASES}/{}/{name}", item.tag))?;
        String::from_utf8(bytes).map_err(|_| "The widget can’t be read.".to_string())
    };
    let manifest = get(MANIFEST)?;
    if sha256(manifest.as_bytes()).map_err(|error| error.message())? != item.hash {
        return Err("This isn’t the version that was approved, so nothing was installed.".into());
    }
    let (package, signature) = (Package::new(manifest, get(SCRIPT)?)?, get(SIGNATURE)?);
    // Only here, until it's installed.
    remembered.approve(&item.hash);
    let signer = check(package.manifest_text.as_bytes(), &signature)?;
    let origin = trust::from_signer(&package, signer, &remembered)?;
    if origin.identity != item.identity || origin.level != Level::Catalog {
        return Err("This isn’t the widget that was approved, so nothing was installed.".into());
    }
    let needs = package.manifest.get("needs");
    if !remembered.allows(&origin, needs) && agreed != item.hash {
        return Ok(Err(ask(&remembered, &origin, needs, &item.hash)));
    }
    Ok(Ok(Ready { package, signature, origin, hash: item.hash, name: item.name }))
}

/// Puts it in place all at once, so that there's always a whole one. What else someone put
/// in the old folder is kept, next to the widgets.
fn replace(widgets: &Path, name: &str, is_update: bool, ready: &Ready) -> Result<(), String> {
    let show = |error: std::io::Error| format!("The widget can’t be saved: {error}");
    // Never used before, because what's kept in an old one is in the way.
    let when = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let aside = |what: &str| widgets.with_file_name(format!("widgets-{what}")).join(format!("{name}-{when}"));
    let (new, old, folder) = (aside("new"), aside("old"), widgets.join(name));
    std::fs::create_dir_all(widgets).map_err(show)?;
    std::fs::create_dir_all(&new).map_err(show)?;
    for (file, text) in [(SCRIPT, &ready.package.script), (MANIFEST, &ready.package.manifest_text), (SIGNATURE, &ready.signature)] {
        std::fs::write(new.join(file), text).map_err(show)?;
    }
    if is_update && folder.exists() {
        std::fs::create_dir_all(old.parent().unwrap_or(&old)).map_err(show)?;
        std::fs::rename(&folder, &old).map_err(show)?;
    } else if folder.exists() {
        let _ = std::fs::remove_dir_all(&new);
        return Err(format!("There’s already something else in the folder {name}."));
    }
    // Fails if something is there after all.
    if let Err(error) = std::fs::rename(&new, &folder) {
        let _ = std::fs::rename(&old, &folder);
        return Err(show(error));
    }
    for file in [SCRIPT, MANIFEST, SIGNATURE] {
        let _ = std::fs::remove_file(old.join(file));
    }
    // Only if there's nothing else in there.
    for empty in [&old, &aside("old").with_file_name(""), &aside("new").with_file_name("")] {
        let _ = std::fs::remove_dir(empty);
    }
    Ok(())
}

/// What someone has to agree to, which of that is new, and for which package that is.
fn ask(remembered: &Remembered, origin: &Origin, needs: &Value, hash: &str) -> String {
    let text = |text: &str| Value::Text(text.into());
    let lines = trust::describe(needs, remembered.before(origin)).into_iter().map(|line| {
        Value::object([("what", text(&line.what)), ("detail", text(&line.detail)), ("isNew", Value::Bool(line.is_new))])
    });
    let lines: Vec<Value> = lines.collect();
    let note = match (lines.is_empty(), trust::can_leak(needs)) {
        (true, _) => trust::NOTHING,
        (_, true) => trust::LEAK,
        _ => "",
    };
    Value::object([("package", text(hash)), ("lines", Value::List(lines)), ("note", text(note))]).json()
}

/// Remembers what's in a folder of ours, for when that gets damaged.
pub fn note(path: &Path, origin: &Origin, remembered: &Remembered) {
    let is_ours = folder().is_ok_and(|widgets| path.parent() == Some(&widgets));
    if let (true, Some(name)) = (is_ours, path.file_name().and_then(|name| name.to_str()))
        && remembered.is_in(name) != Some(origin.identity.as_str())
    {
        let _ = Remembered::change(|now| now.put_in(name, &origin.identity));
    }
}

/// Moves it to the Recycle Bin, and forgets everything about it.
pub fn remove(name: &str) -> Result<(), String> {
    let folder = find(name)?;
    let all = all();
    let identity = |widget: &Installed| widget.found.as_ref().ok().map(|(_, origin)| origin.identity.clone());
    let widget = all.iter().find(|widget| widget.name == name).and_then(identity);
    let widget = widget.or(Remembered::load()?.is_in(name).map(str::to_string));
    let is_elsewhere = all.iter().any(|other| other.name != name && identity(other) == widget);
    let widget = widget.filter(|_| !is_elsewhere);
    close(name)?;
    catalog::recycle(&folder)?;
    crate::settings::forget_open_widget(&format!("{}{name}", super::super::WIDGET));
    Remembered::change(|now| now.forget(name, widget.as_deref()))?;
    if let Some(widget) = widget {
        let own = trust::private_name(&widget);
        saved::forget(&own)?;
        let _ = unsafe { DeleteAppContainerProfile(&HSTRING::from(format!("Driftglass.{own}"))) };
    }
    Ok(())
}

/// Waits until it's gone if it's open, because it saves its settings then.
fn close(name: &str) -> Result<(), String> {
    unsafe {
        let title = HSTRING::from(format!("{}{name}", super::super::WIDGET));
        let Ok(window) = FindWindowW(super::super::CLASS, &title) else { return Ok(()) };
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) else { return Ok(()) };
        let process = Owned::new(process);
        let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        if WaitForSingleObject(*process, 5000) == WAIT_OBJECT_0 { Ok(()) } else { Err("Close the widget first.".into()) }
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::sign::{self, Signer};
    use super::*;

    /// The widgets in the catalog, from what our workflow published. In the list they only
    /// have to have a number of the publisher, an id and a version. Panics for what's wrong.
    pub fn approved(list: &str) -> Vec<String> {
        let list = Value::parse(list).unwrap();
        let widget = |item: &Value| {
            let number = item.get("publisher").get("id").number().unwrap();
            let tag = format!("{number}.{}.{}", item.get("id").text(), item.get("version").text());
            let get = |name: &str| {
                let address = format!("{RELEASES}/{tag}/{name}");
                let bytes = http::get_bytes(&address).unwrap_or_else(|error| panic!("{address}: {}", error.message()));
                String::from_utf8(bytes).unwrap()
            };
            let (package, signature) = (Package::new(get(MANIFEST), get(SCRIPT)).unwrap(), get(SIGNATURE));
            let signer = sign::check(package.manifest_text.as_bytes(), &signature).unwrap();
            let origin = trust::from_signer(&package, signer, &Remembered::default()).unwrap();
            assert_eq!(origin.identity, format!("github/{number}/{}", item.get("id").text()), "{tag}");
            let manifest = &package.manifest;
            let field = |name: &str| format!("      \"{name}\": {}", manifest.get(name).json());
            let mut fields: Vec<String> = ["publisher", "id", "version", "title", "description", "source"].map(field).into();
            fields.push(format!("      \"sha256\": \"{}\"", hash_of(&package)));
            format!("    {{\n{}\n    }}", fields.join(",\n"))
        };
        list.get("widgets").list().iter().map(widget).collect()
    }

    fn manifest(needs: &str, script: &str) -> String {
        let hash = sha256(script.as_bytes()).unwrap();
        format!(
            r#"{{"format":1,"id":"a","version":"1.0","publisher":{{"id":7,"name":"someone"}},"needs":{needs},"files":{{"widget.js":"{hash}"}}}}"#
        )
    }
    fn list(manifest: &str) -> String {
        let hash = sha256(manifest.as_bytes()).unwrap();
        format!(r#"{{"extensions":[],"widgets":[{{"id":"a","publisher":{{"id":7,"name":"someone"}},"version":"1.0","sha256":"{hash}"}}]}}"#)
    }

    #[test]
    fn reads_only_what_is_safe() {
        let good = list("x");
        let items = read(good.as_bytes()).unwrap();
        assert_eq!((items[0].identity.as_str(), items[0].tag.as_str()), ("github/7/a", "7.a.1.0"));
        for (from, to) in [
            (r#""id":"a""#, r#""id":"../a""#),
            (r#""version":"1.0""#, r#""version":"1.0/../x""#),
            (r#""id":7"#, r#""id":"7""#),
            (r#""sha256":""#, r#""sha256":"0"#),
        ] {
            assert_eq!(read(good.replace(from, to).as_bytes()).unwrap().len(), 0, "{to}");
        }
        assert!(read(b"nonsense").is_err());
        // What there is today, for versions that don't know about widgets.
        assert!(read(include_bytes!("../../../extensions/catalog.json")).is_ok());
    }

    #[test]
    fn nothing_is_installed_without_agreeing_or_if_it_differs() {
        let good = manifest(r#"{"cpu":{"type":"system.cpu"}}"#, "script");
        let list = list(&good);
        let try_as = |agreed: &str, manifest: &str, script: &str, signer: Option<Signer>| {
            let fetch = |address: &str| {
                assert!(address.starts_with("https://github.com/driftglass-tb/widget-builds/releases/download/7.a.1.0/"));
                Ok(if address.ends_with(MANIFEST) { manifest } else { script }.as_bytes().to_vec())
            };
            let check = |_: &[u8], _: &str| signer.clone().ok_or("not signed".to_string());
            prepare("github/7/a", agreed, list.as_bytes(), Remembered::default(), fetch, check)
        };
        let us = || Some(Signer::Us("key".into()));
        let try_it = |manifest: &str, script: &str, signer: Option<Signer>| try_as("", manifest, script, signer).map(|ready| ready.err());
        let hash = sha256(good.as_bytes()).unwrap();
        let asks = try_it(&good, "script", us()).unwrap().unwrap();
        assert_eq!(asks, format!(r#"{{"package":"{hash}","lines":[{{"what":"Sees how busy your PC is","detail":"","isNew":false}}],"note":""}}"#));
        // Agreeing is only for the package that it asked about.
        assert!(try_as("another", &good, "script", us()).unwrap().is_err());
        assert!(try_as(&hash, &good, "script", us()).unwrap().is_ok());
        assert!(try_it(&good, "changed", us()).is_err());
        assert!(try_it(&good.replace("1.0", "1.1"), "script", us()).unwrap_err().contains("approved"));
        assert!(try_it(&good, "script", None).is_err());
        assert!(try_it(&good, "script", Some(Signer::Own)).unwrap_err().contains("approved"));
        assert!(prepare("github/7/b", "", list.as_bytes(), Remembered::default(), |_| Err("".into()), |_, _| Err("".into())).is_err());
    }

    #[test]
    fn finds_the_right_one_of_a_widget() {
        let text = manifest("{}", "x");
        let make = |name: &str, version: &str, level: Level| {
            let package = Package::new(text.replace("1.0", version), "x".into()).unwrap();
            let mut origin = trust::from_signer(&package, Signer::Us("key".into()), &Remembered::default()).unwrap();
            origin.level = level;
            Installed { name: name.into(), found: Ok((package, origin)) }
        };
        let broken = |name: &str| Installed { name: name.into(), found: Err("x".into()) };
        let mut remembered = Remembered::default();
        remembered.put_in("c", "github/7/a");
        let name = |all: &[Installed]| choose(all, "github/7/a", &remembered).map(|widget| widget.name.clone());
        let all = [make("a", "1.0", Level::Signed), make("b", "1.10", Level::Signed), make("d", "1.10", Level::Catalog), broken("c")];
        assert_eq!(name(&all).as_deref(), Some("d"));
        assert_eq!(name(&[broken("a"), broken("c")]).as_deref(), Some("c"));
        // Something else is in that folder now.
        let mut other = make("c", "1.0", Level::Signed);
        other.found.as_mut().unwrap().1.identity = "github/8/b".into();
        assert_eq!(name(&[other]), None);
    }

    #[test]
    fn an_update_replaces_only_the_widget() {
        let root = std::env::temp_dir().join(format!("driftglass-installed-{}", std::process::id()));
        let widgets = root.join("widgets");
        let ready = |script: &str| {
            let package = Package::new(manifest("{}", script), script.into()).unwrap();
            let origin = trust::from_signer(&package, Signer::Us("key".into()), &Remembered::default()).unwrap();
            Ready { package, signature: "s".into(), origin, hash: String::new(), name: "a-7".into() }
        };
        let script = || std::fs::read_to_string(widgets.join("a-7").join(SCRIPT)).unwrap();
        replace(&widgets, "a-7", false, &ready("one")).unwrap();
        assert_eq!(script(), "one");
        // Something of someone else, also with other capitals.
        assert!(replace(&widgets, "A-7", false, &ready("two")).is_err());
        assert_eq!(script(), "one");
        std::fs::write(widgets.join("a-7/notes.txt"), "mine").unwrap();
        replace(&widgets, "a-7", true, &ready("two")).unwrap();
        assert_eq!(script(), "two");
        let mut old = std::fs::read_dir(root.join("widgets-old")).unwrap();
        let old = old.next().unwrap().unwrap().path();
        assert_eq!(std::fs::read_to_string(old.join("notes.txt")).unwrap(), "mine");
        assert!(!old.join(SCRIPT).exists() && !root.join("widgets-new").exists());
        // What was kept isn't in the way.
        std::fs::write(widgets.join("a-7/notes.txt"), "more").unwrap();
        replace(&widgets, "a-7", true, &ready("three")).unwrap();
        assert_eq!(script(), "three");
        std::fs::remove_dir_all(root).unwrap();
    }
}
