//! Wi-Fi networks, through Windows' WLAN API.

use super::{Reply, done};
use crate::panel::quote;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{E_FAIL, HANDLE, WIN32_ERROR};
use windows::Win32::NetworkManagement::WiFi::*;
use windows::core::{Error, GUID, HSTRING, PCWSTR, Result};

const CONNECTED: u32 = 1; // WLAN_AVAILABLE_NETWORK_CONNECTED
const HAS_PROFILE: u32 = 2; // WLAN_AVAILABLE_NETWORK_HAS_PROFILE
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

fn check(code: u32) -> Result<()> {
    WIN32_ERROR(code).ok()
}
fn fail<T>(why: &str) -> Result<T> {
    Err(Error::new(E_FAIL, why))
}

/// The first Wi-Fi adapter.
struct Adapter {
    handle: HANDLE,
    id: GUID,
}

struct Network {
    name: String,
    /// The saved profile, or empty if it isn't saved.
    profile: String,
    signal: u32,
    secure: bool,
    connected: bool,
    auth: DOT11_AUTH_ALGORITHM,
}

impl Adapter {
    fn open() -> Result<Self> {
        unsafe {
            let (mut handle, mut version) = (HANDLE::default(), 0);
            check(WlanOpenHandle(2, None, &mut version, &mut handle))?;
            let mut adapter = Self { handle, id: GUID::zeroed() };
            let mut list = std::ptr::null_mut();
            check(WlanEnumInterfaces(handle, None, &mut list))?;
            let found = ((*list).dwNumberOfItems > 0).then(|| (*list).InterfaceInfo[0].InterfaceGuid);
            WlanFreeMemory(list.cast());
            match found {
                Some(id) => adapter.id = id,
                None => return fail("There's no Wi-Fi adapter."),
            }
            Ok(adapter)
        }
    }

    fn scan(&self) {
        unsafe { WlanScan(self.handle, &self.id, None, None, None) };
    }

    /// Strongest first, with the connected one on top. Each name appears once.
    fn networks(&self) -> Result<Vec<Network>> {
        let mut networks: Vec<Network> = Vec::new();
        unsafe {
            let mut list = std::ptr::null_mut();
            check(WlanGetAvailableNetworkList(self.handle, &self.id, 0, None, &mut list))?;
            let first = (&raw const (*list).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            for network in std::slice::from_raw_parts(first, (*list).dwNumberOfItems as usize) {
                let ssid = &network.dot11Ssid;
                let length = (ssid.uSSIDLength as usize).min(ssid.ucSSID.len());
                let name = String::from_utf8_lossy(&ssid.ucSSID[..length]).into_owned();
                if name.is_empty() {
                    continue; // hidden
                }
                let end = network.strProfileName.iter().position(|&c| c == 0).unwrap_or(0);
                let has_profile = network.dwFlags & HAS_PROFILE != 0;
                let profile = String::from_utf16_lossy(&network.strProfileName[..end]);
                let new = Network {
                    name,
                    profile: if has_profile { profile } else { String::new() },
                    signal: network.wlanSignalQuality,
                    secure: network.bSecurityEnabled.as_bool(),
                    connected: network.dwFlags & CONNECTED != 0,
                    auth: network.dot11DefaultAuthAlgorithm,
                };
                match networks.iter_mut().find(|old| old.name == new.name) {
                    // One entry per saved profile and one without; keep the saved one.
                    Some(old) if old.profile.is_empty() && !new.profile.is_empty() => *old = new,
                    Some(_) => {}
                    None => networks.push(new),
                }
            }
            WlanFreeMemory(list.cast());
        }
        networks.sort_by_key(|n| (!n.connected, n.profile.is_empty(), std::cmp::Reverse(n.signal)));
        Ok(networks)
    }

    fn state(&self) -> Result<WLAN_INTERFACE_STATE> {
        unsafe {
            let (mut size, mut data) = (0, std::ptr::null_mut());
            let what = wlan_intf_opcode_interface_state;
            check(WlanQueryInterface(self.handle, &self.id, what, None, &mut size, &mut data, None))?;
            let state = *data.cast::<WLAN_INTERFACE_STATE>();
            WlanFreeMemory(data);
            Ok(state)
        }
    }

    /// Connects with a saved profile, and waits to see if it works.
    fn connect(&self, profile: &str) -> Result<()> {
        let name = HSTRING::from(profile);
        let parameters = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(name.as_ptr()),
            dot11BssType: dot11_BSS_type_any,
            ..Default::default()
        };
        check(unsafe { WlanConnect(self.handle, &self.id, &parameters, None) })?;

        let started = Instant::now();
        let mut busy = false;
        while started.elapsed() < CONNECT_TIMEOUT {
            std::thread::sleep(Duration::from_millis(300));
            let state = self.state()?;
            let is_there = || {
                self.networks().is_ok_and(|all| all.iter().any(|n| n.connected && n.profile == profile))
            };
            if state == wlan_interface_state_connected && is_there() {
                return Ok(());
            }
            if state == wlan_interface_state_disconnected && busy {
                break; // it tried, and gave up
            }
            busy |= state != wlan_interface_state_disconnected && state != wlan_interface_state_connected;
        }
        fail("Couldn't connect. Check the password and try again.")
    }

