//! Choices that are remembered between runs, stored in the registry.

use windows::Win32::System::Registry::*;
use windows::core::{PCWSTR, w};

const KEY: PCWSTR = w!("Software\\TaskbarApp");
const STYLE: PCWSTR = w!("FullWidthBar");
const TIMER_X: PCWSTR = w!("TimerX");
const TIMER_Y: PCWSTR = w!("TimerY");
const NO_FULLSCREEN_TIME: PCWSTR = w!("HideTimeInFullscreen");
/// Only present while we have changed the Windows taskbar's own setting.
const ORIGINAL_AUTO_HIDE: PCWSTR = w!("OriginalAutoHide");

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    /// A floating dock. Tucks away behind a hint when an app is maximized.
    Dock,
    /// An always-visible bar that maximized apps make room for.
    Bar,
}

pub fn load_style() -> Style {
    match read(STYLE) {
        Some(1) => Style::Bar,
        _ => Style::Dock,
    }
}

pub fn save_style(style: Style) {
    write(STYLE, (style == Style::Bar) as u32);
}

/// Windows' own "Transparency effects" setting.
pub fn transparency_effects() -> bool {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    read_from(key, w!("EnableTransparency")) != Some(0)
}

pub fn fullscreen_time() -> bool {
    read(NO_FULLSCREEN_TIME) != Some(1)
}

pub fn save_fullscreen_time(show: bool) {
    write(NO_FULLSCREEN_TIME, !show as u32);
}

/// Where the last timer window was left, in pixels.
pub fn timer_position() -> Option<(i32, i32)> {
    Some((read(TIMER_X)? as i32, read(TIMER_Y)? as i32)) // negative on some monitors
}

pub fn save_timer_position(x: i32, y: i32) {
    write(TIMER_X, x as u32);
    write(TIMER_Y, y as u32);
}

pub fn original_auto_hide() -> Option<bool> {
    read(ORIGINAL_AUTO_HIDE).map(|value| value != 0)
}

pub fn set_original_auto_hide(value: Option<bool>) {
    match value {
        Some(value) => write(ORIGINAL_AUTO_HIDE, value as u32),
        None => {
            let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, ORIGINAL_AUTO_HIDE) };
        }
    }
}

fn read(name: PCWSTR) -> Option<u32> {
    read_from(KEY, name)
}

fn read_from(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let data = Some((&raw mut value).cast());
    let flags = RRF_RT_REG_DWORD;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, flags, None, data, Some(&mut size)) }
        .is_ok()
        .then_some(value)
}

fn write(name: PCWSTR, value: u32) {
    let data = Some((&raw const value).cast());
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_DWORD.0, data, 4) };
}
