//! Gets a window's icon: from the window, its Store app, or its .exe.

use crate::cards::script::images::Picture;
use windows::Win32::Foundation::{CloseHandle, E_OUTOFMEMORY, HWND, LPARAM, PROPERTYKEY, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HPALETTE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoIncrementMTAUsage, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, STREAM_SEEK_CUR, STREAM_SEEK_SET,
};
use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, Result, w};

pub struct IconLoader(IWICImagingFactory);

impl IconLoader {
    pub fn new() -> Result<Self> {
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.map(Self)
    }

    pub fn load(&self, hwnd: HWND) -> Option<IWICBitmapSource> {
        // Explorer's windows have the icon of their folder, which isn't right for all of them.
        let is_explorer = program(hwnd).is_some_and(|path| is_explorer(&path));
        let own = if is_explorer { None } else { from_window(hwnd) };
        // This one belongs to the window, so it must not be destroyed.
        if let Some(icon) = own {
            return self.convert(icon).ok();
        }
        let icon = from_store_app(hwnd).or_else(|| from_exe(hwnd))?;
        let image = self.convert(icon).ok();
        let _ = unsafe { DestroyIcon(icon) };
        image
    }

    /// Gets an app icon from its executable path, for a pinned app without a window.
    /// Or from its id, for an app that has one.
    pub fn load_path(&self, path: &str) -> Option<IWICBitmapSource> {
        let icon = if std::path::Path::new(path).is_absolute() {
            let path = HSTRING::from(path);
            shell_icon(PCWSTR(path.as_ptr()), SHGFI_FLAGS(0))?
        } else {
            from_apps_folder(path)?
        };
        let image = self.convert(icon).ok();
        let _ = unsafe { DestroyIcon(icon) };
        image
    }

    fn encode(&self, bitmap: HBITMAP) -> Result<Vec<u8>> {
        unsafe {
            let (no_palette, alpha) = (HPALETTE::default(), WICBitmapUsePremultipliedAlpha);
            let image = self.0.CreateBitmapFromHBITMAP(bitmap, no_palette, alpha)?;
            let stream = SHCreateMemStream(None).ok_or(E_OUTOFMEMORY)?;
            let encoder = self.0.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.ok_or(E_OUTOFMEMORY)?;
            frame.Initialize(None)?;
            frame.WriteSource(&image, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;

            let mut length = 0;
            stream.Seek(0, STREAM_SEEK_CUR, Some(&mut length))?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut bytes = vec![0; length as usize];
            stream.Read(bytes.as_mut_ptr().cast(), length as u32, None).ok()?;
            Ok(bytes)
        }
    }

    pub fn convert(&self, icon: HICON) -> Result<IWICBitmapSource> {
        unsafe {
            let bitmap = self.0.CreateBitmapFromHICON(icon)?;
            // The pixel format Direct2D needs.
            WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &bitmap)
        }
    }
}

/// A picture of a kind that Windows reads, made smaller if it's larger than `side`.
pub fn read(name: &str, bytes: &[u8], side: u32) -> Option<Picture> {
    let read = || unsafe {
        let factory = IconLoader::new()?.0;
        let stream = SHCreateMemStream(Some(bytes)).ok_or(E_OUTOFMEMORY)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        // An icon has several sizes.
        let (mut best, mut width, mut height) = (None, 0, 0);
        for index in 0..decoder.GetFrameCount()? {
            let frame = decoder.GetFrame(index)?;
            let (mut wide, mut high) = (0, 0);
            frame.GetSize(&mut wide, &mut high)?;
            if wide > width {
                (best, width, height) = (Some(frame), wide, high);
            }
        }
        let image = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &best.ok_or(E_OUTOFMEMORY)?)?;
        let longest = width.max(height).max(side);
        (width, height) = ((width * side).div_ceil(longest).max(1), (height * side).div_ceil(longest).max(1));
        let small = factory.CreateBitmapScaler()?;
        small.Initialize(&image, width, height, WICBitmapInterpolationModeFant)?;
        let mut pixels = vec![0; (width * height * 4) as usize];
        small.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok::<_, windows::core::Error>(Picture { name: name.into(), width, height, pixels })
    };
    // Kept, because more of them follow.
    static READY: std::sync::Once = std::sync::Once::new();
    READY.call_once(|| {
        let _ = unsafe { CoIncrementMTAUsage() };
    });
    read().ok()
}

