//! The catalog of approved extensions: `extensions/catalog.json` of this project on GitHub.
//!
//! It lists each one with its home repository, the commit that was approved and a checksum
//! of every file. Installing gets the files from that commit, and only if they match. A
//! test writes the list, and checks it against the repositories.

use super::extensions::{self, MANIFEST};
use crate::http;
use std::path::Path;
use windows::Data::Json::{JsonArray, JsonObject, JsonValue};
use windows::Security::Cryptography::Core::{HashAlgorithmNames, HashAlgorithmProvider};
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, PCWSTR};

const GITHUB: &str = "https://raw.githubusercontent.com";
pub const LIST: &str = "https://raw.githubusercontent.com/driftglass-tb/driftglass/main/extensions/catalog.json";
/// In the folder of what was installed from here: which files it got.
const RECEIPT: &str = ".catalog";
const MOST_FILES: usize = 20;

struct Item {
    id: String,
    /// Its home on GitHub, as `owner/name`.
    repo: String,
    commit: String,
    /// Where it is in there. Empty if that's not in a folder.
    folder: String,
    /// Name and checksum.
    files: Vec<(String, String)>,
    json: JsonObject,
}

impl Item {
    /// Of one of its files, as it was in the approved commit.
    fn address(&self, name: &str) -> String {
        let folder = if self.folder.is_empty() { String::new() } else { format!("{}/", self.folder) };
        format!("{GITHUB}/{}/{}/{folder}{name}", self.repo, self.commit)
    }

    fn receipt(&self) -> String {
        self.files.iter().map(|(name, hash)| format!("{hash} {name}\n")).collect()
    }

    fn state(&self, folder: &Path) -> &'static str {
        let own = folder.join(&self.id);
        if !own.exists() {
            return "new";
        }
        match std::fs::read_to_string(own.join(RECEIPT)) {
            Ok(receipt) if receipt == self.receipt() => "installed",
            Ok(_) => "update",
            Err(_) => "yours",
        }
    }
}

/// Gets the list, or a file of an extension.
pub fn fetch(address: &str) -> Result<Vec<u8>, String> {
    // For trying out changes to the list before they're merged.
    #[cfg(debug_assertions)]
    if let (LIST, Some(file)) = (address, std::env::var_os("DRIFTGLASS_CATALOG")) {
        return std::fs::read(file).map_err(|error| error.to_string());
    }
    http::get_bytes(address).map_err(|error| format!("Could not reach the catalog: {}", error.message()))
}

/// Everything in it as JSON, each with a `state`: new, installed, update, or yours if there's
/// a folder with that name from somewhere else.
pub fn list() -> Result<String, String> {
    let folder = extensions::folder().ok_or("There's no folder for extensions.")?;
    let list = JsonArray::new().map_err(|error| error.message())?;
    // This version has it built in.
    for item in read(&fetch(LIST)?)?.into_iter().filter(|item| item.id != extensions::TOOLKIT) {
        let add = || {
            let state = JsonValue::CreateStringValue(&HSTRING::from(item.state(&folder)))?;
            item.json.SetNamedValue(&HSTRING::from("state"), &state)?;
            list.Append(&JsonValue::Parse(&item.json.Stringify()?)?)
        };
        add().map_err(|error| error.message())?;
    }
    list.Stringify().map(|json| json.to_string()).map_err(|error| error.message())
}

/// Installs or updates one. New ones are turned on, and updated ones stay as they were.
pub fn install(id: &str) -> Result<(), String> {
    let folder = extensions::folder().ok_or("There's no folder for extensions.")?;
    install_in(&folder, id, fetch)
}

fn install_in(
    folder: &Path,
    id: &str,
    fetch: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let items = read(&fetch(LIST)?)?;
    let item = items.into_iter().find(|item| item.id == id).ok_or("That's no longer in the catalog.")?;
    let state = item.state(folder);
    if state == "yours" {
        return Err(format!("You already have your own extension in a folder called {id}."));
    }
    // Nothing is written until everything has arrived.
    let mut files = Vec::new();
    for (name, hash) in &item.files {
        let bytes = fetch(&item.address(name))?;
        if sha256(&bytes).map_err(|error| error.message())? != *hash {
            return Err("A file isn't the one that was approved, so nothing was installed.".into());
        }
        files.push((name, bytes));
    }
    let own = folder.join(id);
    let write = || {
        std::fs::create_dir_all(&own)?;
        // If this gets interrupted, it's an update that still has to be done.
        std::fs::write(own.join(RECEIPT), "unfinished")?;
        for (name, bytes) in &files {
            std::fs::write(own.join(name), bytes)?;
        }
        std::fs::write(own.join(RECEIPT), item.receipt())
    };
    write().map_err(|error: std::io::Error| error.to_string())?;
    if state == "new" { extensions::set_enabled_in(folder, id, true) } else { Ok(()) }
}

