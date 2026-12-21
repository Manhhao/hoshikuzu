use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};

use kurbo::{Affine, BezPath, PathEl, Shape};
use rustc_hash::FxHashMap;
use skrifa::GlyphId;
use skrifa::font::glyph::bitmap::{Origin as BitmapOrigin, Pixels};

use usvg::fontdb;

use crate::display;
use crate::font::{FaceId, Fonts};
use crate::geom::Rect;
use crate::paint::{
    Canvas, Extend, GlyphKey, GlyphRaster, Gradient, GradientShape, ImagePaint, Mask,
    OutlineRaster, Paint, grey,
};
use crate::platform::{self, FONT_DIRECTORIES};

use super::commands::{
    Bullet, Command, Files, Fill, GradientFill, Layer, LayerFilter, Radii, RoundedRect, Segment,
    bounds, group_end, rounded_path,
};
#[cfg(feature = "tools")]
use super::commands::{needs_picture, split_clip};
#[cfg(feature = "tools")]
use super::layout::PopupLayout;
use super::svg::render_usvg;
#[cfg(feature = "tools")]
use super::{Popup, PopupDocument};

#[cfg(feature = "tools")]
pub struct RenderOptions {
    pub width: f32,
    pub left: f32,
    pub document_tops: Option<Vec<f32>>,
    pub scale: f32,
    pub media: MediaFolders,
    pub system_raster: bool,
    pub draws_pictures: bool,
}

pub struct MediaFolders(FxHashMap<String, Vec<PathBuf>>);

impl Files for MediaFolders {
    fn read(&self, dictionary: &str, path: &str) -> Option<Vec<u8>> {
        std::fs::read(
            self.0
                .get(dictionary)?
                .iter()
                .map(|folder| folder.join(path))
                .find(|file| file.is_file())?,
        )
        .ok()
    }
}

pub fn media(dictionaries: &std::path::Path) -> MediaFolders {
    let mut media: FxHashMap<String, Vec<PathBuf>> = FxHashMap::default();
    for folder in std::fs::read_dir(dictionaries)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
    {
        let index = std::fs::read_to_string(folder.join("index.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
        if let Some(title) = index.as_ref().and_then(|index| index["title"].as_str()) {
            media.entry(title.to_string()).or_default().push(folder);
        }
    }

    MediaFolders(media)
}

pub(super) const NON_ZERO: zeno::Style = zeno::Style::Fill(zeno::Fill::NonZero);

pub(super) fn zeno_path(path: &BezPath) -> Vec<zeno::Command> {
    let point = |p: kurbo::Point| zeno::Point::new(p.x as f32, p.y as f32);
    path.elements()
        .iter()
        .map(|&element| match element {
            PathEl::MoveTo(p) => zeno::Command::MoveTo(point(p)),
            PathEl::LineTo(p) => zeno::Command::LineTo(point(p)),
            PathEl::QuadTo(a, p) => zeno::Command::QuadTo(point(a), point(p)),
            PathEl::CurveTo(a, b, p) => zeno::Command::CurveTo(point(a), point(b), point(p)),
            PathEl::ClosePath => zeno::Command::Close,
        })
        .collect()
}

fn zeno_transform(affine: Affine) -> zeno::Transform {
    let [xx, xy, yx, yy, x, y] = affine.as_coeffs().map(|value| value as f32);
    zeno::Transform::new(xx, xy, yx, yy, x, y)
}

pub(super) fn premultiplied(image: image::RgbaImage) -> Canvas {
    let (width, height) = image.dimensions();
    let mut pixels = image.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        for channel in &mut pixel[..3] {
            *channel = ((*channel as u32 * alpha + 127) / 255) as u8;
        }
    }

    Canvas::with_pixels(width, height, 4, pixels)
}

fn build_path(path: &[Segment]) -> BezPath {
    let mut built = BezPath::new();
    for &segment in path {
        match segment {
            Segment::Move(x, y) => built.move_to((x as f64, y as f64)),
            Segment::Line(x, y) => built.line_to((x as f64, y as f64)),
            Segment::Quad(ax, ay, x, y) => {
                built.quad_to((ax as f64, ay as f64), (x as f64, y as f64))
            }
            Segment::Cubic(ax, ay, bx, by, x, y) => built.curve_to(
                (ax as f64, ay as f64),
                (bx as f64, by as f64),
                (x as f64, y as f64),
            ),
            Segment::Close => built.close_path(),
        }
    }

    built
}

fn shape_path(path: &tiny_skia_path::Path) -> BezPath {
    let mut built = BezPath::new();
    let point = |p: tiny_skia_path::Point| (p.x as f64, p.y as f64);
    for segment in path.segments() {
        match segment {
            tiny_skia_path::PathSegment::MoveTo(p) => built.move_to(point(p)),
            tiny_skia_path::PathSegment::LineTo(p) => built.line_to(point(p)),
            tiny_skia_path::PathSegment::QuadTo(a, p) => built.quad_to(point(a), point(p)),
            tiny_skia_path::PathSegment::CubicTo(a, b, p) => {
                built.curve_to(point(a), point(b), point(p))
            }
            tiny_skia_path::PathSegment::Close => built.close_path(),
        }
    }

    built
}

fn rect_path(rect: Rect) -> BezPath {
    kurbo::Rect::new(
        rect.x as f64,
        rect.y as f64,
        (rect.x + rect.width) as f64,
        (rect.y + rect.height) as f64,
    )
    .to_path(0.1)
}

fn matrix_transform(matrix: [f32; 6]) -> Affine {
    Affine::new(matrix.map(f64::from))
}

pub struct Picture<P = Vec<u8>> {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub pixels: P,
}

type ColorGlyph = (Arc<Canvas>, f32, f32, f32);

enum MaskSource {
    Svg(Box<usvg::Tree>),
    Image(image::RgbaImage),
}

fn coverage(path: &BezPath, width: u16, height: u16) -> Vec<u8> {
    let mut coverage = vec![0; width as usize * height as usize];
    zeno::Mask::new(&zeno_path(path))
        .size(width as u32, height as u32)
        .render_into(&mut coverage, None);
    coverage
}

type ImageKey = (String, String, u32, u32);
type CachedImage = Option<(ImageKey, Arc<Canvas>)>;
type MaskSources = FxHashMap<Arc<[u8]>, Option<Rc<MaskSource>>>;

pub struct PopupRenderer {
    image: CachedImage,
    masks: MaskSources,
    raster: Box<dyn GlyphRaster>,
}

impl Default for PopupRenderer {
    fn default() -> PopupRenderer {
        PopupRenderer {
            image: None,
            masks: MaskSources::default(),
            raster: raster(false),
        }
    }
}

impl PopupRenderer {
    pub fn paint(
        &mut self,
        fonts: &Fonts,
        files: &dyn Files,
        scale: f32,
        commands: &[Command],
        canvas: &mut Canvas,
    ) {
        let mut painter = Painter::new(fonts, files, scale, Some(self.raster.as_mut()));
        painter.cached_image = Some(&mut self.image);
        painter.mask_sources = std::mem::take(&mut self.masks);
        painter.canvases.push(std::mem::take(canvas));
        painter.draw(commands, true);
        *canvas = painter.canvases.pop().unwrap();
        if painter.mask_sources.len() <= 8 {
            painter
                .mask_sources
                .retain(|data, mask| match mask.as_deref() {
                    Some(MaskSource::Svg(_)) => data.len() <= 16 * 1024,
                    Some(MaskSource::Image(image)) => image.as_raw().capacity() <= 64 * 1024,
                    None => false,
                });
            self.masks = painter.mask_sources;
        }
    }
}

fn picture_size((x0, y0): (f32, f32), (x1, y1): (f32, f32)) -> Option<(u16, u16)> {
    let width = u16::try_from((x1 - x0) as u32).ok()?;
    let height = u16::try_from((y1 - y0) as u32).ok()?;
    (width != 0 && height != 0).then_some((width, height))
}

pub struct Painter<'a> {
    canvases: Vec<Canvas>,
    scale: f32,
    origin: (f32, f32),
    raster: Option<&'a mut dyn GlyphRaster>,
    outline: OutlineRaster,
    files: &'a dyn Files,
    images: FxHashMap<ImageKey, Option<Arc<Canvas>>>,
    cached_image: Option<&'a mut CachedImage>,
    fonts: &'a Fonts,
    color_glyphs: FxHashMap<(FaceId, u32, u32), Option<ColorGlyph>>,
    mask_sources: MaskSources,
}

