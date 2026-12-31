//! The current weather, from Open-Meteo, for roughly where this PC is.
//!
//! The location comes from Windows, so its privacy settings apply. It's rounded
//! to about 10 km before it's sent, and nothing else is sent with it.

use crate::http;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Data::Json::JsonObject;
use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator, PositionAccuracy};
use windows::Win32::Globalization::{
    GetLocaleInfoEx, GetUserDefaultLocaleName, LOCALE_IMEASURE,
};
use windows::core::{HSTRING, PCWSTR, Result, h};

const REFRESH: Duration = Duration::from_secs(30 * 60);
const RETRY: Duration = Duration::from_secs(60);
/// When updates fail, an old reading is better than none for this long.
const KEEP_OLD: Duration = Duration::from_secs(2 * 60 * 60);

#[derive(Clone, Debug, PartialEq)]
pub enum Weather {
    Loading,
    /// Windows won't tell us where we are.
    NoLocation,
    Unavailable,
    Now { temperature: String, icon: &'static str, summary: &'static str },
}

static LATEST: Mutex<Weather> = Mutex::new(Weather::Loading);

pub fn latest() -> Weather {
    LATEST.lock().map(|weather| weather.clone()).unwrap_or(Weather::Unavailable)
}

/// Keeps `latest` up to date from a background thread.
pub fn start() {
    std::thread::spawn(|| {
        let mut last_success: Option<Instant> = None;
        loop {
            let weather = fetch().unwrap_or(Weather::Unavailable);
            let worked = matches!(weather, Weather::Now { .. });
            if worked {
                last_success = Some(Instant::now());
            }
            let old_is_stale = last_success.is_none_or(|time| time.elapsed() > KEEP_OLD);
            if (worked || old_is_stale) && let Ok(mut latest) = LATEST.lock() {
                *latest = weather;
            }
            std::thread::sleep(if worked { REFRESH } else { RETRY });
        }
    });
}

fn fetch() -> Result<Weather> {
    match request("current=temperature_2m,weather_code,is_day")? {
        Some(reply) => parse(&HSTRING::from(reply), if uses_fahrenheit() { "°F" } else { "°C" }),
        None => Ok(Weather::NoLocation),
    }
}

/// A full forecast for the widgets panel, as Open-Meteo's own JSON.
pub fn forecast() -> std::result::Result<String, String> {
    let reply = request(
        "current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,\
         wind_speed_10m,is_day\
         &hourly=temperature_2m,weather_code,precipitation_probability,is_day\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,\
         precipitation_probability_max,sunrise,sunset\
         &timezone=auto&forecast_days=7",
    );
    match reply {
        Ok(Some(json)) => Ok(json),
        Ok(None) => Err("no-location".into()),
        Err(error) => Err(error.message()),
    }
}

/// Asks Open-Meteo about here. `None` if Windows won't say where that is.
fn request(what: &str) -> Result<Option<String>> {
    if Geolocator::RequestAccessAsync()?.join()? != GeolocationAccessStatus::Allowed {
        return Ok(None);
    }
    let locator = Geolocator::new()?;
    locator.SetDesiredAccuracy(PositionAccuracy::Default)?;
    let position = locator.GetGeopositionAsync()?.join()?.Coordinate()?.Point()?.Position()?;

    let temperature = if uses_fahrenheit() { "fahrenheit" } else { "celsius" };
    let region = locale();
    let uses_miles = region.ends_with("-GB") || region.ends_with("-US");
    let wind = if uses_miles { "mph" } else { "kmh" };
    let path = format!(
        "/v1/forecast?latitude={:.1}&longitude={:.1}&{what}\
         &temperature_unit={temperature}&wind_speed_unit={wind}",
        position.Latitude, position.Longitude
    );
    http::get("api.open-meteo.com", &path).map(Some)
}

/// The user's regional format, such as `en-GB`.
pub fn locale() -> String {
    let mut name = [0u16; 85];
    let length = unsafe { GetUserDefaultLocaleName(&mut name) }.max(1) as usize;
    String::from_utf16_lossy(&name[..length - 1])
}

fn parse(reply: &HSTRING, unit: &str) -> Result<Weather> {
    let current = JsonObject::Parse(reply)?.GetNamedObject(h!("current"))?;
    let temperature = current.GetNamedNumber(h!("temperature_2m"))?.round() as i32;
    let code = current.GetNamedNumber(h!("weather_code"))? as u32;
    let is_day = current.GetNamedNumber(h!("is_day"))? != 0.0;
    let (icon, summary) = describe(code, is_day);
    Ok(Weather::Now { temperature: format!("{temperature}{unit}"), icon, summary })
}

/// Icon and text for a WMO weather code.
pub fn describe(code: u32, is_day: bool) -> (&'static str, &'static str) {
    match code {
        0 if is_day => ("☀️", "Sunny"),
        0 => ("🌙", "Clear"),
        1 | 2 if is_day => ("⛅", "Some cloud"),
        1 | 2 => ("☁️", "Some cloud"),
        3 => ("☁️", "Cloudy"),
        45 | 48 => ("🌫️", "Fog"),
        51..=57 => ("🌧️", "Drizzle"),
        61..=67 => ("🌧️", "Rain"),
        71..=77 | 85 | 86 => ("❄️", "Snow"),
        80..=82 => ("🌧️", "Showers"),
        95..=99 => ("⛈️", "Storms"),
        _ => ("☁️", "Unknown"),
    }
}

/// Windows has no per-user temperature unit here, so go by the measurement system.
fn uses_fahrenheit() -> bool {
    let mut value = [0u16; 4];
    let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IMEASURE, Some(&mut value)) };
    length > 0 && value[0] == b'1' as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the internet and location access: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn fetches_real_weather() {
        assert!(matches!(fetch().unwrap(), Weather::Now { .. }));
    }

    #[test]
    fn reads_a_reply() {
        let reply = h!(r#"{"current":{"temperature_2m":-0.4,"weather_code":71,"is_day":0}}"#);
        let expected =
            Weather::Now { temperature: "0°C".into(), icon: "❄️", summary: "Snow" };
        assert_eq!(parse(reply, "°C").unwrap(), expected);
        assert!(parse(h!(r#"{"error":true}"#), "°C").is_err());
        assert!(parse(h!("<html>"), "°C").is_err());
    }
}
