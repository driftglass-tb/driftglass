//! Pictures of others: album art, and those of apps and notifications.

use crate::cards::script::images::{self, Picture};
use crate::icons;

/// Made smaller if it's larger than `side`. Nothing if it can't be shown.
pub fn read(name: &str, bytes: &[u8], side: u32) -> Option<Picture> {
    images::from_web(name, bytes, side).or_else(|| match bytes {
        // Old kinds that only Windows reads. Icons of apps can be one of them.
        [0, 0, 1, 0, ..] | [b'B', b'M', ..] => icons::read(name, bytes, side),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_old_kinds_too() {
        let icon = read("icon", include_bytes!("../../assets/icon.ico"), 256).unwrap();
        assert!(icon.width > 0 && icon.pixels.len() as u32 == icon.width * icon.height * 4);
        assert!(icon.pixels.iter().any(|part| *part > 0));
        assert!(read("odd", b"BM not really", 256).is_none());
        assert!(read("odd", b"<svg/>", 256).is_none());
    }
}
