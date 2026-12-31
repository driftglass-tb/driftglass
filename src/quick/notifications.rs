//! The notifications in Windows' notification centre.

use super::stored::{self, Stored};
use super::{Reply, activate, contents, with_com};
use crate::icons;
use std::time::Duration;
use windows::Foundation::Size;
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

#[derive(Clone, PartialEq)]
pub struct Notification {
    pub id: u32,
    /// The id and name of who it's from. Not every app says that.
    pub app: String,
    pub name: String,
    /// In ms since 1970.
    pub time: i64,
    pub texts: Vec<String>,
    pub has_logo: bool,
    pub is_round: bool,
    pub has_picture: bool,
}

/// Newest first.
pub fn list() -> Reply<Vec<Notification>> {
    with_com(|| {
        let all = all()?;
        let ids: Vec<u32> = all.iter().filter_map(|notification| notification.Id().ok()).collect();
        let stored = stored::about(&ids);
        let read = |notification: &UserNotification| read(notification, stored.get(&notification.Id().ok()?)?).ok();
        let mut list: Vec<Notification> = all.iter().filter_map(read).collect();
        list.sort_by_key(|notification| std::cmp::Reverse(notification.time));
        Ok(list)
    })
}

fn read(notification: &UserNotification, stored: &Stored) -> Result<Notification> {
    let name = notification.AppInfo().and_then(|app| app.DisplayInfo()?.DisplayName());
    Ok(Notification {
        id: notification.Id()?,
        app: app_of(notification).unwrap_or_default(),
        name: name.unwrap_or_default().to_string(),
        // From 100 ns since 1601 to ms since 1970.
        time: notification.CreationTime()?.UniversalTime / 10_000 - 11_644_473_600_000,
        texts: texts_of(notification)?,
        has_logo: stored.logo.is_some(),
        is_round: stored.is_round,
        has_picture: stored.picture.is_some(),
    })
}

/// The file of a notification's own picture.
pub fn picture(id: u32, is_logo: bool) -> Option<Vec<u8>> {
    let stored = stored::about_one(id);
    let path = if is_logo { &stored.logo } else { &stored.picture };
    path.as_ref().and_then(stored::read_picture).map(|(bytes, _)| bytes)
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
        Ok(())
    })
}

/// The file of the app's icon.
pub fn logo(app: &str) -> Reply<Option<Vec<u8>>> {
    with_com(|| {
        // The same icon as in the dock. Not every app has the other one.
        if let Some(picture) = icons::picture_of_app(app) {
            return Ok(Some(picture));
        }
        let from_app = |notification: &UserNotification| app_of(notification).is_ok_and(|id| id == app);
        let Some(notification) = all()?.into_iter().find(from_app) else { return Ok(None) };
        let size = Size { Width: 32.0, Height: 32.0 };
        contents(&notification.AppInfo()?.DisplayInfo()?.GetLogo(size)?)
    })
}

pub fn dismiss(ids: &[u32]) -> Reply {
    with_com(|| {
        remove(&listener()?, ids);
        Ok(())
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
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        match all()?.len() {
            0 => Ok(()),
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
        Ok(())
    })
}

fn open_app(app: &str) -> Result<()> {
    let app = HSTRING::from(format!("shell:AppsFolder\\{app}"));
    let none = PCWSTR::null();
    let result = unsafe { ShellExecuteW(None, w!("open"), &app, none, none, SW_SHOWNORMAL) };
    // Values up to 32 are errors.
    if result.0 as usize > 32 { Ok(()) } else { Err(Error::new(E_FAIL, "That app can't be opened from here.")) }
}
