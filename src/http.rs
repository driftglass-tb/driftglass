//! A minimal HTTPS GET using Windows' own WinHTTP.

use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{E_FAIL, GlobalFree, HGLOBAL};
use windows::Win32::NetworkManagement::IpHelper::{
    GetBestRoute2, GetIfEntry2, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, MIB_IF_ROW2, MIB_IPFORWARD_ROW2,
};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Networking::WinSock::SOCKADDR_INET;
use windows::core::{Error, HRESULT, HSTRING, PCWSTR, PWSTR, Result, w};

const TIMEOUT_MS: i32 = 15_000;
pub const MAX_REPLY: usize = 1 << 20;
/// For a whole reply to a widget.
const LONGEST: Duration = Duration::from_secs(30);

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

/// For widgets that others made: only from the web, and without anything that says who's
/// asking. `headers` each end with a new line.
pub fn get_strict(host: &str, path: &str, headers: &str) -> Result<Vec<u8>> {
    get_strict_by(proxy_for(host).as_deref(), host, path, headers)
}

/// `proxies` has a `;` between them. The next one is only for when one can't be reached.
fn get_strict_by(proxies: Option<&str>, host: &str, path: &str, headers: &str) -> Result<Vec<u8>> {
    let Some(proxies) = proxies else { return get_strict_through(None, host, path, headers) };
    let is_gone = |error: &Error| {
        [ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_TIMEOUT]
            .iter()
            .any(|code| error.code() == HRESULT::from_win32(*code))
    };
    let mut last = Err(not_on_the_web());
    for proxy in proxies.split(';') {
        last = get_strict_through(Some(proxy), host, path, headers);
        if !last.as_ref().is_err_and(is_gone) {
            break;
        }
    }
    last
}

fn not_on_the_web() -> Error {
    Error::new(E_FAIL, "That address isn’t on the web, so it wasn’t contacted.")
}

/// Whether a proxy can be asked for it. The proxy looks up the name itself, so this can only
/// be what we would find. But whatever it finds also needs a certificate for that name.
fn is_for_proxy(host: &str) -> bool {
    let found = (host, INTERNET_DEFAULT_HTTPS_PORT).to_socket_addrs();
    // With a proxy it's normal that nothing on the web can be found or reached from here.
    found.map_or(true, |mut all| all.all(|address| is_public(address.ip()) && is_near(address.ip()) != Some(true)))
}

/// What Windows is set to use for `host`, if it's not straight to it.
fn proxy_for(host: &str) -> Option<String> {
    /// These have to be freed by us.
    unsafe fn take(text: PWSTR) -> Option<String> {
        unsafe {
            let taken = (!text.is_null()).then(|| text.to_string().unwrap_or_default());
            let _ = GlobalFree(Some(HGLOBAL(text.0.cast())));
            taken.filter(|text| !text.is_empty())
        }
    }
    unsafe {
        let mut set = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
        WinHttpGetIEProxyConfigForCurrentUser(&mut set).ok()?;
        let (script, proxy, except) = (take(set.lpszAutoConfigUrl), take(set.lpszProxy), take(set.lpszProxyBypass));
        let detects = set.fAutoDetect.as_bool();
        if detects || script.is_some() {
            let none = PCWSTR::null();
            let session = Handle::new(WinHttpOpen(none, WINHTTP_ACCESS_TYPE_NO_PROXY, none, none, 0)).ok()?;
            let script = script.map(HSTRING::from);
            let mut options = WINHTTP_AUTOPROXY_OPTIONS::default();
            if detects {
                options.dwFlags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
                options.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
            }
            if let Some(script) = &script {
                options.dwFlags |= WINHTTP_AUTOPROXY_CONFIG_URL;
                options.lpszAutoConfigUrl = PCWSTR(script.as_ptr());
            }
            let url = HSTRING::from(format!("https://{host}/"));
            let mut found = WINHTTP_PROXY_INFO::default();
            if WinHttpGetProxyForUrl(session.0, &url, &mut options, &mut found).is_ok() {
                let (proxy, _) = (take(found.lpszProxy), take(found.lpszProxyBypass));
                return proxy.and_then(|proxy| https_proxy(&proxy));
            }
        }
        proxy.filter(|_| !is_except(&except.unwrap_or_default(), host)).and_then(|proxy| https_proxy(&proxy))
    }
}

/// From such as `proxy:80` or `http=a:80;https=b:80`. Without one for `https://`, it isn't used.
fn https_proxy(list: &str) -> Option<String> {
    let all = list.split([';', ' ']).filter(|one| !one.is_empty());
    let ours = all.filter_map(|one| match one.split_once('=') {
        Some((kind, proxy)) => kind.eq_ignore_ascii_case("https").then_some(proxy),
        None => Some(one),
    });
    Some(ours.collect::<Vec<_>>().join(";")).filter(|ours| !ours.is_empty())
}