pub fn raster(system_raster: bool) -> Box<dyn GlyphRaster> {
    system_raster
        .then(platform::system_raster)
        .flatten()
        .unwrap_or_else(|| Box::new(OutlineRaster::default()))
}

impl<'a> Painter<'a> {
    pub fn new(
        fonts: &'a Fonts,
        files: &'a dyn Files,
        scale: f32,
        raster: Option<&'a mut dyn GlyphRaster>,
    ) -> Painter<'a> {
        Painter {
            canvases: Vec::new(),
            scale,
            origin: (0.0, 0.0),
            raster,
            outline: OutlineRaster::default(),
            files,
            images: FxHashMap::default(),
            cached_image: None,
            fonts,
            color_glyphs: FxHashMap::default(),
            mask_sources: FxHashMap::default(),
        }
    }

    pub fn picture(&mut self, commands: &[Command]) -> Option<Picture> {
        let everywhere = (f32::INFINITY, f32::INFINITY);
        self.picture_within(commands, (-everywhere.0, -everywhere.1), everywhere)
    }

    pub fn picture_within(
        &mut self,
        commands: &[Command],
        start: (f32, f32),
        end: (f32, f32),
    ) -> Option<Picture> {
        let (start, end) = self.picture_bounds(commands, start, end)?;
        self.render_picture(commands, start, end)
    }

    fn picture_bounds(
        &self,
        commands: &[Command],
        (left, top): (f32, f32),
        (right, bottom): (f32, f32),
    ) -> Option<((f32, f32), (f32, f32))> {
        let bounds = bounds(commands)?;
        let scale = self.scale;
        let start = (
            ((bounds.x * scale).floor() - 1.0).max(left.floor()),
            ((bounds.y * scale).floor() - 1.0).max(top.floor()),
        );
        let end = (
            (((bounds.x + bounds.width) * scale).ceil() + 1.0).min(right.ceil()),
            (((bounds.y + bounds.height) * scale).ceil() + 1.0).min(bottom.ceil()),
        );
        if start.0 >= end.0 || start.1 >= end.1 {
            return None;
        }

        Some((start, end))
    }

    pub fn shadow_pieces(&mut self, command: &Command) -> Vec<(Picture, u32, u32)> {
        let Command::Shadow {
            rect,
            radii,
            clip,
            clip_radii,
            blur,
            color,
            inset,
        } = *command
        else {
            return Vec::new();
        };

        if inset && (rect.width <= 0.0 || rect.height <= 0.0) {
            return self
                .picture(std::slice::from_ref(command))
                .map(|picture| (picture.width, picture.height, picture))
                .map(|(width, height, picture)| (picture, width, height))
                .into_iter()
                .collect();
        }

        let (
            ShadowGrid {
                x0,
                y0,
                width,
                height,
                middle_column,
                extra_columns,
                middle_row,
                extra_rows,
            },
            coverage,
        ) = self.shadow_coverage(
            RoundedRect { rect, radii },
            RoundedRect {
                rect: clip,
                radii: clip_radii,
            },
            blur,
            inset,
            (0.0, 0.0),
        );
        let (coverage_width, coverage_height) = (width - extra_columns, height - extra_rows);
        let thirds = |lo: i32, extra: i32, whole: i32| {
            if extra == 0 {
                vec![(0, whole, 0, whole)]
            } else {
                vec![
                    (0, lo, 0, lo),
                    (lo, 1, lo, extra + 1),
                    (lo + 1, whole - lo - 1, lo + extra + 1, whole - lo - 1),
                ]
            }
        };
        let mut pieces = Vec::new();

        for (source_y, piece_height, y, shown_height) in
            thirds(middle_row, extra_rows, coverage_height)
                .into_iter()
                .filter(|r| r.1 > 0)
        {
            for (source_x, piece_width, x, shown_width) in
                thirds(middle_column, extra_columns, coverage_width)
                    .into_iter()
                    .filter(|c| c.1 > 0)
            {
                let mut pixels = vec![0; (piece_width * piece_height * 4) as usize];

                for (row, column) in (0..piece_height)
                    .flat_map(|row| (0..piece_width).map(move |column| (row, column)))
                {
                    blend(
                        &mut pixels,
                        ((row * piece_width + column) * 4) as usize,
                        color,
                        coverage[((source_y + row) * coverage_width + source_x + column) as usize],
                    );
                }

                if pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0) {
                    pieces.push((
                        Picture {
                            x: x0 + x,
                            y: y0 + y,
                            width: piece_width as u32,
                            height: piece_height as u32,
                            pixels,
                        },
                        shown_width as u32,
                        shown_height as u32,
                    ));
                }
            }
        }

        pieces
    }

    pub fn corner_picture(&mut self, clip: &[Command], corner: Rect) -> Option<Picture> {
        let scale = self.scale;
        let start = (
            (corner.x * scale).round() - 1.0,
            (corner.y * scale).round() - 1.0,
        );
        let end = (
            ((corner.x + corner.width) * scale).round() + 1.0,
            ((corner.y + corner.height) * scale).round() + 1.0,
        );
        let padded = self.render_picture(clip, start, end)?;
        let (width, height) = (padded.width - 2, padded.height - 2);
        let pixels = (1..=height)
            .flat_map(|y| {
                padded.pixels[((y * padded.width + 1) * 4) as usize..][..(width * 4) as usize]
                    .to_vec()
            })
            .collect();

        Some(Picture {
            x: padded.x + 1,
            y: padded.y + 1,
            width,
            height,
            pixels,
        })
    }

    fn render_picture(
        &mut self,
        commands: &[Command],
        (x0, y0): (f32, f32),
        (x1, y1): (f32, f32),
    ) -> Option<Picture> {
        let (width, height) = picture_size((x0, y0), (x1, y1))?;
        let canvas = Canvas::transparent(width as u32, height as u32, 4);
        let pixels = self.draw_canvas(commands, (x0, y0), canvas).pixels;
        Some(Picture {
            x: x0 as i32,
            y: y0 as i32,
            width: width as u32,
            height: height as u32,
            pixels,
        })
    }

    fn draw_canvas(&mut self, commands: &[Command], origin: (f32, f32), canvas: Canvas) -> Canvas {
        self.canvases.push(canvas);
        let previous = std::mem::replace(&mut self.origin, origin);
        self.draw(commands, true);
        self.origin = previous;
        self.canvases.pop().unwrap()
    }

    fn canvas(&mut self) -> &mut Canvas {
        self.canvases.last_mut().unwrap()
    }

    fn canvas_size(&self) -> (u16, u16) {
        let canvas = self.canvases.last().unwrap();
        (canvas.width as u16, canvas.height as u16)
    }

    fn raster(&mut self) -> &mut dyn GlyphRaster {
        match self.raster.as_deref_mut() {
            Some(raster) => raster,
            None => &mut self.outline,
        }
    }

    fn device_transform(&self) -> Affine {
        Affine::translate((-self.origin.0 as f64, -self.origin.1 as f64))
            * Affine::scale(self.scale as f64)
    }

    fn device_rect(&self, rect: Rect) -> (f32, f32, f32, f32) {
        let (scale, (x, y)) = (self.scale, self.origin);
        (
            rect.x * scale - x,
            rect.y * scale - y,
            (rect.x + rect.width) * scale - x,
            (rect.y + rect.height) * scale - y,
        )
    }

    fn misses(&self, rect: Rect) -> bool {
        let (left, top, right, bottom) = self.canvases.last().unwrap().visible();
        let (x0, y0, x1, y1) = self.device_rect(rect);
        x1 < left as f32 - 1.0
            || y1 < top as f32 - 1.0
            || x0 > right as f32 + 1.0
            || y0 > bottom as f32 + 1.0
    }

    fn device_mask(&mut self, path: &BezPath, style: zeno::Style) -> Option<Mask> {
        let commands = zeno_path(&(self.device_transform() * path));
        self.canvas().mask(&commands, style)
    }

    fn fill_path(&mut self, path: &BezPath, style: zeno::Style, paint: &Paint) {
        if let Some(mask) = self.device_mask(path, style) {
            self.canvas().fill(&mask, (0, 0), paint);
        }
    }

    fn push_clip_path(&mut self, path: &BezPath) {
        let mask = self.device_mask(path, NON_ZERO).unwrap_or_default();
        self.canvas().push_clip(&mask);
    }

    fn gradient(&self, fill: &GradientFill) -> Gradient {
        Gradient {
            shape: match fill.radial {
                true => GradientShape::Radial {
                    focus: (0.0, 0.0),
                    center: (0.0, 0.0),
                    radius: 1.0,
                },
                false => GradientShape::Linear {
                    start: (0.0, 0.0),
                    end: (1.0, 0.0),
                },
            },
            stops: fill.stops.clone(),
            extend: match fill.repeats {
                true => Extend::Repeat,
                false => Extend::Pad,
            },
            transform: zeno_transform(self.device_transform() * matrix_transform(fill.matrix)),
        }
    }

    fn fill_box(&mut self, rect: Rect, radii: Radii, fill: &Fill) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let gradient;
        let paint = match fill {
            Fill::Color(color) => Paint::Color(*color),
            Fill::Gradient(fill) => {
                gradient = self.gradient(fill);
                Paint::Gradient(&gradient)
            }
        };

        if radii == [(0.0, 0.0); 4] {
            let corners = self.device_rect(rect);
            self.canvas().fill_rect(corners, &paint);
        } else {
            let shape = shape_path(&rounded_path(rect, radii).unwrap());
            self.fill_path(&shape, NON_ZERO, &paint);
        }
    }

    fn shadow_coverage(
        &self,
        shadow: RoundedRect,
        clip: RoundedRect,
        blur: f32,
        inset: bool,
        origin: (f32, f32),
    ) -> (ShadowGrid, Rc<[u8]>) {
        let scale = self.scale;
        let shadow_grid = shadow_grid(shadow, clip, blur, inset, scale, origin);
        let ShadowGrid {
            x0,
            y0,
            width,
            height,
            extra_columns,
            extra_rows,
            ..
        } = shadow_grid;
        let local = |r: Rect| Rect {
            x: r.x * scale - origin.0 - x0 as f32,
            y: r.y * scale - origin.1 - y0 as f32,
            width: r.width * scale,
            height: r.height * scale,
        };
        let (shadow_rect, shadow_radii, clip_rect, clip_radii) = (
            local(shadow.rect),
            shadow.radii.map(|(x, y)| (x * scale, y * scale)),
            local(clip.rect),
            clip.radii.map(|(x, y)| (x * scale, y * scale)),
        );
        let radii_floats = [shadow_radii, clip_radii]
            .into_iter()
            .flatten()
            .flat_map(|(x, y)| [x, y]);
        let floats = [shadow_rect, clip_rect]
            .into_iter()
            .flat_map(|r| [r.x, r.y, r.width, r.height])
            .chain(radii_floats)
            .chain([blur * scale]);
        let key: Vec<u32> = floats
            .map(f32::to_bits)
            .chain([width, height, extra_columns, extra_rows].map(|value| value as u32))
            .chain([inset as u32])
            .collect();
        if let Some(coverage) =
            COVERAGE_CACHE.with_borrow(|(coverages, _)| coverages.get(&key).cloned())
        {
            return (shadow_grid, coverage);
        }
        let (coverage_width, coverage_height) = (width - extra_columns, height - extra_rows);
        let mask = |rect: Rect, radii: Radii| {
            let path = rounded_path(
                Rect {
                    width: rect.width - extra_columns as f32,
                    height: rect.height - extra_rows as f32,
                    ..rect
                },
                radii,
            );
            match path {
                Some(path) => coverage(
                    &shape_path(&path),
                    coverage_width as u16,
                    coverage_height as u16,
                ),
                None => vec![0; (coverage_width * coverage_height) as usize],
            }
        };
        let mut field: Vec<f32> = mask(shadow_rect, shadow_radii)
            .iter()
            .map(|&value| {
                if inset {
                    1.0 - value as f32 / 255.0
                } else {
                    value as f32 / 255.0
                }
            })
            .collect();
        if blur > 0.0 {
            box_blur(
                &mut field,
                coverage_width as usize,
                coverage_height as usize,
                lobes(blur * scale),
            );
        }
        let clip_coverage = |clip_value: u8| {
            if inset {
                clip_value as f32 / 255.0
            } else {
                1.0 - clip_value as f32 / 255.0
            }
        };
        let coverage: Rc<[u8]> = field
            .iter()
            .zip(mask(clip_rect, clip_radii))
            .map(|(field_value, clip_value)| {
                (field_value * clip_coverage(clip_value) * 255.0).round() as u8
            })
            .collect();
        COVERAGE_CACHE.with_borrow_mut(|(coverages, bytes)| {
            if *bytes + coverage.len() > COVERAGE_LIMIT {
                coverages.clear();
                *bytes = 0;
            }
            *bytes += coverage.len();
            coverages.insert(key, coverage.clone());
        });
        (shadow_grid, coverage)
    }

    fn draw_shadow(
        &mut self,
        shadow: RoundedRect,
        clip: RoundedRect,
        blur: f32,
        paint: [u8; 4],
        inset: bool,
    ) {
        if inset && (shadow.rect.width <= 0.0 || shadow.rect.height <= 0.0) {
            return self.fill_box(clip.rect, clip.radii, &Fill::Color(paint));
        }
        let (grid, coverage) = self.shadow_coverage(shadow, clip, blur, inset, self.origin);
        let (left, top, right, bottom) = self.canvas().visible();
        let (x0, x1) = (grid.x0.max(left), (grid.x0 + grid.width).min(right));
        let (y0, y1) = (grid.y0.max(top), (grid.y0 + grid.height).min(bottom));
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let coverage_width = (grid.width - grid.extra_columns) as usize;
        let columns: Vec<usize> = (x0..x1)
            .map(|x| coverage_index(x - grid.x0, grid.middle_column, grid.extra_columns) as usize)
            .collect();
        let mut values = Vec::with_capacity(columns.len());
        let mut masks = Vec::new();
        let mut filled_row = None;
        for y in y0..y1 {
            let row = coverage_index(y - grid.y0, grid.middle_row, grid.extra_rows) as usize;
            if filled_row != Some(row) {
                let start = row * coverage_width;
                values.clear();
                values.extend(columns.iter().map(|column| coverage[start + column]));
                masks = covered_runs(&values, x0);
                filled_row = Some(row);
            }
            for mask in &mut masks {
                mask.top = y;
                self.canvas().fill(mask, (0, 0), &Paint::Color(paint));
            }
        }
    }

    fn draw_path(
        &mut self,
        path: &[Segment],
        even_odd: bool,
        anti_alias: bool,
        paint: [u8; 4],
        clip: Option<&[Segment]>,
    ) {
        if let Some(clip) = clip {
            self.push_clip_path(&build_path(clip));
        }

        let path = match even_odd {
            true => nested_contours(&build_path(path)),
            false => build_path(path),
        };
        if let Some(mut mask) = self.device_mask(&path, NON_ZERO) {
            if !anti_alias {
                for value in &mut mask.coverage {
                    *value = if *value >= 127 { 255 } else { 0 };
                }
            }
            self.canvas().fill(&mask, (0, 0), &Paint::Color(paint));
        }

        if clip.is_some() {
            self.canvas().pop_clip();
        }
    }

    fn draw_glyphs(&mut self, list: &display::DisplayList, culls: bool) {
        let scale = self.scale;

        for rect in &list.rects {
            let (x0, y0) = ((rect.x * scale).round(), (rect.y * scale).round());
            let (x1, y1) = (
                ((rect.x + rect.width) * scale).round(),
                ((rect.y + rect.height) * scale).round(),
            );

            if x1 > x0 && y1 > y0 {
                let (x, y) = self.origin;
                let corners = (x0 - x, y0 - y, x1 - x, y1 - y);
                self.canvas().fill_rect(corners, &Paint::Color(rect.color));
            } else {
                let path = rect_path(Rect {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                });
                self.fill_path(&path, NON_ZERO, &Paint::Color(rect.color));
            }
        }

        for glyph in &list.glyphs {
            let reach = glyph.size * 1.5;
            let ink = Rect {
                x: glyph.x - reach,
                y: glyph.y - reach,
                width: reach * 2.0,
                height: reach * 2.0,
            };
            if culls && self.misses(ink) {
                continue;
            }

            let px = glyph.size * scale;
            if let Some((image, left, top, ratio)) =
                self.color_glyph(glyph.face, glyph.id, px).cloned()
            {
                let (x, y) = (
                    glyph.x * scale + left - self.origin.0,
                    glyph.y * scale + top - self.origin.1,
                );
                let corners = (
                    x,
                    y,
                    x + image.width as f32 * ratio,
                    y + image.height as f32 * ratio,
                );
                let paint = Paint::Image(ImagePaint {
                    image: &image,
                    transform: zeno::Transform::scale(ratio, ratio).then_translate(x, y),
                    smooth: true,
                    opacity: 1.0,
                    tint: None,
                });
                self.canvas().fill_rect(corners, &paint);
            } else {
                self.draw_glyph(glyph);
            }
        }
    }

    fn draw_glyph(&mut self, glyph: &display::GlyphItem) {
        let raster: &mut dyn GlyphRaster = match self.raster.as_deref_mut() {
            Some(raster) => raster,
            None => &mut self.outline,
        };
        let (key, x, y) = GlyphKey::for_glyph(glyph, glyph.x, glyph.y, self.scale, raster);
        let at = (x - self.origin.0 as i32, y - self.origin.1 as i32);
        let canvas = self.canvases.last_mut().unwrap();
        canvas.fill(raster.mask(key), at, &Paint::Color(glyph.color));
    }

    fn color_glyph(&mut self, face: FaceId, id: u32, px: f32) -> Option<&ColorGlyph> {
        let fonts = self.fonts;
        self.color_glyphs
            .entry((face, id, (px * 64.0).round() as u32))
            .or_insert_with(|| {
                let face = &fonts.faces[face as usize];
                let bitmap = face
                    .font
                    .bitmap_strikes()
                    .select_bitmap(GlyphId::new(id), Some(px))?;
                let image = match bitmap.pixels() {
                    Pixels::Png(data) => premultiplied(
                        image::load_from_memory_with_format(data, image::ImageFormat::Png)
                            .ok()?
                            .to_rgba8(),
                    ),
                    Pixels::Bgra(bgra) => {
                        let rgba = bgra
                            .data()
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
                            .collect();
                        Canvas::with_pixels(bgra.width(), bgra.height(), 4, rgba)
                    }
                    Pixels::Mask(_) => return None,
                };
                let (ratio, unit) = (px / bitmap.ppem() as f32, px / face.upem);
                let above = match bitmap.origin() {
                    BitmapOrigin::TopLeft => bitmap.inner_y_bearing(),
                    BitmapOrigin::BottomLeft => bitmap.inner_y_bearing() + bitmap.height() as i32,
                };
                let left =
                    bitmap.x_bearing() as f32 * unit + bitmap.inner_x_bearing() as f32 * ratio;
                let top = -(bitmap.y_bearing() as f32 * unit + above as f32 * ratio);

                Some((Arc::new(image), left, top, ratio))
            })
            .as_ref()
    }

    fn draw_bullet(&mut self, kind: Bullet, rect: Rect, paint: [u8; 4]) {
        let bounds = kurbo::Rect::new(
            rect.x as f64,
            rect.y as f64,
            (rect.x + rect.width) as f64,
            (rect.y + rect.height) as f64,
        );
        let shape = match kind {
            Bullet::Square => bounds.to_path(0.1),
            _ => kurbo::Ellipse::from_rect(bounds).to_path(0.1),
        };

        let style = match kind {
            Bullet::Circle => zeno::Style::Stroke(zeno::Stroke::new(self.scale)),
            _ => NON_ZERO,
        };
        self.fill_path(&shape, style, &Paint::Color(paint));
    }

    fn draw_image(
        &mut self,
        dictionary: &str,
        path: &str,
        rect: Rect,
        clip: Option<Rect>,
        pixelated: bool,
        tint: Option<[u8; 4]>,
    ) {
        let (width, height) = (
            (rect.width * self.scale).round() as u32,
            (rect.height * self.scale).round() as u32,
        );
        if width == 0 || height == 0 {
            return;
        }
        let (files, fonts) = (self.files, self.fonts);
        let key = (dictionary.to_string(), path.to_string(), width, height);
        let Some(pixels) = self
            .images
            .entry(key)
            .or_insert_with_key(|key| {
                if let Some((cached, pixels)) =
                    self.cached_image.as_deref().and_then(Option::as_ref)
                    && cached == key
                {
                    return Some(pixels.clone());
                }
                let pixels = Arc::new(decode_image(
                    path,
                    &files.read(dictionary, path)?,
                    width,
                    height,
                    fonts,
                )?);
                if let Some(slot) = self.cached_image.as_deref_mut()
                    && pixels.pixels.capacity() + dictionary.len() + path.len() <= 1536 * 1024
                {
                    *slot = Some((key.clone(), pixels.clone()));
                }
                Some(pixels)
            })
            .clone()
        else {
            return;
        };

        let (sx, sy) = (
            rect.width / pixels.width as f32,
            rect.height / pixels.height as f32,
        );
        let transform = self.device_transform()
            * Affine::translate((rect.x as f64, rect.y as f64))
            * Affine::scale_non_uniform(sx as f64, sy as f64);
        if let Some(clip) = clip {
            self.push_clip_path(&rect_path(clip));
        }

        let paint = Paint::Image(ImagePaint {
            image: &pixels,
            transform: zeno_transform(transform),
            smooth: !pixelated,
            opacity: 1.0,
            tint,
        });
        let corners = self.device_rect(rect);
        self.canvas().fill_rect(corners, &paint);

        if clip.is_some() {
            self.canvas().pop_clip();
        }
    }

    fn mask_source(&mut self, data: &Arc<[u8]>) -> Option<Rc<MaskSource>> {
        self.mask_sources
            .entry(Arc::clone(data))
            .or_insert_with(|| {
                let svg = usvg::Tree::from_data(data, &svg_options_without_files());
                match svg {
                    Ok(tree) => Some(Rc::new(MaskSource::Svg(Box::new(tree)))),
                    Err(_) => image::load_from_memory(data)
                        .ok()
                        .map(|image| Rc::new(MaskSource::Image(image.to_rgba8()))),
                }
            })
            .clone()
    }

    fn svg_mask_alpha(
        &self,
        tree: &usvg::Tree,
        rect: Rect,
        origin: (f32, f32),
        (width, height): (u16, u16),
    ) -> Option<Vec<u8>> {
        let size = tree.size();
        let s = (rect.width / size.width()).min(rect.height / size.height());
        let (x, y) = (
            rect.x + (rect.width - size.width() * s) / 2.0,
            rect.y + (rect.height - size.height() * s) / 2.0,
        );
        let (dx, dy) = (x * self.scale - origin.0, y * self.scale - origin.1);
        let transform =
            zeno::Transform::scale(s * self.scale, s * self.scale).then_translate(dx, dy);
        let canvas = render_usvg(tree, transform, width as u32, height as u32);

        Some(
            canvas
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| pixel[3])
                .collect(),
        )
    }

    fn image_mask_alpha(
        &self,
        image: &image::RgbaImage,
        rect: Rect,
        origin: (f32, f32),
        (width, height): (u16, u16),
    ) -> Option<Vec<u8>> {
        let (image_width, image_height) = (image.width() as f32, image.height() as f32);
        let s = (rect.width / image_width).min(rect.height / image_height);
        let (x, y) = (
            rect.x + (rect.width - image_width * s) / 2.0,
            rect.y + (rect.height - image_height * s) / 2.0,
        );
        let fitted = image::imageops::resize(
            image,
            (image_width * s * self.scale).round() as u32,
            (image_height * s * self.scale).round() as u32,
            image::imageops::FilterType::CatmullRom,
        );

        let (left, top) = (
            (x * self.scale - origin.0).round() as i64,
            (y * self.scale - origin.1).round() as i64,
        );
        let mut alpha = vec![0; width as usize * height as usize];
        for (column, row, pixel) in fitted.enumerate_pixels() {
            let (x, y) = (left + column as i64, top + row as i64);
            if (0..width as i64).contains(&x) && (0..height as i64).contains(&y) {
                alpha[y as usize * width as usize + x as usize] = pixel[3];
            }
        }

        Some(alpha)
    }

    fn draw_clipped(&mut self, rect: Rect, radii: Radii, inside: &[Command], culls: bool) {
        if culls && self.misses(rect) {
            return;
        }
        let Some(shape) = rounded_path(rect, radii) else {
            return self.draw(inside, culls);
        };

        self.push_clip_path(&shape_path(&shape));
        self.draw(inside, culls);
        self.canvas().pop_clip();
    }

    fn mask_alpha(
        &mut self,
        data: &Arc<[u8]>,
        rect: Rect,
        origin: (f32, f32),
        size: (u16, u16),
    ) -> Option<Vec<u8>> {
        let source = self.mask_source(data)?;
        match &*source {
            MaskSource::Svg(tree) => self.svg_mask_alpha(tree, rect, origin, size),
            MaskSource::Image(image) => self.image_mask_alpha(image, rect, origin, size),
        }
    }

    fn layer_bounds(&self, layer: &Layer, inside: &[Command]) -> Option<((f32, f32), (f32, f32))> {
        let mut inner = bounds(inside)?;
        let reach = layer.filter_reach();
        if reach > 0.0 {
            inner = Rect {
                x: inner.x - reach,
                y: inner.y - reach,
                width: inner.width + 2.0 * reach,
                height: inner.height + 2.0 * reach,
            };
        }

        let (width, height) = self.canvas_size();
        let origin = self.origin;
        let scale = self.scale;
        let pixel_bounds = |rect: Rect| {
            (
                (
                    (rect.x * scale).floor() - 1.0,
                    (rect.y * scale).floor() - 1.0,
                ),
                (
                    ((rect.x + rect.width) * scale).ceil() + 1.0,
                    ((rect.y + rect.height) * scale).ceil() + 1.0,
                ),
            )
        };
        let (mut start, mut end) = pixel_bounds(inner);

        if layer.transform.is_none() {
            if layer.mask_image.is_some() {
                let (mask_start, mask_end) = pixel_bounds(layer.rect);
                start = (start.0.max(mask_start.0), start.1.max(mask_start.1));
                end = (end.0.min(mask_end.0), end.1.min(mask_end.1));
            }
            let pad = (reach * scale).ceil();
            start = (start.0.max(origin.0 - pad), start.1.max(origin.1 - pad));
            end = (
                end.0.min(origin.0 + width as f32 + pad),
                end.1.min(origin.1 + height as f32 + pad),
            );
        }

        (start.0 < end.0 && start.1 < end.1).then_some((start, end))
    }

    fn draw_layer(&mut self, layer: &Layer, inside: &[Command], culls: bool) {
        if layer.plain() {
            return self.draw(inside, culls);
        }
        if layer.opacity <= 0.0 {
            return;
        }

        let Some((start, end)) = self.layer_bounds(layer, inside) else {
            return;
        };
        let Some((layer_width, layer_height)) = picture_size(start, end) else {
            return;
        };
        let (width, height) = self.canvas_size();
        let origin = self.origin;
        let channels = if self.canvas().channels == 4 { 4 } else { 2 };
        let blank = Canvas::transparent(layer_width as u32, layer_height as u32, channels);
        let mut pixels = self.draw_canvas(inside, start, blank);
        for filter in &layer.filters {
            apply_filter(filter, &mut pixels, self.scale);
        }

        let mut applied_mask = false;
        let mask = if let Some(data) = &layer.mask_image {
            if layer.transform.is_none() {
                if let Some(alpha) =
                    self.mask_alpha(data, layer.rect, start, (layer_width, layer_height))
                {
                    applied_mask = true;
                    apply_alpha_mask(&mut pixels, &alpha);
                }
                None
            } else {
                let mask = self
                    .mask_alpha(data, layer.rect, origin, (width, height))
                    .map(|alpha| Mask {
                        left: 0,
                        top: 0,
                        width: width as u32,
                        height: height as u32,
                        coverage: alpha,
                    });
                applied_mask = mask.is_some();
                mask
            }
        } else {
            None
        };

        let mut transform = Affine::IDENTITY;
        if let Some((matrix, (origin_x, origin_y))) = layer.transform {
            let scale = self.scale as f64;
            let (origin_x, origin_y) = (
                (origin_x * self.scale - self.origin.0) as f64,
                (origin_y * self.scale - self.origin.1) as f64,
            );
            transform = Affine::translate((origin_x, origin_y))
                * Affine::scale(scale)
                * matrix_transform(matrix)
                * Affine::scale(1.0 / scale)
                * Affine::translate((-origin_x, -origin_y));
        }

        let circle = layer
            .clip_circle
            .filter(|_| !applied_mask)
            .map(|(x, y, r)| kurbo::Circle::new((x as f64, y as f64), r as f64).to_path(0.1));
        if let Some(circle) = &circle {
            self.push_clip_path(circle);
        }
        if let Some(mask) = &mask {
            self.canvas().push_clip(mask);
        }

        let placed = transform
            * Affine::translate(((start.0 - origin.0) as f64, (start.1 - origin.1) as f64));
        let paint = Paint::Image(ImagePaint {
            image: &pixels,
            transform: zeno_transform(placed),
            smooth: true,
            opacity: layer.opacity,
            tint: None,
        });
        let outline = placed
            * kurbo::Rect::new(0.0, 0.0, layer_width as f64, layer_height as f64).to_path(0.1);
        let canvas = self.canvas();
        if let Some(cover) = canvas.mask(&zeno_path(&outline), NON_ZERO) {
            canvas.fill(&cover, (0, 0), &paint);
        }

        if mask.is_some() {
            self.canvas().pop_clip();
        }
        if circle.is_some() {
            self.canvas().pop_clip();
        }
    }

    #[cfg(feature = "tools")]
    fn draw_as_pictures(&mut self, commands: &[Command], mut tally: Option<&mut [usize; 4]>) {
        let mut k = 0;
        while k < commands.len() {
            let end = group_end(commands, k);
            let group = &commands[k..end];

            match &commands[k] {
                command if needs_picture(command) => {
                    let picture = self.picture(group);
                    self.draw_picture(picture, tally.as_deref_mut(), 0);
                }
                Command::PushClip { .. } => {
                    let (bands, corners) = split_clip(group, self.scale);
                    for (n, band) in bands.into_iter().enumerate() {
                        self.push_clip_path(&rect_path(band));
                        self.draw_as_pictures(
                            &group[1..group.len() - 1],
                            tally.as_deref_mut().filter(|_| n == 0),
                        );
                        self.canvas().pop_clip();
                    }

                    for corner in corners {
                        let picture = self.corner_picture(group, corner);
                        self.draw_picture(picture, tally.as_deref_mut(), 2);
                    }
                }
                Command::PushLayer(_) => {
                    self.draw_as_pictures(&group[1..group.len() - 1], tally.as_deref_mut())
                }
                _ => self.draw(group, true),
            }

            k = end;
        }
    }

    #[cfg(feature = "tools")]
    fn draw_picture(
        &mut self,
        picture: Option<Picture>,
        tally: Option<&mut [usize; 4]>,
        kind: usize,
    ) {
        let Some(picture) = picture else { return };

        if let Some(tally) = tally {
            tally[kind] += 1;
            tally[kind + 1] += (picture.width * picture.height) as usize;
        }

        let (x, y) = (
            picture.x as f32 - self.origin.0,
            picture.y as f32 - self.origin.1,
        );
        let corners = (x, y, x + picture.width as f32, y + picture.height as f32);
        let image = Canvas::with_pixels(picture.width, picture.height, 4, picture.pixels);
        let paint = Paint::Image(ImagePaint {
            image: &image,
            transform: zeno::Transform::translation(x, y),
            smooth: false,
            opacity: 1.0,
            tint: None,
        });
        self.canvas().fill_rect(corners, &paint);
    }

    fn draw(&mut self, commands: &[Command], culls: bool) {
        let fonts = self.fonts;
        self.raster().sync(fonts);

        let mut k = 0;
        while k < commands.len() {
            let end = group_end(commands, k);
            let group = &commands[k..end];
            let inside = || &group[1..group.len() - 1];

            match &commands[k] {
                Command::PushClip { rect, radii } => {
                    self.draw_clipped(*rect, *radii, inside(), culls)
                }
                Command::PushLayer(layer) => {
                    self.draw_layer(layer, inside(), culls && !moves_pixels(layer))
                }
                command => {
                    let missed = culls
                        && bounds(std::slice::from_ref(command))
                            .is_none_or(|rect| self.misses(rect));
                    if !missed {
                        self.draw_command(command, culls);
                    }
                }
            }

            k = end;
        }
    }

    fn draw_command(&mut self, command: &Command, culls: bool) {
        match command {
            Command::Fill { rect, radii, fill } => self.fill_box(*rect, *radii, fill),
            Command::Path {
                path,
                even_odd,
                anti_alias,
                color,
                clip,
            } => self.draw_path(path, *even_odd, *anti_alias, *color, clip.as_deref()),
            Command::Glyphs(list) => self.draw_glyphs(list, culls),
            Command::Bullet { shape, rect, color } => self.draw_bullet(*shape, *rect, *color),
            Command::Image {
                dictionary,
                path,
                rect,
                clip,
                pixelated,
                tint,
            } => self.draw_image(dictionary, path, *rect, *clip, *pixelated, *tint),
            Command::Shadow {
                rect,
                radii,
                clip,
                clip_radii,
                blur,
                color,
                inset,
            } => self.draw_shadow(
                RoundedRect {
                    rect: *rect,
                    radii: *radii,
                },
                RoundedRect {
                    rect: *clip,
                    radii: *clip_radii,
                },
                *blur,
                *color,
                *inset,
            ),
            Command::PushClip { .. } | Command::PushLayer(_) | Command::Pop => {}
        }
    }
}

