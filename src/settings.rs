//! Choices that are remembered between runs, stored in the registry.

use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, LPARAM, WPARAM};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_B,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{HSTRING, PCWSTR, w};

const KEY: PCWSTR = w!("Software\\Driftglass");
/// Windows' own colour settings.
const THEME: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
/// Windows' own settings for its taskbar.
const TASKBAR: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
const STYLE: PCWSTR = w!("FullWidthBar");
const TIMER_X: PCWSTR = w!("TimerX");
const TIMER_Y: PCWSTR = w!("TimerY");
const AIM_SPEED: PCWSTR = w!("AimSpeed");
const GLASS_TINT: PCWSTR = w!("GlassTint");
const DOCK_SIZE: PCWSTR = w!("DockSize");
const TOUCH_MODE: PCWSTR = w!("TouchMode");
const HOTKEY: PCWSTR = w!("Hotkey");
const RADIOS_BEFORE: PCWSTR = w!("RadiosBeforeAirplane");
const CALENDAR_FOLDED: PCWSTR = w!("CalendarFolded");
const WINDOWS_START: PCWSTR = w!("WindowsStart");
const TIMER_SILENT: PCWSTR = w!("TimerSilent");
const NO_FULLSCREEN_TIME: PCWSTR = w!("HideTimeInFullscreen");
/// Only present while we have changed the Windows taskbar's own setting.
const ORIGINAL_AUTO_HIDE: PCWSTR = w!("OriginalAutoHide");
const PINS: PCWSTR = w!("PinnedApps");
const NATIVE_UNPINS: PCWSTR = w!("UnpinnedNativeApps");
/// Has a value for each widget that's open, so that they don't write over each other.
const WIDGETS: PCWSTR = w!("Software\\Driftglass\\OpenWidgets");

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
    read_from(THEME, w!("EnableTransparency")) != Some(0)
}

/// Windows' own "Show badges on taskbar apps" setting.
pub fn badges() -> bool {
    read_from(TASKBAR, w!("TaskbarBadges")) != Some(0)
}

/// Windows' own "Show flashing on taskbar apps" setting.
pub fn flashing() -> bool {
    read_from(TASKBAR, w!("TaskbarFlashing")) != Some(0)
}

/// Whether Windows and its apps are dark.
pub fn is_dark_mode() -> bool {
    read_from(THEME, w!("AppsUseLightTheme")) == Some(0)
}

pub fn set_dark_mode(dark: bool) {
    for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
        write_to(THEME, name, !dark as u32);
    }
    // Apps watch for this to change colour while they're open.
    let changed = LPARAM(w!("ImmersiveColorSet").as_ptr() as isize);
    let (to_all, nothing) = (HWND_BROADCAST, WPARAM(0));
    unsafe {
        SendMessageTimeoutW(to_all, WM_SETTINGCHANGE, nothing, changed, SMTO_ABORTIFHUNG, 200, None)
    };
}

pub fn fullscreen_time() -> bool {
    read(NO_FULLSCREEN_TIME) != Some(1)
}

pub fn save_fullscreen_time(show: bool) {
    write(NO_FULLSCREEN_TIME, !show as u32);
}

/// How fast the mouse has to head for the dock to open it early, in DIPs per second.
pub fn aim_speed() -> u32 {
    read(AIM_SPEED).unwrap_or(2500).clamp(800, 6000)
}
pub fn save_aim_speed(speed: u32) {
    write(AIM_SPEED, speed);
}

/// How dark the frosted glass is, in percent.
pub fn glass_tint() -> u32 {
    read(GLASS_TINT).unwrap_or(62).clamp(20, 95)
}
pub fn save_glass_tint(percent: u32) {
    write(GLASS_TINT, percent);
}

/// How big the docks are, in percent of what suits the screen.
pub fn dock_size() -> u32 {
    read(DOCK_SIZE).unwrap_or(100).clamp(70, 130)
}
pub fn save_dock_size(percent: u32) {
    write(DOCK_SIZE, percent);
}