/// Moves the folder of an extension to the Recycle Bin.
pub fn remove(id: &str) -> Result<(), String> {
    let folder = extensions::folder().ok_or("There's no folder for extensions.")?;
    if !extensions::all().iter().any(|extension| extension.id == id) {
        return Err("That extension is gone.".into());
    }
    extensions::forget_in(&folder, id)?;
    recycle(&folder.join(id)).map_err(|error| format!("{error} It's turned off."))
}

/// Moves a folder to the Recycle Bin.
pub fn recycle(folder: &Path) -> Result<(), String> {
    // It takes a list that ends with an empty one.
    let path: Vec<u16> = folder.to_string_lossy().encode_utf16().chain([0, 0]).collect();
    let mut job = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(path.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    let result = unsafe { SHFileOperationW(&mut job) };
    if result == 0 && !job.fAnyOperationsAborted.as_bool() {
        Ok(())
    } else {
        Err("Could not remove its folder.".into())
    }
}

pub fn sha256(bytes: &[u8]) -> windows::core::Result<String> {
    let hasher = HashAlgorithmProvider::OpenAlgorithm(&HashAlgorithmNames::Sha256()?)?;
    let hash = hasher.HashData(&CryptographicBuffer::CreateFromByteArray(bytes)?)?;
    Ok(CryptographicBuffer::EncodeToHexString(&hash)?.to_string())
}

fn is_id(id: &str) -> bool {
    let is_fine = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    (1..=40).contains(&id.len()) && id.chars().all(is_fine)
}

/// Only plain names, so that nothing can end up in another folder.
pub fn is_file_name(name: &str) -> bool {
    let is_fine = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    (1..=60).contains(&name.len()) && !name.starts_with('.') && !name.ends_with('.') && name.chars().all(is_fine)
}

/// A repository as `owner/name`.
fn is_repo(repo: &str) -> bool {
    repo.split('/').count() == 2 && repo.split('/').all(is_file_name)
}

/// In full, because a branch or tag can get other files later.
fn is_commit(commit: &str) -> bool {
    commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit())
}

/// Skips what this version doesn't understand.
fn read(list: &[u8]) -> Result<Vec<Item>, String> {
    let json = JsonObject::Parse(&HSTRING::from(&*String::from_utf8_lossy(list)));
    let list = json.and_then(|json| json.GetNamedArray(&HSTRING::from("extensions")));
    let list = list.map_err(|_| "The catalog can't be read.")?;
    let items = (0..list.Size().unwrap_or(0)).filter_map(|index| read_item(list.GetObjectAt(index).ok()?));
    Ok(items.collect())
}

