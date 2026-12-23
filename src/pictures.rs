use std::io::Cursor;

use image::{ImageFormat, RgbaImage};

use crate::platform;

pub(crate) fn shrink_factor((width, height): (u32, u32), side: u32) -> u32 {
    let ratio = width.max(height) / side.max(1);
    1 << ratio.max(1).ilog2()
}

pub(crate) fn decode(bytes: &[u8], side: u32) -> Option<RgbaImage> {
    let is_avif = bytes.get(4..8) == Some(b"ftyp");
    if is_avif {
        return Some(shrink(platform::decode_image(bytes)?, side));
    }

    let format = image::guess_format(bytes).ok()?;
    let small = match format {
        ImageFormat::Jpeg => decode_small_jpeg(bytes, side),
        ImageFormat::Png => decode_small_png(bytes, side),
        _ => None,
    };
    if small.is_some() {
        return small;
    }

    let image = image::load_from_memory_with_format(bytes, format).ok()?;
    Some(shrink(image.into_rgba8(), side))
}

fn decode_small_jpeg(bytes: &[u8], side: u32) -> Option<RgbaImage> {
    use jpeg_decoder::PixelFormat;

    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let factor = shrink_factor((info.width.into(), info.height.into()), side).min(8) as u16;
    if factor == 1 {
        return None;
    }

    let channels = match info.pixel_format {
        PixelFormat::L8 => 1,
        PixelFormat::RGB24 => 3,
        _ => return None,
    };
    let (width, height) = decoder
        .scale(info.width.div_ceil(factor), info.height.div_ceil(factor))
        .ok()?;
    let pixels = decoder.decode().ok()?;
    let size = (width.into(), height.into());

    let mut shrinker = Shrinker::new(size, shrink_factor(size, side));
    for row in pixels.chunks_exact(width as usize * channels) {
        shrinker.add_row(row, channels);
    }
    shrinker.finish()
}

fn decode_small_png(bytes: &[u8], side: u32) -> Option<RgbaImage> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let size = (info.width, info.height);
    let factor = shrink_factor(size, side);
    if factor == 1 || info.interlaced {
        return None;
    }

    let channels = reader.output_color_type().0.samples();
    let mut shrinker = Shrinker::new(size, factor);
    while let Some(row) = reader.next_row().ok()? {
        shrinker.add_row(row.data(), channels);
    }
    shrinker.finish()
}

fn shrink(image: RgbaImage, side: u32) -> RgbaImage {
    let size = image.dimensions();
    let factor = shrink_factor(size, side);
    if factor == 1 {
        return image;
    }

    let mut shrinker = Shrinker::new(size, factor);
    for row in image.as_raw().chunks_exact(size.0 as usize * 4) {
        shrinker.add_row(row, 4);
    }
    shrinker.finish().unwrap()
}

struct Shrinker {
    width: u32,
    height: u32,
    factor: u32,
    row: u32,
    sums: Vec<[u64; 5]>,
    pixels: Vec<u8>,
}

impl Shrinker {
    fn new((width, height): (u32, u32), factor: u32) -> Shrinker {
        let (small_width, small_height) = (width.div_ceil(factor), height.div_ceil(factor));
        Shrinker {
            width: small_width,
            height,
            factor,
            row: 0,
            sums: vec![[0; 5]; small_width as usize],
            pixels: Vec::with_capacity(small_width as usize * small_height as usize * 4),
        }
    }

    fn add_row(&mut self, row: &[u8], channels: usize) {
        let blocks = row.chunks(channels * self.factor as usize);
        for (sum, block) in self.sums.iter_mut().zip(blocks) {
            for pixel in block.chunks_exact(channels) {
                let [red, green, blue, alpha] = match *pixel {
                    [grey] => [grey, grey, grey, 255],
                    [grey, alpha] => [grey, grey, grey, alpha],
                    [red, green, blue] => [red, green, blue, 255],
                    _ => [pixel[0], pixel[1], pixel[2], pixel[3]],
                }
                .map(u64::from);
                sum[0] += red * alpha;
                sum[1] += green * alpha;
                sum[2] += blue * alpha;
                sum[3] += alpha;
                sum[4] += 1;
            }
        }

        self.row += 1;
        if self.row.is_multiple_of(self.factor) || self.row == self.height {
            self.write_row();
        }
    }

    fn write_row(&mut self) {
        for sum in &mut self.sums {
            let [red, green, blue, alpha, count] = std::mem::take(sum);
            let color =
                [red, green, blue].map(|total| (total + alpha / 2).checked_div(alpha).unwrap_or(0));
            self.pixels.extend(color.map(|channel| channel as u8));
            self.pixels.push(((alpha + count / 2) / count) as u8);
        }
    }

    fn finish(self) -> Option<RgbaImage> {
        RgbaImage::from_raw(self.width, self.height.div_ceil(self.factor), self.pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba};

    fn halves(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, _| match x < width / 2 {
            true => Rgba([200, 40, 10, 255]),
            false => Rgba([20, 60, 220, 255]),
        })
    }

    fn encode(image: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn large_pictures_decode_near_the_needed_size_and_small_ones_unchanged() {
        let image = halves(640, 320);
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Bmp,
            ImageFormat::WebP,
        ] {
            let source = DynamicImage::ImageRgba8(image.clone());
            let source = match format {
                ImageFormat::Jpeg => DynamicImage::ImageRgb8(source.to_rgb8()),
                _ => source,
            };
            let bytes = encode(source, format);
            for (side, size) in [
                (640, (640, 320)),
                (321, (640, 320)),
                (100, (160, 80)),
                (20, (20, 10)),
            ] {
                let decoded = decode(&bytes, side).unwrap();
                assert_eq!(decoded.dimensions(), size, "{format:?} {side}");
                for (x, expected) in [(1, [200, 40, 10]), (size.0 - 2, [20, 60, 220])] {
                    let pixel = decoded.get_pixel(x, 2).0;
                    let is_close = (0..3).all(|k| pixel[k].abs_diff(expected[k]) < 6);
                    assert!(is_close, "{format:?} {side} {pixel:?}");
                }
            }
        }
    }

    #[test]
    fn hidden_pixels_do_not_tint_a_shrunk_edge() {
        let image = RgbaImage::from_fn(7, 5, |x, _| match x % 2 {
            0 => Rgba([255, 0, 0, 255]),
            _ => Rgba([0, 255, 0, 0]),
        });
        let decoded = decode(&encode(image.into(), ImageFormat::Png), 3).unwrap();
        assert_eq!(decoded.dimensions(), (4, 3));
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 128]);
        assert_eq!(decoded.get_pixel(3, 2).0, [255, 0, 0, 255]);
    }
}
