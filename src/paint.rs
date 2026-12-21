use std::path::Path;

use rustc_hash::FxHashMap;
use tiny_skia_path::{PathBuilder, PathSegment, Rect};

use crate::display::{DisplayList, GlyphItem, ImageItem, RectItem, Shape};
use crate::font::{Face, FaceId, Fonts};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub face: FaceId,
    pub id: u32,
    pub size: u32,
    pub x_scale: u16,
    pub sideways: bool,
    pub light: bool,
    pub subpixel_x: u8,
    pub subpixel_y: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    WebKit,
    Chromium,
    PixelAligned,
}

impl GlyphKey {
    pub fn for_glyph<R: GlyphRaster + ?Sized>(
        glyph: &GlyphItem,
        x: f32,
        y: f32,
        scale: f32,
        raster: &mut R,
    ) -> (GlyphKey, i32, i32) {
        let mut key = GlyphKey {
            face: glyph.face,
            id: glyph.id,
            size: (glyph.size * scale * 64.0).round() as u32,
            x_scale: (glyph.x_scale * 1024.0).round() as u16,
            sideways: glyph.sideways,
            light: is_light(glyph.color),
            subpixel_x: 0,
            subpixel_y: 0,
        };

        let quarter = |v: f32| (v * 4.0).round() as i32;
        let whole = |v: f32| v.round() as i32 * 4;
        let (quarter_x, quarter_y) = match raster.placement() {
            Placement::WebKit if glyph.vertical => (whole(x * scale), quarter(y * scale)),
            Placement::WebKit => (quarter(x * scale), whole(y * scale)),
            Placement::Chromium => {
                let line_top = glyph.line_top + y - glyph.y;
                let y = (line_top * scale).round() + (y - line_top) * scale;
                if glyph.sideways {
                    (whole(x * scale), quarter(y))
                } else if glyph.vertical {
                    (quarter(x * scale), whole(y + raster.upright_shift(key)))
                } else {
                    (quarter(x * scale), whole(y))
                }
            }
            Placement::PixelAligned => (whole(x * scale), whole(y * scale)),
        };

        key.subpixel_x = quarter_x.rem_euclid(4) as u8;
        key.subpixel_y = quarter_y.rem_euclid(4) as u8;
        (key, quarter_x.div_euclid(4), quarter_y.div_euclid(4))
    }
}

#[derive(Default)]
pub struct Mask {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub coverage: Vec<u8>,
}

pub fn is_light(color: [u8; 4]) -> bool {
    color[0] as u32 * 3 + color[1] as u32 * 6 + color[2] as u32 > 1275
}

pub type GammaTables = [[u8; 256]; 8];

pub fn luminance_level([r, g, b, _]: [u8; 4]) -> usize {
    let canonical = |v: u8| {
        let level = (v >> 5) as u32;
        (level << 5) | (level << 2) | (level >> 1)
    };
    let luminance = (canonical(r) * 54 + canonical(g) * 183 + canonical(b) * 19) >> 8;
    (luminance >> 5) as usize
}

pub fn mask_gamma(contrast: f32, gamma: f32) -> GammaTables {
    let contrast = ((contrast * 255.0) + 0.5) as u8 as f32 / 255.0;
    let gamma = (gamma * 64.0) as u8 as f32 / 64.0;
    let to_luma = |v: f32| {
        if gamma == 0.0 {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        } else {
            v.powf(gamma)
        }
    };
    let from_luma = |v: f32| {
        if gamma == 0.0 {
            if v <= 0.0031308 {
                v * 12.92
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            }
        } else {
            v.powf(1.0 / gamma)
        }
    };
    let round = |v: f32| (v + 0.5).floor().clamp(0.0, 255.0) as u8;

    std::array::from_fn(|level| {
        let level = level as u32;
        let src = ((level << 5) | (level << 2) | (level >> 1)) as f32 / 255.0;
        let dst = 1.0 - src;
        let (lin_src, lin_dst) = (to_luma(src), to_luma(dst));
        let contrast = contrast * lin_dst;

        std::array::from_fn(|i| {
            let raw = i as f32 / 255.0;
            let srca = raw + (1.0 - raw) * contrast * raw;
            if (src - dst).abs() < 1.0 / 256.0 {
                return round(255.0 * srca);
            }
            let out = from_luma(lin_src * srca + (1.0 - srca) * lin_dst);
            round(255.0 * (out - dst) / (src - dst))
        })
    })
}

pub trait GlyphRaster: Send {
    fn sync(&mut self, fonts: &Fonts);
    fn mask(&mut self, key: GlyphKey) -> &Mask;
    fn prepare(&mut self, keys: &[GlyphKey]) {
        for &key in keys {
            self.mask(key);
        }
    }
    fn placement(&self) -> Placement {
        Placement::WebKit
    }

