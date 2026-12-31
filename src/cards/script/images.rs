//! The images of a widget, from its package and from the web. They come from others, so they're
//! read by code that can't be broken into, and not by that of Windows.

use super::super::value::Value;
use crate::start::catalog::sha256;
use png::{ColorType, Decoder, Limits, Transformations};
use std::io::Cursor;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use windows::Win32::Security::Cryptography::{CRYPT_STRING_BASE64, CryptStringToBinaryW};
use windows::core::HSTRING;

/// Of all of them together. The compiler has the same limits.
const MOST_PIXELS: usize = 4_000_000;
/// Of one from the web, before it's made smaller.
const MOST_PIXELS_WEB: usize = 10_000_000;
/// Wider than any widget, also on a screen with a high resolution.
const LONGEST_SIDE_WEB: u32 = 1024;
const LONGEST_SIDE: u32 = 4096;

/// Before the names of those from the web.
pub const WEB: &str = "web:";

/// Ready to draw: blue, green, red and alpha, already multiplied by that.
pub struct Picture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// What a script has instead of the image itself.
pub fn for_script(name: &str) -> Value {
    Value::object([("image", Value::Text(name.into()))])
}

/// For one that isn't in the package, from what's unique about it.
pub fn web_name(unique: &str) -> String {
    format!("{WEB}{}", sha256(unique.as_bytes()).unwrap_or_default())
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

/// The longest side that each of so many images of one reply gets, so that all of them
/// together are never more than those of a package.
pub fn side_for(count: usize) -> u32 {
    ((MOST_PIXELS as f64 / count.max(1) as f64).sqrt() as u32).min(LONGEST_SIDE_WEB)
}

/// One from the web, made smaller if it's larger than `side`.
pub fn from_web(name: &str, bytes: &[u8], side: u32) -> Option<Picture> {
    decode(name, bytes, &mut MOST_PIXELS_WEB.clone()).map(|picture| shrink(picture, side))
}

/// Every pixel becomes the average of a square of them.
fn shrink(picture: Picture, side: u32) -> Picture {
    let by = picture.width.max(picture.height).div_ceil(side);
    if by < 2 {
        return picture;
    }
    let (width, height) = (picture.width.div_ceil(by), picture.height.div_ceil(by));
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for (top, left) in (0..height).flat_map(|y| (0..width).map(move |x| (y * by, x * by))) {
        let (bottom, right) = ((top + by).min(picture.height), (left + by).min(picture.width));
        let mut sums = [0u32; 4];
        for y in top..bottom {
            let row = (y * picture.width) as usize * 4;
            for pixel in picture.pixels[row + left as usize * 4..row + right as usize * 4].as_chunks::<4>().0 {
                sums.iter_mut().zip(pixel).for_each(|(sum, part)| *sum += *part as u32);
            }
        }
        let count = (bottom - top) * (right - left);
        pixels.extend(sums.map(|sum| ((sum + count / 2) / count) as u8));
    }
    Picture { width, height, pixels, ..picture }
}

/// Takes its pixels from what's `left`, before it uses any memory for them. Of something that
/// moves, it's the first image.
fn decode(name: &str, bytes: &[u8], left: &mut usize) -> Option<Picture> {
    let read = match bytes {
        [0x89, b'P', b'N', b'G', ..] => png,
        [0xff, 0xd8, ..] => jpeg,
        [b'G', b'I', b'F', ..] => gif,
        [b'R', b'I', b'F', b'F', ..] => webp,
        _ => return None,
    };
    let (width, height, mut pixels) = read(bytes, &mut |width, height| {
        let is_fine = (1..=LONGEST_SIDE).contains(&width) && (1..=LONGEST_SIDE).contains(&height);
        *left = is_fine.then(|| left.checked_sub(width as usize * height as usize))??;
        Some(())
    })?;
    if pixels.len() != width as usize * height as usize * 4 {
        return None;
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let part = |color: u8| ((color as u32 * pixel[3] as u32 + 127) / 255) as u8;
        let ready = [part(pixel[2]), part(pixel[1]), part(pixel[0]), pixel[3]];
        pixel.copy_from_slice(&ready);
    }
    Some(Picture { name: name.into(), width, height, pixels })
}

/// The size, and red, green, blue and alpha.
type Raw = (u32, u32, Vec<u8>);
/// Called with the size before there's memory for it.
type Allow<'a> = &'a mut dyn FnMut(u32, u32) -> Option<()>;
/// For what a decoder needs besides that.
const MOST_MEMORY: usize = 8 * MOST_PIXELS_WEB;

fn with_alpha(rgb: &[u8]) -> Vec<u8> {
    rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
}

fn png(bytes: &[u8], allow: Allow) -> Option<Raw> {
    let mut decoder = Decoder::new_with_limits(Cursor::new(bytes), Limits { bytes: MOST_MEMORY });
    decoder.set_transformations(Transformations::normalize_to_color8() | Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width, reader.info().height);
    allow(width, height)?;
    let mut data = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut data).ok()?;
    if (frame.width, frame.height) != (width, height) {
        return None;
    }
    data.truncate(frame.buffer_size());
    match frame.color_type {
        ColorType::Rgba => Some((width, height, data)),
        ColorType::GrayscaleAlpha => {
            Some((width, height, data.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()))
        }
        _ => None,
    }
}

