//! What the quick settings can see and change. Everything here can be slow, so it's called from other threads.
//!
//! What's read is returned as JSON.

mod activate;
mod bluetooth;
mod night_light;
mod notifications;
mod quiet;
mod snooze;
mod stored;
pub use stored::badges;
mod wifi;

use crate::panel::{Notifier, quote};
use crate::settings;
use std::ffi::c_void;
use windows::Data::Json::JsonObject;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as MediaSessions,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
use windows::Networking::NetworkOperators::{
    NetworkOperatorTetheringManager, TetheringOperationStatus, TetheringOperationalState,
};
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Storage::Streams::{Buffer, IRandomAccessStreamReference, InputStreamOptions};
use windows::Win32::Devices::Display::*;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, E_FAIL, LPARAM, RECT, S_OK};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::*;
use windows::core::{BOOL, Interface, Error, GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, PCWSTR, PWSTR, Result};
use windows_core::interface;

type Reply = std::result::Result<String, String>;

/// Runs `work` with COM ready on this thread.
fn with_com(work: impl FnOnce() -> Result<String>) -> Reply {
    // Once for the whole process, and kept, because some things outlive one request.
    static READY: std::sync::Once = std::sync::Once::new();
    READY.call_once(|| {
        let _ = unsafe { CoIncrementMTAUsage() };
    });
    work().map_err(|error| error.message())
}
fn done() -> Result<String> {
    Ok("null".into())
}

/// Takes ownership of text Windows allocated for us.
unsafe fn take(text: PWSTR) -> String {
    unsafe {
        let copy = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast()));
        copy
    }
}

// ---------------------------------------------------------------- requests

/// The work for a request from the page, if it's one of ours.
pub fn request(call: &str, message: &JsonObject, notifier: Notifier) -> Option<Box<dyn FnOnce() -> Reply + Send>> {
    let text = |name: &str| {
        message.GetNamedString(&HSTRING::from(name)).map(|text| text.to_string()).unwrap_or_default()
    };
    let number = |name: &str| message.GetNamedNumber(&HSTRING::from(name)).unwrap_or(0.0);
    let on = number("value") != 0.0;
    Some(match call {
        "sound" => Box::new(sound),
        "setVolume" => {
            let value = number("value") as f32;
            Box::new(move || set_volume(value))
        }
        "setMuted" => Box::new(move || set_muted(on)),
        "setOutput" => {
            let device = text("device");
            Box::new(move || set_output(&device))
        }
        "mixer" => Box::new(mixer),
        "setAppVolume" => {
            let (app, value) = (text("app"), number("value") as f32);
            Box::new(move || set_app_volume(&app, value))
        }
        "playing" => Box::new(playing),
        "artwork" => Box::new(artwork),
        "media" => {
            let command = text("command");
            Box::new(move || control_media(&command))
        }
        "tiles" => Box::new(tiles),
        "setTile" => {
            let tile = text("tile");
            Box::new(move || set_tile(&tile, on))
        }
        "brightness" => Box::new(brightness),
        "setBrightness" => {
            let (screen, percent) = (number("screen") as usize, number("value") as u32);
            Box::new(move || set_brightness(screen, percent))
        }
        "networks" => Box::new(move || wifi::networks(on)),
        "connect" => {
            let (name, password) = (text("name"), text("password"));
            let automatic = number("automatic") != 0.0;
            Box::new(move || wifi::connect(&name, &password, automatic))
        }
        "disconnect" => Box::new(wifi::disconnect),
        "forget" => {
            let profile = text("profile");
            Box::new(move || wifi::forget(&profile))
        }
        "notifications" => Box::new(notifications::list),
        "appLogo" => {
            let app = text("app");
            Box::new(move || notifications::logo(&app))
        }
        "dismiss" => {
            let ids: Vec<u32> = text("ids").split(',').filter_map(|id| id.parse().ok()).collect();
            Box::new(move || notifications::dismiss(&ids))
        }
        "notificationPicture" => {
            let (id, is_logo) = (number("notification") as u32, text("which") == "logo");
            Box::new(move || notifications::picture(id, is_logo))
        }
        "snooze" => {
            let (id, until) = (number("notification") as u32, number("until") as i64);
            Box::new(move || notifications::snooze(id, until))
        }
        "snoozed" => Box::new(snooze::waiting),
        "wake" => {
            let id = text("snoozed");
            Box::new(move || snooze::wake(&id))
        }
        "dismissAll" => Box::new(notifications::dismiss_all),
        "openNotification" => {
            let id = number("notification") as u32;
            Box::new(move || notifications::open(id))
        }
        "bluetooth" => Box::new(bluetooth::paired),
        "nearby" => Box::new(bluetooth::nearby),
        "stopNearby" => Box::new(bluetooth::stop_nearby),
        "pair" => {
            let id = text("device");
            Box::new(move || bluetooth::pair(&id, notifier))
        }
        "answerPairing" => {
            let answer = on.then(|| text("pin"));
            Box::new(move || {
                bluetooth::answer(answer);
                Ok("null".into())
            })
        }
        "connectDevice" => {
            let container = text("container");
            Box::new(move || bluetooth::connect(&container, on))
        }
        "removeDevice" => {
            let ids = text("devices").split('\n').map(String::from).collect::<Vec<_>>();
            Box::new(move || bluetooth::remove(&ids))
        }
        _ => return None,
    })
}

