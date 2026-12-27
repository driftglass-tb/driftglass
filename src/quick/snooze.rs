//! Putting notifications off until later.
//!
//! A copy is handed to Windows to show at that time, so it also comes back when this app
//! isn't running. It's from us rather than from the original app, which only that app
//! itself could change.

use super::stored::{Stored, read_picture};
use super::{Reply, done, with_com};
use crate::icons;
use crate::panel::quote;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::DateTime;
use windows::UI::Notifications::*;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Registry::*;
use windows::core::{Error, HSTRING, Result, w};

/// What Windows knows us by. Still the old name of this app, because Windows has
/// notifications waiting under it.
pub const APP: &str = "TaskbarApp.Snoozed";
/// In front of the original app and its instructions, when there's no link.
const PREFIX: &str = "snoozed|";
/// Between 1601 and 1970, in ms.
const EPOCH: i64 = 11_644_473_600_000;
/// Pictures are only needed until the notification has been shown.
const KEEP_PICTURES: Duration = Duration::from_secs(8 * 24 * 60 * 60);

fn notifier() -> Result<ToastNotifier> {
    let key = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{APP}"));
    let name = w!("DisplayName");
    let flags = RRF_RT_REG_SZ;
    let known = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, name, flags, None, None, None) };
    // Only once: when it's written again, Windows forgets what we asked it to show later.
    if known.is_err() {
        let text = HSTRING::from("Snoozed");
        let (data, size) = (Some(text.as_ptr().cast()), (text.len() as u32 + 1) * 2);
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, name, REG_SZ.0, data, size) }.ok()?;
    }
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP))
}

/// The original app and its instructions, from what a snoozed notification says.
pub fn original(launch: &str) -> Option<(&str, &str)> {
    launch.strip_prefix(PREFIX)?.split_once('|')
}

fn escape(text: &str) -> String {
    let is_allowed = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    let text: String = text.chars().filter(is_allowed).collect();
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `until` is in ms since 1970.
pub fn snooze(app: &str, name: &str, texts: &[String], stored: &Stored, until: i64) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as i64);
    if until <= now + 1000 {
        return Err(Error::new(E_FAIL, "That time has already been."));
    }
    // Snoozing it again shouldn't make it from us.
    let (app, launch) = match original(&stored.launch) {
        Some((app, launch)) => (app, launch),
        None => (app, stored.launch.as_str()),
    };
    let (kind, launch) = match stored.is_link {
        true => ("protocol", launch.to_string()),
        false => ("foreground", format!("{PREFIX}{app}|{launch}")),
    };
    let from = if app == APP || name == "Snoozed" { "Snoozed".into() } else { format!("Snoozed, from {name}") };

    // The app may delete its own pictures when the notification goes.
    let folder = pictures()?;
    let logo = stored.logo.as_deref().and_then(|path| keep(&folder, path, now, "logo"));
    let logo = logo.or_else(|| {
        let path = folder.join(format!("{now}-app.png"));
        std::fs::write(&path, icons::picture_of_app(app)?).ok()?;
        Some(path)
    });
    let picture = stored.picture.as_deref().and_then(|path| keep(&folder, path, now, "picture"));
    let image = |path: Option<PathBuf>, extra: &str| {
        path.map_or(String::new(), |path| {
            format!("<image {extra} src=\"{}\"/>", escape(&path.display().to_string()))
        })
    };
    let crop = if stored.is_round { "circle" } else { "none" };
    let xml = format!(
        "<toast activationType=\"{kind}\" launch=\"{}\"><visual><binding template=\"ToastGeneric\">\
         {}<text placement=\"attribution\">{}</text>{}{}</binding></visual></toast>",
        escape(&launch),
        texts.iter().take(3).map(|text| format!("<text>{}</text>", escape(text))).collect::<String>(),
        escape(&from),
        image(logo, &format!("placement=\"appLogoOverride\" hint-crop=\"{crop}\"")),
        image(picture, ""),
    );
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml))?;
    let time = DateTime { UniversalTime: (until + EPOCH) * 10_000 };
    let later = ScheduledToastNotification::CreateScheduledToastNotification(&document, time)?;
    later.SetId(&HSTRING::from(format!("{}", now % 1_000_000_000)))?; // at most 16 characters
    notifier()?.AddToSchedule(&later)
}

fn pictures() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or(E_FAIL)?;
    let folder = PathBuf::from(base).join("Driftglass").join("Snoozed");
    std::fs::create_dir_all(&folder).map_err(|_| E_FAIL)?;
    // Only ours are in there.
    for file in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        let age = file.metadata().and_then(|data| data.modified()).ok().and_then(|time| time.elapsed().ok());
        if age.is_some_and(|age| age > KEEP_PICTURES) {
            let _ = std::fs::remove_file(file.path());
        }
    }
    Ok(folder)
}

fn keep(folder: &Path, picture: &Path, now: i64, name: &str) -> Option<PathBuf> {
    let (bytes, kind) = read_picture(&picture.to_path_buf())?;
    let copy = folder.join(format!("{now}-{name}.{kind}"));
    std::fs::write(&copy, bytes).ok()?;
    Some(copy)
}

/// What's still to come back, soonest first.
pub fn waiting() -> Reply {
    with_com(|| {
        let mut all = Vec::new();
        for later in notifier()?.GetScheduledToastNotifications()? {
            let texts = later.Content()?.GetElementsByTagName(&HSTRING::from("text"))?;
            let title = texts.GetAt(0)?.InnerText()?.to_string();
            let until = later.DeliveryTime()?.UniversalTime / 10_000 - EPOCH;
            let id = later.Id()?.to_string();
            all.push((until, format!("{{\"id\":{},\"title\":{},\"until\":{until}}}", quote(&id), quote(&title))));
        }
        all.sort();
        let all: Vec<String> = all.into_iter().map(|(_, json)| json).collect();
        Ok(format!("[{}]", all.join(",")))
    })
}

/// Brings one back right away.
pub fn wake(id: &str) -> Reply {
    with_com(|| {
        let notifier = notifier()?;
        for later in notifier.GetScheduledToastNotifications()? {
            if later.Id()? == id {
                notifier.RemoveFromSchedule(&later)?;
                notifier.Show(&ToastNotification::CreateToastNotification(&later.Content()?)?)?;
            }
        }
        done()
    })
}