    fn upright_shift(&mut self, _key: GlyphKey) -> f32 {
        0.0
    }

    fn gamma_tables(&self) -> Option<&GammaTables> {
        None
    }
}

pub fn path_commands(path: &tiny_skia_path::Path) -> Vec<zeno::Command> {
    path.segments()
        .map(|segment| match segment {
            PathSegment::MoveTo(p) => zeno::Command::MoveTo([p.x, p.y].into()),
            PathSegment::LineTo(p) => zeno::Command::LineTo([p.x, p.y].into()),
            PathSegment::QuadTo(a, p) => {
                zeno::Command::QuadTo([a.x, a.y].into(), [p.x, p.y].into())
            }
            PathSegment::CubicTo(a, b, p) => {
                zeno::Command::CurveTo([a.x, a.y].into(), [b.x, b.y].into(), [p.x, p.y].into())
            }
            PathSegment::Close => zeno::Command::Close,
        })
        .collect()
}

#[derive(Default)]
pub struct OutlineRaster {
    faces: Vec<Face>,
    paths: FxHashMap<(FaceId, u32), Option<Vec<zeno::Command>>>,
    masks: FxHashMap<GlyphKey, Mask>,
    scratch: zeno::Scratch,
}

impl OutlineRaster {
    pub fn new(fonts: &Fonts) -> Self {
        OutlineRaster {
            faces: fonts.faces.clone(),
            paths: FxHashMap::default(),
            masks: FxHashMap::default(),
            scratch: zeno::Scratch::new(),
        }
    }
}

impl GlyphRaster for OutlineRaster {
    fn sync(&mut self, fonts: &Fonts) {
        self.faces
            .extend_from_slice(&fonts.faces[self.faces.len()..]);
    }

    fn mask(&mut self, key: GlyphKey) -> &Mask {
        let face = &self.faces[key.face as usize];
        let paths = &mut self.paths;
        let scratch = &mut self.scratch;

        self.masks.entry(key).or_insert_with(|| {
            let commands = paths
                .entry((key.face, key.id))
                .or_insert_with(|| crate::font::outline(face, key.id).map(|p| path_commands(&p)));
            let Some(commands) = commands.as_deref() else {
                return Mask::default();
            };
            let scale = key.size as f32 / 64.0 / face.upem;
            let (tx, ty) = (key.subpixel_x as f32 / 4.0, key.subpixel_y as f32 / 4.0);
            let transform = if key.sideways {
                zeno::Transform::new(0.0, scale, scale, 0.0, tx, ty)
            } else {
                zeno::Transform::new(
                    scale * key.x_scale as f32 / 1024.0,
                    0.0,
                    0.0,
                    -scale,
                    tx,
                    ty,
                )
            };
            let (coverage, placement) = zeno::Mask::with_scratch(commands, scratch)
                .style(zeno::Style::Fill(zeno::Fill::NonZero))
                .transform(Some(transform))
                .origin(zeno::Origin::TopLeft)
                .render();
            if placement.width == 0 || placement.height == 0 {
                return Mask::default();
            }

            Mask {
                left: placement.left,
                top: placement.top,
                width: placement.width,
                height: placement.height,
                coverage,
            }
        })
    }
}

#[derive(Default)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub pixels: Vec<u8>,
    clips: Vec<Clip>,
    row: Vec<u8>,
}

struct Clip {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    coverage: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
pub enum Extend {
    Pad,
    Repeat,
    Reflect,
}

#[derive(Clone, Copy)]
pub enum GradientShape {
    Linear {
        start: (f32, f32),
        end: (f32, f32),
    },
    Radial {
        focus: (f32, f32),
        center: (f32, f32),
        radius: f32,
    },
}

pub struct Gradient {
    pub shape: GradientShape,
    pub stops: Vec<(f32, [u8; 4])>,
    pub extend: Extend,
    pub transform: zeno::Transform,
}

pub struct ImagePaint<'a> {
    pub image: &'a Canvas,
    pub transform: zeno::Transform,
    pub smooth: bool,
    pub opacity: f32,
    pub tint: Option<[u8; 4]>,
}

pub enum Paint<'a> {
    Color([u8; 4]),
    Gradient(&'a Gradient),
    Image(ImagePaint<'a>),
}

enum Shader<'a> {
    Color([u8; 4]),
    Gradient {
        inverse: zeno::Transform,
        shape: GradientShape,
        extend: Extend,
        colors: Box<[[u8; 4]; 256]>,
    },
    Image {
        image: &'a Canvas,
        inverse: zeno::Transform,
        smooth: bool,
        opacity: u32,
        tint: Option<[u8; 4]>,
    },
}

