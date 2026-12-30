//! Where the start menu gets its apps, icons and files. All of these can take a while,
//! so they're only used from background threads.

use super::search::{Action, App, Entry, Icon, score};
use crate::icons;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::*;
use windows::core::{BSTR, GUID, HSTRING, Interface, PCWSTR, PWSTR, Result, w};

/// Everything in Windows' own list of apps.
pub fn apps() -> Vec<App> {
    let uses = uses();
    let mut apps: Vec<App> = list_apps().unwrap_or_default();
    for app in &mut apps {
        app.uses = uses.get(&app.id).copied().unwrap_or(0);
    }
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    apps.dedup_by(|a, b| a.id == b.id);
    apps
}

fn list_apps() -> Result<Vec<App>> {
    unsafe {
        let folder: IShellItem =
            SHCreateItemFromParsingName(w!("shell:AppsFolder"), None::<&IBindCtx>)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut apps = Vec::new();
        loop {
            let mut next = [None];
            let _ = items.Next(&mut next, None);
            let [Some(item)] = next else { return Ok(apps) };
            let text = |kind| item.GetDisplayName(kind).ok().and_then(|text| take(text));
            if let (Some(name), Some(id)) = (text(SIGDN_NORMALDISPLAY), text(SIGDN_PARENTRELATIVEPARSING))
            {
                apps.push(App { id, name, uses: 0 });
            }
        }
    }
}

unsafe fn take(text: PWSTR) -> Option<String> {
    unsafe {
        let result = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        result
    }
}

/// How much each app is used, by id. Windows counts this for its own Start menu.
fn uses() -> HashMap<String, u32> {
    let mut uses = HashMap::new();
    let path = w!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist\\{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}\\Count"
    );
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, path, None, KEY_READ, &mut key).is_err() {
            return uses;
        }
        for index in 0.. {
            let (mut name, mut data) = ([0u16; 1024], [0u8; 72]);
            let (mut name_length, mut size) = (name.len() as u32, data.len() as u32);
            let into = Some(PWSTR(name.as_mut_ptr()));
            let bytes = Some(data.as_mut_ptr());
            let result =
                RegEnumValueW(key, index, into, &mut name_length, None, None, bytes, Some(&mut size));
            if result == windows::Win32::Foundation::ERROR_MORE_DATA {
                continue; // some other kind of value
            }
            if result.is_err() {
                break;
            }
            let number = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
            // Apps that start with Windows are used without being launched, so the
            // time spent in them counts too: ten minutes is worth a launch.
            let total = number(4).saturating_add(number(12) / 600_000);
            let id = String::from_utf16_lossy(&name[..name_length as usize]);
            if size == 72 && total > 0 {
                uses.insert(id.chars().map(rot13).collect(), total);
            }
        }
        let _ = RegCloseKey(key);
    }
    uses
}

/// How Windows writes the names in that list.
fn rot13(c: char) -> char {
    let turn = |first: u8| (first + (c as u8 - first + 13) % 26) as char;
    match c {
        'a'..='z' => turn(b'a'),
        'A'..='Z' => turn(b'A'),
        _ => c,
    }
}

/// Pixels as Direct2D wants them: blue, green, red and alpha, already multiplied.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The icon of an app or file, from what the shell calls it.
pub fn picture(name: &str, size: i32) -> Option<Picture> {
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(name), None::<&IBindCtx>).ok()?;
        let bitmap = item.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY).ok()?;
        let picture = pixels_of(bitmap);
        let _ = DeleteObject(bitmap.into());
        picture
    }
}

unsafe fn pixels_of(bitmap: HBITMAP) -> Option<Picture> {
    unsafe {
        let mut about = BITMAP::default();
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut about).cast()));
        let (width, height) = (about.bmWidth, about.bmHeight.abs());
        if width <= 0 || height <= 0 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top row first
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let into = Some(pixels.as_mut_ptr().cast());
        let rows = GetDIBits(dc, bitmap, 0, height as u32, into, &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        (rows == height).then_some(Picture { width: width as u32, height: height as u32, pixels })
    }
}

/// Finds files and folders by name.
pub struct Files {
    /// Windows' search index, once it was needed.
    index: Option<IDispatch>,
}

const MOST_FILES: usize = 40;

impl Files {
    pub fn new() -> Self {
        Self { index: None }
    }

