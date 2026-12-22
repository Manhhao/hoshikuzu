use std::io::{self, Read};

pub fn read_image_size(mut reader: impl Read) -> Option<(u32, u32)> {
    let mut start = Vec::with_capacity(30);
    reader.by_ref().take(30).read_to_end(&mut start).ok()?;

    match start.get(..4)? {
        [0x89, b'P', b'N', b'G'] => Some((big_endian(&start, 16, 4)?, big_endian(&start, 20, 4)?)),
        [b'B', b'M', ..] => bitmap_size(&start),
        [b'G', b'I', b'F', b'8'] => {
            Some((little_endian(&start, 6, 2)?, little_endian(&start, 8, 2)?))
        }
        [0xff, 0xd8, ..] => jpeg_size(start[2..].chain(reader)),
        [b'R', b'I', b'F', b'F'] if start.get(8..12)? == b"WEBP" => webp_size(&start),
        _ if start.get(4..8) == Some(b"ftyp") => {
            reader.take(64 * 1024 * 1024).read_to_end(&mut start).ok()?;
            crate::platform::pixel_size(&start)
        }
        _ if crate::svg::svg_prefix(&start) => {
            reader.take(8 * 1024 * 1024).read_to_end(&mut start).ok()?;
            let doc = crate::svg::document(&start)?;
            let root = doc.root_element();
            let (width, height) = crate::tree::svg_size(root).unwrap_or((300.0, 150.0));
            Some((width.ceil() as u32, height.ceil() as u32))
        }
        _ => None,
    }
}

fn big_endian(bytes: &[u8], at: usize, length: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + length)?;
    Some(
        bytes
            .iter()
            .fold(0, |value, &byte| value << 8 | byte as u32),
    )
}

fn little_endian(bytes: &[u8], at: usize, length: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + length)?;
    Some(
        bytes
            .iter()
            .rev()
            .fold(0, |value, &byte| value << 8 | byte as u32),
    )
}

fn bitmap_size(start: &[u8]) -> Option<(u32, u32)> {
    let (width, height) = match little_endian(start, 14, 4)? {
        12 => (little_endian(start, 18, 2)?, little_endian(start, 20, 2)?),
        40.. => {
            let width = little_endian(start, 18, 4)?;
            let height = little_endian(start, 22, 4)? as i32;
            (width, height.unsigned_abs())
        }
        _ => return None,
    };
    let valid = 1..=i32::MAX as u32;
    (valid.contains(&width) && valid.contains(&height)).then_some((width, height))
}

fn webp_size(start: &[u8]) -> Option<(u32, u32)> {
    match start.get(12..16)? {
        b"VP8 " => Some((
            little_endian(start, 26, 2)? & 0x3fff,
            little_endian(start, 28, 2)? & 0x3fff,
        )),
        b"VP8L" => {
            let bits = little_endian(start, 21, 4)?;
            Some(((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1))
        }
        b"VP8X" => Some((
            little_endian(start, 24, 3)? + 1,
            little_endian(start, 27, 3)? + 1,
        )),
        _ => None,
    }
}

fn jpeg_size(mut reader: impl Read) -> Option<(u32, u32)> {
    loop {
        let marker = jpeg_marker(&mut reader)?;
        let mut segment = [0; 7];
        reader.read_exact(&mut segment[..2]).ok()?;
        let length = big_endian(&segment, 0, 2)?;
        match marker {
            0xc0..=0xc2 => {
                reader.read_exact(&mut segment[2..]).ok()?;
                let height = big_endian(&segment, 3, 2)?;
                let width = big_endian(&segment, 5, 2)?;
                return (segment[2] == 8 && width > 0 && height > 0).then_some((width, height));
            }
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return None,
            _ => {
                let rest = u64::from(length.checked_sub(2)?);
                io::copy(&mut reader.by_ref().take(rest), &mut io::sink()).ok()?;
            }
        }
    }
}

fn jpeg_marker(reader: &mut impl Read) -> Option<u8> {
    let mut byte = [0];
    while byte[0] != 0xff {
        reader.read_exact(&mut byte).ok()?;
    }
    while matches!(byte[0], 0xff | 0) {
        reader.read_exact(&mut byte).ok()?;
    }
    Some(byte[0])
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, RgbImage};

    use super::read_image_size;

    #[test]
    fn top_down_bitmaps_have_a_positive_height() {
        let mut bytes = [0; 54];
        bytes[..2].copy_from_slice(b"BM");
        bytes[14..18].copy_from_slice(&40_u32.to_le_bytes());
        bytes[18..22].copy_from_slice(&31_i32.to_le_bytes());
        bytes[22..26].copy_from_slice(&(-17_i32).to_le_bytes());
        bytes[26..28].copy_from_slice(&1_u16.to_le_bytes());
        bytes[28..30].copy_from_slice(&24_u16.to_le_bytes());
        assert_eq!(read_image_size(&bytes[..]), Some((31, 17)));
    }

    #[test]
    fn svg_dimensions_come_from_the_root_after_the_prolog() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="37" height="21"/>"#;
        for prefix in [
            "",
            "<!DOCTYPE svg>",
            "<!DOCTYPE svg SYSTEM 'unused.dtd'>",
            "\u{feff}                                ",
        ] {
            assert_eq!(
                read_image_size(format!("{prefix}{svg}").as_bytes()),
                Some((37, 21))
            );
        }
        assert_eq!(
            read_image_size(format!("<html>{svg}</html>").as_bytes()),
            None
        );
    }

    #[test]
    fn image_sizes_match_the_decoder() {
        let image = RgbImage::new(37, 21);
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::Bmp,
            ImageFormat::WebP,
        ] {
            let mut bytes = Cursor::new(Vec::new());
            image.write_to(&mut bytes, format).unwrap();
            assert_eq!(
                read_image_size(bytes.get_ref().as_slice()),
                Some((37, 21)),
                "{format:?}"
            );
        }
    }
}