    fn forget(&self, profile: &str) -> Result<()> {
        let name = HSTRING::from(profile);
        check(unsafe { WlanDeleteProfile(self.handle, &self.id, PCWSTR(name.as_ptr()), None) })
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.handle, None) };
    }
}

/// `scan` asks Windows to look around first; the results come in over the next
/// few seconds.
pub fn networks(scan: bool) -> Reply {
    let list = || -> Result<String> {
        let adapter = Adapter::open()?;
        if scan {
            adapter.scan();
        }
        let networks: Vec<String> = adapter
            .networks()?
            .iter()
            .map(|n| {
                format!(
                    "{{\"name\":{},\"profile\":{},\"signal\":{},\"secure\":{},\"connected\":{},\"supported\":{}}}",
                    quote(&n.name),
                    quote(&n.profile),
                    n.signal,
                    n.secure,
                    n.connected,
                    !n.profile.is_empty() || security(n.auth).is_some(),
                )
            })
            .collect();
        Ok(format!("[{}]", networks.join(",")))
    };
    list().map_err(|error| match error.code().0 as u32 {
        0x80070005 => "Windows only shows networks when location is on.".into(),
        0x80342002 => "Wi-Fi is turned off.".into(), // ERROR_NDIS_DOT11_POWER_STATE_INVALID
        _ => error.message(),
    })
}

/// How a profile describes the security, for the kinds that only need a password
/// or nothing at all. Work and school networks need more than that.
fn security(auth: DOT11_AUTH_ALGORITHM) -> Option<(&'static str, &'static str)> {
    Some(match auth {
        DOT11_AUTH_ALGO_80211_OPEN => ("open", "none"),
        DOT11_AUTH_ALGO_WPA_PSK => ("WPAPSK", "AES"),
        DOT11_AUTH_ALGO_RSNA_PSK => ("WPA2PSK", "AES"),
        DOT11_AUTH_ALGO_WPA3_SAE => ("WPA3SAE", "AES"),
        DOT11_AUTH_ALGO_OWE => ("OWE", "AES"),
        _ => return None,
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn profile_xml(name: &str, auth: (&str, &str), password: &str, automatic: bool) -> String {
    let hex: String = name.bytes().map(|byte| format!("{byte:02X}")).collect();
    let key = if password.is_empty() {
        String::new()
    } else {
        format!(
            "<sharedKey><keyType>passPhrase</keyType><protected>false</protected>\
             <keyMaterial>{}</keyMaterial></sharedKey>",
            escape(password)
        )
    };
    format!(
        "<?xml version=\"1.0\"?>\
         <WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name}</name>\
         <SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>{mode}</connectionMode>\
         <MSM><security><authEncryption><authentication>{}</authentication>\
         <encryption>{}</encryption><useOneX>false</useOneX></authEncryption>{key}</security></MSM>\
         </WLANProfile>",
        auth.0,
        auth.1,
        name = escape(name),
        mode = if automatic { "auto" } else { "manual" },
    )
}

/// Connects to a network by name. The password is only for ones that aren't saved.
pub fn connect(name: &str, password: &str, automatic: bool) -> Reply {
    let connect = || -> Result<String> {
        let adapter = Adapter::open()?;
        let networks = adapter.networks()?;
        let Some(network) = networks.iter().find(|n| n.name == name) else {
            return fail("That network is out of range.");
        };
        if !network.profile.is_empty() {
            adapter.connect(&network.profile)?;
            return done();
        }
        let Some(auth) = security(network.auth) else {
            return fail("This network needs more than a password. Use Windows' Wi-Fi settings.");
        };
        if network.secure && auth.0 != "OWE" && !(8..=63).contains(&password.len()) {
            return fail("The password must be 8 to 63 characters.");
        }
        let xml = HSTRING::from(profile_xml(name, auth, password, automatic));
        let mut reason = 0;
        check(unsafe {
            let (handle, id, xml) = (adapter.handle, &adapter.id, PCWSTR(xml.as_ptr()));
            WlanSetProfile(handle, id, 0, xml, None, true, None, &mut reason)
        })?;
        if let Err(error) = adapter.connect(name) {
            let _ = adapter.forget(name); // so that the wrong password isn't kept
            return Err(error);
        }
        done()
    };
    connect().map_err(|error| error.message())
}

pub fn disconnect() -> Reply {
    let disconnect = || -> Result<String> {
        let adapter = Adapter::open()?;
        check(unsafe { WlanDisconnect(adapter.handle, &adapter.id, None) })?;
        done()
    };
    disconnect().map_err(|error| error.message())
}

pub fn forget(profile: &str) -> Reply {
    Adapter::open()
        .and_then(|adapter| adapter.forget(profile))
        .map(|()| "null".into())
        .map_err(|error| error.message())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_passwords_cannot_break_out_of_the_profile() {
        let xml = profile_xml("A&B <x>", ("WPA2PSK", "AES"), "p\"<&>word", true);
        assert!(xml.contains("<name>A&amp;B &lt;x&gt;</name>"));
        assert!(xml.contains("<hex>412642203C783E</hex>"));
        assert!(xml.contains("<keyMaterial>p&quot;&lt;&amp;&gt;word</keyMaterial>"));
        assert!(!profile_xml("Open", ("open", "none"), "", false).contains("sharedKey"));
    }
}