    /// Best first.
    pub fn find(&mut self, query: &str) -> Vec<Entry> {
        let mut found: Vec<(i32, PathBuf)> = Vec::new();
        // Also has files from places that aren't in the index.
        for link in recent_links() {
            let name = link.file_stem().unwrap_or_default().to_string_lossy();
            if let Some(score) = score(query, &name)
                && let Some(path) = target_of(&link)
            {
                found.push((score + 100, path));
            }
        }
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        for path in self.ask_index(query) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            // Elsewhere, it's mostly files that came with programs and games.
            let bonus = if path.starts_with(&home) { 60 } else { 0 };
            found.push((score(query, &name).unwrap_or(0) + bonus, path));
        }
        // Keeps the order of the index, newest first, where names fit equally well.
        found.sort_by_key(|(score, _)| -score);
        let mut entries: Vec<Entry> = Vec::new();
        for (_, path) in found {
            let entry = entry(&path);
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
        entries.truncate(MOST_FILES);
        entries
    }

    fn ask_index(&mut self, query: &str) -> Vec<PathBuf> {
        let Some(sql) = sql(query) else { return Vec::new() };
        if self.index.is_none() {
            self.index = connect().ok();
        }
        let Some(index) = &self.index else { return Vec::new() };
        match rows(index, &sql) {
            Ok(rows) => rows.split(['\r', '\n']).filter_map(path_of_url).collect(),
            Err(_) => {
                self.index = None; // connect again next time
                Vec::new()
            }
        }
    }
}

/// `None` if there's nothing to look for.
fn sql(query: &str) -> Option<String> {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| format!("\"{word}*\""))
        .collect();
    (!words.is_empty()).then(|| {
        let words = words.join(" AND ");
        format!(
            "SELECT TOP 150 System.ItemUrl FROM SystemIndex WHERE SCOPE='file:' \
             AND CONTAINS(System.ItemNameDisplay, '{words}') AND System.ItemType <> '.lnk' \
             ORDER BY System.DateModified DESC"
        )
    })
}

fn path_of_url(url: &str) -> Option<PathBuf> {
    // Leaving these out in the question itself makes it ten times slower.
    let path = url.trim().strip_prefix("file:").filter(|path| !path.contains("/$Recycle.Bin/"))?;
    Some(PathBuf::from(path.trim_start_matches("///").replace('/', "\\")))
}

fn entry(path: &Path) -> Entry {
    let text = path.to_string_lossy().into_owned();
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let folder = path.parent().unwrap_or(path).to_string_lossy().into_owned();
    let detail = match folder.strip_prefix(&home) {
        Some("") => "Home".to_string(),
        Some(rest) if rest.starts_with('\\') => rest[1..].replace('\\', " › "),
        _ => folder,
    };
    let title = path.file_name().map_or(text.clone(), |name| name.to_string_lossy().into_owned());
    Entry { title, detail, icon: Icon::Shell(text.clone()), action: Action::File(text) }
}

/// The files that were opened last.
pub fn recent_files(count: usize) -> Vec<Entry> {
    recent_links()
        .into_iter()
        .take(40)
        .filter_map(|link| target_of(&link).filter(|path| path.is_file()))
        .map(|path| entry(&path))
        .take(count)
        .collect()
}

/// Windows keeps a shortcut to everything that was opened. Newest first.
fn recent_links() -> Vec<PathBuf> {
    let Ok(roaming) = std::env::var("APPDATA") else { return Vec::new() };
    let folder = Path::new(&roaming).join("Microsoft\\Windows\\Recent");
    let mut links: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|file| file.path().extension().is_some_and(|kind| kind == "lnk"))
        .filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file.path())))
        .collect();
    links.sort_by(|a, b| b.cmp(a));
    links.into_iter().map(|(_, path)| path).collect()
}

/// Launch targets from shortcuts Windows keeps pinned to its taskbar, or the ids of Firefox
/// web apps, because the target doesn't say which one it is.
pub fn taskbar_pins() -> Vec<(String, String)> {
    let Ok(roaming) = std::env::var("APPDATA") else { return Vec::new() };
    let folder = Path::new(&roaming).join(
        "Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar",
    );
    let mut pins: Vec<(String, String)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|file| file.path().extension().is_some_and(|kind| kind.eq_ignore_ascii_case("lnk")))
        .filter_map(|file| {
            let path = file.path();
            let shortcut = load(&path)?;
            let target = target(&shortcut)?;
            let title = path.file_stem()?.to_string_lossy().into_owned();
            let web_app = id_of(&shortcut).filter(|id| icons::is_firefox_web_app(id));
            let app = web_app.unwrap_or_else(|| target.to_string_lossy().into_owned());
            Some((app.to_lowercase(), title))
        })
        .collect();
    pins.sort_by(|a, b| a.0.cmp(&b.0));
    pins.dedup_by(|a, b| a.0 == b.0);
    pins
}

