//! A second process that brings the Windows taskbar back when the app ends,
//! including when it crashes or is killed.

use crate::{peek, taskbar};
use std::process::Command;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
use windows::core::{HSTRING, PCWSTR, PWSTR, Result};

/// Starts the watchdog for this process.
pub fn start() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let pid = std::process::id().to_string();
    let command = format!("\"{}\" --watchdog {pid}", exe.display());
    // Whatever ends our whole process tree would take an ordinary child with it.
    if start_under_explorer(&command).is_err() {
        Command::new(exe).args(["--watchdog", &pid]).spawn()?;
    }
    Ok(())
}

/// The watchdog process itself.
pub fn run(pid: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(process, INFINITE);
            let _ = CloseHandle(process);
        }
    }
    taskbar::show();
    peek::stop(); // in case it ended in the middle of one
}

/// Starts a process as if Explorer had, so that it isn't part of our tree or job.
fn start_under_explorer(command: &str) -> Result<()> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
        let explorer = OpenProcess(PROCESS_CREATE_PROCESS, false, pid)?;
        let result = start_under(explorer, command);
        let _ = CloseHandle(explorer);
        result
    }
}

unsafe fn start_under(parent: HANDLE, command: &str) -> Result<()> {
    unsafe {
        // The first call only reports the size, by failing.
        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let attributes = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(attributes), 1, None, &mut size)?;

        let mut startup = STARTUPINFOEXW { lpAttributeList: attributes, ..Default::default() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        let mut started = PROCESS_INFORMATION::default();
        let mut command: Vec<u16> = HSTRING::from(command).iter().copied().chain([0]).collect();
        let result = UpdateProcThreadAttribute(
            attributes,
            0,
            PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize,
            Some((&raw const parent).cast()),
            size_of::<HANDLE>(),
            None,
            None,
        )
        .and_then(|()| {
            CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT,
                None,
                PCWSTR::null(),
                &startup.StartupInfo,
                &mut started,
            )
        });
        DeleteProcThreadAttributeList(attributes);
        result?;
        let _ = CloseHandle(started.hThread);
        let _ = CloseHandle(started.hProcess);
        Ok(())
    }
}