fn jpeg(bytes: &[u8], allow: Allow) -> Option<Raw> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    let (width, height) = (width as u32, height as u32);
    allow(width, height)?;
    Some((width, height, with_alpha(&decoder.decode().ok()?)))
}

fn gif(bytes: &[u8], allow: Allow) -> Option<Raw> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.check_frame_consistency(true); // before there's memory for it
    options.set_memory_limit(gif::MemoryLimit::Bytes((MOST_MEMORY as u64).try_into().ok()?));
    let mut decoder = options.read_info(bytes).ok()?;
    let (width, height) = (decoder.width() as usize, decoder.height() as usize);
    allow(width as u32, height as u32)?;
    let mut pixels = vec![0; width * height * 4];
    // It can be only a part of the whole.
    let frame = decoder.read_next_frame().ok()??;
    let (left, top, wide) = (frame.left as usize, frame.top as usize, frame.width as usize);
    if wide == 0 || left + wide > width || top + frame.height as usize > height {
        return None;
    }
    for (y, row) in frame.buffer.chunks_exact(wide * 4).enumerate() {
        let at = ((top + y) * width + left) * 4;
        pixels[at..at + row.len()].copy_from_slice(row);
    }
    Some((width as u32, height as u32, pixels))
}

/// The parts of a WebP file, by their name.
fn parts(mut rest: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let (head, after) = rest.split_first_chunk::<8>()?;
        let name = &rest[..4];
        let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        rest = after.get(length.saturating_add(length % 2)..).unwrap_or_default();
        Some((name, &after[..length.min(after.len())]))
    })
}

/// Whether every image in the parts of a WebP file has the size that it should have. The
/// decoder only looks at that after it used memory for them.
fn frames_fit(file: &[u8], width: u32, height: u32) -> bool {
    let number = |part: &[u8], at: usize| part.get(at..at + 3).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], 0]));
    let is_size = |(name, part): (&[u8], &[u8]), width: u32, height: u32| match name {
        b"VP8 " => (number(part, 6) & 0x3fff, number(part, 8) & 0x3fff) == (width, height) && part.len() > 10,
        b"VP8L" => (number(part, 1) & 0x3fff, (number(part, 2) >> 6) & 0x3fff) == (width - 1, height - 1) && part.len() > 5,
        _ => false,
    };
    parts(file).all(|(name, part)| match name {
        b"VP8 " | b"VP8L" => is_size((name, part), width, height),
        // One of something that moves. It has a size of its own, and then its parts.
        b"ANMF" => {
            let (wide, high) = (number(part, 6) + 1, number(part, 9) + 1);
            let mut inside = parts(part.get(16..).unwrap_or_default());
            let is_right = match inside.next() {
                // How clear it is comes before the only kind that doesn't have that itself.
                Some((b"ALPH", _)) => inside.next().is_some_and(|image| image.0 == b"VP8 " && is_size(image, wide, high)),
                Some(image) => is_size(image, wide, high),
                None => false,
            };
            is_right && wide <= width && high <= height
        }
        _ => true,
    })
}