/// Whether `host` is on the list of what's reached without the proxy, such as `*.example.com`.
fn is_except(list: &str, host: &str) -> bool {
    fn fits(pattern: &str, text: &str) -> bool {
        match pattern.split_once('*') {
            None => pattern == text,
            Some((start, rest)) => text.strip_prefix(start).is_some_and(|text| {
                (0..=text.len()).any(|at| text.is_char_boundary(at) && fits(rest, &text[at..]))
            }),
        }
    }
    list.split([';', ' ']).any(|one| fits(one.trim_start_matches("https://").to_lowercase().trim_end_matches(":443"), host))
}

/// Without a proxy, it's checked where it really connects to.
fn get_strict_through(proxy: Option<&str>, host: &str, path: &str, headers: &str) -> Result<Vec<u8>> {
    /// Before it connects, with the address that was found for the name.
    unsafe extern "system" fn connecting(
        request: *mut c_void,
        refused: usize,
        _status: u32,
        address: *mut c_void,
        _length: u32,
    ) {
        unsafe {
            let address = PCWSTR(address.cast()).to_string().unwrap_or_default();
            if refused != 0 && !address.parse().is_ok_and(|address| is_public(address) && is_near(address) == Some(false)) {
                (*(refused as *const AtomicBool)).store(true, Ordering::Relaxed);
                let _ = WinHttpCloseHandle(request); // which stops it
            }
        }
    }
    if proxy.is_some() && !is_for_proxy(host) {
        return Err(not_on_the_web());
    }
    let (refused, start) = (AtomicBool::new(false), Instant::now());
    let result = unsafe {
        let named = proxy.map(HSTRING::from);
        let session = Handle::new(WinHttpOpen(
            PCWSTR::null(),
            if proxy.is_some() { WINHTTP_ACCESS_TYPE_NAMED_PROXY } else { WINHTTP_ACCESS_TYPE_NO_PROXY },
            named.as_ref().map_or(PCWSTR::null(), |named| PCWSTR(named.as_ptr())),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)?;
        let connection =
            Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let off = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION;
        WinHttpSetOption(Some(request.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&off.to_ne_bytes()))?;
        let events = WINHTTP_CALLBACK_STATUS_CONNECTING_TO_SERVER;
        if proxy.is_none() {
            let before = WinHttpSetStatusCallback(request.0, Some(connecting), events, 0);
            if before.is_some_and(|before| before as usize == usize::MAX) {
                return Err(Error::from_thread()); // never without that check
            }
        }
        let headers: Vec<u16> = headers.encode_utf16().collect();
        let headers = (!headers.is_empty()).then_some(headers.as_slice());
        let sent = WinHttpSendRequest(request.0, headers, None, 0, 0, &raw const refused as usize)
            .and_then(|()| WinHttpReceiveResponse(request.0, std::ptr::null_mut()))
            .and_then(|()| read_reply(&request, MAX_REPLY, Some(start + LONGEST)));
        if refused.load(Ordering::Relaxed) {
            std::mem::forget(request); // it's closed already
        }
        sent
    };
    if refused.load(Ordering::Relaxed) {
        return Err(not_on_the_web());
    }
    result
}

/// Whether it's this PC or on its own network, also with an address that others can reach.
/// Nothing if there's no way to it at all.
fn is_near(address: IpAddr) -> Option<bool> {
    let to: SOCKADDR_INET = SocketAddr::new(address, 0).into();
    let (mut route, mut from) = (MIB_IPFORWARD_ROW2::default(), SOCKADDR_INET::default());
    let found = unsafe { GetBestRoute2(None, 0, None, &to, 0, &mut route, &mut from) };
    if found.is_err() {
        return None;
    }
    let is_direct = unsafe {
        match address {
            IpAddr::V4(_) => route.NextHop.Ipv4.sin_addr.S_un.S_addr == 0,
            IpAddr::V6(_) => route.NextHop.Ipv6.sin6_addr.u.Byte == [0; 16],
        }
    };
    // A VPN is direct too, for everything that goes through it, and can look like a cable.
    // But no network of cables or Wi-Fi is that large.
    let mut interface = MIB_IF_ROW2 { InterfaceLuid: route.InterfaceLuid, ..Default::default() };
    let is_known = unsafe { GetIfEntry2(&mut interface) }.is_ok();
    let is_network = !is_known || [IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211].contains(&interface.Type);
    let smallest = match (is_network, address.is_ipv4()) {
        (true, true) => 8,
        (true, false) => 16,
        (false, true) => 16,
        (false, false) => 48,
    };
    Some(is_direct && route.DestinationPrefix.PrefixLength >= smallest)
}

/// Not this PC, the local network, or something with a special meaning.
fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [a, b, c, _] = address.octets();
            !(address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || address.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (b == 18 || b == 19)))
        }
        IpAddr::V6(address) => {
            let parts = address.segments();
            let inside = |high: u16, low: u16| {
                is_public(IpAddr::V4(Ipv4Addr::from((high as u32) << 16 | low as u32)))
            };
            match parts {
                // An older address in a newer one.
                [0x64, 0xff9b, 0, 0, 0, 0, high, low] | [0x2002, high, low, ..] => inside(high, low),
                // Only these are given out. That leaves out Teredo and examples.
                [0x2001, second, ..] => second >= 0x200 && second != 0xdb8,
                [first, ..] => first & 0xe000 == 0x2000,
            }
        }
    }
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
        read_reply(&request, most, None)
    }
}

