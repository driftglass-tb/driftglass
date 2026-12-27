//! Doing what a click on a notification does: going to what it's about.
//!
//! Windows doesn't offer this to other apps. But a notification often says where to go,
//! and Windows keeps that in a database.
//!
//! Ordinary programs that don't say so, such as many made with Electron, can only be
//! told while the pop-up is on screen. After that, a click doesn't reach them, not even
//! in Windows' own notification centre.

use super::stored::Stored;
use std::path::{Path, PathBuf};
use windows::Foundation::Uri;
use windows::System::Launcher;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_ToastActivatorCLSID,
};
use windows::Win32::Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily};
use windows::Win32::System::Com::StructuredStorage::{PropVariantToGUID, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoAllowSetForegroundWindow, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Notifications::INotificationActivationCallback;
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName,
};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, Result, w};

/// Goes to what a notification from `app` is about. Fails if it doesn't say.
pub fn activate(app: &str, stored: &Stored) -> Result<()> {
    if stored.launch.is_empty() {
        return Err(E_FAIL.into());
    }
    if stored.is_link { follow(&stored.launch) } else { tell(app, &stored.launch) }
}

fn follow(link: &str) -> Result<()> {
    // Only ever opens links, unlike the function that also runs programs.
    let opened = Launcher::LaunchUriAsync(&Uri::CreateUri(&HSTRING::from(link))?)?.join()?;
    if opened { Ok(()) } else { Err(E_FAIL.into()) }
}

/// Hands the app its own instructions, as Windows does after a click.
fn tell(app: &str, instructions: &str) -> Result<()> {
    let activator = activator_of(app).ok_or(E_FAIL)?;
    let (app, instructions) = (HSTRING::from(app), HSTRING::from(instructions));
    unsafe {
        let callback: INotificationActivationCallback =
            CoCreateInstance(&activator, None, CLSCTX_LOCAL_SERVER)?;
        // So that it can bring its window to the front.
        let _ = CoAllowSetForegroundWindow(&callback, None);
        callback.Activate(&app, &instructions, &[])
    }
}

/// What an app wants to be told about clicks through. Store apps have it in their
/// package, others in the registry or in their Start menu entry.
fn activator_of(app: &str) -> Option<GUID> {
    if let Some(folder) = package_folder(app) {
        return activator_in(&std::fs::read_to_string(folder.join("AppxManifest.xml")).ok()?);
    }
    let key = HSTRING::from(format!("AppUserModelId\\{app}"));
    let mut text = [0u16; 64];
    let mut size = size_of_val(&text) as u32;
    let into = Some(text.as_mut_ptr().cast());
    let name = w!("CustomActivator");
    let read =
        unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &key, name, RRF_RT_REG_SZ, None, into, Some(&mut size)) };
    if read.is_ok() {
        let text = String::from_utf16_lossy(&text);
        return GUID::try_from(text.trim_matches(['{', '}', '\0'])).ok();
    }
    let app = app.to_string();
    let find = move || unsafe {
        // What reading shortcuts needs.
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let found = shortcuts().iter().find_map(|path| activator_of_shortcut(path, &app).ok().flatten());
        CoUninitialize();
        found
    };
    std::thread::spawn(find).join().ok()?
}

/// Everything in the Start menu, for this user and for all.
fn shortcuts() -> Vec<PathBuf> {
    let menus = ["APPDATA", "ProgramData"].map(|variable| {
        let base = PathBuf::from(std::env::var_os(variable).unwrap_or_default());
        base.join("Microsoft\\Windows\\Start Menu\\Programs")
    });
    let mut found = Vec::new();
    let mut folders = menus.to_vec();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            // Not through links to folders, which could go round in circles.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("lnk")) {
                found.push(path);
            }
        }
    }
    found
}

/// `None` if the shortcut is for another app, or doesn't have one.
fn activator_of_shortcut(path: &Path, app: &str) -> Result<Option<GUID>> {
    unsafe {
        let store: IPropertyStore =
            SHGetPropertyStoreFromParsingName(&HSTRING::from(path), None, GPS_DEFAULT)?;
        let id = PropVariantToStringAlloc(&store.GetValue(&PKEY_AppUserModel_ID)?)?;
        let is_same = id.to_string().is_ok_and(|id| id == app);
        CoTaskMemFree(Some(id.0.cast()));
        if !is_same {
            return Ok(None);
        }
        let activator = PropVariantToGUID(&store.GetValue(&PKEY_AppUserModel_ToastActivatorCLSID)?)?;
        Ok(Some(activator).filter(|activator| *activator != GUID::zeroed()))
    }
}