impl<'a> Shader<'a> {
    fn new(paint: &Paint<'a>) -> Option<Shader<'a>> {
        Some(match *paint {
            Paint::Color(color) => Shader::Color(color),
            Paint::Gradient(gradient) => Shader::Gradient {
                inverse: gradient.transform.invert()?,
                shape: gradient.shape,
                extend: gradient.extend,
                colors: gradient_colors(&gradient.stops),
            },
            Paint::Image(ImagePaint {
                image,
                transform,
                smooth,
                opacity,
                tint,
            }) => {
                let inverse = transform.invert()?;
                let is_whole_shift = inverse.xx == 1.0
                    && inverse.yy == 1.0
                    && inverse.xy == 0.0
                    && inverse.yx == 0.0
                    && inverse.x.fract() == 0.0
                    && inverse.y.fract() == 0.0;
                Shader::Image {
                    image,
                    inverse,
                    smooth: smooth && !is_whole_shift,
                    opacity: (opacity.clamp(0.0, 1.0) * 255.0).round() as u32,
                    tint,
                }
            }
        })
    }

    fn at(&self, x: i32, y: i32) -> [u8; 4] {
        let center = zeno::Point::new(x as f32 + 0.5, y as f32 + 0.5);
        match self {
            Shader::Color(color) => premultiply(*color),
            Shader::Gradient {
                inverse,
                shape,
                extend,
                colors,
            } => {
                let point = inverse.transform_point(center);
                match gradient_offset(*shape, (point.x, point.y)) {
                    Some(offset) => colors[(extended(offset, *extend) * 255.0).round() as usize],
                    None => [0; 4],
                }
            }
            Shader::Image {
                image,
                inverse,
                smooth,
                opacity,
                tint,
            } => {
                let point = inverse.transform_point(center);
                let sample = match smooth {
                    true => image.bilinear(point.x - 0.5, point.y - 0.5),
                    false => image.pixel(point.x.floor() as i32, point.y.floor() as i32),
                };
                let sample = match tint {
                    Some(tint) => {
                        premultiply(*tint).map(|channel| scale(channel, sample[3] as u32))
                    }
                    None => sample,
                };
                match *opacity {
                    255 => sample,
                    opacity => sample.map(|channel| scale(channel, opacity)),
                }
            }
        }
    }
}

fn gradient_colors(stops: &[(f32, [u8; 4])]) -> Box<[[u8; 4]; 256]> {
    let premultiplied: Vec<(f32, [u8; 4])> = stops
        .iter()
        .map(|&(offset, color)| (offset, premultiply(color)))
        .collect();
    Box::new(std::array::from_fn(|index| {
        let offset = index as f32 / 255.0;
        let after = premultiplied
            .iter()
            .position(|&(stop, _)| stop > offset)
            .unwrap_or(premultiplied.len());
        match after {
            0 => premultiplied[0].1,
            after if after == premultiplied.len() => premultiplied[after - 1].1,
            after => {
                let ((start, from), (end, to)) = (premultiplied[after - 1], premultiplied[after]);
                let t = (offset - start) / (end - start);
                std::array::from_fn(|k| {
                    (from[k] as f32 + (to[k] as f32 - from[k] as f32) * t).round() as u8
                })
            }
        }
    }))
}

fn gradient_offset(shape: GradientShape, (x, y): (f32, f32)) -> Option<f32> {
    match shape {
        GradientShape::Linear { start, end } => {
            let (dx, dy) = (end.0 - start.0, end.1 - start.1);
            Some(((x - start.0) * dx + (y - start.1) * dy) / (dx * dx + dy * dy))
        }
        GradientShape::Radial {
            focus,
            center,
            radius,
        } => {
            let (cx, cy) = (center.0 - focus.0, center.1 - focus.1);
            let (px, py) = (x - focus.0, y - focus.1);
            let a = cx * cx + cy * cy - radius * radius;
            let b = px * cx + py * cy;
            let c = px * px + py * py;
            if a.abs() < 1e-6 {
                return Some(c / (2.0 * b));
            }

            let discriminant = b * b - a * c;
            if discriminant < 0.0 {
                return None;
            }
            let root = discriminant.sqrt();
            let offset = if a < 0.0 {
                (b - root) / a
            } else {
                (b + root) / a
            };
            (offset >= 0.0).then_some(offset)
        }
    }
}

fn extended(offset: f32, extend: Extend) -> f32 {
    match extend {
        Extend::Pad => offset.clamp(0.0, 1.0),
        Extend::Repeat => offset - offset.floor(),
        Extend::Reflect => {
            let period = offset.rem_euclid(2.0);
            if period > 1.0 { 2.0 - period } else { period }
        }
    }
}

#[inline(always)]
fn scale(value: u8, by: u32) -> u8 {
    divide_by_255(value as u16 * by as u16 + 127) as u8
}

fn premultiply([red, green, blue, alpha]: [u8; 4]) -> [u8; 4] {
    let alpha_u32 = alpha as u32;
    [
        scale(red, alpha_u32),
        scale(green, alpha_u32),
        scale(blue, alpha_u32),
        alpha,
    ]
}

#[inline(always)]
fn blend_premultiplied(pixel: &mut [u8], source: [u8; 4], coverage: u8) {
    let source = match coverage {
        255 => source,
        coverage => source.map(|channel| scale(channel, coverage as u32)),
    };
    let keep = 255 - source[3] as u32;
    let over = |paint: u8, under: u8| paint + divide_by_255(under as u16 * keep as u16 + 127) as u8;
    match pixel.len() {
        1 => pixel[0] = over(grey(source), pixel[0]),
        2 => {
            pixel[0] = over(grey(source), pixel[0]);
            pixel[1] = over(source[3], pixel[1]);
        }
        _ => {
            for k in 0..4 {
                pixel[k] = over(source[k], pixel[k]);
            }
        }
    }
}

#[inline(always)]
fn mix_partial(paint: u8, under: u8, alpha: u32) -> u8 {
    let alpha = alpha as u16;
    divide_by_255(paint as u16 * alpha + under as u16 * (255 - alpha) + 127) as u8
}

#[inline(always)]
fn divide_by_255(value: u16) -> u16 {
    (value + 1 + (value >> 8)) >> 8
}

#[inline(always)]
pub fn grey([red, green, blue, _]: [u8; 4]) -> u8 {
    ((red as u32 * 77 + green as u32 * 150 + blue as u32 * 29) >> 8) as u8
}

#[inline(always)]
fn blend_grey_row(pixels: &mut [u8], coverage: &[u8], paint: u8, opacity: u8) {
    for (pixel, &coverage) in pixels.iter_mut().zip(coverage) {
        let alpha = divide_by_255(opacity as u16 * coverage as u16);
        *pixel = mix_partial(paint, *pixel, alpha as u32);
    }
}

#[inline(always)]
fn blend_grey_alpha_row(pixels: &mut [u8], coverage: &[u8], paint: u8, opacity: u8) {
    for (pixel, &coverage) in pixels.as_chunks_mut::<2>().0.iter_mut().zip(coverage) {
        let alpha = divide_by_255(opacity as u16 * coverage as u16) as u32;
        *pixel = [
            mix_partial(paint, pixel[0], alpha),
            mix_partial(255, pixel[1], alpha),
        ];
    }
}

#[inline(always)]
fn blend_rgba_row(pixels: &mut [u8], coverage: &[u8], color: [u8; 4]) {
    let pixels = pixels.as_chunks_mut::<4>().0;

    if color[3] == 255 {
        for (pixel, &coverage) in pixels.iter_mut().zip(coverage) {
            if coverage == 255 {
                *pixel = color;
            } else if coverage != 0 {
                let alpha = coverage as u32;
                pixel[0] = mix_partial(color[0], pixel[0], alpha);
                pixel[1] = mix_partial(color[1], pixel[1], alpha);
                pixel[2] = mix_partial(color[2], pixel[2], alpha);
                pixel[3] = mix_partial(255, pixel[3], alpha);
            }
        }
    } else {
        let opacity = color[3] as u32;
        for (pixel, &coverage) in pixels.iter_mut().zip(coverage) {
            let alpha = opacity * coverage as u32 / 255;
            if alpha != 0 {
                pixel[0] = mix_partial(color[0], pixel[0], alpha);
                pixel[1] = mix_partial(color[1], pixel[1], alpha);
                pixel[2] = mix_partial(color[2], pixel[2], alpha);
                pixel[3] = mix_partial(255, pixel[3], alpha);
            }
        }
    }
}

#[inline(always)]
fn blend_color_row(pixels: &mut [u8], channels: usize, coverage: &[u8], color: [u8; 4]) {
    match channels {
        1 => blend_grey_row(pixels, coverage, grey(color), color[3]),
        2 => blend_grey_alpha_row(pixels, coverage, grey(color), color[3]),
        _ => blend_rgba_row(pixels, coverage, color),
    }
}

#[inline(always)]
fn draw_image_grey_row(
    row: &mut [u8],
    pixels: &[u8],
    row_offset: usize,
    x0: i32,
    (x, width, scale, image_width): (f32, f32, f32, u32),
) {
    for (dx, pixel) in row.iter_mut().enumerate() {
        let px = x0 + dx as i32;
        let u = (((px as f32 + 0.5) / scale - x) / width * image_width as f32) as u32;
        let at = (row_offset + u.min(image_width - 1) as usize) * 4;
        let color = [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]];
        let alpha = color[3] as u32;
        if alpha == 255 {
            *pixel = grey(color);
        } else if alpha != 0 {
            *pixel = mix_partial(grey(color), *pixel, alpha);
        }
    }
}

