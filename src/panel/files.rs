//! Asking for a file with Windows' own windows. They wait until something's chosen, so these
//! are called from other threads.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, Result, w};

fn choose(owner: isize, dialog: &GUID, name: Option<&str>) -> Result<String> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let dialog: IFileDialog = CoCreateInstance(dialog, None, CLSCTX_INPROC_SERVER)?;
        let kinds = [COMDLG_FILTERSPEC { pszName: w!("JSON"), pszSpec: w!("*.json") }];
        dialog.SetFileTypes(&kinds)?;
        dialog.SetDefaultExtension(w!("json"))?;
        if let Some(name) = name {
            dialog.SetFileName(&HSTRING::from(name))?;
        }
        dialog.Show(Some(HWND(owner as _)))?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = path.to_string().unwrap_or_default();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(text)
    }
}

/// What's in the file that was chosen. Nothing if none was.
pub fn open(owner: isize) -> Option<std::result::Result<String, String>> {
    let path = choose(owner, &FileOpenDialog, None).ok()?;
    let read = || {
        const LARGEST: u64 = 4 << 20;
        if std::fs::metadata(&path)?.len() > LARGEST {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        std::fs::read_to_string(&path)
    };
    Some(read().map_err(|error: std::io::Error| error.to_string()))
}

/// Nothing if no place was chosen.
pub fn save(owner: isize, name: &str, text: &str) -> Option<std::result::Result<(), String>> {
    let path = choose(owner, &FileSaveDialog, Some(name)).ok()?;
    Some(std::fs::write(path, text).map_err(|error| error.to_string()))
}

