//! Bluetooth devices: which there are, pairing, and connecting audio ones.

use super::{Reply, devices, done, take, with_com};
use crate::panel::{Notifier, quote};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;
use windows::Devices::Enumeration::*;
use windows::Foundation::{IReference, TypedEventHandler};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_ContainerId;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
use windows::Win32::System::Com::{CLSCTX_ALL, STGM_READ};
use windows::core::{Error, GUID, HSTRING, Interface, Ref, Result};
use windows_collections::IIterable;

/// Classic Bluetooth and Bluetooth Low Energy. Many devices are both.
const IS_BLUETOOTH: &str = "(System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" \
     OR System.Devices.Aep.ProtocolId:=\"{bb7bb05e-5972-42b5-94fc-76eaa7084d49}\")";
const ANSWER_TIME: Duration = Duration::from_secs(60);

/// One thing with a name, which can be several devices to Windows.
struct Device {
    name: String,
    ids: Vec<String>,
    connected: bool,
}

fn property<T: windows::core::RuntimeType + 'static>(device: &DeviceInformation, name: &str) -> Option<T> {
    let value = device.Properties().ok()?.Lookup(&HSTRING::from(name)).ok()?;
    value.cast::<IReference<T>>().ok()?.Value().ok()
}

fn filter(paired: bool) -> HSTRING {
    let paired = if paired { "True" } else { "False" };
    HSTRING::from(format!(
        "{IS_BLUETOOTH} AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#{paired}"
    ))
}
fn wanted() -> IIterable<HSTRING> {
    let names = ["System.Devices.Aep.IsConnected", "System.Devices.Aep.ContainerId"];
    names.map(HSTRING::from).to_vec().into()
}

/// By physical device.
fn group(all: impl IntoIterator<Item = DeviceInformation>) -> Result<HashMap<GUID, Device>> {
    let mut devices: HashMap<GUID, Device> = HashMap::new();
    for device in all {
        let name = device.Name()?.to_string();
        if name.trim().is_empty() {
            continue; // nobody could tell what these are
        }
        let id = device.Id()?.to_string();
        let container = property(&device, "System.Devices.Aep.ContainerId").unwrap_or_else(GUID::zeroed);
        let connected = property(&device, "System.Devices.Aep.IsConnected").unwrap_or(false);
        // Without a container, only a shared name could tell that it's one device.
        let key = devices.iter().find(|(_, d)| d.name == name).map_or(container, |(key, _)| *key);
        let entry = devices.entry(key).or_insert(Device { name, ids: Vec::new(), connected: false });
        entry.ids.push(id);
        entry.connected |= connected;
    }
    Ok(devices)
}

fn to_json(devices: &HashMap<GUID, Device>, audio: &[GUID]) -> String {
    let mut all: Vec<_> = devices.iter().collect();
    all.sort_by_key(|(_, device)| (!device.connected, device.name.to_lowercase()));
    let all: Vec<String> = all
        .into_iter()
        .map(|(container, device)| {
            let ids: Vec<String> = device.ids.iter().map(|id| quote(id)).collect();
            format!(
                "{{\"name\":{},\"ids\":[{}],\"container\":\"{container:?}\",\"connected\":{},\"audio\":{}}}",
                quote(&device.name),
                ids.join(","),
                device.connected,
                audio.contains(container),
            )
        })
        .collect();
    format!("[{}]", all.join(","))
}

type Found = Arc<Mutex<HashMap<HSTRING, DeviceInformation>>>;
struct Search {
    watcher: DeviceWatcher,
    found: Found,
}
/// For paired devices, and for new ones. They keep looking for as long as they're
/// here, because a one-off list takes Windows half a minute.
static PAIRED: Mutex<Option<Search>> = Mutex::new(None);
static NEARBY: Mutex<Option<Search>> = Mutex::new(None);

/// What a search has found so far. The first call starts it.
fn found_by(search: &Mutex<Option<Search>>, paired: bool) -> Result<HashMap<GUID, Device>> {
    let Ok(mut search) = search.lock() else { return Err(E_FAIL.into()) };
    if search.is_none() {
        *search = Some(start_search(paired)?);
        // What Windows already knows arrives almost at once.
        std::thread::sleep(Duration::from_millis(400));
    }
    let found: Vec<_> = match search.as_ref().map(|search| search.found.lock()) {
        Some(Ok(found)) => found.values().cloned().collect(),
        _ => Vec::new(),
    };
    group(found)
}

