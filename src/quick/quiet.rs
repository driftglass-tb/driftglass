//! Windows' do not disturb. There's no documented way to switch it; this is what
//! Windows' own settings use.

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, PCWSTR, PWSTR, Result};
use windows_core::interface;

#[interface("6bff4732-81ec-4ffb-ae67-b6c1bc29631f")]
unsafe trait IQuietHoursSettings: IUnknown {
    unsafe fn selected_profile(&self, profile: *mut PWSTR) -> HRESULT;
    unsafe fn select_profile(&self, profile: PCWSTR) -> HRESULT;
}
const SETTINGS: GUID = GUID::from_u128(0xf53321fa_34f8_4b7f_b9a3_361877cb94cf);
const EVERYTHING: &str = "Microsoft.QuietHoursProfile.Unrestricted";
const PRIORITY_ONLY: &str = "Microsoft.QuietHoursProfile.PriorityOnly";

fn settings() -> Result<IQuietHoursSettings> {
    unsafe { CoCreateInstance(&SETTINGS, None, CLSCTX_ALL) }
}

pub fn is_on() -> Result<bool> {
    unsafe {
        let mut profile = PWSTR::null();
        settings()?.selected_profile(&mut profile).ok()?;
        let is_on = profile.to_string().is_ok_and(|profile| profile != EVERYTHING);
        CoTaskMemFree(Some(profile.0.cast()));
        Ok(is_on)
    }
}

pub fn set(on: bool) -> Result<()> {
    let profile = HSTRING::from(if on { PRIORITY_ONLY } else { EVERYTHING });
    unsafe { settings()?.select_profile(PCWSTR(profile.as_ptr())).ok() }
}
