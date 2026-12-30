//! What Windows keeps about notifications, but doesn't offer to other apps: where they
//! lead, and their pictures.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows::Data::Xml::Dom::{XmlDocument, XmlElement};
use windows::Foundation::Uri;
use windows::core::{HSTRING, Interface};

const LARGEST_PICTURE: u64 = 4 << 20;

#[derive(Default)]
pub struct Stored {
    /// The link to open or the text to hand to the app when it's clicked. Can be empty.
    pub launch: String,
    pub is_link: bool,
    /// Next to the text, such as a profile picture.
    pub logo: Option<PathBuf>,
    pub is_round: bool,
    /// Under the text.
    pub picture: Option<PathBuf>,
}

/// They never change, so each is only read once.
static KNOWN: Mutex<Option<HashMap<u32, Arc<Stored>>>> = Mutex::new(None);

/// About these notifications. Ones that couldn't be found are empty.
pub fn about(ids: &[u32]) -> HashMap<u32, Arc<Stored>> {
    let Ok(mut known) = KNOWN.lock() else { return HashMap::new() };
    let known = known.get_or_insert_with(HashMap::new);
    known.retain(|id, _| ids.contains(id));
    if ids.iter().any(|id| !known.contains_key(id)) {
        for (id, app, xml) in read_all() {
            known.entry(id).or_insert_with(|| Arc::new(parse(&app, &xml).unwrap_or_default()));
        }
        // So that one that isn't there doesn't make us look every time.
        for id in ids {
            known.entry(*id).or_default();
        }
    }
    known.clone()
}

pub fn about_one(id: u32) -> Arc<Stored> {
    let find = || {
        if let Some(found) = KNOWN.lock().ok()?.as_ref().and_then(|known| known.get(&id).cloned()) {
            return Some(found);
        }
        let (_, app, xml) = read_all().into_iter().find(|(other, ..)| *other == id)?;
        parse(&app, &xml).map(Arc::new)
    };
    find().unwrap_or_default()
}

fn parse(app: &str, xml: &str) -> Option<Stored> {
    let document = XmlDocument::new().ok()?;
    document.LoadXml(&HSTRING::from(xml.trim_start_matches('\u{feff}'))).ok()?;
    let toast = document.DocumentElement().ok()?;
    let mut stored = Stored {
        launch: attribute(&toast, "launch"),
        is_link: attribute(&toast, "activationType") == "protocol",
        ..Default::default()
    };
    for image in document.GetElementsByTagName(&HSTRING::from("image")).ok()? {
        let Ok(image) = image.cast::<XmlElement>() else { continue };
        let path = local_path(app, &attribute(&image, "src")).filter(|path| path.is_file());
        if attribute(&image, "placement") == "appLogoOverride" {
            stored.is_round = attribute(&image, "hint-crop") == "circle";
            stored.logo = path;
        } else {
            stored.picture = stored.picture.or(path);
        }
    }
    Some(stored)
}

fn attribute(element: &XmlElement, name: &str) -> String {
    element.GetAttribute(&HSTRING::from(name)).unwrap_or_default().to_string()
}

/// Only for files on this PC: getting them from elsewhere would tell someone that the
/// notification was looked at.
fn local_path(app: &str, source: &str) -> Option<PathBuf> {
    let is_drive = |path: &str| {
        let bytes = path.as_bytes();
        bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
    };
    if is_drive(source) {
        return Some(PathBuf::from(source));
    }
    let decode = |text: &str| Uri::UnescapeComponent(&HSTRING::from(text)).ok().map(|text| text.to_string());
    if let Some(path) = source.strip_prefix("file:///") {
        return decode(path).filter(|path| is_drive(path)).map(PathBuf::from);
    }
    // Inside the data of the app, for packaged apps.
    let (folder, file) = source.strip_prefix("ms-appdata:///")?.split_once('/')?;
    let folder = match folder {
        "local" => "LocalState",
        "temp" => "TempState",
        "roaming" => "RoamingState",
        _ => return None,
    };
    let (family, file) = (app.split('!').next()?, decode(file)?);
    let packages = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Packages");
    let goes_up = |text: &str| text.contains("..") || text.contains(':');
    (!goes_up(family) && !goes_up(&file)).then(|| packages.join(family).join(folder).join(file))
}