pub fn paired() -> Reply {
    with_com(|| {
        let audio: Vec<GUID> = audio_controls()?.into_iter().map(|(container, _)| container).collect();
        Ok(to_json(&found_by(&PAIRED, true)?, &audio))
    })
}

pub fn nearby() -> Reply {
    with_com(|| Ok(to_json(&found_by(&NEARBY, false)?, &[])))
}

pub fn stop_nearby() -> Reply {
    with_com(|| {
        if let Some(search) = NEARBY.lock().ok().and_then(|mut search| search.take()) {
            let _ = search.watcher.Stop();
        }
        done()
    })
}

fn start_search(paired: bool) -> Result<Search> {
    let kind = DeviceInformationKind::AssociationEndpoint;
    let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &filter(paired),
        &wanted(),
        kind,
    )?;
    let found = Found::default();
    let list = found.clone();
    watcher.Added(&TypedEventHandler::new(move |_, device: Ref<DeviceInformation>| {
        if let (Ok(device), Ok(mut list)) = (device.ok(), list.lock()) {
            list.insert(device.Id()?, device.clone());
        }
        Ok(())
    }))?;
    // Names often arrive a little later.
    let list = found.clone();
    watcher.Updated(&TypedEventHandler::new(move |_, update: Ref<DeviceInformationUpdate>| {
        let update = update.ok()?;
        if let Some(device) = list.lock().ok().and_then(|list| list.get(&update.Id().ok()?).cloned()) {
            device.Update(update)?;
        }
        Ok(())
    }))?;
    let list = found.clone();
    watcher.Removed(&TypedEventHandler::new(move |_, update: Ref<DeviceInformationUpdate>| {
        if let (Ok(update), Ok(mut list)) = (update.ok(), list.lock()) {
            list.remove(&update.Id()?);
        }
        Ok(())
    }))?;
    watcher.Start()?;
    Ok(Search { watcher, found })
}

// ---------------------------------------------------------------- pairing

/// Where the user's answer to a pairing question goes.
static ANSWER: Mutex<Option<Sender<Option<String>>>> = Mutex::new(None);

/// `None` means no.
pub fn answer(text: Option<String>) {
    if let Some(sender) = ANSWER.lock().ok().and_then(|mut answer| answer.take()) {
        let _ = sender.send(text);
    }
}

/// Pairs with a device. If it needs a PIN, the page gets a `pairing` event, and
/// replies through `answer`.
pub fn pair(id: &str, notifier: Notifier) -> Reply {
    with_com(|| {
        let device = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))?.join()?;
        let pairing = device.Pairing()?.Custom()?;
        let ask = move |kind: &str, pin: &str| {
            let (sender, receiver) = channel();
            if let Ok(mut answer) = ANSWER.lock() {
                *answer = Some(sender);
            }
            notifier.send(&format!(
                "{{\"event\":\"pairing\",\"kind\":\"{kind}\",\"pin\":{}}}",
                quote(pin)
            ));
            receiver.recv_timeout(ANSWER_TIME).ok().flatten()
        };
        pairing.PairingRequested(&TypedEventHandler::new(
            move |_, request: Ref<DevicePairingRequestedEventArgs>| {
                let request = request.ok()?;
                let waiting = request.GetDeferral()?;
                let pin = request.Pin().map(|pin| pin.to_string()).unwrap_or_default();
                match request.PairingKind()? {
                    DevicePairingKinds::ConfirmOnly => request.Accept()?,
                    DevicePairingKinds::ConfirmPinMatch => {
                        if ask("match", &pin).is_some() {
                            request.Accept()?;
                        }
                    }
                    DevicePairingKinds::ProvidePin => {
                        if let Some(pin) = ask("enter", "") {
                            request.AcceptWithPin(&HSTRING::from(pin))?;
                        }
                    }
                    // To be typed on the device itself. Windows waits for that.
                    DevicePairingKinds::DisplayPin => {
                        notifier.send(&format!(
                            "{{\"event\":\"pairing\",\"kind\":\"show\",\"pin\":{}}}",
                            quote(&pin)
                        ));
                        request.Accept()?;
                    }
                    _ => {}
                }
                waiting.Complete()
            },
        ))?;
        let kinds = DevicePairingKinds::ConfirmOnly
            | DevicePairingKinds::ConfirmPinMatch
            | DevicePairingKinds::ProvidePin
            | DevicePairingKinds::DisplayPin;
        let status = pairing.PairAsync(kinds)?.join()?.Status()?;
        let problem = match status {
            DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired => return done(),
            DevicePairingResultStatus::NotReadyToPair => "It isn't in pairing mode.",
            DevicePairingResultStatus::ConnectionRejected
            | DevicePairingResultStatus::RejectedByHandler => "Pairing was refused.",
            DevicePairingResultStatus::AuthenticationTimeout => "It took too long to answer.",
            DevicePairingResultStatus::AuthenticationFailure => "The PIN didn't match.",
            _ => "Couldn't pair. Make sure it's on, close by and in pairing mode.",
        };
        Err(Error::new(E_FAIL, problem))
    })
}

