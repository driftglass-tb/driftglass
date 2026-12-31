//! The images in the package of a widget. They come from others, so they're read by code that
//! can't be broken into, and not by that of Windows.

use super::super::value::Value;
use png::{ColorType, Decoder, Limits, Transformations};
use std::io::Cursor;
use windows::Win32::Security::Cryptography::{CRYPT_STRING_BASE64, CryptStringToBinaryW};
use windows::core::HSTRING;

/// Of all of them together. The compiler has the same limits.
const MOST_PIXELS: usize = 4_000_000;
const LONGEST_SIDE: u32 = 4096;

/// Ready to draw: blue, green, red and alpha, already multiplied by that.
pub struct Picture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// From the `images` of a `widget.json`, which has them as base64 by their name.
pub fn read(images: &Value) -> Result<Vec<Picture>, String> {
    let Value::Object(images) = images else { return Ok(Vec::new()) };
    let mut left = MOST_PIXELS;
    images
        .iter()
        .map(|(name, data)| {
            let picture = bytes(data.text()).and_then(|bytes| decode(name, &bytes, &mut left));
            picture.ok_or(format!("The image {name} can’t be used."))
        })
        .collect()
}

fn bytes(base64: &str) -> Option<Vec<u8>> {
    let base64 = HSTRING::from(base64);
    let mut length = 0;
    unsafe {
        CryptStringToBinaryW(&base64, CRYPT_STRING_BASE64, None, &mut length, None, None).ok()?;
        let mut bytes = vec![0; length as usize];
        CryptStringToBinaryW(&base64, CRYPT_STRING_BASE64, Some(bytes.as_mut_ptr()), &mut length, None, None).ok()?;
        bytes.truncate(length as usize);
        Some(bytes)
    }
}

/// Takes its pixels from what's `left`, before it uses any memory for them.
fn decode(name: &str, png: &[u8], left: &mut usize) -> Option<Picture> {
    let mut decoder = Decoder::new_with_limits(Cursor::new(png), Limits { bytes: 8 * MOST_PIXELS });
    decoder.set_transformations(Transformations::normalize_to_color8() | Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width > LONGEST_SIDE || height > LONGEST_SIDE {
        return None;
    }
    *left = left.checked_sub(width as usize * height as usize)?;
    let mut data = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut data).ok()?;
    if (frame.width, frame.height) != (width, height) {
        return None;
    }
    data.truncate(frame.buffer_size());
    let ready = |red: u8, green: u8, blue: u8, alpha: u8| {
        let part = |color: u8| ((color as u32 * alpha as u32 + 127) / 255) as u8;
        [part(blue), part(green), part(red), alpha]
    };
    let pixels = match frame.color_type {
        ColorType::Rgba => data.chunks_exact(4).flat_map(|p| ready(p[0], p[1], p[2], p[3])).collect(),
        ColorType::GrayscaleAlpha => data.chunks_exact(2).flat_map(|p| ready(p[0], p[0], p[0], p[1])).collect(),
        _ => return None,
    };
    Some(Picture { name: name.into(), width, height, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(color: ColorType, width: u32, height: u32, data: &[u8]) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, width, height);
        encoder.set_color(color);
        encoder.write_header().unwrap().write_image_data(data).unwrap();
        file
    }

    #[test]
    fn reads_every_kind() {
        let read = |png: &[u8]| decode("a", png, &mut MOST_PIXELS.clone()).map(|picture| picture.pixels);
        assert_eq!(read(&png(ColorType::Rgba, 2, 1, &[255, 0, 0, 255, 0, 200, 0, 128])).unwrap(), [0, 0, 255, 255, 0, 100, 0, 128]);
        assert_eq!(read(&png(ColorType::Rgb, 1, 1, &[1, 2, 3])).unwrap(), [3, 2, 1, 255]);
        assert_eq!(read(&png(ColorType::Grayscale, 1, 1, &[9])).unwrap(), [9, 9, 9, 255]);
        let whole = png(ColorType::Rgb, 1, 1, &[1, 2, 3]);
        for cut in 0..whole.len() - 12 {
            assert!(read(&whole[..cut]).is_none(), "{cut}");
        }
    }

    #[test]
    fn a_small_file_cannot_become_a_huge_image() {
        let (side, mut left) = (1500, MOST_PIXELS);
        let large = png(ColorType::Grayscale, side, side, &vec![0; (side * side) as usize]);
        assert!(large.len() < 10_000);
        assert!(decode("a", &large, &mut left).is_some());
        assert!(decode("b", &large, &mut left).is_none(), "together that's too much");
        // Only says that it's large.
        let mut lies = png(ColorType::Rgb, 1, 1, &[1, 2, 3]);
        lies[16..24].copy_from_slice(&[0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff]);
        assert!(decode("a", &lies, &mut MOST_PIXELS.clone()).is_none());
    }

    #[test]
    fn reads_them_from_a_package() {
        let dot = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let package = |data: &str| Value::object([("a.png", Value::Text(data.into()))]);
        let all = read(&package(dot)).unwrap();
        assert_eq!((all[0].name.as_str(), all[0].width, all[0].pixels.len()), ("a.png", 1, 4));
        for wrong in ["", "!", "aGVsbG8="] {
            assert!(read(&package(wrong)).is_err(), "{wrong}");
        }
        assert!(read(&Value::Null).unwrap().is_empty());
    }
}
