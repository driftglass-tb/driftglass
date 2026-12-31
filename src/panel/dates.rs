//! Days and times, the way that people write them where this PC is.

use crate::weather;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Foundation::DateTime;
use windows::Globalization::DateTimeFormatting::DateTimeFormatter;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime};
use windows::core::{HSTRING, PCSTR, PCWSTR, s, w};
use windows_collections::IIterable;

/// Between 1601 and 1970, in ms.
const EPOCH: i64 = 11_644_473_600_000;
const DAY_MS: i64 = 86_400_000;

/// In ms since 1970.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as i64)
}

/// A day of the calendar, as the number of days since 1970.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Day(pub i64);

impl Day {
    /// The month can be outside 1 to 12, for one in another year.
    pub fn of(year: i64, month: i64, day: i64) -> Self {
        let (year, month) = (year + (month - 1).div_euclid(12), (month - 1).rem_euclid(12) + 1);
        // Years that start in March have their extra day at the end.
        let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
        let (era, of_era) = (year.div_euclid(400), year.rem_euclid(400));
        let of_year = (153 * month + 2) / 5 + day - 1;
        Self(era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468)
    }

    /// Year, month and day.
    pub fn parts(self) -> (i64, i64, i64) {
        let days = self.0 + 719_468;
        let (era, of_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
        let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year + year / 4 - year / 100);
        let month = (5 * of_year + 2) / 153;
        let day = of_year - (153 * month + 2) / 5 + 1;
        let (year, month) = if month < 10 { (year, month + 3) } else { (year + 1, month - 9) };
        (year + era * 400, month, day)
    }

    pub fn today() -> Self {
        let now = unsafe { GetLocalTime() };
        Self::of(now.wYear as i64, now.wMonth as i64, now.wDay as i64)
    }

    /// Written as 2027-01-31.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.get(..10)?.split('-').map(|part| part.parse::<i64>().ok());
        let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
        let found = Self::of(year, month, day);
        (found.parts() == (year, month, day)).then_some(found)
    }

    pub fn text(self) -> String {
        let (year, month, day) = self.parts();
        format!("{year:04}-{month:02}-{day:02}")
    }

    /// From 0 for Monday.
    pub fn weekday(self) -> i64 {
        (self.0 + 3).rem_euclid(7)
    }

    /// Such as "dayofweek day month". Windows puts those in the right order.
    pub fn format(self, template: &str) -> String {
        // Noon in a place without summer time is always on that day.
        format(template, self.0 * DAY_MS + DAY_MS / 2, Some("UTC"))
    }
}

/// `time` is in ms since 1970, and `zone` is as in "Asia/Tokyo", or else that of this PC.
pub fn format(template: &str, time: i64, zone: Option<&str>) -> String {
    let make = || {
        let languages: IIterable<HSTRING> = vec![HSTRING::from(weather::locale())].into();
        let formatter = DateTimeFormatter::CreateDateTimeFormatterLanguages(&HSTRING::from(template), &languages)?;
        let time = DateTime { UniversalTime: (time + EPOCH) * 10_000 };
        match zone {
            Some(zone) => formatter.FormatUsingTimeZone(time, &HSTRING::from(zone)),
            None => formatter.Format(time),
        }
    };
    let text = make().map(|text: HSTRING| text.to_string()).unwrap_or_default();
    // Marks for the direction of the text.
    text.replace(['\u{200E}', '\u{200F}'], "")
}

pub const CLOCK: &str = "hour minute";

/// Of a forecast, which is local to its place, as in 2027-01-31T14:00.
pub fn clock_of(text: &str) -> String {
    let time = Day::parse(text).zip(text.get(11..13)).zip(text.get(14..16));
    let ms = time.and_then(|((day, hour), minute)| {
        Some(day.0 * DAY_MS + hour.parse::<i64>().ok()? * 3_600_000 + minute.parse::<i64>().ok()? * 60_000)
    });
    ms.map(|ms| format(CLOCK, ms, Some("UTC"))).unwrap_or_default()
}

fn ms_of(time: &SYSTEMTIME) -> Option<i64> {
    let mut file = FILETIME::default();
    unsafe { SystemTimeToFileTime(time, &mut file) }.ok()?;
    Some(((file.dwHighDateTime as i64) << 32 | file.dwLowDateTime as i64) / 10_000 - EPOCH)
}