#[inline(always)]
fn copy_image_row(
    row: &mut [u8],
    pixels: &[u8],
    row_offset: usize,
    x0: i32,
    (x, width, scale, image_width): (f32, f32, f32, u32),
) {
    for (dx, pixel) in row.iter_mut().enumerate() {
        let px = x0 + dx as i32;
        let u = (((px as f32 + 0.5) / scale - x) / width * image_width as f32) as u32;
        *pixel = pixels[row_offset + u.min(image_width - 1) as usize];
    }
}

#[inline(always)]
fn draw_image_rgba_row(
    row: &mut [[u8; 4]],
    pixels: &[u8],
    row_offset: usize,
    x0: i32,
    (x, width, scale, image_width): (f32, f32, f32, u32),
) {
    for (dx, pixel) in row.iter_mut().enumerate() {
        let px = x0 + dx as i32;
        let u = (((px as f32 + 0.5) / scale - x) / width * image_width as f32) as u32;
        let at = (row_offset + u.min(image_width - 1) as usize) * 4;
        let alpha = pixels[at + 3] as u32;
        if alpha == 255 {
            pixel[0] = pixels[at];
            pixel[1] = pixels[at + 1];
            pixel[2] = pixels[at + 2];
        } else if alpha != 0 {
            pixel[0] = mix_partial(pixels[at], pixel[0], alpha);
            pixel[1] = mix_partial(pixels[at + 1], pixel[1], alpha);
            pixel[2] = mix_partial(pixels[at + 2], pixel[2], alpha);
        }
    }
}

