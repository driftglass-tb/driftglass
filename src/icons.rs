//! Gets a window's icon: from the window, its Store app, or its .exe.

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, Result};

pub struct IconLoader(IWICImagingFactory);

impl IconLoader {
    pub fn new() -> Result<Self> {
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.map(Self)
    }

    pub fn load(&self, hwnd: HWND) -> Option<IWICBitmapSource> {
        // This one belongs to the window, so it must not be destroyed.
        if let Some(icon) = from_window(hwnd) {
            return self.convert(icon).ok();
        }
        let icon = from_store_app(hwnd).or_else(|| from_exe(hwnd))?;
        let image = self.convert(icon).ok();
        let _ = unsafe { DestroyIcon(icon) };
        image
    }

    pub fn convert(&self, icon: HICON) -> Result<IWICBitmapSource> {
        unsafe {
            let bitmap = self.0.CreateBitmapFromHICON(icon)?;
            // The pixel format Direct2D needs.
            WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &bitmap)
        }
    }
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

/// Store apps always have one, others can.
fn app_id(hwnd: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        if value.is_empty() {
            return None;
        }
        let id = PropVariantToStringAlloc(&value).ok()?;
        let text = id.to_string().ok();
        CoTaskMemFree(Some(id.0.cast()));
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
    let path = HSTRING::from(format!("shell:AppsFolder\\{}", app_id(hwnd)?));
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