/// Where the package that an app is from is installed.
fn package_folder(app: &str) -> Option<PathBuf> {
    let family = HSTRING::from(app.split_once('!')?.0);
    unsafe {
        // The first call only asks how much room is needed.
        let (mut count, mut length) = (0, 0);
        let _ = GetPackagesByPackageFamily(&family, &mut count, None, &mut length, None);
        let mut names = vec![PWSTR::null(); count as usize];
        let mut text = vec![0u16; length as usize];
        let (list, buffer) = (Some(names.as_mut_ptr()), Some(PWSTR(text.as_mut_ptr())));
        GetPackagesByPackageFamily(&family, &mut count, list, &mut length, buffer).ok().ok()?;

        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let buffer = Some(PWSTR(path.as_mut_ptr()));
        GetPackagePathByFullName(PCWSTR(names.first()?.0), &mut length, buffer).ok().ok()?;
        let end = path.iter().position(|&c| c == 0)?;
        Some(PathBuf::from(String::from_utf16_lossy(&path[..end])))
    }
}

/// From the description of a package.
fn activator_in(manifest: &str) -> Option<GUID> {
    let (_, rest) = manifest.split_once("ToastActivatorCLSID=\"")?;
    let (id, _) = rest.split_once('"')?;
    GUID::try_from(id.trim_matches(['{', '}'])).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Sender, channel};
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Registry::*;
    use windows::Win32::UI::Notifications::*;
    use windows::core::{BOOL, IUnknown, Interface, Ref, implement};

    #[implement(INotificationActivationCallback)]
    struct PretendApp(Sender<(String, String)>);
    impl INotificationActivationCallback_Impl for PretendApp_Impl {
        fn Activate(
            &self,
            app: &PCWSTR,
            instructions: &PCWSTR,
            _: *const NOTIFICATION_USER_INPUT_DATA,
            _: u32,
        ) -> Result<()> {
            let text = |text: &PCWSTR| unsafe { text.to_string() }.unwrap_or_default();
            let _ = self.0.send((text(app), text(instructions)));
            Ok(())
        }
    }
    #[implement(IClassFactory)]
    struct Factory(Sender<(String, String)>);
    impl IClassFactory_Impl for Factory_Impl {
        fn CreateInstance(
            &self,
            _: Ref<IUnknown>,
            id: *const GUID,
            object: *mut *mut std::ffi::c_void,
        ) -> Result<()> {
            let app: IUnknown = PretendApp(self.0.clone()).into();
            unsafe { app.query(id, object) }.ok()
        }
        fn LockServer(&self, _: BOOL) -> Result<()> {
            Ok(())
        }
    }

    /// Registers a pretend app for a moment: `cargo test -- --ignored hands`
    #[test]
    #[ignore]
    fn hands_an_app_its_instructions() {
        let id = "5d1c1d0e-8a53-4c0f-9d1b-7f3a52c4a001";
        let key = HSTRING::from("Software\\Classes\\AppUserModelId\\Driftglass.Test");
        let text = HSTRING::from(format!("{{{id}}}"));
        let (send, receive) = channel();
        let result = unsafe {
            let _ = CoIncrementMTAUsage();
            let (data, size) = (Some(text.as_ptr().cast()), (text.len() as u32 + 1) * 2);
            let name = w!("CustomActivator");
            RegSetKeyValueW(HKEY_CURRENT_USER, &key, name, REG_SZ.0, data, size).ok().unwrap();
            let factory: IClassFactory = Factory(send).into();
            let class = GUID::try_from(id).unwrap();
            let context = CLSCTX_LOCAL_SERVER;
            let cookie = CoRegisterClassObject(&class, &factory, context, REGCLS_MULTIPLEUSE).unwrap();

            let launch = "chat=42&message=7".to_string();
            let result = activate("Driftglass.Test", &Stored { launch, ..Default::default() });
            let _ = CoRevokeClassObject(cookie);
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &key);
            result
        };
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(receive.try_recv(), Ok(("Driftglass.Test".into(), "chat=42&message=7".into())));
    }

    #[test]
    fn finds_the_activator_of_a_package() {
        let id = "bebd6a5e-1b14-4a57-a195-c772d28b6d15";
        let manifest = format!("<a><desktop:ToastNotificationActivation ToastActivatorCLSID=\"{id}\"/></a>");
        assert_eq!(activator_in(&manifest), GUID::try_from(id).ok());
        assert_eq!(activator_in("<Package/>"), None);
    }
}