/// Whether everything is bigger, for fingers.
pub fn touch_mode() -> bool {
    read(TOUCH_MODE) == Some(1)
}
pub fn save_touch_mode(on: bool) {
    write(TOUCH_MODE, on as u32);
}

/// Which kinds of radio to turn back on after aeroplane mode, as bits.
pub fn radios_before_airplane() -> u32 {
    read(RADIOS_BEFORE).unwrap_or(u32::MAX)
}
pub fn save_radios_before_airplane(radios: u32) {
    write(RADIOS_BEFORE, radios);
}

/// Whether the calendar under the notifications is folded away.
pub fn calendar_folded() -> bool {
    read(CALENDAR_FOLDED) == Some(1)
}
pub fn save_calendar_folded(folded: bool) {
    write(CALENDAR_FOLDED, folded as u32);
}

/// Whether the Windows key opens our start menu instead of the one in Windows.
pub fn own_start_menu() -> bool {
    read(WINDOWS_START) != Some(1)
}
pub fn save_own_start_menu(on: bool) {
    write(WINDOWS_START, !on as u32);
}

pub fn timer_sound() -> bool {
    read(TIMER_SILENT) != Some(1)
}
pub fn save_timer_sound(on: bool) {
    write(TIMER_SILENT, !on as u32);
}

/// The shortcut that switches to the Windows taskbar and back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hotkey {
    pub modifiers: HOT_KEY_MODIFIERS,
    /// A letter, a digit or F1 to F12, as a virtual key code.
    pub key: u32,
}

impl Hotkey {
    /// `None` if it isn't one we allow: it needs Ctrl or Alt, to not get in the
    /// way of typing.
    pub fn new(modifiers: u32, key: u32) -> Option<Self> {
        let modifiers = HOT_KEY_MODIFIERS(modifiers & (MOD_CONTROL | MOD_ALT | MOD_SHIFT).0);
        let has_modifier = modifiers.0 & (MOD_CONTROL | MOD_ALT).0 != 0;
        let is_key = matches!(key, 0x30..=0x39 | 0x41..=0x5A | 0x70..=0x7B);
        (has_modifier && is_key).then_some(Self { modifiers, key })
    }

    pub fn load() -> Self {
        read(HOTKEY).and_then(|value| Self::new(value >> 16, value & 0xFFFF)).unwrap_or(Self {
            modifiers: MOD_CONTROL | MOD_ALT,
            key: VK_B.0 as u32,
        })
    }

    pub fn save(self) {
        write(HOTKEY, self.modifiers.0 << 16 | self.key);
    }
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for (modifier, name) in [(MOD_CONTROL, "Ctrl+"), (MOD_ALT, "Alt+"), (MOD_SHIFT, "Shift+")] {
            if self.modifiers.0 & modifier.0 != 0 {
                f.write_str(name)?;
            }
        }
        match self.key {
            0x70..=0x7B => write!(f, "F{}", self.key - 0x6F),
            key => write!(f, "{}", key as u8 as char),
        }
    }
}

/// Where the last timer window was left, in pixels.
pub fn timer_position() -> Option<(i32, i32)> {
    Some((read(TIMER_X)? as i32, read(TIMER_Y)? as i32)) // negative on some monitors
}

pub fn save_timer_position(x: i32, y: i32) {
    write(TIMER_X, x as u32);
    write(TIMER_Y, y as u32);
}