fn nested_contours(path: &BezPath) -> BezPath {
    let mut contours: Vec<BezPath> = Vec::new();
    for element in path.elements() {
        if matches!(element, kurbo::PathEl::MoveTo(_)) || contours.is_empty() {
            contours.push(BezPath::new());
        }
        contours.last_mut().unwrap().push(*element);
    }

    let bounds: Vec<(kurbo::Rect, f64)> = contours
        .iter()
        .map(|contour| (contour.bounding_box(), contour.area().abs()))
        .collect();
    let encloses = |(outer, outer_area): (kurbo::Rect, f64),
                    (inner, inner_area): (kurbo::Rect, f64)| {
        outer_area > inner_area
            && outer.x0 <= inner.x0
            && outer.y0 <= inner.y0
            && outer.x1 >= inner.x1
            && outer.y1 >= inner.y1
    };
    let mut nested = BezPath::new();
    for (index, contour) in contours.iter().enumerate() {
        let depth = bounds
            .iter()
            .filter(|&&outer| encloses(outer, bounds[index]))
            .count();
        let is_clockwise = contour.area() > 0.0;
        let oriented = match is_clockwise == (depth % 2 == 0) {
            true => contour.clone(),
            false => contour.reverse_subpaths(),
        };
        nested.extend(oriented);
    }

    nested
}