/// The app id that a shortcut has, if any.
fn id_of(shortcut: &IShellLinkW) -> Option<String> {
    unsafe {
        let store: IPropertyStore = shortcut.cast().ok()?;
        let id = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        take(PropVariantToStringAlloc(&id).ok()?)
    }
}

/// `None` if it's gone. Network places are left out, because they can take very long.
fn target_of(link: &Path) -> Option<PathBuf> {
    target(&load(link)?)
}

fn load(link: &Path) -> Option<IShellLinkW> {
    unsafe {
        let shortcut: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = shortcut.cast().ok()?;
        file.Load(&HSTRING::from(link), STGM_READ).ok()?;
        Some(shortcut)
    }
}

fn target(shortcut: &IShellLinkW) -> Option<PathBuf> {
    unsafe {
        let mut path = [0u16; 1024];
        shortcut.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
        let end = path.iter().position(|&c| c == 0)?;
        let path = PathBuf::from(String::from_utf16_lossy(&path[..end]));
        let is_here = path.is_absolute() && !path.to_string_lossy().starts_with("\\\\");
        (is_here && path.exists()).then_some(path)
    }
}

// ---------------------------------------------------------------- Windows' index

fn connect() -> Result<IDispatch> {
    unsafe {
        let class = CLSIDFromProgID(w!("ADODB.Connection"))?;
        let connection: IDispatch = CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER)?;
        let provider = "Provider=Search.CollatorDSO;Extended Properties='Application=Windows';";
        call(&connection, w!("Open"), &[VARIANT::from(BSTR::from(provider))])?;
        Ok(connection)
    }
}

/// One line for each row.
fn rows(connection: &IDispatch, sql: &str) -> Result<String> {
    let result = call(connection, w!("Execute"), &[VARIANT::from(BSTR::from(sql))])?;
    let records = IDispatch::try_from(&result)?;
    // It's an error to ask for the rows of an empty result.
    let text = call(&records, w!("GetString"), &[]).map(|text| text.to_string()).unwrap_or_default();
    let _ = call(&records, w!("Close"), &[]);
    Ok(text)
}

/// Calls a method by its name, the way scripts do.
fn call(object: &IDispatch, method: PCWSTR, arguments: &[VARIANT]) -> Result<VARIANT> {
    unsafe {
        let mut id = 0;
        object.GetIDsOfNames(&GUID::zeroed(), &method, 1, 0x409, &mut id)?;
        // These go in backwards.
        let mut arguments: Vec<VARIANT> = arguments.iter().rev().cloned().collect();
        let parameters = DISPPARAMS {
            rgvarg: arguments.as_mut_ptr(),
            cArgs: arguments.len() as u32,
            ..Default::default()
        };
        let mut result = VARIANT::default();
        let into = Some(&raw mut result);
        object.Invoke(id, &GUID::zeroed(), 0x409, DISPATCH_METHOD, &parameters, into, None, None)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_the_index_only_for_words() {
        assert!(sql("tax return").unwrap().contains("'\"tax*\" AND \"return*\"'"));
        assert!(sql("o'neil\" --").unwrap().contains("'\"o*\" AND \"neil*\"'"));
        assert_eq!(sql("'\"*"), None);
    }

    #[test]
    fn reads_windows_names() {
        assert_eq!(path_of_url("file:C:/Users/a b.txt"), Some("C:\\Users\\a b.txt".into()));
        assert_eq!("Sversbk".chars().map(rot13).collect::<String>(), "Firefox");
    }

    /// Needs a real PC: run with `--ignored`.
    #[test]
    #[ignore]
    fn finds_what_is_on_this_pc() {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let time = std::time::Instant::now();
        let apps = apps();
        println!("{} apps, {} used, {:?}", apps.len(), apps.iter().filter(|a| a.uses > 0).count(), time.elapsed());
        assert!(apps.len() > 20);
        let time = std::time::Instant::now();
        let icons = apps.iter().filter(|app| match app.entry().icon {
            Icon::Shell(name) => picture(&name, 32).is_some(),
            _ => false,
        });
        println!("{} icons, {:?}", icons.count(), time.elapsed());
        let mut files = Files::new();
        for query in ["readme", "read", "zzqqxx"] {
            let time = std::time::Instant::now();
            println!("{query}: {} files, {:?}", files.find(query).len(), time.elapsed());
        }
        assert!(files.index.is_some());
        assert!(files.ask_index("read").len() > 1);
        let time = std::time::Instant::now();
        println!("{} recent, {:?}", recent_files(3).len(), time.elapsed());
    }
}