fn webp(bytes: &[u8], allow: Allow) -> Option<Raw> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    allow(width, height)?;
    if !frames_fit(bytes.get(12..)?, width, height) {
        return None;
    }
    decoder.set_memory_limit(MOST_MEMORY);
    let mut data = vec![0; decoder.output_buffer_size()?];
    decoder.read_image(&mut data).ok()?;
    Some((width, height, if decoder.has_alpha() { data } else { with_alpha(&data) }))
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

    const EXTENDED: &str = "UklGRnwAAABXRUJQVlA4WAoAAAAQAAAADwAABwAAQUxQSBIAAAABD3CF/4iIIBBIQt9+hYj+pwtWUDggRAAAAFACAJ0BKhAACAAAwBIloAJ0ugH4AAN3lL0EsAD++9nJ+R/cdfVkz5N/ly9P/2d36d36d3+Bj/9vh/t8P9vh/+3ZAAAA";
    const MOVING_CLEAR: &str = "UklGRgABAABXRUJQVlA4WAoAAAASAAAADwAABwAAQU5JTQYAAAAAAAAAAABBTk1GdgAAAAAAAAAAAA8AAAcAAGQAAAJBTFBIDwAAAAEP8AT7iAjxv/+I/sf/HwBWUDggRgAAAFABAJ0BKhAACAACgEIloAAEdAAA/u5XG08B9UGHr77bxkmLl/H3+/+Bv8ff7/4J//1t+OfzXU3//6gz//SbP/6TZ82gAABBTk1GVgAAAAAAAAAAAA8AAAcAAGQAAAJBTFBICgAAAAEHUOSICERE/wNWUDggLAAAADABAJ0BKhAACAACgEIloAADcAD+9uYH//3sF//uwX/+7Bf7Mf/XrS3NuIAA";
    const MOVING: &str = "UklGRtYAAABXRUJQVlA4WAoAAAACAAAADwAABwAAQU5JTQYAAAAAAAAAAABBTk1GUgAAAAAAAAAAAA8AAAcAAGQAAAJWUDggOgAAALABAJ0BKhAACAAAwBIloAADXxQWlwAA/vtlGn//7Wh//s7v/+nd/kq///t8P//toH//toH/27IAAABBTk1GUAAAAAAAAAAAAA8AAAcAAGQAAABWUDggOAAAAJQBAJ0BKhAACAAAABIloAADXxDkIAD+/8JX9C///60c//9XRf/9XRf+tHP//lK/+v3/X7qcAAAA";

    /// Each is 16 by 8 and red, other than the grey one.
    #[test]
    fn reads_other_formats() {
        for (kind, base64) in [
            ("jpeg", "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4RDgsLEBYQERMUFRUVDA8XGBYUGBIUFRT/2wBDAQMEBAUEBQkFBQkUDQsNFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBT/wAARCAAIABADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwDw+iiivxw/ts//2Q=="),
            ("progressive jpeg", "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4RDgsLEBYQERMUFRUVDA8XGBYUGBIUFRT/2wBDAQMEBAUEBQkFBQkUDQsNFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBT/wgARCAAIABADASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAb/xAAVAQEBAAAAAAAAAAAAAAAAAAAGB//aAAwDAQACEAMQAAABhwNtv//EABQQAQAAAAAAAAAAAAAAAAAAABD/2gAIAQEAAQUCP//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQMBAT8Bf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQIBAT8Bf//EABQQAQAAAAAAAAAAAAAAAAAAABD/2gAIAQEABj8CP//EABQQAQAAAAAAAAAAAAAAAAAAABD/2gAIAQEAAT8hP//aAAwDAQACAAMAAAAQD//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQMBAT8Qf//EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQIBAT8Qf//EABQQAQAAAAAAAAAAAAAAAAAAABD/2gAIAQEAAT8QP//Z"),
            ("grey jpeg", "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4RDgsLEBYQERMUFRUVDA8XGBYUGBIUFRT/wAALCAAIABABAREA/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/9oACAEBAAA/APD6K//Z"),
            ("gif", "R0lGODdhEAAIAIEAAMgoFAAAAAAAAAAAACwAAAAAEAAIAAAIFQABCBxIsKDBgwgTKlzIsKHDhwgDAgA7"),
            ("webp", "UklGRkAAAABXRUJQVlA4IDQAAADwAQCdASoQAAgAAMASJaACdLoB+AAETAAA/vgEP/9nd+nd+nd/gY//b4f7jy/b4f/t2QAA"),
            ("lossless webp", "UklGRh4AAABXRUJQVlA4TBEAAAAvD8ABAAdQlCKXov+BiOh/AAA="),
            ("moving gif", "R0lGODdhEAAIAIEAAMgoFAAAAAAAAAAAACwAAAAAEAAIAAAIFQABCBxIsKDBgwgTKlzIsKHDhwgDAgAh+QQBAAABACwAAAAAEAAIAIEAAP8AAAAAAAAAAAAIFQABCBxIsKDBgwgTKlzIsKHDhwgDAgA7"),
            ("extended webp", EXTENDED),
            ("moving webp", MOVING),
        ] {
            let bytes = bytes(base64).unwrap();
            let picture = decode("a", &bytes, &mut MOST_PIXELS.clone()).unwrap_or_else(|| panic!("{kind}"));
            assert_eq!((picture.width, picture.height, picture.pixels.len()), (16, 8, 16 * 8 * 4), "{kind}");
            let expected = if kind == "grey jpeg" { [86, 86, 86, 255] } else { [20, 40, 200, 255] };
            let is_near = |(one, other): (&u8, u8)| one.abs_diff(other) < 12;
            assert!(picture.pixels[..4].iter().zip(expected).all(is_near), "{kind}: {:?}", &picture.pixels[..4]);
            assert!(decode("a", &bytes, &mut 100).is_none(), "{kind} has more pixels than that");
            for cut in 0..bytes.len() {
                let _ = decode("a", &bytes[..cut], &mut MOST_PIXELS.clone()); // which may not end the app
            }
        }
        // Larger than it says at the start.
        for (base64, kind) in [(EXTENDED, b"VP8 "), (MOVING, b"VP8 ")] {
            let mut lies = bytes(base64).unwrap();
            let at = lies.windows(4).position(|part| part == kind).unwrap() + 8 + 6;
            lies[at..at + 4].copy_from_slice(&[0xff, 0x3f, 0xff, 0x3f]);
            assert!(!frames_fit(&lies[12..], 16, 8));
            assert!(decode("a", &lies, &mut MOST_PIXELS.clone()).is_none());
        }
        // Something else after how clear it is, which would be read as an image.
        let mut odd = bytes(MOVING_CLEAR).unwrap();
        assert!(decode("a", &odd, &mut MOST_PIXELS.clone()).is_some());
        let at = odd.windows(4).position(|part| part == b"VP8 ").unwrap();
        odd[at..at + 4].copy_from_slice(b"JUNK");
        assert!(!frames_fit(&odd[12..], 16, 8));
        // Many of them in each other.
        let nested: Vec<u8> = std::iter::repeat_n([&b"ANMF"[..], &[0xff, 0xff, 0xff, 0], &[0; 16]].concat(), 40_000).flatten().collect();
        assert!(!frames_fit(&nested, 16, 8));
        let clear = "UklGRhwAAABXRUJQVlA4TA8AAAAvA0AAEAcQ/Y8CBiKi/wEA";
        assert_eq!(decode("a", &bytes(clear).unwrap(), &mut MOST_PIXELS.clone()).unwrap().pixels[..4], [0, 0, 128, 128]);
        assert!(decode("a", b"<svg/>", &mut MOST_PIXELS.clone()).is_none());
    }

    #[test]
    fn large_ones_from_the_web_get_smaller() {
        let data: Vec<u8> = (0..5).flat_map(|_| [0, 0, 100, 100, 50]).collect();
        let large = png(ColorType::Grayscale, 5, 5, &data);
        let small = from_web("a", &large, 3).unwrap();
        assert_eq!((small.width, small.height), (3, 3));
        let row: Vec<u8> = small.pixels.chunks(4).take(3).map(|pixel| pixel[0]).collect();
        assert_eq!(row, [0, 100, 50]);
        assert_eq!(from_web("a", &large, 5).unwrap().width, 5);
        assert!([1, 4, 20].iter().all(|count| side_for(*count).pow(2) as usize * count <= MOST_PIXELS + 200_000));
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