fn moves_pixels(layer: &Layer) -> bool {
    !layer.filters.is_empty() || layer.transform.is_some()
}

const COVERAGE_LIMIT: usize = 4 << 20;

type CoverageCache = (FxHashMap<Vec<u32>, Rc<[u8]>>, usize);

thread_local! {
    static COVERAGE_CACHE: RefCell<CoverageCache> = RefCell::new((FxHashMap::default(), 0));
}

struct ShadowGrid {
    x0: i32,
    y0: i32,
    width: i32,
    height: i32,
    middle_column: i32,
    extra_columns: i32,
    middle_row: i32,
    extra_rows: i32,
}

fn shadow_grid(
    shadow: RoundedRect,
    clip: RoundedRect,
    blur: f32,
    inset: bool,
    scale: f32,
    (origin_x, origin_y): (f32, f32),
) -> ShadowGrid {
    let lobes = lobes(blur * scale);
    let reach = if blur > 0.0 {
        lobes.iter().map(|lobe| lobe.0.max(lobe.1)).sum::<usize>() as i32
    } else {
        0
    };
    let bounds = if inset { clip.rect } else { shadow.rect };
    let (x0, y0) = (
        (bounds.x * scale - origin_x).floor() as i32 - reach - 1,
        (bounds.y * scale - origin_y).floor() as i32 - reach - 1,
    );
    let (x1, y1) = (
        ((bounds.x + bounds.width) * scale - origin_x).ceil() as i32 + reach + 1,
        ((bounds.y + bounds.height) * scale - origin_y).ceil() as i32 + reach + 1,
    );
    let local = |r: Rect| Rect {
        x: r.x * scale - origin_x - x0 as f32,
        y: r.y * scale - origin_y - y0 as f32,
        width: r.width * scale,
        height: r.height * scale,
    };
    let (shadow_rect, shadow_radii, clip_rect, clip_radii) = (
        local(shadow.rect),
        shadow.radii.map(|(x, y)| (x * scale, y * scale)),
        local(clip.rect),
        clip.radii.map(|(x, y)| (x * scale, y * scale)),
    );
    let margin = reach as f32 + 2.0;
    let span = |a: (f32, f32), b: (f32, f32)| {
        let (lo, hi) = (
            (a.0.max(b.0) + margin).ceil() as i32,
            (a.1.min(b.1) - margin).floor() as i32,
        );
        (lo, (hi - lo - 1).max(0))
    };
    let across = |rect: Rect, radii: Radii| {
        (
            rect.x + radii[0].0.max(radii[3].0),
            rect.x + rect.width - radii[1].0.max(radii[2].0),
        )
    };
    let down = |rect: Rect, radii: Radii| {
        (
            rect.y + radii[0].1.max(radii[1].1),
            rect.y + rect.height - radii[3].1.max(radii[2].1),
        )
    };
    let ((middle_column, extra_columns), (middle_row, extra_rows)) = (
        span(
            across(shadow_rect, shadow_radii),
            across(clip_rect, clip_radii),
        ),
        span(down(shadow_rect, shadow_radii), down(clip_rect, clip_radii)),
    );
    ShadowGrid {
        x0,
        y0,
        width: x1 - x0,
        height: y1 - y0,
        middle_column,
        extra_columns,
        middle_row,
        extra_rows,
    }
}

