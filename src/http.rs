//! A minimal HTTPS GET using Windows' own WinHTTP.

use std::ffi::c_void;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Networking::WinHttp::*;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

const TIMEOUT_MS: i32 = 15_000;
pub const MAX_REPLY: usize = 1 << 20;

/// Closes itself. Declared in order, these close children before parents.
struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() { Err(Error::from_thread()) } else { Ok(Self(raw)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Gets any `https://` address.
pub fn get_url(url: &str) -> Result<String> {
    get_bytes(url).map(|reply| String::from_utf8_lossy(&reply).into_owned())
}

/// The same, and `http://` for servers on this PC.
pub fn get_data(url: &str) -> Result<String> {
    let Some(rest) = url.strip_prefix("http://") else { return get_url(url) };
    let split = rest.find('/').unwrap_or(rest.len());
    let (address, path) = rest.split_at(split);
    let (host, port) = address.split_once(':').unwrap_or((address, "80"));
    let port = port.parse().ok().filter(|_| ["127.0.0.1", "localhost"].contains(&host));
    let port = port.ok_or_else(|| Error::new(E_FAIL, "Only this PC can be reached without https://"))?;
    let path = if path.is_empty() { "/" } else { path };
    request(host, Some(port), path, PCWSTR::null(), MAX_REPLY)
        .map(|reply| String::from_utf8_lossy(&reply).into_owned())
}

pub fn get_bytes(url: &str) -> Result<Vec<u8>> {
    get_any(url, PCWSTR::null(), MAX_REPLY)
}

/// The same for larger files, and for servers that want to know which app is asking.
pub fn download(url: &str, most: usize) -> Result<Vec<u8>> {
    get_any(url, w!("Driftglass"), most)
}

/// `agent` can be null, to not say which app this is.
fn get_any(url: &str, agent: PCWSTR, most: usize) -> Result<Vec<u8>> {
    let rest = url.strip_prefix("https://");
    let rest = rest.ok_or_else(|| Error::new(E_FAIL, "The address must start with https://"))?;
    let split = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(split);
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    if host.is_empty() || !host.chars().all(is_plain) {
        return Err(Error::new(E_FAIL, "That web address isn't supported"));
    }
    let path = path.split('#').next().unwrap_or_default();
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    request(host, None, &path, agent, most)
}

pub fn get(host: &str, path: &str) -> Result<String> {
    request(host, None, path, PCWSTR::null(), MAX_REPLY).map(|reply| String::from_utf8_lossy(&reply).into_owned())
}

/// `local` is the port of a server on this PC, which is reached without encryption or a proxy.
fn request(host: &str, local: Option<u16>, path: &str, agent: PCWSTR, most: usize) -> Result<Vec<u8>> {
    let (proxy, port, flags) = match local {
        Some(port) => (WINHTTP_ACCESS_TYPE_NO_PROXY, port, WINHTTP_OPEN_REQUEST_FLAGS(0)),
        None => (WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_FLAG_SECURE),
    };
    unsafe {
        let session = Handle::new(WinHttpOpen(
            agent,
            proxy,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)?;
        let host = HSTRING::from(host);
        let connection =
            Handle::new(WinHttpConnect(session.0, &host, port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;

        let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )?;
        if status != 200 {
            return Err(Error::new(E_FAIL, format!("HTTP {status}")));
        }

        let mut reply = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let mut read = 0;
            WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read)?;
            if read == 0 {
                return Ok(reply);
            }
            reply.extend_from_slice(&buffer[..read as usize]);
            if reply.len() > most {
                return Err(Error::new(E_FAIL, "reply too large"));
            }
        }
    }
}
