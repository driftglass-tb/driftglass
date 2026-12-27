//! The notifications in Windows' notification centre.

use super::stored::{self, Stored};
use super::{Reply, activate, data_address, done, with_com};
use crate::icons;
use crate::panel::quote;
use std::time::Duration;
use windows::Foundation::Size;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::UI::Notifications::Management::*;
use windows::UI::Notifications::*;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

fn listener() -> Result<UserNotificationListener> {
    let listener = UserNotificationListener::Current()?;
    match listener.RequestAccessAsync()?.join()? {
        UserNotificationListenerAccessStatus::Allowed => Ok(listener),
        _ => Err(Error::new(E_FAIL, "no-access")),
    }
}

fn all() -> Result<Vec<UserNotification>> {
    let all = listener()?.GetNotificationsAsync(NotificationKinds::Toast)?.join()?;
    Ok(all.into_iter().collect())
}

fn app_of(notification: &UserNotification) -> Result<String> {
    Ok(notification.AppInfo()?.AppUserModelId()?.to_string())
}

fn texts_of(notification: &UserNotification) -> Result<Vec<String>> {
    let kind = KnownNotificationBindings::ToastGeneric()?;
    let texts = notification.Notification()?.Visual()?.GetBinding(&kind)?.GetTextElements()?;
    texts.into_iter().map(|text| Ok(text.Text()?.to_string())).collect()
}

/// Newest first.
pub fn list() -> Reply {
    with_com(|| {
        let all = all()?;
        let ids: Vec<u32> = all.iter().filter_map(|notification| notification.Id().ok()).collect();
        let stored = stored::about(&ids);
        let mut list: Vec<(i64, String)> = all
            .iter()
            .filter_map(|notification| {
                // From 100 ns since 1601 to ms since 1970.
                let time = notification.CreationTime().ok()?.UniversalTime / 10_000 - 11_644_473_600_000;
                Some((time, to_json(notification, time, stored.get(&notification.Id().ok()?)?).ok()?))
            })
            .collect();
        list.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
        let list: Vec<String> = list.into_iter().map(|(_, json)| json).collect();
        Ok(format!("[{}]", list.join(",")))
    })
}

fn to_json(notification: &UserNotification, time: i64, stored: &Stored) -> Result<String> {
    // Not every app says who it is.
    let app = app_of(notification).unwrap_or_default();
    let name = notification.AppInfo().and_then(|app| app.DisplayInfo()?.DisplayName());
    let texts: Vec<String> = texts_of(notification)?.iter().map(|text| quote(text)).collect();
    Ok(format!(
        "{{\"id\":{},\"app\":{},\"name\":{},\"time\":{time},\"texts\":[{}],\
         \"logo\":{},\"round\":{},\"picture\":{}}}",
        notification.Id()?,
        quote(&app),
        quote(&name.unwrap_or_default().to_string()),
        texts.join(","),
        stored.logo.is_some(),
        stored.is_round,
        stored.picture.is_some(),
    ))
}

/// A notification's own picture as a `data:` address, or `null`.
pub fn picture(id: u32, is_logo: bool) -> Reply {
    with_com(|| {
        let stored = stored::about_one(id);
        let path = if is_logo { &stored.logo } else { &stored.picture };
        let Some((bytes, kind)) = path.as_ref().and_then(stored::read_picture) else { return done() };
        let text = CryptographicBuffer::EncodeToBase64String(&CryptographicBuffer::CreateFromByteArray(&bytes)?)?;
        Ok(quote(&format!("data:image/{kind};base64,{text}")))
    })
}

fn find(id: u32) -> Result<UserNotification> {
    let found = all()?.into_iter().find(|n| n.Id().is_ok_and(|other| other == id));
    found.ok_or_else(|| Error::new(E_FAIL, "That notification has gone."))
}

