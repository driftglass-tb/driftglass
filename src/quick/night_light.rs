//! Night light. Windows has no official way to switch it, so this edits the
//! setting where Windows keeps it, and Windows picks up the change by itself.
//!
//! The data is in Microsoft's "compact binary" format: a header, the time it was
//! changed, and then a block that starts with `10 00` when night light is on.

use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::System::Registry::*;
use windows::core::{PCWSTR, w};

const KEY: PCWSTR = w!(
    "Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current\\default$windows.data.bluelightreduction.bluelightreductionstate\\windows.data.bluelightreduction.bluelightreductionstate"
);
const HEADER: [u8; 10] = [0x43, 0x42, 1, 0, 0x0A, 2, 1, 0, 0x2A, 6];
const BLOCK: [u8; 3] = [0x2A, 0x2B, 0x0E];
const BLOCK_HEADER: [u8; 4] = [0x43, 0x42, 1, 0];
const IS_ON: [u8; 2] = [0x10, 0];

/// Where the block's length is, if this is the data we know.
fn length_at(data: &[u8]) -> Option<usize> {
    if !data.starts_with(&HEADER) {
        return None;
    }
    // The time in between is up to ten bytes.
    let at = (HEADER.len()..HEADER.len() + 11).find(|&i| data.get(i..).is_some_and(|rest| rest.starts_with(&BLOCK)))?
        + BLOCK.len();
    (*data.get(at)? < 0x7E && data[at + 1..].starts_with(&BLOCK_HEADER)).then_some(at)
}

fn is_on(data: &[u8]) -> Option<bool> {
    length_at(data).map(|at| data[at + 1 + BLOCK_HEADER.len()..].starts_with(&IS_ON))
}

/// The same data with night light on or off, changed at `time`.
fn with(data: &[u8], on: bool, mut time: u64) -> Option<Vec<u8>> {
    let at = length_at(data)?;
    let rest = &data[at + 1 + BLOCK_HEADER.len()..];
    let rest = rest.strip_prefix(&IS_ON).unwrap_or(rest);
    let length = if is_on(data)? { data[at].checked_sub(2)? } else { data[at] };

    let mut new = HEADER.to_vec();
    while time >= 0x80 {
        new.push(time as u8 | 0x80);
        time >>= 7;
    }
    new.push(time as u8);
    new.extend(BLOCK);
    new.push(if on { length + 2 } else { length });
    new.extend(BLOCK_HEADER);
    if on {
        new.extend(IS_ON);
    }
    new.extend(rest);
    Some(new)
}

fn read() -> Option<Vec<u8>> {
    let mut data = vec![0u8; 1024];
    let mut size = data.len() as u32;
    let into = Some(data.as_mut_ptr().cast());
    let flags = RRF_RT_REG_BINARY;
    let read =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, w!("Data"), flags, None, into, Some(&mut size)) };
    data.truncate(size as usize);
    read.is_ok().then_some(data)
}

/// `None` if this Windows keeps it some other way.
pub fn state() -> Option<bool> {
    is_on(&read()?)
}

pub fn set(on: bool) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let Some(new) = read().and_then(|data| with(&data, on, now)) else { return false };
    let data = Some(new.as_ptr().cast());
    let size = new.len() as u32;
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, w!("Data"), REG_BINARY.0, data, size) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFF: [u8; 27] = [
        0x43, 0x42, 1, 0, 0x0A, 2, 1, 0, 0x2A, 6, 0x80, 0xFE, 0xF5, 0xCF, 6, 0x2A, 0x2B, 0x0E, 5,
        0x43, 0x42, 1, 0, 0, 0, 0, 0,
    ];
    const TIME: u64 = 0x80 & 0x7F | (0x7E << 7) | (0x75 << 14) | (0x4F << 21) | (6 << 28);

    #[test]
    fn turns_on_and_back_off_without_changing_anything_else() {
        assert_eq!(is_on(&OFF), Some(false));
        let on = with(&OFF, true, TIME).unwrap();
        assert_eq!((is_on(&on), on.len(), on[18]), (Some(true), 29, 7));
        assert_eq!(with(&on, true, TIME).unwrap(), on);
        assert_eq!(with(&on, false, TIME).unwrap(), OFF);
    }

    #[test]
    fn leaves_unknown_data_alone() {
        for data in [&[][..], &OFF[..12], &[0; 40]] {
            assert_eq!(with(data, true, TIME), None);
        }
    }
}