fn lobes(blur: f32) -> [(usize, usize); 3] {
    let diameter = (blur / 2.0 * 0.75 * (2.0 * std::f32::consts::PI).sqrt() * 0.88 + 0.5).floor();
    lobes_of(diameter as usize)
}

fn filter_lobes(deviation: f32) -> [(usize, usize); 3] {
    let diameter = (deviation * 0.75 * (2.0 * std::f32::consts::PI).sqrt() + 0.5).floor();
    lobes_of(diameter as usize)
}

fn lobes_of(diameter: usize) -> [(usize, usize); 3] {
    let diameter = diameter.max(2);
    let side = diameter / 2;

    if diameter % 2 == 1 {
        [(side, side); 3]
    } else {
        [(side, side - 1), (side - 1, side), (side, side)]
    }
}

fn box_blur(field: &mut [f32], w: usize, h: usize, lobes: [(usize, usize); 3]) {
    let pass =
        |field: &mut [f32], count: usize, length: usize, index: &dyn Fn(usize, usize) -> usize| {
            let (mut line, mut out) = (vec![0.0; length], vec![0.0; length]);
            for n in 0..count {
                for (i, v) in line.iter_mut().enumerate() {
                    *v = field[index(n, i)];
                }

                for (left, right) in lobes {
                    let sample = |j: isize| line[j.clamp(0, length as isize - 1) as usize];
                    let mut sum: f32 = (-(left as isize)..=right as isize).map(sample).sum();
                    for (i, o) in out.iter_mut().enumerate() {
                        *o = sum / (left + right + 1) as f32;
                        sum += sample(i as isize + right as isize + 1)
                            - sample(i as isize - left as isize);
                    }

                    std::mem::swap(&mut line, &mut out);
                }

                for (i, v) in line.iter().enumerate() {
                    field[index(n, i)] = *v;
                }
            }
        };

    pass(field, h, w, &|n, i| n * w + i);
    pass(field, w, h, &|n, i| i * w + n);
}