impl Canvas {
    pub fn new(width: u32, height: u32, background: [u8; 4]) -> Canvas {
        Canvas {
            width,
            height,
            channels: 4,
            pixels: background.repeat((width * height) as usize),
            ..Canvas::default()
        }
    }

    pub fn grey(width: u32, height: u32, background: [u8; 4]) -> Canvas {
        Canvas {
            width,
            height,
            channels: 1,
            pixels: vec![grey(background); (width * height) as usize],
            ..Canvas::default()
        }
    }

    pub fn transparent(width: u32, height: u32, channels: u32) -> Canvas {
        Canvas {
            width,
            height,
            channels,
            pixels: vec![0; (width * height * channels) as usize],
            ..Canvas::default()
        }
    }

    pub fn with_pixels(width: u32, height: u32, channels: u32, pixels: Vec<u8>) -> Canvas {
        Canvas {
            width,
            height,
            channels,
            pixels,
            ..Canvas::default()
        }
    }

    pub fn visible(&self) -> (i32, i32, i32, i32) {
        self.clips
            .last()
            .map_or((0, 0, self.width as i32, self.height as i32), |clip| {
                (clip.left, clip.top, clip.right, clip.bottom)
            })
    }

    pub fn mask(&self, path: &[zeno::Command], style: zeno::Style) -> Option<Mask> {
        let (left, top, right, bottom) = self.visible();
        let bounds = zeno::bounds(path, style, None);
        let (x0, y0) = (
            (bounds.min.x.floor() as i32).max(left),
            (bounds.min.y.floor() as i32).max(top),
        );
        let (x1, y1) = (
            (bounds.max.x.ceil() as i32).min(right),
            (bounds.max.y.ceil() as i32).min(bottom),
        );
        if x0 >= x1 || y0 >= y1 {
            return None;
        }

        let (width, height) = ((x1 - x0) as u32, (y1 - y0) as u32);
        let mut coverage = vec![0; (width * height) as usize];
        zeno::Mask::new(path)
            .style(style)
            .offset((-x0 as f32, -y0 as f32))
            .size(width, height)
            .render_into(&mut coverage, None);
        Some(Mask {
            left: x0,
            top: y0,
            width,
            height,
            coverage,
        })
    }

    pub fn push_clip(&mut self, mask: &Mask) {
        let (left, top, right, bottom) = self.visible();
        let (x0, y0) = (mask.left.max(left), mask.top.max(top));
        let (x1, y1) = (
            (mask.left + mask.width as i32).min(right).max(x0),
            (mask.top + mask.height as i32).min(bottom).max(y0),
        );
        let width = (x1 - x0) as usize;
        let mut coverage = Vec::with_capacity(width * (y1 - y0) as usize);
        for y in y0..y1 {
            let start = (y - mask.top) as usize * mask.width as usize + (x0 - mask.left) as usize;
            let row = &mask.coverage[start..][..width];
            match self.clip_row(x0, y, width) {
                Some(clip) => coverage.extend(
                    row.iter()
                        .zip(clip)
                        .map(|(&value, &clip)| scale(value, clip as u32)),
                ),
                None => coverage.extend_from_slice(row),
            }
        }
        self.clips.push(Clip {
            left: x0,
            top: y0,
            right: x1,
            bottom: y1,
            coverage: Some(coverage),
        });
    }