/// An app's icon as the contents of an image file. Can take a moment.
pub fn picture_of_app(id: &str) -> Option<Vec<u8>> {
    let id = id.to_string();
    // The shell only finds the icons of ordinary programs from this kind of thread.
    let from_shell = |id: String| unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let png = start_menu_picture(&id).ok();
        CoUninitialize();
        png.or_else(|| std::fs::read(registered_picture(&id)?).ok())
    };
    std::thread::spawn(move || from_shell(id)).join().ok()?
}

/// As a PNG file, for any app that's in the Start menu.
fn start_menu_picture(id: &str) -> Result<Vec<u8>> {
    let path = HSTRING::from(format!("shell:AppsFolder\\{id}"));
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&path, None)?;
        let bitmap = item.GetImage(SIZE { cx: 32, cy: 32 }, SIIGBF_ICONONLY)?;
        let png = IconLoader::new().and_then(|loader| loader.encode(bitmap));
        let _ = DeleteObject(bitmap.into());
        png
    }
}

/// The picture that an app registered for its notifications.
fn registered_picture(id: &str) -> Option<String> {
    let key = HSTRING::from(format!("AppUserModelId\\{id}"));
    let mut path = [0u16; 1024];
    let mut size = size_of_val(&path) as u32;
    let into = Some(path.as_mut_ptr().cast());
    let name = w!("IconUri");
    unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &key, name, RRF_RT_REG_SZ, None, into, Some(&mut size)) }
        .ok()
        .ok()?;
    let end = path.iter().position(|&c| c == 0)?;
    Some(String::from_utf16_lossy(&path[..end]))
}

fn from_window(hwnd: HWND) -> Option<HICON> {
    unsafe {
        for size in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            let mut icon = 0usize;
            let ok = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(size as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                50,
                Some(&mut icon),
            );
            if ok.0 != 0 && icon != 0 {
                return Some(HICON(icon as _));
            }
        }
        [GCLP_HICON, GCLP_HICONSM]
            .into_iter()
            .map(|index| GetClassLongPtrW(hwnd, index))
            .find(|&icon| icon != 0)
            .map(|icon| HICON(icon as _))
    }
}

/// What makes windows belong to the same app: the id that the app gave them, or else
/// the program they're from.
pub fn app_of(hwnd: HWND) -> String {
    let id = app_id(hwnd).or_else(|| program(hwnd));
    id.map_or_else(|| format!("{hwnd:?}"), |id| id.to_lowercase())
}

/// These share their program with the browser or each other, so only the id tells them apart.
/// Firefox's own have a GUID, and the ones of PWAsForFirefox start with its name.
/// Edge makes a package of each, named after the site and a hash. Chrome's have `_crx_`, but
/// so do the popups of its extensions, which aren't in the Start menu.
pub fn is_web_app(id: &str) -> bool {
    let is_guid = || {
        let parts = id.split('-').map(|part| part.len());
        parts.eq([8, 4, 4, 4, 12]) && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
    };
    let id_lower = id.to_lowercase();
    let is_edge = || {
        let package = id_lower.strip_suffix("!app").and_then(|name| name.split_once('_'));
        let hash = package.and_then(|(name, _)| name.rsplit_once('-')).map(|(_, hash)| hash);
        hash.is_some_and(|hash| hash.len() == 8 && hash.chars().all(|c| c.is_ascii_hexdigit()))
    };
    let is_chrome = || id_lower.contains("._crx_") && name_of_app(id).is_some();
    id_lower.starts_with("filips.firefoxpwa.") || is_guid() || is_edge() || is_chrome()
}

/// Whether a window of a Store app is from a program that shows those of other apps too, such
/// as Edge for web apps. Both in lowercase.
pub fn is_hosted(id: &str, program: &str) -> bool {
    let hosts = ["\\msedge.exe", "\\applicationframehost.exe"];
    id.contains('!') && hosts.iter().any(|host| program.ends_with(host))
}

fn is_explorer(program: &str) -> bool {
    program.to_lowercase().ends_with("\\explorer.exe")
}