struct Region {
    x0: usize,
    y0: usize,
    width: usize,
    height: usize,
}

fn painted_region(canvas: &Canvas, grow: usize) -> Option<Region> {
    let (width, height) = (canvas.width as usize, canvas.height as usize);
    let channels = canvas.channels as usize;
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (index, pixel) in canvas.pixels.chunks_exact(channels).enumerate() {
        if pixel[channels - 1] != 0 {
            let (x, y) = (index % width, index / width);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    if x0 == usize::MAX {
        return None;
    }

    let (x0, y0) = (x0.saturating_sub(grow), y0.saturating_sub(grow));
    let (x1, y1) = ((x1 + grow).min(width - 1), (y1 + grow).min(height - 1));
    Some(Region {
        x0,
        y0,
        width: x1 - x0 + 1,
        height: y1 - y0 + 1,
    })
}

fn reach(lobes: [(usize, usize); 3]) -> usize {
    lobes
        .iter()
        .map(|&(left, right)| left.max(right))
        .sum::<usize>()
        + 1
}

fn region_channel(canvas: &Canvas, region: &Region, channel: usize) -> Vec<f32> {
    let stride = canvas.width as usize;
    let channels = canvas.channels as usize;
    (0..region.height)
        .flat_map(|y| {
            (0..region.width).map(move |x| {
                canvas.pixels[((region.y0 + y) * stride + region.x0 + x) * channels + channel]
                    as f32
            })
        })
        .collect()
}

fn blur(canvas: &mut Canvas, deviation: f32) {
    if deviation <= 0.0 {
        return;
    }
    let lobes = filter_lobes(deviation);
    let Some(region) = painted_region(canvas, reach(lobes)) else {
        return;
    };

    let channels = canvas.channels as usize;
    let fields: Vec<Vec<f32>> = (0..channels)
        .map(|channel| {
            let mut field = region_channel(canvas, &region, channel);
            box_blur(&mut field, region.width, region.height, lobes);
            field
        })
        .collect();
    let stride = canvas.width as usize;
    for y in 0..region.height {
        for x in 0..region.width {
            let index = ((region.y0 + y) * stride + region.x0 + x) * channels;
            let at = y * region.width + x;
            let alpha = fields[channels - 1][at].round().clamp(0.0, 255.0);
            canvas.pixels[index + channels - 1] = alpha as u8;
            for channel in 0..channels - 1 {
                canvas.pixels[index + channel] =
                    fields[channel][at].round().clamp(0.0, alpha) as u8;
            }
        }
    }
}

fn add_drop_shadow(canvas: &mut Canvas, offset: (f32, f32), deviation: f32, color: [u8; 4]) {
    let lobes = filter_lobes(deviation);
    let grow = if deviation > 0.0 { reach(lobes) } else { 0 };
    let shift = offset.0.abs().max(offset.1.abs()) as usize;
    let Some(region) = painted_region(canvas, grow + shift) else {
        return;
    };

    let channels = canvas.channels as usize;
    let mut alpha = region_channel(canvas, &region, channels - 1);
    if deviation > 0.0 {
        box_blur(&mut alpha, region.width, region.height, lobes);
    }
    let shades = match channels {
        4 => vec![color[0], color[1], color[2]],
        _ => vec![grey(color)],
    };
    let (dx, dy) = (offset.0 as isize, offset.1 as isize);
    let stride = canvas.width as usize;
    for y in 0..region.height {
        for x in 0..region.width {
            let (sx, sy) = (x as isize - dx, y as isize - dy);
            if sx < 0 || sy < 0 || sx >= region.width as isize || sy >= region.height as isize {
                continue;
            }
            let coverage = alpha[sy as usize * region.width + sx as usize] / 255.0;
            let shadow_alpha = color[3] as f32 / 255.0 * coverage;
            let index = ((region.y0 + y) * stride + region.x0 + x) * channels;
            let pixel = &mut canvas.pixels[index..][..channels];
            let under = 1.0 - pixel[channels - 1] as f32 / 255.0;
            for (channel, &shade) in pixel.iter_mut().zip(&shades) {
                let shadow = shade as f32 * shadow_alpha;
                *channel = (*channel as f32 + shadow * under).round() as u8;
            }
            pixel[channels - 1] =
                (pixel[channels - 1] as f32 + 255.0 * shadow_alpha * under).round() as u8;
        }
    }
}

fn blend(pixels: &mut [u8], index: usize, color: [u8; 4], coverage: u8) {
    let alpha = color[3] as u32 * coverage as u32 / 255;

    for k in 0..3 {
        let under = pixels[index + k] as u32;
        pixels[index + k] = ((color[k] as u32 * alpha + under * (255 - alpha) + 127) / 255) as u8;
    }

    let under = pixels[index + 3] as u32;
    pixels[index + 3] = (alpha + (under * (255 - alpha) + 127) / 255) as u8;
}

type SvgFontsKey = (Vec<(String, Option<String>)>, &'static str, &'static str);

static SYSTEM_SVG_FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut fontdb = fontdb::Database::new();
    fontdb.load_system_fonts();
    for directory in FONT_DIRECTORIES {
        fontdb.load_fonts_dir(directory);
    }

    Arc::new(fontdb)
});