// ---------------------------------------------------------------- sound

fn devices() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}
/// Of the default speakers (`eRender`) or microphone (`eCapture`).
fn volume_of(flow: EDataFlow) -> Result<IAudioEndpointVolume> {
    unsafe { devices()?.GetDefaultAudioEndpoint(flow, eMultimedia)?.Activate(CLSCTX_ALL, None) }
}
fn volume() -> Result<IAudioEndpointVolume> {
    volume_of(eRender)
}

fn sound() -> Reply {
    with_com(|| unsafe {
        let devices = devices()?;
        let current = take(devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?.GetId()?);
        let all = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut outputs = Vec::new();
        for index in 0..all.GetCount()? {
            let device = all.Item(index)?;
            let id = take(device.GetId()?);
            let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
            let name = take(PropVariantToStringAlloc(&name)?);
            outputs.push(format!(
                "{{\"id\":{},\"name\":{},\"current\":{}}}",
                quote(&id),
                quote(&name),
                id == current
            ));
        }
        let volume = volume()?;
        Ok(format!(
            "{{\"volume\":{},\"muted\":{},\"outputs\":[{}]}}",
            volume.GetMasterVolumeLevelScalar()?,
            volume.GetMute()?.as_bool(),
            outputs.join(",")
        ))
    })
}

fn set_volume(value: f32) -> Reply {
    with_com(|| unsafe {
        let volume = volume()?;
        volume.SetMasterVolumeLevelScalar(value.clamp(0.0, 1.0), std::ptr::null())?;
        // As in Windows, moving the slider turns the sound back on.
        volume.SetMute(false, std::ptr::null())?;
        done()
    })
}
fn set_muted(muted: bool) -> Reply {
    with_com(|| unsafe {
        volume()?.SetMute(muted, std::ptr::null())?;
        done()
    })
}

/// Windows has no official way to choose the output. This is what its own sound
/// settings use, and has been the same since Windows 7. Only the one method we
/// need is spelled out; the rest just hold their places.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    unsafe fn get_mix_format(&self) -> HRESULT;
    unsafe fn get_device_format(&self) -> HRESULT;
    unsafe fn reset_device_format(&self) -> HRESULT;
    unsafe fn set_device_format(&self) -> HRESULT;
    unsafe fn get_processing_period(&self) -> HRESULT;
    unsafe fn set_processing_period(&self) -> HRESULT;
    unsafe fn get_share_mode(&self) -> HRESULT;
    unsafe fn set_share_mode(&self) -> HRESULT;
    unsafe fn get_property_value(&self) -> HRESULT;
    unsafe fn set_property_value(&self) -> HRESULT;
    unsafe fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

fn set_output(id: &str) -> Reply {
    with_com(|| unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        let id = HSTRING::from(id);
        for role in [eConsole, eMultimedia, eCommunications] {
            policy.set_default_endpoint(PCWSTR(id.as_ptr()), role).ok()?;
        }
        done()
    })
}