    pub fn push_clip_rect(&mut self, (x0, y0, x1, y1): (i32, i32, i32, i32)) {
        let (left, top, right, bottom) = self.visible();
        let (x0, y0) = (x0.max(left), y0.max(top));
        let (x1, y1) = (x1.min(right).max(x0), y1.min(bottom).max(y0));
        let width = (x1 - x0) as usize;
        let coverage = self
            .clips
            .last()
            .and_then(|clip| clip.coverage.as_ref())
            .map(|_| {
                (y0..y1)
                    .flat_map(|y| self.clip_row(x0, y, width).unwrap_or_default())
                    .copied()
                    .collect()
            });
        self.clips.push(Clip {
            left: x0,
            top: y0,
            right: x1,
            bottom: y1,
            coverage,
        });
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn clip_row(&self, x: i32, y: i32, width: usize) -> Option<&[u8]> {
        let Clip {
            coverage: Some(coverage),
            left,
            top,
            right,
            ..
        } = self.clips.last()?
        else {
            return None;
        };
        let start = ((y - top) * (right - left) + x - left) as usize;
        Some(&coverage[start..][..width])
    }

    pub fn fill(&mut self, mask: &Mask, (x, y): (i32, i32), paint: &Paint) {
        let Some(shader) = Shader::new(paint) else {
            return;
        };
        let (left, top) = (x + mask.left, y + mask.top);
        let (visible_left, visible_top, visible_right, visible_bottom) = self.visible();
        let columns =
            (visible_left - left).max(0)..(visible_right - left).clamp(0, mask.width as i32);
        let rows = (visible_top - top).max(0)..(visible_bottom - top).clamp(0, mask.height as i32);
        if columns.is_empty() || rows.is_empty() {
            return;
        }

        for row in rows {
            let start = row as usize * mask.width as usize;
            let coverage = &mask.coverage[start..][columns.start as usize..columns.end as usize];
            self.fill_row(left + columns.start, top + row, coverage, &shader);
        }
    }

    pub fn fill_rect(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), paint: &Paint) {
        let Some(shader) = Shader::new(paint) else {
            return;
        };
        let (left, top, right, bottom) = self.visible();
        let columns = (x0.floor() as i32).max(left)..(x1.ceil() as i32).min(right);
        let rows = (y0.floor() as i32).max(top)..(y1.ceil() as i32).min(bottom);
        if columns.is_empty() || rows.is_empty() {
            return;
        }

        let span = |start: f32, end: f32, at: i32| {
            let inside = end.min(at as f32 + 1.0) - start.max(at as f32);
            (inside.clamp(0.0, 1.0) * 255.0).round() as u8
        };
        let across: Vec<u8> = columns.clone().map(|x| span(x0, x1, x)).collect();
        let mut partial = Vec::with_capacity(across.len());
        for y in rows {
            match span(y0, y1, y) {
                255 => self.fill_row(columns.start, y, &across, &shader),
                down => {
                    partial.clear();
                    partial.extend(across.iter().map(|&value| scale(value, down as u32)));
                    self.fill_row(columns.start, y, &partial, &shader);
                }
            }
        }
    }

    fn fill_row(&mut self, x: i32, y: i32, coverage: &[u8], shader: &Shader) {
        let Canvas {
            width,
            channels,
            pixels,
            clips,
            row,
            ..
        } = self;
        let coverage = match clips.last() {
            Some(Clip {
                coverage: Some(clip),
                left,
                top,
                right,
                ..
            }) => {
                let start = ((y - top) * (right - left) + x - left) as usize;
                row.clear();
                row.extend(
                    coverage
                        .iter()
                        .zip(&clip[start..])
                        .map(|(&value, &clip)| scale(value, clip as u32)),
                );
                row.as_slice()
            }
            _ => coverage,
        };

        let channels = *channels as usize;
        let start = (y as usize * *width as usize + x as usize) * channels;
        let pixels = &mut pixels[start..][..coverage.len() * channels];
        match shader {
            Shader::Color(color) => blend_color_row(pixels, channels, coverage, *color),
            _ => {
                for (index, (pixel, &coverage)) in
                    pixels.chunks_exact_mut(channels).zip(coverage).enumerate()
                {
                    if coverage != 0 {
                        blend_premultiplied(pixel, shader.at(x + index as i32, y), coverage);
                    }
                }
            }
        }
    }