/// The name of an app that's in the Start menu.
pub fn name_of_app(id: &str) -> Option<String> {
    let path = HSTRING::from(format!("shell:AppsFolder\\{id}"));
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&path, None).ok()?;
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        text
    }
}

/// What the shell calls the app of a window, and the app's id if it has one.
pub fn shell_names(hwnd: HWND) -> (Option<String>, Option<String>) {
    (program(hwnd), app_id(hwnd))
}

/// Store apps always have one, others can.
fn app_id(hwnd: HWND) -> Option<String> {
    window_property(hwnd, &PKEY_AppUserModel_ID)
}

/// How to open another window like this one, if the app says so. Browsers put the profile in.
pub fn relaunch_command(hwnd: HWND) -> Option<String> {
    window_property(hwnd, &PKEY_AppUserModel_RelaunchCommand)
}

fn window_property(hwnd: HWND, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let value = store.GetValue(key).ok()?;
        if value.is_empty() {
            return None;
        }
        let value = PropVariantToStringAlloc(&value).ok()?;
        let text = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast()));
        text.filter(|text| !text.is_empty())
    }
}

/// The path of the window's `.exe`.
fn program(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let text = PWSTR(path.as_mut_ptr());
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, text, &mut length);
        let _ = CloseHandle(process);
        found.ok()?;
        Some(String::from_utf16_lossy(&path[..length as usize]))
    }
}

fn from_store_app(hwnd: HWND) -> Option<HICON> {
    from_apps_folder(&app_id(hwnd)?)
}

fn from_apps_folder(id: &str) -> Option<HICON> {
    let path = HSTRING::from(format!("shell:AppsFolder\\{id}"));
    unsafe {
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(&path, None, &mut pidl, 0, None).ok()?;
        let icon = shell_icon(PCWSTR(pidl.cast()), SHGFI_PIDL);
        CoTaskMemFree(Some(pidl.cast()));
        icon
    }
}

fn from_exe(hwnd: HWND) -> Option<HICON> {
    let path = HSTRING::from(program(hwnd)?);
    shell_icon(PCWSTR(path.as_ptr()), SHGFI_FLAGS(0))
}

fn shell_icon(item: PCWSTR, flags: SHGFI_FLAGS) -> Option<HICON> {
    let mut info = SHFILEINFOW::default();
    unsafe {
        SHGetFileInfoW(
            item,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | flags,
        )
    };
    (!info.hIcon.is_invalid()).then_some(info.hIcon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_web_apps_by_their_id() {
        assert!(is_web_app("1b4e28ba-2fa1-41d2-883f-0016d3cca427"));
        assert!(is_web_app("filips.firefoxpwa.01ARZ3NDEKTSV4RRFFQ69G5FAV"));
        assert!(is_web_app("www.example.com-1A2B3C4D_abcdefghjkmnp!App"));
        let others = [
            "308046B0AF4A39CB", // Firefox itself
            "308046B0AF4A39CB;PrivateBrowsingAUMID",
            "c:\\program files\\mozilla firefox\\firefox.exe",
            "Chrome",
            "Chrome.UserData.Profile1",
            "Chrome._crx_abcdefghijklmnop", // An extension's popup
            "MSEdge",
            "MSEdge.UserData.Profile1",
            "MSEdge._crx__abcdefghijklmn.UserData.Profile1", // The same in Edge
            "MSEdge.example.com_/.edge.Default",
            "Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!MSEDGE",
            "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
        ];
        assert!(!others.into_iter().any(is_web_app));
    }

    #[test]
    fn knows_explorer() {
        assert!(is_explorer("C:\\Windows\\explorer.exe"));
        assert!(!is_explorer("C:\\Program Files\\Other\\iexplorer.exe"));
    }

    #[test]
    fn knows_store_apps_shown_by_another_program() {
        let edge = "c:\\program files (x86)\\microsoft\\edge\\application\\msedge.exe";
        let frame = "c:\\windows\\system32\\applicationframehost.exe";
        assert!(is_hosted("1234example.webapp_abcdefghjkmnp!app", edge));
        assert!(is_hosted("microsoft.windowscalculator_8wekyb3d8bbwe!app", frame));
        assert!(!is_hosted("msedge.userdata.profile1", edge));
        assert!(!is_hosted("example.app_abcdefghjkmnp!app", "c:\\program files\\windowsapps\\example.app\\app.exe"));
    }
}