const MAX_SVG_OPTIONS: usize = 8;

static SVG_OPTIONS: LazyLock<Mutex<FxHashMap<SvgFontsKey, Arc<usvg::Options<'static>>>>> =
    LazyLock::new(Mutex::default);

fn svg_options(fonts: &Fonts) -> Arc<usvg::Options<'static>> {
    let key = (fonts.added_files().to_vec(), fonts.mincho(), fonts.gothic());
    if let Some(options) = SVG_OPTIONS.lock().unwrap().get(&key).cloned() {
        return options;
    }

    let options = Arc::new(svg_options_with(fonts));
    let mut cache = SVG_OPTIONS.lock().unwrap();
    if let Some(existing) = cache.get(&key).cloned() {
        return existing;
    }
    if cache.len() >= MAX_SVG_OPTIONS {
        cache.clear();
    }
    cache.insert(key, options.clone());
    options
}

fn svg_options_without_files() -> usvg::Options<'static> {
    usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn svg_options_with(fonts: &Fonts) -> usvg::Options<'static> {
    let mut options = usvg::Options {
        fontdb: SYSTEM_SVG_FONTS.clone(),
        ..svg_options_without_files()
    };
    let fontdb = options.fontdb_mut();
    for (path, name) in fonts.added_files() {
        let ids = fontdb.load_font_source(fontdb::Source::File(path.into()));
        if let Some(name) = name {
            for id in ids {
                let mut info = fontdb.face(id).unwrap().clone();
                fontdb.remove_face(id);
                info.families = vec![(name.clone(), fontdb::Language::English_UnitedStates)];
                fontdb.push_face_info(info);
            }
        }
    }

    let family = |name: &str| {
        fontdb
            .faces()
            .flat_map(|face| &face.families)
            .map(|family| family.0.clone())
            .find(|family| family.to_lowercase() == name)
    };
    let (sans, serif) = (family(fonts.gothic()), family(fonts.mincho()));

    if let Some(sans) = sans {
        fontdb.set_sans_serif_family(sans);
    }
    if let Some(serif) = serif {
        fontdb.set_serif_family(serif);
    }

    options
}

pub fn is_svg(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
}

pub fn fit_svg(bytes: &[u8], max_size: u32, fonts: &Fonts) -> Option<Canvas> {
    if max_size == 0 {
        return None;
    }
    let tree = usvg::Tree::from_data(bytes, &svg_options(fonts)).ok()?;
    let size = tree.size();
    let scale = max_size as f32 / size.width().max(size.height());
    let width = (size.width() * scale).round().max(1.0) as u32;
    let height = (size.height() * scale).round().max(1.0) as u32;
    Some(render_usvg(
        &tree,
        zeno::Transform::scale(scale, scale),
        width,
        height,
    ))
}

pub fn decode_image(
    path: &str,
    bytes: &[u8],
    width: u32,
    height: u32,
    fonts: &Fonts,
) -> Option<Canvas> {
    if is_svg(path) {
        if width == 0 || height == 0 {
            return None;
        }
        let tree = usvg::Tree::from_data(bytes, &svg_options(fonts)).ok()?;
        let size = tree.size();
        let transform =
            zeno::Transform::scale(width as f32 / size.width(), height as f32 / size.height());
        return Some(render_usvg(&tree, transform, width, height));
    }

    let image = if image::guess_format(bytes).ok() == Some(image::ImageFormat::Avif) {
        platform::decode_image(bytes)?
    } else {
        image::load_from_memory(bytes).ok()?.to_rgba8()
    };
    Some(premultiplied(image))
}