    pub fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        let x = x.clamp(0, self.width as i32 - 1) as usize;
        let y = y.clamp(0, self.height as i32 - 1) as usize;
        let channels = self.channels as usize;
        let pixel = &self.pixels[(y * self.width as usize + x) * channels..][..channels];
        match channels {
            1 => [pixel[0], pixel[0], pixel[0], 255],
            2 => [pixel[0], pixel[0], pixel[0], pixel[1]],
            _ => [pixel[0], pixel[1], pixel[2], pixel[3]],
        }
    }

    fn bilinear(&self, x: f32, y: f32) -> [u8; 4] {
        let (left, top) = (x.floor(), y.floor());
        let (right_weight, bottom_weight) =
            (((x - left) * 256.0) as u32, ((y - top) * 256.0) as u32);
        let (left, top) = (left as i32, top as i32);
        let is_inside =
            left >= 0 && top >= 0 && left + 1 < self.width as i32 && top + 1 < self.height as i32;
        let corners = match (self.channels, is_inside) {
            (4, true) => {
                let pixels = self.pixels.as_chunks::<4>().0;
                let at = top as usize * self.width as usize + left as usize;
                let below = at + self.width as usize;
                [pixels[at], pixels[at + 1], pixels[below], pixels[below + 1]]
            }
            _ => [
                self.pixel(left, top),
                self.pixel(left + 1, top),
                self.pixel(left, top + 1),
                self.pixel(left + 1, top + 1),
            ],
        };
        let weights = [
            (256 - right_weight) * (256 - bottom_weight),
            right_weight * (256 - bottom_weight),
            (256 - right_weight) * bottom_weight,
            right_weight * bottom_weight,
        ];
        std::array::from_fn(|k| {
            let sum: u32 = corners
                .iter()
                .zip(weights)
                .map(|(corner, weight)| corner[k] as u32 * weight)
                .sum();
            ((sum + 32768) >> 16) as u8
        })
    }

    pub fn clear(&mut self, background: [u8; 4]) {
        match self.channels {
            1 => self.pixels.fill(grey(background)),
            _ => {
                for pixel in self.pixels.as_chunks_mut::<4>().0 {
                    *pixel = background;
                }
            }
        }
    }

    pub fn draw_image(
        &mut self,
        image: &image::DynamicImage,
        &ImageItem {
            x,
            y,
            width,
            height,
            ..
        }: &ImageItem,
        scale: f32,
    ) {
        let x0 = ((x * scale).round() as i32).max(0);
        let x1 = (((x + width) * scale).round() as i32).min(self.width as i32);
        let y0 = ((y * scale).round() as i32).max(0);
        let y1 = (((y + height) * scale).round() as i32).min(self.height as i32);
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let size = (image.width(), image.height());
        let pixels = image.as_bytes();
        let channels = self.channels as usize;
        let row_stride = self.width as usize * channels;
        let row_width = (x1 - x0) as usize;

        for py in y0..y1 {
            let v = (((py as f32 + 0.5) / scale - y) / height * size.1 as f32) as u32;
            let row_offset = (v.min(size.1 - 1) * size.0) as usize;
            let start = py as usize * row_stride + x0 as usize * channels;

            match (channels, image) {
                (1, image::DynamicImage::ImageLuma8(_)) => copy_image_row(
                    &mut self.pixels[start..][..row_width],
                    pixels,
                    row_offset,
                    x0,
                    (x, width, scale, size.0),
                ),
                (1, _) => draw_image_grey_row(
                    &mut self.pixels[start..][..row_width],
                    pixels,
                    row_offset,
                    x0,
                    (x, width, scale, size.0),
                ),
                _ => draw_image_rgba_row(
                    self.pixels[start..][..row_width * 4].as_chunks_mut::<4>().0,
                    pixels,
                    row_offset,
                    x0,
                    (x, width, scale, size.0),
                ),
            }
        }
    }

    pub fn draw_rects(&mut self, list: &DisplayList, scale: f32) {
        for rect in &list.rects {
            if rect.shape != Shape::Rect {
                self.draw_oval(rect, scale);
                continue;
            }

            let corners = (
                (rect.x * scale).round(),
                (rect.y * scale).round(),
                ((rect.x + rect.width) * scale).round(),
                ((rect.y + rect.height) * scale).round(),
            );
            self.fill_rect(corners, &Paint::Color(rect.color));
        }
    }

    fn draw_oval(&mut self, rect: &RectItem, scale: f32) {
        let path = PathBuilder::from_oval(
            Rect::from_xywh(
                rect.x * scale,
                rect.y * scale,
                rect.width * scale,
                rect.height * scale,
            )
            .unwrap(),
        )
        .unwrap();
        let style = if rect.shape == Shape::Circle {
            zeno::Style::Stroke(zeno::Stroke::new(scale))
        } else {
            zeno::Style::Fill(zeno::Fill::NonZero)
        };
        if let Some(mask) = self.mask(&path_commands(&path), style) {
            self.fill(&mask, (0, 0), &Paint::Color(rect.color));
        }
    }

    pub fn draw_glyphs(&mut self, list: &DisplayList, scale: f32, raster: &mut impl GlyphRaster) {
        for glyph in &list.glyphs {
            let (key, x, y) = GlyphKey::for_glyph(glyph, glyph.x, glyph.y, scale, raster);
            self.fill(raster.mask(key), (x, y), &Paint::Color(glyph.color));
        }
    }

    pub fn paint_page(
        list: &DisplayList,
        size: (u32, u32),
        scale: f32,
        background: [u8; 4],
        raster: &mut impl GlyphRaster,
        load_image: &mut dyn FnMut(u32) -> Option<image::DynamicImage>,
    ) -> Canvas {
        let mut canvas = Canvas::new(size.0, size.1, background);
        canvas.draw_list(list, scale, raster, load_image);
        canvas
    }

    pub fn repaint(
        &mut self,
        list: &DisplayList,
        scale: f32,
        background: [u8; 4],
        raster: &mut impl GlyphRaster,
        load_image: &mut dyn FnMut(u32) -> Option<image::DynamicImage>,
    ) {
        self.clear(background);
        self.draw_list(list, scale, raster, load_image);
    }

    fn draw_list(
        &mut self,
        list: &DisplayList,
        scale: f32,
        raster: &mut impl GlyphRaster,
        load_image: &mut dyn FnMut(u32) -> Option<image::DynamicImage>,
    ) {
        self.draw_rects(list, scale);

        for item in &list.images {
            if let Some(image) = load_image(item.image) {
                self.draw_image(&image, item, scale);
            }
        }

        self.draw_glyphs(list, scale, raster);
    }

    pub fn save_png(self, path: &Path) {
        image::save_buffer(
            path,
            &self.pixels,
            self.width,
            self.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::Role;

    struct DummyRaster {
        placement: Placement,
        empty: Mask,
    }

    impl DummyRaster {
        fn new(placement: Placement) -> Self {
            Self {
                placement,
                empty: Mask::default(),
            }
        }
    }

    impl GlyphRaster for DummyRaster {
        fn sync(&mut self, _fonts: &Fonts) {}

        fn mask(&mut self, _key: GlyphKey) -> &Mask {
            &self.empty
        }

        fn placement(&self) -> Placement {
            self.placement
        }
    }

    fn sample_glyph(x: f32, y: f32, vertical: bool, sideways: bool) -> GlyphItem {
        GlyphItem {
            face: 0,
            id: 1,
            size: 32.0,
            x,
            y,
            line_top: 0.0,
            x_scale: 1.0,
            sideways,
            vertical,
            color: [0, 0, 0, 255],
            text: 0..1,
            role: Role::Base,
        }
    }

    #[test]
    fn pixel_aligned_rounds_all_orientations_and_scales() {
        let mut raster = DummyRaster::new(Placement::PixelAligned);
        for (vertical, sideways) in [(true, false), (false, false), (true, true)] {
            for (x, y, scale) in [
                (10.3_f32, 20.7_f32, 1.0_f32),
                (10.3, 20.7, 1.5),
                (-3.4, -7.6, 2.0),
            ] {
                let glyph = sample_glyph(x, y, vertical, sideways);
                let (key, px, py) = GlyphKey::for_glyph(&glyph, x, y, scale, &mut raster);
                assert_eq!(key.subpixel_x, 0);
                assert_eq!(key.subpixel_y, 0);
                assert_eq!(px, (x * scale).round() as i32);
                assert_eq!(py, (y * scale).round() as i32);
                assert!((px as f32 - x * scale).abs() <= 0.5);
                assert!((py as f32 - y * scale).abs() <= 0.5);
            }
        }
    }

    #[test]
    fn pixel_aligned_preserves_integer_and_fractional_grids() {
        let mut raster = DummyRaster::new(Placement::PixelAligned);

        let positions: Vec<i32> = (0..5)
            .map(|i| {
                let y = 47.72 + i as f32 * 44.0;
                let glyph = sample_glyph(1014.5, y, true, false);
                let (key, _, py) = GlyphKey::for_glyph(&glyph, glyph.x, glyph.y, 1.0, &mut raster);
                assert_eq!((key.subpixel_x, key.subpixel_y), (0, 0));
                py
            })
            .collect();
        for pair in positions.windows(2) {
            assert_eq!(pair[1] - pair[0], 44);
        }

        let fractional: Vec<i32> = (0..5)
            .map(|i| {
                let y = i as f32 * 32.4;
                let glyph = sample_glyph(100.0, y, true, false);
                let (key, _, py) = GlyphKey::for_glyph(&glyph, glyph.x, glyph.y, 1.0, &mut raster);
                assert_eq!((key.subpixel_x, key.subpixel_y), (0, 0));
                assert!((py as f32 - y).abs() <= 0.5);
                py
            })
            .collect();
        assert_eq!(fractional, vec![0, 32, 65, 97, 130]);
    }
}