/// The day and hour here.
pub fn local(time: i64) -> (Day, u32) {
    let ticks = (time + EPOCH) * 10_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut here);
    }
    (Day::of(here.wYear as i64, here.wMonth as i64, here.wDay as i64), here.wHour as u32)
}

/// When it's that hour here, in ms since 1970.
pub fn at(day: Day, hour: u16) -> i64 {
    let (year, month, date) = day.parts();
    let here = SYSTEMTIME { wYear: year as u16, wMonth: month as u16, wDay: date as u16, wHour: hour, ..Default::default() };
    let mut utc = SYSTEMTIME::default();
    let _ = unsafe { TzSpecificLocalTimeToSystemTime(None, &here, &mut utc) };
    ms_of(&utc).unwrap_or(0)
}

/// From 0 for Monday.
pub fn first_weekday() -> i64 {
    let mut value = [0u16; 4];
    let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTDAYOFWEEK, Some(&mut value)) };
    if length > 0 { (value[0] as i64 - '0' as i64).clamp(0, 6) } else { 0 }
}

/// Places with a time of their own, such as "Asia/Tokyo". From the ICU that's part of Windows,
/// which is large, so it's only loaded for this.
pub fn zones() -> Vec<String> {
    type Open = unsafe extern "C" fn(i32, PCSTR, *const i32, *mut i32) -> *mut std::ffi::c_void;
    type Next = unsafe extern "C" fn(*mut std::ffi::c_void, *mut i32, *mut i32) -> PCSTR;
    type Close = unsafe extern "C" fn(*mut std::ffi::c_void);
    const CANONICAL_LOCATION: i32 = 2;
    let mut all = Vec::new();
    unsafe {
        let Ok(icu) = LoadLibraryW(w!("icu.dll")) else { return all };
        let open = GetProcAddress(icu, s!("ucal_openTimeZoneIDEnumeration"));
        let (next, close) = (GetProcAddress(icu, s!("uenum_next")), GetProcAddress(icu, s!("uenum_close")));
        let (Some(open), Some(next), Some(close)) = (open, next, close) else { return all };
        let open = std::mem::transmute::<unsafe extern "system" fn() -> isize, Open>(open);
        let next = std::mem::transmute::<unsafe extern "system" fn() -> isize, Next>(next);
        let close = std::mem::transmute::<unsafe extern "system" fn() -> isize, Close>(close);
        let mut status = 0;
        let list = open(CANONICAL_LOCATION, PCSTR::null(), std::ptr::null(), &mut status);
        if list.is_null() {
            return all;
        }
        loop {
            let (mut length, mut status) = (0, 0);
            let zone = next(list, &mut length, &mut status);
            if zone.is_null() || status > 0 {
                break;
            }
            all.extend(zone.to_string());
        }
        close(list);
    }
    all.sort();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days() {
        assert_eq!(Day::of(1970, 1, 1).0, 0);
        assert_eq!(Day::of(2027, 1, 31).0 - Day::of(2024, 2, 28).0, 1068);
        for days in [-800_000, -1, 0, 59, 60, 19_782, 19_783, 800_000] {
            let (year, month, day) = Day(days).parts();
            assert_eq!(Day::of(year, month, day), Day(days));
        }
        assert_eq!(Day::of(2026, 14, 1).parts(), (2027, 2, 1));
        assert_eq!(Day::of(2026, 0, 1).parts(), (2025, 12, 1));
        assert_eq!(Day::of(2026, 12, 31).weekday(), 3, "a Thursday");
    }

    #[test]
    fn reads_and_writes_days() {
        assert_eq!(Day::parse("2028-02-29").unwrap().text(), "2028-02-29");
        for wrong in ["2027-02-29", "2027-13-01", "31-01-2027", "soon", ""] {
            assert_eq!(Day::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn shows_times() {
        let evening = at(Day::of(2027, 6, 1), 18);
        assert_eq!(local(evening), (Day::of(2027, 6, 1), 18));
        // The same moment is never the same hour in these.
        assert_ne!(format(CLOCK, evening, Some("Asia/Tokyo")), format(CLOCK, evening, Some("America/New_York")));
        assert!(clock_of("2027-01-31T14:05").contains("05"));
        assert_eq!(clock_of("nonsense"), "");
        assert!(Day::of(2027, 6, 1).format("month year").contains("2027"));
    }

    #[test]
    fn knows_places() {
        let zones = zones();
        assert!(zones.len() > 300 && zones.iter().any(|zone| zone == "Asia/Tokyo"), "{}", zones.len());
    }
}