/// Everything that can make a sound right now: the program's name, and its volume.
/// A program can have several.
fn app_volumes() -> Result<Vec<(String, ISimpleAudioVolume)>> {
    let mut apps = Vec::new();
    unsafe {
        let device = devices()?.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for index in 0..sessions.GetCount()? {
            let session: IAudioSessionControl2 = sessions.GetSession(index)?.cast()?;
            if session.GetState()? == AudioSessionStateExpired {
                continue;
            }
            let is_system = session.IsSystemSoundsSession() == S_OK;
            let name = if is_system { None } else { program(session.GetProcessId()?) };
            if is_system || name.is_some() {
                apps.push((name.unwrap_or("System sounds".into()), session.cast()?));
            }
        }
    }
    Ok(apps)
}

/// The name of a program's file, such as `Spotify`.
fn program(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let text = PWSTR(path.as_mut_ptr());
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, text, &mut length);
        let _ = CloseHandle(process);
        found.ok()?;
        let path = String::from_utf16_lossy(&path[..length as usize]);
        std::path::Path::new(&path).file_stem().map(|name| name.to_string_lossy().into_owned())
    }
}

fn mixer() -> Reply {
    with_com(|| {
        let mut apps: std::collections::BTreeMap<String, f32> = Default::default();
        for (name, volume) in app_volumes()? {
            let level = unsafe { volume.GetMasterVolume() }?;
            apps.entry(name).and_modify(|old| *old = old.max(level)).or_insert(level);
        }
        let apps: Vec<String> = apps
            .iter()
            .map(|(name, level)| format!("{{\"app\":{},\"volume\":{level}}}", quote(name)))
            .collect();
        Ok(format!("[{}]", apps.join(",")))
    })
}

fn set_app_volume(app: &str, value: f32) -> Reply {
    with_com(|| {
        for (name, volume) in app_volumes()? {
            if name == app {
                unsafe { volume.SetMasterVolume(value.clamp(0.0, 1.0), std::ptr::null()) }?;
            }
        }
        done()
    })
}

// ---------------------------------------------------------------- what's playing

/// `null` if nothing is.
fn playing() -> Reply {
    with_com(|| {
        // Having no current session is reported as an error.
        let Ok(session) = MediaSessions::RequestAsync()?.join()?.GetCurrentSession() else {
            return done();
        };
        let about = session.TryGetMediaPropertiesAsync()?.join()?;
        let info = session.GetPlaybackInfo()?;
        let can = info.Controls()?;
        Ok(format!(
            "{{\"title\":{},\"artist\":{},\"playing\":{},\"canNext\":{},\"canPrevious\":{}}}",
            quote(&about.Title()?.to_string()),
            quote(&about.Artist()?.to_string()),
            info.PlaybackStatus()? == PlaybackStatus::Playing,
            can.IsNextEnabled()?,
            can.IsPreviousEnabled()?,
        ))
    })
}

/// The album art or video picture as a `data:` address, or `null`.
fn artwork() -> Reply {
    with_com(|| {
        let session = MediaSessions::RequestAsync()?.join()?.GetCurrentSession()?;
        data_address(&session.TryGetMediaPropertiesAsync()?.join()?.Thumbnail()?)
    })
}

/// A picture in a form that the page can show, or `null` if there's nothing in it.
fn data_address(picture: &impl Interface) -> Result<String> {
    const LARGEST: u32 = 4 << 20;
    let stream = picture.cast::<IRandomAccessStreamReference>()?.OpenReadAsync()?.join()?;
    let size = u32::try_from(stream.Size()?).unwrap_or(u32::MAX);
    if size == 0 || size > LARGEST {
        return done();
    }
    let buffer = Buffer::Create(size)?;
    let bytes = stream.ReadAsync(&buffer, size, InputStreamOptions::None)?.join()?;
    let text = CryptographicBuffer::EncodeToBase64String(&bytes)?;
    Ok(quote(&format!("data:{};base64,{text}", stream.ContentType()?)))
}