/// The contents of a picture and its type, if it's really one.
pub fn read_picture(path: &PathBuf) -> Option<(Vec<u8>, &'static str)> {
    if std::fs::metadata(path).ok()?.len() > LARGEST_PICTURE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let kind = match bytes.get(..12)? {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, ..] => "jpeg",
        [b'G', b'I', b'F', ..] => "gif",
        [b'B', b'M', ..] => "bmp",
        [0, 0, 1, 0, ..] => "x-icon",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => "webp",
        _ => return None,
    };
    Some((bytes, kind))
}

// ---------------------------------------------------------------- the database

// The SQLite that's part of Windows.
#[link(name = "winsqlite3", kind = "raw-dylib")]
unsafe extern "C" {
    fn sqlite3_open_v2(file: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_busy_timeout(db: *mut c_void, ms: c_int) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        length: c_int,
        statement: *mut *mut c_void,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(statement: *mut c_void) -> c_int;
    fn sqlite3_column_int64(statement: *mut c_void, column: c_int) -> i64;
    fn sqlite3_column_blob(statement: *mut c_void, column: c_int) -> *const u8;
    fn sqlite3_column_bytes(statement: *mut c_void, column: c_int) -> c_int;
    fn sqlite3_finalize(statement: *mut c_void) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
}

/// Id, app and XML of every notification.
fn read_all() -> Vec<(u32, String, String)> {
    read(c"SELECT n.Id, h.PrimaryId, n.Payload FROM Notification n \
           JOIN NotificationHandler h ON h.RecordId = n.HandlerId WHERE n.Type = 'toast'")
}

/// App and XML of the badge of every app that has one, such as the number of messages.
pub fn badges() -> Vec<(String, String)> {
    let all = read(c"SELECT n.Id, h.PrimaryId, n.Payload FROM Notification n \
                     JOIN NotificationHandler h ON h.RecordId = n.HandlerId WHERE n.Type = 'badge' \
                     ORDER BY n.ArrivalTime");
    all.into_iter().map(|(_, app, xml)| (app, xml)).collect()
}

/// Runs a query for a number and two texts.
fn read(sql: &CStr) -> Vec<(u32, String, String)> {
    const READ_ONLY: c_int = 1;
    const ROW: c_int = 100;
    let mut all = Vec::new();
    let Ok(folder) = std::env::var("LOCALAPPDATA") else { return all };
    let file = format!("{folder}\\Microsoft\\Windows\\Notifications\\wpndatabase.db");
    let Ok(file) = CString::new(file) else { return all };
    let (mut db, mut statement) = (std::ptr::null_mut(), std::ptr::null_mut());
    unsafe {
        if sqlite3_open_v2(file.as_ptr(), &mut db, READ_ONLY, std::ptr::null()) == 0 {
            sqlite3_busy_timeout(db, 500);
            if sqlite3_prepare_v2(db, sql.as_ptr(), -1, &mut statement, std::ptr::null_mut()) == 0 {
                let text = |column| {
                    let bytes = sqlite3_column_blob(statement, column);
                    let length = sqlite3_column_bytes(statement, column).max(0) as usize;
                    if bytes.is_null() {
                        return String::new();
                    }
                    String::from_utf8_lossy(std::slice::from_raw_parts(bytes, length)).into_owned()
                };
                while sqlite3_step(statement) == ROW {
                    all.push((sqlite3_column_int64(statement, 0) as u32, text(1), text(2)));
                }
            }
            sqlite3_finalize(statement);
        }
        sqlite3_close(db); // also needed when opening failed
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_finds_pictures_on_this_pc() {
        let path = |source| local_path("Some.App_abc!App", source).map(|p| p.display().to_string());
        assert_eq!(path("C:\\a b.png").as_deref(), Some("C:\\a b.png"));
        assert_eq!(path("file:///C:/a%20b.png").as_deref(), Some("C:/a b.png"));
        assert!(path("ms-appdata:///local/x/y.png").unwrap().ends_with("Some.App_abc\\LocalState\\x/y.png"));
        for elsewhere in ["https://example.com/a.png", "\\\\server\\a.png", "file://server/a.png", ""] {
            assert_eq!(path(elsewhere), None, "{elsewhere}");
        }
        assert_eq!(path("ms-appdata:///local/../../secret.png"), None);
    }

    #[test]
    fn reads_what_a_notification_says() {
        let xml = "<toast activationType='protocol' launch='app:go?a=1&amp;b=2'><visual><binding>\
                   <text>Hi</text></binding></visual></toast>";
        let stored = parse("App", xml).unwrap();
        assert_eq!((stored.launch.as_str(), stored.is_link), ("app:go?a=1&b=2", true));
        assert!(parse("App", "<not xml").is_none());
    }
}
