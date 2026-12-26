//! What the widgets dock shows.

use crate::weather::{self, Weather};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::HSTRING;

pub struct Widgets {
    /// Fractions from 0 to 1.
    pub cpu: f32,
    pub memory: f32,
    pub memory_text: String,
    pub weather: Weather,
    last_times: (u64, u64),
}

impl Widgets {
    pub fn new() -> Self {
        Self {
            cpu: 0.0,
            memory: 0.0,
            memory_text: String::new(),
            weather: Weather::Loading,
            last_times: cpu_times(),
        }
    }

    /// CPU use is the average since the last call.
    pub fn refresh(&mut self) {
        let (idle, total) = cpu_times();
        let (last_idle, last_total) = self.last_times;
        let elapsed = total.saturating_sub(last_total);
        if elapsed > 0 {
            let idle_part = idle.saturating_sub(last_idle) as f32 / elapsed as f32;
            self.cpu = (1.0 - idle_part).clamp(0.0, 1.0);
            self.last_times = (idle, total);
        }

        let mut status =
            MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok() && status.ullTotalPhys > 0 {
            let gigabytes = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
            let used = status.ullTotalPhys - status.ullAvailPhys;
            self.memory = used as f32 / status.ullTotalPhys as f32;
            self.memory_text =
                format!("{:.1} of {:.0} GB used", gigabytes(used), gigabytes(status.ullTotalPhys));
        }
        self.weather = weather::latest();
    }
}

/// Name, used and total bytes of each built-in drive.
pub fn disks() -> Vec<(String, u64, u64)> {
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|index| mask >> index & 1 != 0)
        .filter_map(|index| {
            let name = format!("{}:", (b'A' + index) as char);
            let root = HSTRING::from(format!("{name}\\"));
            let (mut total, mut free) = (0, 0);
            unsafe {
                if GetDriveTypeW(&root) != DRIVE_FIXED {
                    return None;
                }
                GetDiskFreeSpaceExW(&root, None, Some(&mut total), Some(&mut free)).ok()?;
            }
            Some((name, total - free, total))
        })
        .collect()
}

/// Idle and total processor time so far.
fn cpu_times() -> (u64, u64) {
    let (mut idle, mut kernel, mut user) = Default::default();
    let _ = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    // Kernel time includes idle time.
    (ticks(idle), ticks(kernel) + ticks(user))
}