fn control_media(command: &str) -> Reply {
    with_com(|| {
        let session = MediaSessions::RequestAsync()?.join()?.GetCurrentSession()?;
        match command {
            "next" => session.TrySkipNextAsync()?.join()?,
            "previous" => session.TrySkipPreviousAsync()?.join()?,
            _ => session.TryTogglePlayPauseAsync()?.join()?,
        };
        done()
    })
}

// ---------------------------------------------------------------- tiles

fn radio_name(kind: RadioKind) -> Option<&'static str> {
    match kind {
        RadioKind::WiFi => Some("wifi"),
        RadioKind::Bluetooth => Some("bluetooth"),
        _ => None,
    }
}

/// The network's name, if it's connected by Wi-Fi.
fn wifi_network() -> Result<String> {
    for profile in NetworkInformation::GetConnectionProfiles()? {
        let connected = profile.GetNetworkConnectivityLevel()? != NetworkConnectivityLevel::None;
        if profile.IsWlanConnectionProfile()? && connected {
            return Ok(profile.ProfileName()?.to_string());
        }
    }
    Ok(String::new())
}

/// What's on and off. Things this PC doesn't have are left out.
fn tiles() -> Reply {
    with_com(|| {
        let mut parts = vec![format!("\"dark\":{}", settings::is_dark_mode())];
        let mut any_on = false;
        let mut has_radio = false;
        for radio in Radio::GetRadiosAsync()?.join()? {
            let on = radio.State()? == RadioState::On;
            (any_on, has_radio) = (any_on || on, true);
            if let Some(name) = radio_name(radio.Kind()?) {
                parts.push(format!("\"{name}\":{on}"));
            }
        }
        if has_radio {
            parts.push(format!("\"airplane\":{}", !any_on));
        }
        if let Ok(on) = quiet::is_on() {
            parts.push(format!("\"quiet\":{on}"));
        }
        if let Some(on) = night_light::state() {
            parts.push(format!("\"night\":{on}"));
        }
        if let Ok(state) = hotspot().and_then(|hotspot| hotspot.TetheringOperationalState()) {
            parts.push(format!("\"hotspot\":{}", state == TetheringOperationalState::On));
        }
        parts.push(format!("\"network\":{}", quote(&wifi_network().unwrap_or_default())));
        if let Ok(muted) = volume_of(eCapture).and_then(|mic| unsafe { mic.GetMute() }) {
            parts.push(format!("\"microphone\":{}", !muted.as_bool()));
        }
        let mut power = SYSTEM_POWER_STATUS::default();
        let has_power = unsafe { GetSystemPowerStatus(&mut power) }.is_ok();
        // 255 means there's no battery.
        if has_power && power.BatteryLifePercent <= 100 {
            let (percent, charging) = (power.BatteryLifePercent, power.ACLineStatus == 1);
            parts.push(format!("\"battery\":{percent},\"charging\":{charging}"));
        }
        Ok(format!("{{{}}}", parts.join(",")))
    })
}

fn set_tile(name: &str, on: bool) -> Reply {
    match name {
        "wifi" | "bluetooth" => set_radios(|kind| radio_name(kind) == Some(name), on),
        "airplane" => airplane_mode(on),
        "quiet" => with_com(|| {
            quiet::set(on)?;
            done()
        }),
        "hotspot" => with_com(|| {
            let hotspot = hotspot()?;
            let result = if on { hotspot.StartTetheringAsync()? } else { hotspot.StopTetheringAsync()? };
            match result.join()?.Status()? {
                TetheringOperationStatus::Success => done(),
                _ => Err(Error::new(E_FAIL, "Windows couldn't change the hotspot.")),
            }
        }),
        "night" => match night_light::set(on) {
            true => Ok("null".into()),
            false => Err("Night light can't be switched on this version of Windows.".into()),
        },
        "microphone" => with_com(|| unsafe {
            volume_of(eCapture)?.SetMute(!on, std::ptr::null())?;
            done()
        }),
        "dark" => {
            settings::set_dark_mode(on);
            Ok("null".into())
        }
        _ => Err("Unknown tile.".into()),
    }
}