/// `until` is in ms since 1970.
pub fn snooze(id: u32, until: i64) -> Reply {
    with_com(|| {
        let notification = find(id)?;
        let name = notification.AppInfo()?.DisplayInfo()?.DisplayName()?.to_string();
        let (app, texts) = (app_of(&notification)?, texts_of(&notification)?);
        super::snooze::snooze(&app, &name, &texts, &stored::about_one(id), until)?;
        let _ = listener()?.RemoveNotification(id);
        done()
    })
}

/// The app's icon as a `data:` address, or `null`.
pub fn logo(app: &str) -> Reply {
    with_com(|| {
        let from_app = |notification: &UserNotification| app_of(notification).is_ok_and(|id| id == app);
        let Some(notification) = all()?.into_iter().find(from_app) else { return done() };
        // The same icon as in the dock. Not every app has the other one.
        if let Some(picture) = icons::picture_of_app(app) {
            let text = CryptographicBuffer::EncodeToBase64String(&CryptographicBuffer::CreateFromByteArray(&picture)?)?;
            // Registered ones can be anything that browsers show; most are PNG or ICO.
            let kind = if picture.starts_with(&[0, 0, 1, 0]) { "x-icon" } else { "png" };
            return Ok(quote(&format!("data:image/{kind};base64,{text}")));
        }
        let size = Size { Width: 32.0, Height: 32.0 };
        let logo = notification.AppInfo()?.DisplayInfo()?.GetLogo(size)?;
        data_address(&logo)
    })
}

pub fn dismiss(ids: &[u32]) -> Reply {
    with_com(|| {
        remove(&listener()?, ids);
        done()
    })
}

/// Windows takes a while for each, but can do several at once.
fn remove(listener: &UserNotificationListener, ids: &[u32]) {
    const AT_ONCE: usize = 12;
    std::thread::scope(|scope| {
        for part in ids.chunks(ids.len().div_ceil(AT_ONCE).max(1)) {
            scope.spawn(move || {
                for id in part {
                    // It may have been dismissed elsewhere already.
                    let _ = listener.RemoveNotification(*id);
                }
            });
        }
    });
}

/// Each by itself: Windows has a function that clears them all, but it does nothing for apps
/// that aren't from the Store.
pub fn dismiss_all() -> Reply {
    with_com(|| {
        let ids: Vec<u32> = all()?.iter().filter_map(|notification| notification.Id().ok()).collect();
        remove(&listener()?, &ids);
        // It takes Windows a moment, and new ones can arrive meanwhile.
        for _ in 0..10 {
            if all()?.is_empty() {
                return done();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        match all()?.len() {
            0 => done(),
            1 => Err(Error::new(E_FAIL, "One notification couldn't be cleared.")),
            left => Err(Error::new(E_FAIL, format!("{left} notifications couldn't be cleared."))),
        }
    })
}

/// Goes to what a notification is about, and dismisses it. If that doesn't work, it at
/// least opens the app.
pub fn open(id: u32) -> Reply {
    with_com(|| {
        let notification = find(id)?;
        let app = app_of(&notification)?;
        let stored = stored::about_one(id);
        // A snoozed one is from us, but should do what the original did.
        match super::snooze::original(&stored.launch) {
            Some((app, launch)) => {
                let original = Stored { launch: launch.to_string(), ..Default::default() };
                let is_told = activate::activate(app, &original).is_ok();
                if !is_told {
                    open_app(app)?;
                }
            }
            None => {
                if activate::activate(&app, &stored).is_err() {
                    open_app(&app)?;
                }
            }
        }
        let _ = listener()?.RemoveNotification(id);
        done()
    })
}

fn open_app(app: &str) -> Result<()> {
    let app = HSTRING::from(format!("shell:AppsFolder\\{app}"));
    let none = PCWSTR::null();
    let result = unsafe { ShellExecuteW(None, w!("open"), &app, none, none, SW_SHOWNORMAL) };
    // Values up to 32 are errors.
    if result.0 as usize > 32 { Ok(()) } else { Err(Error::new(E_FAIL, "That app can't be opened from here.")) }
}