fn read_item(json: JsonObject) -> Option<Item> {
    let text = |json: &JsonObject, name: &str| json.GetNamedString(&HSTRING::from(name)).ok().map(|text| text.to_string());
    let (id, repo, commit) = (text(&json, "id")?, text(&json, "repo")?, text(&json, "commit")?);
    let folder = text(&json, "folder").unwrap_or_default();
    let list = json.GetNamedArray(&HSTRING::from("files")).ok()?;
    let mut files = Vec::new();
    for index in 0..list.Size().ok()? {
        let file = list.GetObjectAt(index).ok()?;
        // Nothing matches a checksum that's missing.
        files.push((text(&file, "name")?, text(&file, "sha256").unwrap_or_default()));
    }
    let is_fine = is_id(&id)
        && is_repo(&repo)
        && is_commit(&commit)
        && (folder.is_empty() || folder.split('/').all(is_file_name))
        && files.len() <= MOST_FILES
        && files.iter().all(|(name, _)| is_file_name(name))
        && files.iter().any(|(name, _)| name == MANIFEST);
    is_fine.then_some(Item { id, repo, commit, folder, files, json })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::quote;
    use std::cell::Cell;
    use std::path::PathBuf;

    /// The extensions that have this repository as their home.
    fn own() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("extensions")
    }
    fn saved() -> String {
        std::fs::read_to_string(own().join("catalog.json")).unwrap()
    }
    fn temporary(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("driftglass-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// Reads the whole list. Panics if something in it would be skipped.
    fn read_all(list: &str) -> Vec<Item> {
        let items = read(list.as_bytes()).unwrap();
        let all = JsonObject::Parse(&HSTRING::from(list)).unwrap();
        let count = all.GetNamedArray(&HSTRING::from("extensions")).unwrap().Size().unwrap();
        assert_eq!(items.len(), count as usize, "one has an id, repo, commit, folder or file that isn't allowed");
        items
    }

    /// What `catalog.json` should be, from the approved commits. Panics for what can't be approved.
    fn make(folder: &Path) -> String {
        let sources = read_all(&saved());
        for item in &sources {
            std::fs::create_dir_all(folder.join(&item.id)).unwrap();
            for (name, _) in &item.files {
                let address = item.address(name);
                let bytes = http::get_bytes(&address).unwrap_or_else(|error| panic!("{address}: {}", error.message()));
                std::fs::write(folder.join(&item.id).join(name), bytes).unwrap();
            }
        }
        let mut keywords = std::collections::HashMap::new();
        let mut items = Vec::new();
        let mut all = extensions::all_in(folder);
        all.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(sources.len(), all.len(), "two have the same id");
        for extension in all {
            let id = &extension.id;
            let source = sources.iter().find(|item| item.id == *id).unwrap();
            assert!(extension.errors.is_empty(), "{id}: {:?}", extension.errors);
            for (what, text) in [
                ("description", &extension.description),
                ("version", &extension.version),
                ("author", &extension.author),
            ] {
                assert!(!text.is_empty(), "{id}: needs a {what}");
            }
            for command in extension.commands.iter().filter(|command| !command.keyword.is_empty()) {
                let other = keywords.insert(command.keyword.to_lowercase(), id.clone());
                assert!(other.is_none_or(|other| other == *id), "{id}: {} is already used", command.keyword);
            }
            let mut names: Vec<&String> = source.files.iter().map(|(name, _)| name).collect();
            names.sort();
            let files = names.iter().map(|name| {
                let bytes = std::fs::read(folder.join(id).join(name)).unwrap();
                format!("        {{ \"name\": {}, \"sha256\": \"{}\" }}", quote(name), sha256(&bytes).unwrap())
            });
            let files: Vec<String> = files.collect();
            let commands = extension.commands.iter().map(|command| {
                let (title, keyword) = (quote(&command.title), quote(&command.keyword));
                format!("        {{ \"title\": {title}, \"keyword\": {keyword} }}")
            });
            // Left out if there are none, so that the others stay as they were.
            let widgets = extension.widgets.iter().map(|widget| format!("        {{ \"title\": {} }}", quote(&widget.title)));
            let mut widgets = widgets.collect::<Vec<_>>().join(",\n");
            if !widgets.is_empty() {
                widgets = format!("\n      \"widgets\": [\n{widgets}\n      ],");
            }
            items.push(format!(
                "    {{\n      \"id\": {},\n      \"repo\": {},\n      \"commit\": {},\n      \"folder\": {},\n      \
                 \"name\": {},\n      \"description\": {},\n      \
                 \"version\": {},\n      \"author\": {},\n      \"runsPrograms\": {},\n      \
                 \"commands\": [\n{}\n      ],{widgets}\n      \"files\": [\n{}\n      ]\n    }}",
                quote(id),
                quote(&source.repo),
                quote(&source.commit),
                quote(&source.folder),
                quote(&extension.name),
                quote(&extension.description),
                quote(&extension.version),
                quote(&extension.author),
                extension.runs_programs(),
                commands.collect::<Vec<_>>().join(",\n"),
                files.join(",\n"),
            ));
        }
        let widgets = crate::cards::script::installed::tests::approved(&saved());
        let widgets = if widgets.is_empty() { "[]".into() } else { format!("[\n{}\n  ]", widgets.join(",\n")) };
        format!("{{\n  \"extensions\": [\n{}\n  ],\n  \"widgets\": {widgets}\n}}\n", items.join(",\n"))
    }

    #[test]
    fn the_catalog_can_be_read() {
        for item in read_all(&saved()) {
            assert!(item.files.iter().all(|(_, hash)| hash.len() == 64), "{}: a file has no checksum", item.id);
        }
    }

    /// Checks the catalog against the repositories: `cargo test the_catalog_matches -- --ignored`.
    /// `UPDATE_CATALOG=1` writes the list again.
    #[test]
    #[ignore = "downloads every extension"]
    fn the_catalog_matches_the_repositories() {
        let folder = temporary("approved");
        let list = make(&folder);
        let _ = std::fs::remove_dir_all(folder);
        if std::env::var_os("UPDATE_CATALOG").is_some() {
            std::fs::write(own().join("catalog.json"), &list).unwrap();
        }
        assert!(saved() == list, "run this with UPDATE_CATALOG=1, and commit catalog.json");
    }

    #[test]
    fn installs_and_updates() {
        let folder = temporary("catalog");
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let file = format!("https://raw.githubusercontent.com/someone/tools/{commit}/start/a/extension.json");
        let sum = |text: &str| sha256(text.as_bytes()).unwrap();
        let (old, new) = (r#"{"commands":[{"title":"a","copy":"1"}]}"#, r#"{"commands":[{"title":"b","copy":"2"}]}"#);
        let served = Cell::new(old);
        let approved = Cell::new(old);
        let fetch = |address: &str| match address {
            LIST => Ok(format!(
                r#"{{"extensions":[{{"id":"a","repo":"someone/tools","commit":"{commit}","folder":"start/a","files":[{{"name":"extension.json","sha256":"{}"}}]}}]}}"#,
                sum(approved.get())
            )
            .into_bytes()),
            _ if address == file => Ok(served.get().as_bytes().to_vec()),
            _ => Err(format!("{address} isn't its home")),
        };
        let state = || read(&fetch(LIST).unwrap()).unwrap()[0].state(&folder);
        let first = || extensions::all_in(&folder).remove(0);

        approved.set(new);
        assert!(install_in(&folder, "a", fetch).is_err(), "not what was approved");
        assert_eq!(state(), "new", "and nothing was written");
        approved.set(old);
        install_in(&folder, "a", fetch).unwrap();
        assert!(first().enabled && state() == "installed");

        std::fs::write(folder.join("a\\notes.txt"), "mine").unwrap();
        extensions::set_enabled_in(&folder, "a", false).unwrap();
        approved.set(new);
        served.set(new);
        assert_eq!(state(), "update");
        install_in(&folder, "a", fetch).unwrap();
        assert!(!first().enabled && first().commands[0].title == "b" && state() == "installed");
        assert!(folder.join("a\\notes.txt").exists(), "what it saved stays");

        std::fs::remove_file(folder.join("a").join(RECEIPT)).unwrap();
        assert_eq!(state(), "yours");
        assert!(install_in(&folder, "a", fetch).is_err(), "never replaces someone's own");
        assert!(install_in(&folder, "other", fetch).is_err());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn files_stay_in_their_folder() {
        for name in ["..", ".catalog", "a/b", "a\\b", "C:x", "", "a."] {
            assert!(!is_file_name(name), "{name}");
        }
        for id in ["..", "A", "a b", "", "a/b"] {
            assert!(!is_id(id), "{id}");
        }
    }

    #[test]
    fn homes_are_a_repository_and_a_commit() {
        assert!(is_repo("driftglass-tb/driftglass"));
        for repo in ["", "a", "a/", "/a", "a/b/c", "../a", "a/..", "a/b?c", "a b/c"] {
            assert!(!is_repo(repo), "{repo}");
        }
        assert!(is_commit(&"a1".repeat(20)));
        for commit in ["", "main", "v1.0", "a1a1a1a", &"g".repeat(40), &"a".repeat(41)] {
            assert!(!is_commit(commit), "{commit}");
        }
    }

    /// Everything of our own that answers while typing has to work. A window with driftglass in its
    /// title can come before the programs with that name, of which this test is always one.
    #[test]
    fn approved_programs_answer() {
        let commands: Vec<_> = extensions::all_in(&own()).into_iter().flat_map(|e| e.commands).collect();
        for (typed, wanted) in [("kill driftglass", "Stop driftglass"), ("text aGk=", "hi"), ("new ", "-")] {
            let found = extensions::asked(&commands, typed).unwrap().launches[0].results(|| true);
            let wanted = wanted.to_lowercase();
            assert!(found.iter().any(|entry| entry.title.to_lowercase().contains(&wanted)), "{typed}: {found:?}");
        }
    }
}