/// Shares the connection that's in use now.
fn hotspot() -> Result<NetworkOperatorTetheringManager> {
    let connection = NetworkInformation::GetInternetConnectionProfile()?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&connection)
}

fn set_radios(which: impl Fn(RadioKind) -> bool, on: bool) -> Reply {
    with_com(|| {
        if Radio::RequestAccessAsync()?.join()? != RadioAccessStatus::Allowed {
            return Err(Error::new(E_FAIL, "Windows doesn't let apps change this."));
        }
        let state = if on { RadioState::On } else { RadioState::Off };
        for radio in Radio::GetRadiosAsync()?.join()? {
            if which(radio.Kind()?) {
                radio.SetStateAsync(state)?.join()?;
            }
        }
        done()
    })
}

/// Turns every radio off, or those back on that were on before.
fn airplane_mode(on: bool) -> Reply {
    if !on {
        let before = settings::radios_before_airplane();
        return set_radios(|kind| before & 1 << kind.0 != 0, true);
    }
    let was_on = with_com(|| {
        let mut was_on = 0u32;
        for radio in Radio::GetRadiosAsync()?.join()? {
            if radio.State()? == RadioState::On {
                was_on |= 1 << radio.Kind()?.0;
            }
        }
        Ok(was_on.to_string())
    })?;
    settings::save_radios_before_airplane(was_on.parse().unwrap_or(u32::MAX));
    set_radios(|_| true, false)
}

// ---------------------------------------------------------------- brightness

/// Every screen that can be controlled, from left to right.
struct Screens(Vec<PHYSICAL_MONITOR>);

impl Screens {
    fn new() -> Self {
        unsafe extern "system" fn collect(m: HMONITOR, _: HDC, area: *mut RECT, out: LPARAM) -> BOOL {
            let out = unsafe { &mut *(out.0 as *mut Vec<(i32, HMONITOR)>) };
            out.push((unsafe { (*area).left }, m));
            true.into()
        }
        let mut monitors: Vec<(i32, HMONITOR)> = Vec::new();
        let mut screens = Vec::new();
        unsafe {
            let out = LPARAM((&raw mut monitors).cast::<c_void>() as isize);
            let _ = EnumDisplayMonitors(None, None, Some(collect), out);
            monitors.sort_by_key(|(left, _)| *left);
            for (_, monitor) in monitors {
                let mut count = 0;
                if GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count).is_err() {
                    continue;
                }
                let mut found = vec![PHYSICAL_MONITOR::default(); count as usize];
                if GetPhysicalMonitorsFromHMONITOR(monitor, &mut found).is_ok() {
                    screens.append(&mut found);
                }
            }
        }
        Self(screens)
    }
}
impl Drop for Screens {
    fn drop(&mut self) {
        let _ = unsafe { DestroyPhysicalMonitors(&self.0) };
    }
}

/// Lowest, current and highest. `None` if the screen can't be controlled.
fn brightness_of(screen: &PHYSICAL_MONITOR) -> Option<(u32, u32, u32)> {
    let (mut low, mut now, mut high) = (0, 0, 0);
    let ok = unsafe { GetMonitorBrightness(screen.hPhysicalMonitor, &mut low, &mut now, &mut high) };
    (ok != 0 && high > low).then_some((low, now, high))
}

/// Percentages, or `null` for screens that can't be controlled.
fn brightness() -> Reply {
    let screens = Screens::new();
    let all: Vec<String> = screens
        .0
        .iter()
        .map(|screen| match brightness_of(screen) {
            Some((low, now, high)) => (now.saturating_sub(low) * 100 / (high - low)).to_string(),
            None => "null".into(),
        })
        .collect();
    Ok(format!("[{}]", all.join(",")))
}

fn set_brightness(index: usize, percent: u32) -> Reply {
    let screens = Screens::new();
    let screen = screens.0.get(index).ok_or("That screen has gone.")?;
    let (low, _, high) = brightness_of(screen).ok_or("This screen can't be controlled.")?;
    let value = low + percent.min(100) * (high - low) / 100;
    if unsafe { SetMonitorBrightness(screen.hPhysicalMonitor, value) } == 0 {
        return Err("The screen didn't accept that.".into());
    }
    Ok("null".into())
}