fn read_reply(request: &Handle, most: usize, until: Option<Instant>) -> Result<Vec<u8>> {
    unsafe {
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
            // Every part can be in time, and all of it still take forever.
            if until.is_some_and(|until| Instant::now() > until) {
                return Err(Error::new(E_FAIL, "The reply took too long"));
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_is_on_the_web() {
        for address in ["1.1.1.1", "93.184.216.34", "2606:4700::1111", "2001:4860:4860::8888", "64:ff9b::101:101"] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
        for address in [
            "127.0.0.1", "10.0.0.1", "192.168.1.1", "172.16.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0",
            "255.255.255.255", "224.0.0.1", "::1", "::", "fe80::1", "fd00::1", "ff02::1", "::ffff:127.0.0.1",
            "::ffff:1.1.1.1", "64:ff9b::7f00:1", "2002:7f00:1::", "2001:db8::1", "2001::1",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn knows_its_own_network() {
        assert_eq!(is_near("127.0.0.1".parse().unwrap()), Some(true));
        // The address that this PC would use to get out, if it's online.
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        if socket.connect("1.1.1.1:443").is_ok() {
            assert_eq!(is_near(socket.local_addr().unwrap().ip()), Some(true));
            assert_eq!(is_near("1.1.1.1".parse().unwrap()), Some(false));
        }
    }

    /// Also when nothing listens there, so it didn't even try.
    #[test]
    fn strict_requests_stay_off_this_pc() {
        for host in ["127.0.0.1", "localhost"] {
            let error = get_strict(host, "/", "").unwrap_err();
            assert!(error.message().contains("isn’t on the web"), "{host}: {error}");
        }
    }

    #[test]
    fn understands_the_settings_of_a_proxy() {
        for (list, proxy) in [
            ("proxy:8080", Some("proxy:8080")),
            ("http=a:80;https=b:81", Some("b:81")),
            ("a:80 b:81;http=c:82", Some("a:80;b:81")),
            ("http=a:80;socks=c:82", None),
            ("", None),
        ] {
            assert_eq!(https_proxy(list).as_deref(), proxy, "{list}");
        }
        let list = "<local>;*.Example.com;https://a.org;10.*;b*.net:443";
        for host in ["www.example.com", "a.org", "10.0.0.1", "bcd.net"] {
            assert!(is_except(list, host), "{host}");
        }
        for host in ["example.com", "b.org", "www.example.com.evil.org", "a.org.uk"] {
            assert!(!is_except(list, host), "{host}");
        }
    }

    /// One that answers everything with `reply`. Gives its address, and what it was asked.
    fn proxy(reply: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (send, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, mut buffer) = (stream.unwrap(), [0; 2000]);
                let read = stream.read(&mut buffer).unwrap_or(0);
                let _ = send.send(String::from_utf8_lossy(&buffer[..read]).into_owned());
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (address, asked)
    }

    #[test]
    fn a_proxy_is_not_asked_for_this_network() {
        let (address, asked) = proxy("HTTP/1.1 407 No\r\nContent-Length: 0\r\n\r\n");
        for host in ["127.0.0.1", "localhost", "192.168.1.1", "169.254.169.254"] {
            let error = get_strict_through(Some(&address), host, "/", "").unwrap_err();
            assert!(error.message().contains("isn’t on the web"), "{host}: {error}");
        }
        assert!(asked.try_recv().is_err());
        // A name that can't be found here could still be one that the proxy knows. It only
        // hears which site it is. The first one here can't be reached.
        assert!(get_strict_by(Some(&format!("127.0.0.1:1;{address}")), "a.invalid", "/secret", "X-Key: secret\r\n").is_err());
        let asked = asked.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(asked.starts_with("CONNECT a.invalid:443 ") && !asked.contains("secret"), "{asked}");
    }

    #[test]
    #[ignore = "uses the web"]
    fn strict_requests_work_through_a_proxy() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut from, mut buffer) = (listener.accept().unwrap().0, [0; 2000]);
            let read = from.read(&mut buffer).unwrap();
            assert!(buffer[..read].starts_with(b"CONNECT api.github.com:443 "));
            let mut to = std::net::TcpStream::connect("api.github.com:443").unwrap();
            from.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            let (mut back, mut forth) = (to.try_clone().unwrap(), from.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut back, &mut forth));
            let _ = std::io::copy(&mut from, &mut to);
        });
        assert!(!get_strict_through(Some(&address), "api.github.com", "/zen", "User-Agent: test\r\n").unwrap().is_empty());
    }

    #[test]
    #[ignore = "uses the web"]
    fn strict_requests_do_not_follow() {
        assert!(!get_strict("api.github.com", "/zen", "User-Agent: test\r\n").unwrap().is_empty());
        // It would go to www.
        assert!(get_strict("google.com", "/", "").unwrap_err().message().contains("HTTP 301"));
    }
}