/// The widgets that are open, or were when Windows ended, with their left and bottom in pixels.
pub fn open_widgets() -> Vec<(String, (i32, i32))> {
    let mut all = Vec::new();
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, WIDGETS, None, KEY_READ, &mut key).is_err() {
            return all;
        }
        for index in 0.. {
            let mut name = [0u16; 512];
            let (mut length, mut kind) = (name.len() as u32, 0);
            let (mut at, mut size) = ([0u8; 8], 8);
            let text = Some(windows::core::PWSTR(name.as_mut_ptr()));
            let read = RegEnumValueW(key, index, text, &mut length, None, Some(&mut kind), Some(at.as_mut_ptr()), Some(&mut size));
            if read == ERROR_NO_MORE_ITEMS {
                break;
            }
            if read.is_ok() && kind == REG_QWORD.0 && size == 8 {
                let at = u64::from_le_bytes(at);
                all.push((String::from_utf16_lossy(&name[..length as usize]), ((at >> 32) as i32, at as i32)));
            } else if read.is_err() && read != ERROR_MORE_DATA {
                break;
            }
        }
        let _ = RegCloseKey(key);
    }
    all
}

pub fn save_open_widget(which: &str, (left, bottom): (i32, i32)) {
    let at = (left as u32 as u64) << 32 | bottom as u32 as u64;
    let data = Some((&raw const at).cast());
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, WIDGETS, &HSTRING::from(which), REG_QWORD.0, data, 8) };
}

pub fn forget_open_widget(which: &str) {
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, WIDGETS, &HSTRING::from(which)) };
}

/// Apps kept on the taskbar when they have no open windows.
pub fn pinned_apps() -> Vec<String> {
    read_string_list(PINS)
}

pub fn unpinned_native_apps() -> Vec<String> {
    read_string_list(NATIVE_UNPINS)
}

fn read_string_list(name: PCWSTR) -> Vec<String> {
    let mut data = vec![0u16; 32768];
    let mut size = (data.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_MULTI_SZ, None,
            Some(data.as_mut_ptr().cast()), Some(&mut size))
    };
    if result.is_err() { return Vec::new(); }
    data.split(|unit| *unit == 0).take_while(|part| !part.is_empty())
        .map(String::from_utf16_lossy).collect()
}

pub fn save_pinned_apps(apps: &[String]) {
    save_string_list(PINS, apps);
}

pub fn save_unpinned_native_apps(apps: &[String]) {
    save_string_list(NATIVE_UNPINS, apps);
}

fn save_string_list(name: PCWSTR, apps: &[String]) {
    let mut data: Vec<u16> = apps.iter().flat_map(|app| app.encode_utf16().chain(std::iter::once(0))).collect();
    data.push(0);
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_MULTI_SZ.0,
        Some(data.as_ptr().cast()), (data.len() * 2) as u32) };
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

/// Text from anywhere in the current user's registry.
pub fn read_text(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    let data = Some(text.as_mut_ptr().cast());
    unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_SZ, None, data, Some(&mut size)) }.ok().ok()?;
    let end = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
    Some(String::from_utf16_lossy(&text[..end]))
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
    write_to(KEY, name, value);
}

fn write_to(key: PCWSTR, name: PCWSTR, value: u32) {
    let data = Some((&raw const value).cast());
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_DWORD.0, data, 4) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_where_widgets_are() {
        let which = format!("widget:test-{}", std::process::id());
        let mine = || open_widgets().into_iter().find(|(name, _)| *name == which).map(|(_, at)| at);
        for at in [(10, 1000), (-1910, -5)] {
            save_open_widget(&which, at);
            assert_eq!(mine(), Some(at));
        }
        forget_open_widget(&which);
        assert_eq!(mine(), None);
    }

    #[test]
    fn hotkeys_need_a_modifier_and_an_ordinary_key() {
        let text = |modifiers, key| Hotkey::new(modifiers, key).map(|hotkey| hotkey.to_string());
        assert_eq!(text(3, 'B' as u32).as_deref(), Some("Ctrl+Alt+B"));
        assert_eq!(text(6, 0x7B).as_deref(), Some("Ctrl+Shift+F12"));
        assert_eq!(text(0, 'B' as u32), None, "would block typing");
        assert_eq!(text(4, 'B' as u32), None, "just a capital letter");
        assert_eq!(text(2, 0x0D), None, "not Enter");
    }
}
