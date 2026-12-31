//! The widgets that are here, and getting more of them from the catalog.

use super::super::value::Value;
use super::trust::{self, Level, Origin, Remembered};
use super::{MANIFEST, Package, SCRIPT, SIGNATURE, saved};
use crate::http;
use crate::start::catalog::{self, sha256};
use std::path::PathBuf;
use windows::Win32::Security::Isolation::DeleteAppContainerProfile;
use windows::core::HSTRING;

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

/// Everything in it, each with a `state`: new, installed or update.
pub fn offers() -> Result<String, String> {
    let installed = all();
    let offers = read(&catalog::fetch(catalog::LIST)?)?.into_iter().map(|item| {
        let mine = installed.iter().filter_map(|widget| widget.found.as_ref().ok());
        let mine = mine.filter(|(_, origin)| origin.identity == item.identity).map(|(package, _)| hash_of(package)).next();
        let state = match mine {
            None => "new",
            Some(hash) if hash == item.hash => "installed",
            Some(_) => "update",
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

/// Installs or updates one. If it needs something that wasn't agreed to yet, nothing
/// happens other than saying what that is, unless `agreed`.
pub fn install(key: &str, agreed: bool) -> Result<String, String> {
    let fetch = |address: &str| {
        http::get_bytes(address).map_err(|error| format!("Could not get the widget: {}", error.message()))
    };
    install_with(key, agreed, &catalog::fetch(catalog::LIST)?, Remembered::load()?, fetch, super::sign::check)
}

fn install_with(
    key: &str,
    agreed: bool,
    list: &[u8],
    mut remembered: Remembered,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
    check: impl Fn(&[u8], &str) -> Result<super::sign::Signer, String>,
) -> Result<String, String> {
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
    // From here on this package counts as reviewed, whatever folder it's in.
    remembered.approve(&item.hash);
    let signer = check(package.manifest_text.as_bytes(), &signature)?;
    let origin = trust::from_signer(&package, signer, &remembered)?;
    if origin.identity != item.identity || origin.level != Level::Catalog {
        return Err("This isn’t the widget that was approved, so nothing was installed.".into());
    }
    let needs = package.manifest.get("needs");
    if !remembered.allows(&origin, needs) {
        if !agreed {
            return Ok(ask(&remembered, &origin, needs));
        }
        remembered.agree(&origin, needs)?;
    }
    remembered.save()?;

    let existing = all().into_iter().find(|widget| {
        widget.found.as_ref().is_ok_and(|(_, origin)| origin.identity == item.identity && origin.level != Level::Own)
    });
    let folder = match existing {
        Some(widget) => folder()?.join(widget.name),
        None => {
            let folder = folder()?.join(&item.name);
            let is_other = |widget: Installed| widget.name == item.name && widget.found.is_ok();
            if all().into_iter().any(is_other) {
                return Err(format!("There’s already another widget in the folder {}.", item.name));
            }
            folder
        }
    };
    // Half of an update can't run: it wouldn't be what was signed.
    std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(folder.join(SCRIPT), &package.script))
        .and_then(|()| std::fs::write(folder.join(MANIFEST), &package.manifest_text))
        .and_then(|()| std::fs::write(folder.join(SIGNATURE), &signature))
        .map_err(|error| error.to_string())?;
    Ok("[]".into())
}

/// What someone has to agree to, and which of that is new.
fn ask(remembered: &Remembered, origin: &Origin, needs: &Value) -> String {
    let lines = trust::describe(needs, remembered.before(origin)).into_iter().map(|line| {
        let (what, detail) = (Value::Text(line.what), Value::Text(line.detail));
        Value::object([("what", what), ("detail", detail), ("isNew", Value::Bool(line.is_new))])
    });
    let mut lines: Vec<Value> = lines.collect();
    if lines.is_empty() {
        let nothing = "It can’t see or do anything outside its own window.";
        lines.push(Value::object([("nothing", Value::Text(nothing.into()))]));
    }
    Value::List(lines).json()
}

/// Moves it to the Recycle Bin, and forgets everything about it.
pub fn remove(name: &str) -> Result<(), String> {
    let folder = find(name)?;
    let origin = all().into_iter().find(|widget| widget.name == name).and_then(|widget| widget.found.ok());
    catalog::recycle(&folder)?;
    if let Some((_, origin)) = origin {
        Remembered::load()?.forget(&origin)?;
        let own = origin.private_name();
        saved::forget(&own);
        let _ = unsafe { DeleteAppContainerProfile(&HSTRING::from(format!("Driftglass.{own}"))) };
    }
    Ok(())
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
        let try_it = |manifest: &str, script: &str, signer: Option<Signer>| {
            let fetch = |address: &str| {
                assert!(address.starts_with("https://github.com/driftglass-tb/widget-builds/releases/download/7.a.1.0/"));
                Ok(if address.ends_with(MANIFEST) { manifest } else { script }.as_bytes().to_vec())
            };
            let check = |_: &[u8], _: &str| signer.clone().ok_or("not signed".to_string());
            install_with("github/7/a", false, list.as_bytes(), Remembered::default(), fetch, check)
        };
        let us = || Some(Signer::Us("key".into()));
        let asks = try_it(&good, "script", us()).unwrap();
        assert_eq!(asks, r#"[{"what":"Sees how busy your PC is","detail":"","isNew":false}]"#);
        assert!(try_it(&good, "changed", us()).is_err());
        assert!(try_it(&good.replace("1.0", "1.1"), "script", us()).unwrap_err().contains("approved"));
        assert!(try_it(&good, "script", None).is_err());
        assert!(try_it(&good, "script", Some(Signer::Own)).unwrap_err().contains("approved"));
        assert!(install_with("github/7/b", true, list.as_bytes(), Remembered::default(), |_| Err("".into()), |_, _| Err("".into())).is_err());
    }
}