pub fn remove(ids: &[String]) -> Reply {
    with_com(|| {
        for id in ids {
            let device = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))?.join()?;
            let status = device.Pairing()?.UnpairAsync()?.join()?.Status()?;
            let gone = [DeviceUnpairingResultStatus::Unpaired, DeviceUnpairingResultStatus::AlreadyUnpaired];
            if !gone.contains(&status) {
                return Err(Error::new(E_FAIL, "Windows couldn't remove it."));
            }
        }
        done()
    })
}

// ---------------------------------------------------------------- connecting audio

/// Bluetooth's own part of the audio driver.
const BLUETOOTH_AUDIO: GUID = GUID::from_u128(0x7fa06c40_b8f6_4c7e_8556_e8c33a12e54d);
const RECONNECT: u32 = 0;
const DISCONNECT: u32 = 1;

/// For each Bluetooth sound device, connected or not: which physical device it
/// belongs to, and what controls its connection.
fn audio_controls() -> Result<Vec<(GUID, IKsControl)>> {
    let mut found = Vec::new();
    unsafe {
        let devices = devices()?;
        let states = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0);
        let all = devices.EnumAudioEndpoints(eAll, states)?;
        for index in 0..all.GetCount()? {
            let control = || -> Result<(GUID, IKsControl)> {
                let endpoint = all.Item(index)?;
                let container = endpoint.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_ContainerId)?;
                let container = PropVariantToGUID(&container)?;
                let topology: IDeviceTopology = endpoint.Activate(CLSCTX_ALL, None)?;
                let driver = take(topology.GetConnector(0)?.GetDeviceIdConnectedTo()?);
                // Bluetooth drivers have this in their path.
                if !driver.to_lowercase().contains("bth") {
                    return Err(E_FAIL.into());
                }
                let driver = devices.GetDevice(&HSTRING::from(driver))?;
                Ok((container, driver.Activate(CLSCTX_ALL, None)?))
            };
            found.extend(control());
        }
    }
    Ok(found)
}

/// Connects or disconnects a sound device. Others do that by themselves.
pub fn connect(container: &str, on: bool) -> Reply {
    with_com(|| {
        let mut worked = false;
        for (id, control) in audio_controls()? {
            if format!("{id:?}") != container {
                continue;
            }
            let property = KSIDENTIFIER {
                Anonymous: KSIDENTIFIER_0 {
                    Anonymous: KSIDENTIFIER_0_0 {
                        Set: BLUETOOTH_AUDIO,
                        Id: if on { RECONNECT } else { DISCONNECT },
                        Flags: KSPROPERTY_TYPE_GET,
                    },
                },
            };
            let mut returned = 0;
            let size = size_of::<KSIDENTIFIER>() as u32;
            worked |= unsafe {
                control.KsProperty(&property, size, std::ptr::null_mut(), 0, &mut returned)
            }
            .is_ok();
        }
        if worked { done() } else { Err(Error::new(E_FAIL, "Couldn't reach it. Is it on and close by?")) }
    })
}