fn apply_filter(filter: &LayerFilter, canvas: &mut Canvas, scale: f32) {
    let matrix: [f32; 9] = match *filter {
        LayerFilter::Blur(deviation) => return blur(canvas, deviation * scale),
        LayerFilter::DropShadow {
            offset,
            deviation,
            color,
        } => {
            let offset = ((offset.0 * scale).round(), (offset.1 * scale).round());
            return add_drop_shadow(canvas, offset, deviation * scale, color);
        }
        LayerFilter::Brightness(amount) => [amount, 0.0, 0.0, 0.0, amount, 0.0, 0.0, 0.0, amount],
        LayerFilter::Contrast(amount) => {
            return map_colors(canvas, |color| {
                color.map(|channel| (channel - 0.5) * amount + 0.5)
            });
        }
        LayerFilter::Invert(amount) => {
            return map_colors(canvas, |color| {
                color.map(|channel| channel * (1.0 - amount) + (1.0 - channel) * amount)
            });
        }
        LayerFilter::Grayscale(amount) => {
            let a = 1.0 - amount;
            [
                0.2126 + 0.7874 * a,
                0.7152 - 0.7152 * a,
                0.0722 - 0.0722 * a,
                0.2126 - 0.2126 * a,
                0.7152 + 0.2848 * a,
                0.0722 - 0.0722 * a,
                0.2126 - 0.2126 * a,
                0.7152 - 0.7152 * a,
                0.0722 + 0.9278 * a,
            ]
        }
        LayerFilter::Sepia(amount) => {
            let a = 1.0 - amount;
            [
                0.393 + 0.607 * a,
                0.769 - 0.769 * a,
                0.189 - 0.189 * a,
                0.349 - 0.349 * a,
                0.686 + 0.314 * a,
                0.168 - 0.168 * a,
                0.272 - 0.272 * a,
                0.534 - 0.534 * a,
                0.131 + 0.869 * a,
            ]
        }
        LayerFilter::Saturate(amount) => [
            0.213 + 0.787 * amount,
            0.715 - 0.715 * amount,
            0.072 - 0.072 * amount,
            0.213 - 0.213 * amount,
            0.715 + 0.285 * amount,
            0.072 - 0.072 * amount,
            0.213 - 0.213 * amount,
            0.715 - 0.715 * amount,
            0.072 + 0.928 * amount,
        ],
        LayerFilter::HueRotate(angle) => {
            let (sin, cos) = angle.sin_cos();
            [
                0.213 + cos * 0.787 - sin * 0.213,
                0.715 - cos * 0.715 - sin * 0.715,
                0.072 - cos * 0.072 + sin * 0.928,
                0.213 - cos * 0.213 + sin * 0.143,
                0.715 + cos * 0.285 + sin * 0.140,
                0.072 - cos * 0.072 - sin * 0.283,
                0.213 - cos * 0.213 - sin * 0.787,
                0.715 - cos * 0.715 + sin * 0.715,
                0.072 + cos * 0.928 + sin * 0.072,
            ]
        }
        LayerFilter::Opacity(amount) => {
            for channel in &mut canvas.pixels {
                *channel = (*channel as f32 * amount).round() as u8;
            }
            return;
        }
    };

    map_colors(canvas, |[r, g, b]| {
        [0, 3, 6].map(|k| matrix[k] * r + matrix[k + 1] * g + matrix[k + 2] * b)
    });
}

fn map_colors(canvas: &mut Canvas, f: impl Fn([f32; 3]) -> [f32; 3]) {
    let channels = canvas.channels as usize;
    for pixel in canvas.pixels.chunks_exact_mut(channels) {
        let alpha = pixel[channels - 1] as f32 / 255.0;
        if alpha == 0.0 {
            continue;
        }

        let color = match channels {
            4 => [pixel[0], pixel[1], pixel[2]],
            _ => [pixel[0]; 3],
        };
        let out = f(color.map(|channel| channel as f32 / 255.0 / alpha))
            .map(|channel| channel.clamp(0.0, 1.0) * alpha * 255.0);
        match channels {
            4 => {
                for k in 0..3 {
                    pixel[k] = out[k].round() as u8;
                }
            }
            _ => {
                pixel[0] = ((out[0] * 77.0 + out[1] * 150.0 + out[2] * 29.0) / 256.0).round() as u8
            }
        }
    }
}

#[cfg(feature = "tools")]
pub fn render(
    documents: &[(PopupDocument, PopupLayout)],
    popup: &Popup,
    fonts: &Fonts,
    options: &RenderOptions,
    path: &std::path::Path,
) {
    let (mut top, mut bottom) = (0.0f32, 0.0f32);
    let mut tops = Vec::new();
    for (k, (_, layout)) in documents.iter().enumerate() {
        if let Some(given) = &options.document_tops {
            top = given[k];
        }

        tops.push(top);
        top += layout.height;
        bottom = bottom.max(top);
    }

    let size = (
        (options.width * options.scale).round() as u16,
        ((bottom * options.scale).ceil() as u16).max(1),
    );
    let mut glyph_raster = raster(options.system_raster);
    let mut painter = Painter::new(
        fonts,
        &options.media,
        options.scale,
        Some(glyph_raster.as_mut()),
    );
    painter
        .canvases
        .push(Canvas::new(size.0 as u32, size.1 as u32, [255; 4]));
    let (mut tally, mut total) = ([0; 4], 0);
    for ((document, layout), top) in documents.iter().zip(tops) {
        let commands = layout.draw_commands(document, popup, (options.left, top));
        total += commands.len();

        if options.draws_pictures {
            painter.draw_as_pictures(&commands, Some(&mut tally));
        } else {
            painter.draw(&commands, false);
        }
    }
    if options.draws_pictures {
        println!(
            concat!(
                "commands {}, subtrees as pictures {}, {} device pixels, ",
                "corners as pictures {}, {} device pixels, of {}"
            ),
            total,
            tally[0],
            tally[1],
            tally[2],
            tally[3],
            size.0 as u32 * size.1 as u32
        );
    }
    let pixels = painter.canvases.pop().unwrap().pixels;
    image::RgbaImage::from_raw(size.0 as u32, size.1 as u32, pixels)
        .unwrap()
        .save(path)
        .unwrap();
}

fn covered_runs(values: &[u8], mut left: i32) -> Vec<Mask> {
    let mut masks = Vec::new();
    for run in values.chunk_by(|a, b| (*a == 0) == (*b == 0)) {
        if run[0] != 0 {
            masks.push(Mask {
                left,
                top: 0,
                width: run.len() as u32,
                height: 1,
                coverage: run.to_vec(),
            });
        }
        left += run.len() as i32;
    }
    masks
}

fn coverage_index(v: i32, lo: i32, extra: i32) -> i32 {
    if v <= lo {
        v
    } else if v <= lo + extra {
        lo
    } else {
        v - extra
    }
}

fn apply_alpha_mask(canvas: &mut Canvas, alpha: &[u8]) {
    let channels = canvas.channels as usize;
    for (pixel, &mask_alpha) in canvas.pixels.chunks_exact_mut(channels).zip(alpha) {
        if mask_alpha == 0 {
            pixel.fill(0);
        } else if mask_alpha < 255 {
            for channel in pixel.iter_mut() {
                *channel = ((*channel as u32 * mask_alpha as u32 + 127) / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod renderer_tests {
    use super::*;

    #[test]
    fn paints_like_a_picture_and_reuses_mask() {
        let fonts = Fonts::from_files(&[], "", "");
        let files = MediaFolders(FxHashMap::default());
        let mut renderer = PopupRenderer::default();
        let rect = Rect {
            x: 0.,
            y: 0.,
            width: 32.,
            height: 32.,
        };
        let mask: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><circle cx="16" cy="16" r="13"/></svg>"#;
        let mut previous = None;
        for alpha in [255, 64, 128, 255] {
            let commands = [
                Command::PushLayer(Layer {
                    rect,
                    opacity: 1.,
                    filters: vec![],
                    clip_circle: None,
                    mask_image: Some(mask.into()),
                    transform: None,
                }),
                Command::Fill {
                    rect,
                    radii: [(0., 0.); 4],
                    fill: Fill::Color([255, 0, 0, alpha]),
                },
                Command::Pop,
            ];
            let expected = Painter::new(&fonts, &files, 1., None)
                .picture_within(&commands, (0., 0.), (32., 32.))
                .unwrap();
            let mut canvas = Canvas::transparent(32, 32, 4);
            renderer.paint(&fonts, &files, 1., &commands, &mut canvas);
            assert_eq!(canvas.pixels, expected.pixels);
            let source = renderer.masks[mask].as_ref().unwrap();
            if let Some(old) = &previous {
                assert!(Rc::ptr_eq(source, old));
            }
            previous = Some(source.clone());
        }
    }
}
