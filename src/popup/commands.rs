use std::ops::Range;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::css::properties::ComputedStyle;
use crate::css::types::{
    BackgroundBox, BackgroundSize, BorderCollapse, BorderStyle, ClipPath, DisplayInside,
    Filter as CssFilter, Gradient as CssGradient, GradientDirection, GradientShape, Image,
    ImageRendering, ObjectFit, OutlineStyle, Point, RadialSize, Repeat, ShapeRadius, Transform,
};
use crate::css::values::{Color, LengthPercentage, Rgba};
use tiny_skia_path::{Path, PathBuilder, PathSegment, Stroke, StrokeDash};

use crate::display::{self, DisplayList};
use crate::font::Fonts;
use crate::geom::Rect;
use crate::settings::Settings;

use super::layout::{LaidRun, Paint, PopupLayout, TermScroll};
use super::{Popup, PopupDocument};

pub type Radii = [(f32, f32); 4];

#[derive(Clone, Copy)]
pub struct RoundedRect {
    pub rect: Rect,
    pub radii: Radii,
}

#[derive(Clone, Copy, PartialEq)]
enum BorderLine {
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

#[derive(Clone, Copy)]
pub enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

pub struct GradientFill {
    pub radial: bool,
    pub repeats: bool,
    pub matrix: [f32; 6],
    pub stops: Vec<(f32, [u8; 4])>,
}

pub enum Fill {
    Color([u8; 4]),
    Gradient(GradientFill),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Bullet {
    Disc,
    Circle,
    Square,
}

#[derive(Clone, Copy)]
pub enum LayerFilter {
    Brightness(f32),
    Contrast(f32),
    Grayscale(f32),
    Invert(f32),
    Sepia(f32),
    Saturate(f32),
    HueRotate(f32),
    Opacity(f32),
    Blur(f32),
    DropShadow {
        offset: (f32, f32),
        deviation: f32,
        color: [u8; 4],
    },
}

pub struct Layer {
    pub rect: Rect,
    pub opacity: f32,
    pub filters: Vec<LayerFilter>,
    pub clip_circle: Option<(f32, f32, f32)>,
    pub mask_image: Option<Arc<[u8]>>,
    pub transform: Option<([f32; 6], (f32, f32))>,
}

impl Layer {
    pub(super) fn filter_reach(&self) -> f32 {
        self.filters
            .iter()
            .map(|filter| match *filter {
                LayerFilter::Blur(deviation) => 3.0 * deviation,
                LayerFilter::DropShadow {
                    offset, deviation, ..
                } => offset.0.abs().max(offset.1.abs()) + 3.0 * deviation,
                _ => 0.0,
            })
            .sum::<f32>()
            .ceil()
    }

    pub fn plain(&self) -> bool {
        self.opacity >= 1.0
            && self.filters.is_empty()
            && self.clip_circle.is_none()
            && self.mask_image.is_none()
            && self.transform.is_none()
    }
}

pub fn needs_picture(command: &Command) -> bool {
    match command {
        Command::Path { clip, .. } => clip.is_some(),
        Command::PushLayer(layer) => !layer.plain(),
        _ => false,
    }
}

pub fn group_end(commands: &[Command], k: usize) -> usize {
    let mut end = k;
    let mut depth = 0;

    loop {
        match commands[end] {
            Command::PushClip { .. } | Command::PushLayer(_) => depth += 1,
            Command::Pop => depth -= 1,
            _ => {}
        }

        end += 1;

        if depth == 0 {
            return end;
        }
    }
}

pub fn apply_layer_opacity(commands: Vec<Command>, fonts: &mut Fonts, scale: f32) -> Vec<Command> {
    let mut layers = Vec::new();
    let mut k = 0;
    while k < commands.len() {
        match &commands[k] {
            Command::PushLayer(layer)
                if layer.opacity < 1.0
                    && layer.filters.is_empty()
                    && layer.clip_circle.is_none()
                    && layer.mask_image.is_none()
                    && layer.transform.is_none() =>
            {
                let end = group_end(&commands, k);
                if is_disjoint(&commands[k + 1..end - 1], fonts, scale) {
                    layers.push((k..end, layer.opacity));
                    k = end;
                } else {
                    k += 1;
                }
            }
            _ => k += 1,
        }
    }

    let mut layers = layers.into_iter().peekable();
    let mut out = Vec::with_capacity(commands.len());
    for (k, mut command) in commands.into_iter().enumerate() {
        while layers.peek().is_some_and(|(range, _)| range.end <= k) {
            layers.next();
        }

        let Some((range, opacity)) = layers.peek().filter(|(range, _)| range.contains(&k)) else {
            out.push(command);
            continue;
        };

        if k == range.start || k == range.end - 1 {
            continue;
        }

        let scale_alpha = |color: &mut [u8; 4]| {
            color[3] = ((color[3] as f32 / 255.0 * opacity).clamp(0.0, 1.0) * 255.0).round() as u8
        };

        match &mut command {
            Command::Fill {
                fill: Fill::Color(color),
                ..
            }
            | Command::Path { color, .. }
            | Command::Bullet { color, .. } => scale_alpha(color),
            Command::Glyphs(list) => {
                list.rects
                    .iter_mut()
                    .for_each(|rect| scale_alpha(&mut rect.color));
                list.glyphs
                    .iter_mut()
                    .for_each(|glyph| scale_alpha(&mut glyph.color));
            }
            _ => {}
        }

        out.push(command);
    }

    out
}

const CELL: i32 = 64;

fn is_disjoint(commands: &[Command], fonts: &mut Fonts, scale: f32) -> bool {
    let mut boxes: Vec<[i32; 4]> = Vec::new();
    let mut cells: FxHashMap<(i32, i32), Vec<usize>> = FxHashMap::default();
    let mut add = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let (left, top, right, bottom) = (
            (x0 * scale).floor() as i32,
            (y0 * scale).floor() as i32,
            (x1 * scale).ceil() as i32,
            (y1 * scale).ceil() as i32,
        );
        let mut overlaps = false;
        for column in left.div_euclid(CELL)..=right.div_euclid(CELL) {
            for row in top.div_euclid(CELL)..=bottom.div_euclid(CELL) {
                let cell = cells.entry((column, row)).or_default();
                overlaps |= cell.iter().any(|&index| {
                    let other = boxes[index];
                    left < other[2] && other[0] < right && top < other[3] && other[1] < bottom
                });
                cell.push(boxes.len());
            }
        }
        boxes.push([left, top, right, bottom]);
        !overlaps
    };

    for command in commands {
        let apart = match command {
            Command::Fill {
                rect,
                fill: Fill::Color(_),
                ..
            }
            | Command::Bullet { rect, .. } => {
                add(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
            }
            Command::Path {
                path, clip: None, ..
            } => path_bounds(path)
                .is_none_or(|rect| add(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)),
            Command::Glyphs(list) => {
                list.images.is_empty()
                    && list
                        .rects
                        .iter()
                        .all(|rect| add(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height))
                    && list.glyphs.iter().all(|glyph| {
                        let ink = fonts.glyph_bounds(glyph.face, glyph.id);
                        let face = &fonts.faces[glyph.face as usize];
                        let plain = !glyph.sideways
                            && face.font.bitmap_strikes().is_empty()
                            && face.font.color_glyphs().is_empty();
                        let (pixels_per_unit, (x, y)) = (
                            glyph.size / face.upem,
                            (
                                (glyph.x * scale * 4.0).round() / scale / 4.0,
                                (glyph.y * scale * 4.0).round() / scale / 4.0,
                            ),
                        );
                        plain
                            && ink.is_none_or(|ink| {
                                let (left, right) = (
                                    x + ink.left() * pixels_per_unit * glyph.x_scale,
                                    x + ink.right() * pixels_per_unit * glyph.x_scale,
                                );
                                add(
                                    left,
                                    y - ink.bottom() * pixels_per_unit,
                                    right,
                                    y - ink.top() * pixels_per_unit,
                                )
                            })
                    })
            }
            _ => false,
        };

        if !apart {
            return false;
        }
    }

    true
}

pub fn picture_groups(commands: &[Command]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < commands.len() {
        if needs_picture(&commands[k]) {
            out.push(k..group_end(commands, k));
            k = group_end(commands, k);
        } else {
            k += 1;
        }
    }

    out
}

pub fn split_clip(clip: &[Command], scale: f32) -> (Vec<Rect>, Vec<Rect>) {
    let Command::PushClip { rect, radii, .. } = &clip[0] else {
        return (Vec::new(), Vec::new());
    };
    let (x0, y0, x1, y1) = (
        rect.x * scale,
        rect.y * scale,
        (rect.x + rect.width) * scale,
        (rect.y + rect.height) * scale,
    );
    let [top_left, top_right, bottom_right, bottom_left] =
        radii.map(|r| (r.0 * scale, r.1 * scale));
    let mut corners = [
        [
            x0.floor(),
            y0.floor(),
            (x0 + top_left.0).ceil(),
            (y0 + top_left.1).ceil(),
        ],
        [
            (x1 - top_right.0).floor(),
            y0.floor(),
            x1.ceil(),
            (y0 + top_right.1).ceil(),
        ],
        [
            (x1 - bottom_right.0).floor(),
            (y1 - bottom_right.1).floor(),
            x1.ceil(),
            y1.ceil(),
        ],
        [
            x0.floor(),
            (y1 - bottom_left.1).floor(),
            (x0 + bottom_left.0).ceil(),
            y1.ceil(),
        ],
    ];

    corners[1][0] = corners[1][0].max(corners[0][2]);
    corners[2][0] = corners[2][0].max(corners[3][2]);
    corners[3][1] = corners[3][1].max(corners[0][3]);
    corners[2][1] = corners[2][1].max(corners[1][3]);

    let mut content = Vec::new();
    let mut k = 1;
    while k < clip.len() - 1 {
        let end = group_end(clip, k);
        content.extend(bounds(&clip[k..end]).and_then(|r| intersect(r, *rect)));
        k = end;
    }

    let logical = |corner: [f32; 4]| Rect {
        x: corner[0] / scale,
        y: corner[1] / scale,
        width: (corner[2] - corner[0]) / scale,
        height: (corner[3] - corner[1]) / scale,
    };
    let is_touched = |i: usize| {
        radii[i].0 > 0.0
            && radii[i].1 > 0.0
            && content
                .iter()
                .any(|&r| intersect(r, logical(corners[i])).is_some())
    };
    let reached: Vec<usize> = (0..4).filter(|&i| is_touched(i)).collect();
    let mut ys = vec![y0, y1];
    ys.extend(
        reached
            .iter()
            .map(|&i| corners[i][if i < 2 { 3 } else { 1 }].clamp(y0, y1)),
    );
    ys.sort_by(f32::total_cmp);

    let mut bands: Vec<[f32; 4]> = Vec::new();
    for y in ys.windows(2).filter(|y| y[1] > y[0]) {
        let beside = |i: &&usize| corners[**i][1] < y[1] && corners[**i][3] > y[0];
        let left = reached
            .iter()
            .filter(beside)
            .filter(|&&i| i % 3 == 0)
            .map(|&i| corners[i][2])
            .fold(x0, f32::max);
        let right = reached
            .iter()
            .filter(beside)
            .filter(|&&i| i % 3 != 0)
            .map(|&i| corners[i][0])
            .fold(x1, f32::min);

        match bands.last_mut() {
            Some(last) if last[0] == left && last[2] == right && last[3] == y[0] => last[3] = y[1],
            _ if right > left => bands.push([left, y[0], right, y[1]]),
            _ => {}
        }
    }

    (
        bands.into_iter().map(logical).collect(),
        reached.into_iter().map(|i| logical(corners[i])).collect(),
    )
}

fn path_bounds(path: &[Segment]) -> Option<Rect> {
    let mut bounds: Option<(f32, f32, f32, f32)> = None;
    let mut add = |x: f32, y: f32| {
        bounds = Some(bounds.map_or((x, y, x, y), |b| {
            (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y))
        }))
    };
    for &segment in path {
        match segment {
            Segment::Move(x, y) | Segment::Line(x, y) => add(x, y),
            Segment::Quad(ax, ay, x, y) => {
                [(ax, ay), (x, y)].into_iter().for_each(|(x, y)| add(x, y))
            }
            Segment::Cubic(ax, ay, bx, by, x, y) => [(ax, ay), (bx, by), (x, y)]
                .into_iter()
                .for_each(|(x, y)| add(x, y)),
            Segment::Close => {}
        }
    }

    bounds.map(|b| Rect {
        x: b.0,
        y: b.1,
        width: b.2 - b.0,
        height: b.3 - b.1,
    })
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let (x0, y0, x1, y1) = (
        a.x.max(b.x),
        a.y.max(b.y),
        (a.x + a.width).min(b.x + b.width),
        (a.y + a.height).min(b.y + b.height),
    );
    (x1 > x0 && y1 > y0).then_some(Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

pub fn bounds(commands: &[Command]) -> Option<Rect> {
    let mut untransformed = None;
    let bounds = command_bounds(commands, &mut 0, &mut untransformed);

    match (bounds, untransformed) {
        (Some(a), Some(b)) => {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Some(Rect {
                x,
                y,
                width: (a.x + a.width).max(b.x + b.width) - x,
                height: (a.y + a.height).max(b.y + b.height) - y,
            })
        }
        (a, b) => a.or(b),
    }
}

fn join_visible(slot: &mut Option<Rect>, rect: Option<Rect>) {
    if let Some(rect) = rect.filter(|rect| rect.width > 0.0 && rect.height > 0.0) {
        *slot = Some(slot.map_or(rect, |slot_bounds| {
            let (x, y) = (slot_bounds.x.min(rect.x), slot_bounds.y.min(rect.y));
            Rect {
                x,
                y,
                width: (slot_bounds.x + slot_bounds.width).max(rect.x + rect.width) - x,
                height: (slot_bounds.y + slot_bounds.height).max(rect.y + rect.height) - y,
            }
        }));
    }
}

fn command_bounds(
    commands: &[Command],
    k: &mut usize,
    untransformed: &mut Option<Rect>,
) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    while *k < commands.len() {
        let command = &commands[*k];
        *k += 1;

        let found = match command {
            Command::Fill { rect, .. } => Some(*rect),
            Command::Path { path, clip, .. } => {
                match (path_bounds(path), clip.as_deref().map(path_bounds)) {
                    (Some(path), Some(clip)) => clip.and_then(|clip| intersect(path, clip)),
                    (path, _) => path,
                }
            }
            Command::Glyphs(list) => list_bounds(list),
            Command::Bullet { rect, .. } => Some(Rect {
                x: rect.x - 1.0,
                y: rect.y - 1.0,
                width: rect.width + 2.0,
                height: rect.height + 2.0,
            }),
            Command::Image { rect, clip, .. } => {
                clip.map_or(Some(*rect), |clip| intersect(*rect, clip))
            }
            Command::Shadow {
                clip, inset: true, ..
            } => Some(*clip),
            Command::Shadow { rect, blur, .. } => {
                let grow = (blur * 1.4).ceil() + 1.0;
                Some(Rect {
                    x: rect.x - grow,
                    y: rect.y - grow,
                    width: rect.width + 2.0 * grow,
                    height: rect.height + 2.0 * grow,
                })
            }
            Command::PushClip { rect, .. } => {
                let inside = command_bounds(commands, k, untransformed);
                inside.and_then(|inside| intersect(inside, *rect))
            }
            Command::PushLayer(layer) => {
                let reach = layer.filter_reach();
                let inside = command_bounds(commands, k, untransformed).map(|rect| Rect {
                    x: rect.x - reach,
                    y: rect.y - reach,
                    width: rect.width + 2.0 * reach,
                    height: rect.height + 2.0 * reach,
                });
                join_visible(untransformed, inside);
                match (inside, layer.transform) {
                    (Some(rect), Some(transform)) => transformed_bounds(rect, transform),
                    (inside, _) => inside,
                }
            }
            Command::Pop => break,
        };
        join_visible(&mut bounds, found);
    }

    bounds
}

fn list_bounds(list: &DisplayList) -> Option<Rect> {
    let mut ink = None;
    for rect in &list.rects {
        join_visible(
            &mut ink,
            Some(Rect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            }),
        );
    }

    for glyph in &list.glyphs {
        join_visible(
            &mut ink,
            Some(Rect {
                x: glyph.x - glyph.size * 1.5,
                y: glyph.y - glyph.size * 1.5,
                width: glyph.size * 3.0,
                height: glyph.size * 3.0,
            }),
        );
    }

    ink
}

fn transformed_bounds(
    rect: Rect,
    (matrix, (origin_x, origin_y)): ([f32; 6], (f32, f32)),
) -> Option<Rect> {
    let corners = [
        (rect.x, rect.y),
        (rect.x + rect.width, rect.y),
        (rect.x, rect.y + rect.height),
        (rect.x + rect.width, rect.y + rect.height),
    ]
    .map(|(x, y)| {
        let (x, y) = (x - origin_x, y - origin_y);
        Segment::Line(
            matrix[0] * x + matrix[2] * y + matrix[4] + origin_x,
            matrix[1] * x + matrix[3] * y + matrix[5] + origin_y,
        )
    });
    path_bounds(&corners)
}

pub trait Files {
    fn read(&self, dictionary: &str, path: &str) -> Option<Vec<u8>>;

    fn image_size(&self, dictionary: &str, path: &str) -> Option<(f64, f64)> {
        self.read(dictionary, path)
            .and_then(|bytes| super::build::image_size(&bytes))
    }
}

pub enum Command {
    Fill {
        rect: Rect,
        radii: Radii,
        fill: Fill,
    },
    Path {
        path: Vec<Segment>,
        even_odd: bool,
        anti_alias: bool,
        color: [u8; 4],
        clip: Option<Vec<Segment>>,
    },
    Glyphs(DisplayList),
    Bullet {
        shape: Bullet,
        rect: Rect,
        color: [u8; 4],
    },
    Image {
        dictionary: String,
        path: String,
        rect: Rect,
        clip: Option<Rect>,
        pixelated: bool,
        tint: Option<[u8; 4]>,
    },
    Shadow {
        rect: Rect,
        radii: Radii,
        clip: Rect,
        clip_radii: Radii,
        blur: f32,
        color: [u8; 4],
        inset: bool,
    },
    PushClip {
        rect: Rect,
        radii: Radii,
        scroll: Option<TermScroll>,
    },
    PushLayer(Layer),
    Pop,
}

pub fn rgba(color: Rgba, opacity: f32) -> [u8; 4] {
    let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
    [
        byte(color.red),
        byte(color.green),
        byte(color.blue),
        byte(color.alpha * opacity),
    ]
}

pub fn resolved_rgba(style: &ComputedStyle, color: &Color, opacity: f32) -> [u8; 4] {
    rgba(
        color.resolve(style.inherited_text.color.resolve(Rgba::BLACK)),
        opacity,
    )
}

fn radii(style: &ComputedStyle, rect: Rect, ends: [bool; 2]) -> Radii {
    let corner = |(width, height): &(LengthPercentage, LengthPercentage)| {
        (width.resolve(rect.width), height.resolve(rect.height))
    };
    let mut radii = [
        corner(&style.border.border_top_left_radius),
        corner(&style.border.border_top_right_radius),
        corner(&style.border.border_bottom_right_radius),
        corner(&style.border.border_bottom_left_radius),
    ];
    if !ends[0] {
        (radii[0], radii[3]) = ((0.0, 0.0), (0.0, 0.0));
    }

    if !ends[1] {
        (radii[1], radii[2]) = ((0.0, 0.0), (0.0, 0.0));
    }

    fit_radii(radii, rect)
}

fn fit_radii(radii: Radii, rect: Rect) -> Radii {
    let sums = [
        (radii[0].0 + radii[1].0, rect.width),
        (radii[3].0 + radii[2].0, rect.width),
        (radii[0].1 + radii[3].1, rect.height),
        (radii[1].1 + radii[2].1, rect.height),
    ];
    let f = sums
        .iter()
        .filter(|(sum, _)| *sum > 0.0)
        .map(|(sum, side)| side / sum)
        .fold(1.0f32, f32::min);

    radii.map(|(x, y)| (x * f, y * f))
}

pub fn inset(rect: Rect, radii: Radii, [top, right, bottom, left]: [f32; 4]) -> (Rect, Radii) {
    let rect = Rect {
        x: rect.x + left,
        y: rect.y + top,
        width: (rect.width - left - right).max(0.0),
        height: (rect.height - top - bottom).max(0.0),
    };
    let radii = [
        (radii[0].0 - left, radii[0].1 - top),
        (radii[1].0 - right, radii[1].1 - top),
        (radii[2].0 - right, radii[2].1 - bottom),
        (radii[3].0 - left, radii[3].1 - bottom),
    ];

    (rect, radii.map(|(x, y)| (x.max(0.0), y.max(0.0))))
}

pub fn rounded_path(rect: Rect, radii: Radii) -> Option<Path> {
    const KAPPA: f32 = 0.552_284_8;

    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
    let [top_left, top_right, bottom_right, bottom_left] = radii;
    let mut builder = PathBuilder::new();
    builder.move_to(x0 + top_left.0, y0);
    builder.line_to(x1 - top_right.0, y0);
    builder.cubic_to(
        x1 - top_right.0 * (1.0 - KAPPA),
        y0,
        x1,
        y0 + top_right.1 * (1.0 - KAPPA),
        x1,
        y0 + top_right.1,
    );
    builder.line_to(x1, y1 - bottom_right.1);
    builder.cubic_to(
        x1,
        y1 - bottom_right.1 * (1.0 - KAPPA),
        x1 - bottom_right.0 * (1.0 - KAPPA),
        y1,
        x1 - bottom_right.0,
        y1,
    );
    builder.line_to(x0 + bottom_left.0, y1);
    builder.cubic_to(
        x0 + bottom_left.0 * (1.0 - KAPPA),
        y1,
        x0,
        y1 - bottom_left.1 * (1.0 - KAPPA),
        x0,
        y1 - bottom_left.1,
    );
    builder.line_to(x0, y0 + top_left.1);
    builder.cubic_to(
        x0,
        y0 + top_left.1 * (1.0 - KAPPA),
        x0 + top_left.0 * (1.0 - KAPPA),
        y0,
        x0 + top_left.0,
        y0,
    );
    builder.close();

    builder.finish()
}

fn segments(path: &Path) -> Vec<Segment> {
    path.segments()
        .map(|segment| match segment {
            PathSegment::MoveTo(p) => Segment::Move(p.x, p.y),
            PathSegment::LineTo(p) => Segment::Line(p.x, p.y),
            PathSegment::QuadTo(a, p) => Segment::Quad(a.x, a.y, p.x, p.y),
            PathSegment::CubicTo(a, b, p) => Segment::Cubic(a.x, a.y, b.x, b.y, p.x, p.y),
            PathSegment::Close => Segment::Close,
        })
        .collect()
}

fn add_polygon(builder: &mut PathBuilder, points: &[(f32, f32)]) {
    builder.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
        builder.line_to(x, y);
    }
    builder.close();
}

fn add_border(
    rect: Rect,
    radii: Radii,
    widths: [f32; 4],
    lines: [BorderLine; 4],
    colors: [[u8; 4]; 4],
    scale: f32,
    out: &mut Vec<Command>,
) {
    let (inner, inner_radii) = inset(rect, radii, widths);
    let (Some(outer_path), Some(inner_path)) =
        (rounded_path(rect, radii), rounded_path(inner, inner_radii))
    else {
        return;
    };
    let round = radii.iter().any(|&(x, y)| x > 0.0 || y > 0.0);
    let wedges = border_wedges(rect, radii, widths);
    let mut done = [false; 4];
    for (k, &kind) in lines.iter().enumerate() {
        if widths[k] == 0.0 || done[k] {
            continue;
        }

        let color = colors[k];
        let joined = !matches!(kind, BorderLine::Dashed | BorderLine::Dotted);
        let sides: Vec<usize> = (k..4)
            .filter(|&j| {
                j == k || (joined && widths[j] > 0.0 && lines[j] == kind && colors[j] == color)
            })
            .collect();
        let mut group_wedges = PathBuilder::new();
        for &j in &sides {
            done[j] = true;
            add_polygon(&mut group_wedges, &wedges[j]);
        }

        let is_other_group = |n: usize| widths[n] > 0.0 && !sides.contains(&n);
        let is_mitered = sides
            .iter()
            .any(|&j| is_other_group((j + 1) % 4) || is_other_group((j + 3) % 4));
        let mut group = BorderGroup {
            rect,
            radii,
            widths,
            scale,
            sides,
            kind,
            color,
            wedges: group_wedges,
            is_mitered,
            out: &mut *out,
        };

        match kind {
            BorderLine::Dashed | BorderLine::Dotted if round => group.draw_rounded_dashes(),
            BorderLine::Dashed | BorderLine::Dotted => group.draw_straight_dashes(),
            _ if round || !group.is_on_device_pixels() => {
                group.draw_rings(&outer_path, &inner_path)
            }
            _ => group.draw_quads(),
        }
    }
}

fn border_wedges(rect: Rect, radii: Radii, widths: [f32; 4]) -> [[(f32, f32); 4]; 4] {
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
    let [top, right, bottom, left] = widths;
    let (top_left, top_right) = (
        (x0 + radii[0].0.max(left), y0 + radii[0].1.max(top)),
        (x1 - radii[1].0.max(right), y0 + radii[1].1.max(top)),
    );
    let (bottom_right, bottom_left) = (
        (x1 - radii[2].0.max(right), y1 - radii[2].1.max(bottom)),
        (x0 + radii[3].0.max(left), y1 - radii[3].1.max(bottom)),
    );
    let corner_or_edge = |corner, edge, width: f32| if width == 0.0 { edge } else { corner };

    [
        [
            (x0, y0),
            (x1, y0),
            corner_or_edge(top_right, (x1, top_right.1), right),
            corner_or_edge(top_left, (x0, top_left.1), left),
        ],
        [
            (x1, y0),
            (x1, y1),
            corner_or_edge(bottom_right, (bottom_right.0, y1), bottom),
            corner_or_edge(top_right, (top_right.0, y0), top),
        ],
        [
            (x1, y1),
            (x0, y1),
            corner_or_edge(bottom_left, (x0, bottom_left.1), left),
            corner_or_edge(bottom_right, (x1, bottom_right.1), right),
        ],
        [
            (x0, y1),
            (x0, y0),
            corner_or_edge(top_left, (top_left.0, y0), top),
            corner_or_edge(bottom_left, (bottom_left.0, y1), bottom),
        ],
    ]
}

struct BorderGroup<'a> {
    rect: Rect,
    radii: Radii,
    widths: [f32; 4],
    scale: f32,
    sides: Vec<usize>,
    kind: BorderLine,
    color: [u8; 4],
    wedges: PathBuilder,
    is_mitered: bool,
    out: &'a mut Vec<Command>,
}

impl BorderGroup<'_> {
    fn edges(&self) -> (f32, f32, f32, f32) {
        (
            self.rect.x,
            self.rect.y,
            self.rect.x + self.rect.width,
            self.rect.y + self.rect.height,
        )
    }

    fn width(&self) -> f32 {
        self.widths[self.sides[0]]
    }

    fn line_ranges(&self) -> &'static [(f32, f32)] {
        if self.kind == BorderLine::Double && self.width() >= 3.0 {
            &[(0.0, 1.0 / 3.0), (2.0 / 3.0, 1.0)]
        } else {
            &[(0.0, 1.0)]
        }
    }

    fn is_other_group(&self, n: usize) -> bool {
        self.widths[n] > 0.0 && !self.sides.contains(&n)
    }

    fn is_on_device_pixels(&self) -> bool {
        let (x0, y0, x1, y1) = self.edges();
        let [top, right, bottom, left] = self.widths;
        [x0, y0, x1, y1, top, right, bottom, left]
            .iter()
            .all(|v| ((v * self.scale).round() - v * self.scale).abs() < 1e-3)
    }

    fn wedge_clip(&self, needed: bool) -> Option<Vec<Segment>> {
        needed.then(|| segments(&self.wedges.clone().finish().unwrap()))
    }

    fn push_path(
        &mut self,
        path: Option<Path>,
        even_odd: bool,
        anti_alias: bool,
        clip: Option<Vec<Segment>>,
    ) {
        if let Some(path) = path {
            self.out.push(Command::Path {
                path: segments(&path),
                even_odd,
                anti_alias,
                color: self.color,
                clip,
            });
        }
    }

    fn draw_rounded_dashes(&mut self) {
        let width = self.width();
        let dash_length = if self.kind == BorderLine::Dotted {
            width
        } else {
            3.0 * width
        };
        let (center, center_radii) = inset(self.rect, self.radii, self.widths.map(|w| w / 2.0));
        let stroke = Stroke {
            width,
            dash: StrokeDash::new(vec![dash_length, dash_length], 0.0),
            ..Stroke::default()
        };
        let line = rounded_path(center, center_radii)
            .and_then(|line| line.dash(stroke.dash.as_ref()?, self.scale));
        let clip = self.wedge_clip(true);

        self.push_path(
            line.and_then(|line| line.stroke(&stroke, self.scale)),
            false,
            true,
            clip,
        );
    }

    fn draw_straight_dashes(&mut self) {
        let width = self.width();
        let (center, _) = inset(self.rect, self.radii, self.widths.map(|w| w / 2.0));
        let (x0, y0, x1, y1) = self.edges();
        let (start, end) = match self.sides[0] {
            0 => ((x0, center.y), (x1, center.y)),
            1 => ((center.x + center.width, y0), (center.x + center.width, y1)),
            2 => (
                (x1, center.y + center.height),
                (x0, center.y + center.height),
            ),
            _ => ((center.x, y1), (center.x, y0)),
        };
        let length = (end.0 - start.0).abs() + (end.1 - start.1).abs();
        let (ux, uy) = ((end.0 - start.0) / length, (end.1 - start.1) / length);
        let dotted = self.kind == BorderLine::Dotted;
        let corner = if dotted {
            width
        } else {
            (length / 3.0).max(width).min(2.0 * width)
        };
        let mut ends = PathBuilder::new();
        for (from, to) in [
            (start, (start.0 + ux * corner, start.1 + uy * corner)),
            (end, (end.0 - ux * corner, end.1 - uy * corner)),
        ] {
            ends.move_to(from.0, from.1);
            ends.line_to(to.0, to.1);
        }

        let clip = self.wedge_clip(self.is_mitered);
        self.push_path(
            ends.finish().unwrap().stroke(
                &Stroke {
                    width,
                    ..Stroke::default()
                },
                self.scale,
            ),
            false,
            false,
            clip,
        );

        let rest = length - 2.0 * corner;
        let dash_length = if dotted {
            width
        } else {
            (rest / 3.0).max(width).min(3.0 * width)
        };

        if rest <= dash_length + 1.0 {
            return;
        }

        let mut line = PathBuilder::new();
        line.move_to(start.0 + ux * corner, start.1 + uy * corner);
        line.line_to(end.0 - ux * corner, end.1 - uy * corner);

        let stroke = Stroke {
            width,
            dash: StrokeDash::new(
                vec![dash_length, dash_length],
                dash_phase(rest, dash_length),
            ),
            ..Stroke::default()
        };
        let line = stroke
            .dash
            .as_ref()
            .and_then(|dash| line.finish().unwrap().dash(dash, self.scale));
        let clip = self.wedge_clip(self.is_mitered);

        self.push_path(
            line.and_then(|line| line.stroke(&stroke, self.scale)),
            false,
            false,
            clip,
        );
    }

    fn draw_rings(&mut self, outer_path: &Path, inner_path: &Path) {
        for &(f0, f1) in self.line_ranges() {
            let (outer, outer_radii) = inset(self.rect, self.radii, self.widths.map(|w| w * f0));
            let (inner, inner_radii) = inset(self.rect, self.radii, self.widths.map(|w| w * f1));
            let outer = if f0 == 0.0 {
                Some(outer_path.clone())
            } else {
                rounded_path(outer, outer_radii)
            };
            let inner = if f1 == 1.0 {
                Some(inner_path.clone())
            } else {
                rounded_path(inner, inner_radii)
            };

            if let (Some(outer), Some(inner)) = (outer, inner) {
                let mut ring = PathBuilder::new();
                ring.push_path(&outer);
                ring.push_path(&inner);

                let clip = self.wedge_clip(self.is_mitered);
                self.push_path(ring.finish(), true, true, clip);
            }
        }
    }

    fn draw_quads(&mut self) {
        let mut quads = PathBuilder::new();
        for &(f0, f1) in self.line_ranges() {
            for &j in &self.sides {
                let quad = self.side_quad(j, f0, f1);

                if self.is_mitered {
                    add_polygon(&mut quads, &quad);
                    continue;
                }

                let (xa, xb, ya, yb) = (
                    quad[0].0.min(quad[2].0),
                    quad[0].0.max(quad[2].0),
                    quad[0].1.min(quad[2].1),
                    quad[0].1.max(quad[2].1),
                );

                if xb > xa && yb > ya {
                    self.out.push(Command::Fill {
                        rect: Rect {
                            x: xa,
                            y: ya,
                            width: xb - xa,
                            height: yb - ya,
                        },
                        radii: [(0.0, 0.0); 4],
                        fill: Fill::Color(self.color),
                    });
                }
            }
        }

        if self.is_mitered {
            self.out.push(Command::Path {
                path: segments(&quads.finish().unwrap()),
                even_odd: false,
                anti_alias: true,
                color: self.color,
                clip: None,
            });
        }
    }

    fn side_quad(&self, j: usize, f0: f32, f1: f32) -> [(f32, f32); 4] {
        let (x0, y0, x1, y1) = self.edges();
        let [top, right, bottom, left] = self.widths;
        let cut = |n: usize, f: f32| {
            if self.is_other_group(n) {
                f
            } else if j.is_multiple_of(2) {
                f0
            } else {
                f1
            }
        };

        match j {
            0 => [
                (x0 + f0 * left, y0 + f0 * top),
                (x1 - f0 * right, y0 + f0 * top),
                (x1 - cut(1, f1) * right, y0 + f1 * top),
                (x0 + cut(3, f1) * left, y0 + f1 * top),
            ],
            1 => [
                (x1 - f0 * right, y0 + cut(0, f0) * top),
                (x1 - f0 * right, y1 - cut(2, f0) * bottom),
                (x1 - f1 * right, y1 - f1 * bottom),
                (x1 - f1 * right, y0 + f1 * top),
            ],
            2 => [
                (x1 - f0 * right, y1 - f0 * bottom),
                (x0 + f0 * left, y1 - f0 * bottom),
                (x0 + cut(3, f1) * left, y1 - f1 * bottom),
                (x1 - cut(1, f1) * right, y1 - f1 * bottom),
            ],
            _ => [
                (x0 + f0 * left, y1 - cut(2, f0) * bottom),
                (x0 + f0 * left, y0 + cut(0, f0) * top),
                (x0 + f1 * left, y0 + f1 * top),
                (x0 + f1 * left, y1 - f1 * bottom),
            ],
        }
    }
}

fn dash_phase(rest: f32, dash_length: f32) -> f32 {
    let count = (rest / dash_length).floor() as i32;
    let remainder = rest - count as f32 * dash_length;

    match (count % 2 == 1, remainder > 0.0) {
        (true, true) => dash_length - remainder / 2.0,
        (true, false) => dash_length,
        (false, true) => 2.0 * dash_length - (dash_length + remainder) / 2.0,
        (false, false) => dash_length * 1.5,
    }
}

fn border_widths(style: &ComputedStyle, ends: [bool; 2]) -> [f32; 4] {
    let side = |width: f32, kind: BorderStyle| {
        if matches!(kind, BorderStyle::None | BorderStyle::Hidden) {
            0.0
        } else {
            width
        }
    };

    [
        side(style.border.border_top_width, style.border.border_top_style),
        if ends[1] {
            side(
                style.border.border_right_width,
                style.border.border_right_style,
            )
        } else {
            0.0
        },
        side(
            style.border.border_bottom_width,
            style.border.border_bottom_style,
        ),
        if ends[0] {
            side(
                style.border.border_left_width,
                style.border.border_left_style,
            )
        } else {
            0.0
        },
    ]
}

fn border_line(kind: BorderStyle) -> BorderLine {
    match kind {
        BorderStyle::Dashed => BorderLine::Dashed,
        BorderStyle::Dotted => BorderLine::Dotted,
        BorderStyle::Double => BorderLine::Double,
        BorderStyle::Groove => BorderLine::Groove,
        BorderStyle::Ridge => BorderLine::Ridge,
        BorderStyle::Inset => BorderLine::Inset,
        BorderStyle::Outset => BorderLine::Outset,
        _ => BorderLine::Solid,
    }
}

fn gradient(
    style: &ComputedStyle,
    gradient: &CssGradient,
    rect: Rect,
    opacity: f32,
) -> Option<GradientFill> {
    let (length, matrix) = match &gradient.shape {
        GradientShape::Linear(direction) => linear_matrix(direction, rect),
        GradientShape::Radial {
            is_circle,
            size,
            center,
        } => radial_matrix(*is_circle, size, center, rect),
    };
    let stops = color_stops(style, &gradient.stops, length, opacity)?;
    let period = stops[stops.len() - 1].0 - stops[0].0;
    let repeats = gradient.is_repeating && period > 0.0;
    let (matrix, stops) = match repeats {
        true => (scale_matrix(matrix, period), one_period(&stops, period)),
        false => (matrix, stops),
    };

    Some(GradientFill {
        radial: matches!(gradient.shape, GradientShape::Radial { .. }),
        repeats,
        matrix,
        stops,
    })
}

fn scale_matrix([a, b, c, d, e, f]: [f32; 6], scale: f32) -> [f32; 6] {
    [a * scale, b * scale, c * scale, d * scale, e, f]
}

fn one_period(stops: &[(f32, [u8; 4])], period: f32) -> Vec<(f32, [u8; 4])> {
    let start = stops[0].0.rem_euclid(period);
    let tiled: Vec<(f32, [u8; 4])> = [start - period, start]
        .iter()
        .flat_map(|&offset| {
            stops
                .iter()
                .map(move |&(position, color)| ((position - stops[0].0 + offset) / period, color))
        })
        .collect();

    let mut out = vec![(0.0, color_at(&tiled, 0.0))];
    out.extend(tiled.iter().copied().filter(|&(t, _)| t > 0.0 && t < 1.0));
    out.push((1.0, color_at(&tiled, 1.0)));
    out
}

fn color_at(stops: &[(f32, [u8; 4])], t: f32) -> [u8; 4] {
    let after = stops.partition_point(|&(position, _)| position <= t);
    let (p0, c0) = stops[after.saturating_sub(1)];
    let (p1, c1) = stops[after.min(stops.len() - 1)];
    let mix = if p1 > p0 { (t - p0) / (p1 - p0) } else { 0.0 };
    std::array::from_fn(|k| (c0[k] as f32 + (c1[k] as f32 - c0[k] as f32) * mix).round() as u8)
}

fn linear_matrix(direction: &GradientDirection, rect: Rect) -> (f32, [f32; 6]) {
    let (dx, dy) = match direction {
        GradientDirection::Angle(angle) => (angle.to_radians().sin(), -angle.to_radians().cos()),
        GradientDirection::Corner(horizontal, vertical) => {
            let diagonal = rect.width.hypot(rect.height);
            (
                *horizontal as f32 * rect.height / diagonal,
                *vertical as f32 * rect.width / diagonal,
            )
        }
    };
    let length = (rect.width * dx).abs() + (rect.height * dy).abs();

    (
        length,
        [
            dx * length,
            dy * length,
            -dy * length,
            dx * length,
            rect.x + rect.width / 2.0 - dx * length / 2.0,
            rect.y + rect.height / 2.0 - dy * length / 2.0,
        ],
    )
}

fn radial_matrix(
    is_circle: bool,
    size: &RadialSize,
    center: &Point,
    rect: Rect,
) -> (f32, [f32; 6]) {
    let (cx, cy) = (center.0.resolve(rect.width), center.1.resolve(rect.height));
    let (near, far) = (
        (cx.min(rect.width - cx), cy.min(rect.height - cy)),
        (cx.max(rect.width - cx), cy.max(rect.height - cy)),
    );
    let (rx, ry) = match (size, is_circle) {
        (RadialSize::ClosestSide, true) => (near.0.min(near.1), near.0.min(near.1)),
        (RadialSize::FarthestSide, true) => (far.0.max(far.1), far.0.max(far.1)),
        (RadialSize::ClosestCorner, true) => (near.0.hypot(near.1), near.0.hypot(near.1)),
        (RadialSize::FarthestCorner, true) => (far.0.hypot(far.1), far.0.hypot(far.1)),
        (RadialSize::ClosestSide, false) => near,
        (RadialSize::FarthestSide, false) => far,
        (RadialSize::ClosestCorner, false) => (
            near.0 * std::f32::consts::SQRT_2,
            near.1 * std::f32::consts::SQRT_2,
        ),
        (RadialSize::FarthestCorner, false) => (
            far.0 * std::f32::consts::SQRT_2,
            far.1 * std::f32::consts::SQRT_2,
        ),
        (RadialSize::Explicit(width, _), true) => {
            (width.resolve(rect.width), width.resolve(rect.width))
        }
        (RadialSize::Explicit(width, height), false) => {
            (width.resolve(rect.width), height.resolve(rect.height))
        }
    };

    (
        rx,
        [
            rx.max(1e-3),
            0.0,
            0.0,
            ry.max(1e-3),
            rect.x + cx,
            rect.y + cy,
        ],
    )
}

fn color_stops(
    style: &ComputedStyle,
    items: &[(Color, Option<LengthPercentage>)],
    length: f32,
    opacity: f32,
) -> Option<Vec<(f32, [u8; 4])>> {
    let mut stops: Vec<(Option<f32>, [u8; 4])> = items
        .iter()
        .map(|(color, position)| {
            let offset = position.map(|position| position.resolve(length) / length.max(1e-3));
            (offset, resolved_rgba(style, color, opacity))
        })
        .collect();
    let last = stops.len().checked_sub(1)?;
    stops[0].0.get_or_insert(0.0);
    stops[last].0.get_or_insert(1.0);
    let mut previous = 0.0f32;
    for stop in &mut stops {
        if let Some(position) = &mut stop.0 {
            *position = position.max(previous);
            previous = *position;
        }
    }
    let mut k = 0;
    while k < last {
        let next = (k + 1..=last).find(|&j| stops[j].0.is_some()).unwrap();
        let (a, b) = (stops[k].0.unwrap(), stops[next].0.unwrap());

        for (j, stop) in stops.iter_mut().enumerate().take(next).skip(k + 1) {
            stop.0 = Some(a + (b - a) * (j - k) as f32 / (next - k) as f32);
        }

        k = next;
    }
    Some(
        stops
            .into_iter()
            .map(|(position, color)| (position.unwrap(), color))
            .collect(),
    )
}

fn clip_circle(style: &ComputedStyle, rect: Rect) -> Option<(f32, f32, f32)> {
    let ClipPath::Circle(radius, center) = &style.effects.clip_path else {
        return None;
    };
    let (cx, cy) = (center.0.resolve(rect.width), center.1.resolve(rect.height));
    let radius = match radius {
        ShapeRadius::Length(length) => length.resolve(
            (rect.width * rect.width + rect.height * rect.height).sqrt() / std::f32::consts::SQRT_2,
        ),
        ShapeRadius::ClosestSide => cx.min(rect.width - cx).min(cy).min(rect.height - cy),
        ShapeRadius::FarthestSide => cx.max(rect.width - cx).max(cy).max(rect.height - cy),
    };
    Some((rect.x + cx, rect.y + cy, radius.max(0.0)))
}

fn filter(style: &ComputedStyle, filter: &CssFilter) -> Option<LayerFilter> {
    Some(match filter {
        CssFilter::Brightness(amount) => LayerFilter::Brightness(*amount),
        CssFilter::Contrast(amount) => LayerFilter::Contrast(*amount),
        CssFilter::Grayscale(amount) => LayerFilter::Grayscale(*amount),
        CssFilter::Invert(amount) => LayerFilter::Invert(*amount),
        CssFilter::Sepia(amount) => LayerFilter::Sepia(*amount),
        CssFilter::Saturate(amount) => LayerFilter::Saturate(*amount),
        CssFilter::HueRotate(angle) => LayerFilter::HueRotate(angle.to_radians()),
        CssFilter::Opacity(amount) => LayerFilter::Opacity(*amount),
        CssFilter::Blur(deviation) => LayerFilter::Blur(*deviation),
        CssFilter::DropShadow(shadow) => LayerFilter::DropShadow {
            offset: (shadow.x, shadow.y),
            deviation: shadow.blur / 2.0,
            color: resolved_rgba(style, &shadow.color, 1.0),
        },
        CssFilter::Url(_) => return None,
    })
}

fn add_text_shadows(
    document: &PopupDocument,
    run: &LaidRun,
    rect: Rect,
    glyphs: &[display::GlyphItem],
    out: &mut Vec<Command>,
) {
    let shadowed: Vec<(Range<u32>, Arc<ComputedStyle>)> = run
        .tree
        .paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.spans)
        .filter_map(|span| Some((span.text.clone(), shadow_style(document, run, span)?)))
        .collect();
    let Some(count) = shadowed
        .iter()
        .map(|(_, style)| style.inherited_text.text_shadow.len())
        .max()
    else {
        return;
    };

    for layer in (0..count).rev() {
        let mut copies: Vec<(f32, display::GlyphItem)> = glyphs
            .iter()
            .filter_map(|glyph| {
                let (_, style) = shadowed
                    .iter()
                    .find(|(text, _)| text.contains(&glyph.text.start))?;
                let shadow = style.inherited_text.text_shadow.get(layer)?;
                let color = resolved_rgba(style, &shadow.color, glyph.color[3] as f32 / 255.0);
                Some((
                    shadow.blur,
                    display::GlyphItem {
                        x: glyph.x + shadow.x,
                        y: glyph.y + shadow.y,
                        line_top: glyph.line_top + shadow.y,
                        color,
                        ..glyph.clone()
                    },
                ))
            })
            .collect();
        copies.sort_by(|a, b| a.0.total_cmp(&b.0));

        let mut copies = copies.into_iter().peekable();
        while let Some((blur, glyph)) = copies.next() {
            let mut glyphs = vec![glyph];
            while let Some((_, glyph)) = copies.next_if(|(other, _)| *other == blur) {
                glyphs.push(glyph);
            }
            add_shadow_glyphs(rect, blur, glyphs, out);
        }
    }
}

fn is_outside(
    document: &PopupDocument,
    run: &LaidRun,
    rect: Rect,
    (top, bottom): (f32, f32),
) -> bool {
    let mut spans = run
        .tree
        .paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.spans);
    let reach = spans
        .clone()
        .map(|span| span.style.font_size * 1.5 + span.relative_offset.1.abs() + span.shift.abs())
        .fold(0.0, f32::max);
    (rect.y + rect.height + reach < top || rect.y - reach > bottom)
        && spans.all(|span| shadow_style(document, run, span).is_none())
}

fn shadow_style(
    document: &PopupDocument,
    run: &LaidRun,
    span: &crate::tree::Span,
) -> Option<Arc<ComputedStyle>> {
    let node = run.element_node(span.element)?;
    document
        .computed_style(node)
        .or_else(|| document.computed_style(document.parent(node)?))
        .filter(|style| !style.inherited_text.text_shadow.is_empty())
}

fn add_shadow_glyphs(
    rect: Rect,
    blur: f32,
    glyphs: Vec<display::GlyphItem>,
    out: &mut Vec<Command>,
) {
    let list = Command::Glyphs(DisplayList {
        rects: Vec::new(),
        glyphs,
        images: Vec::new(),
        reading_bars: Vec::new(),
    });
    if blur == 0.0 {
        out.push(list);
        return;
    }

    out.push(Command::PushLayer(Layer {
        rect,
        opacity: 1.0,
        filters: vec![LayerFilter::Blur(blur / 2.0)],
        clip_circle: None,
        mask_image: None,
        transform: None,
    }));
    out.push(list);
    out.push(Command::Pop);
}

fn add_shadows(
    style: &ComputedStyle,
    RoundedRect { rect, radii }: RoundedRect,
    widths: [f32; 4],
    is_inset: bool,
    opacity: f32,
    scale: f32,
    out: &mut Vec<Command>,
) {
    let snap = |v: f32| (v * scale).round() / scale;
    for shadow in style
        .effects
        .box_shadow
        .iter()
        .rev()
        .filter(|shadow| shadow.is_inset == is_inset)
    {
        let (dx, dy, blur, spread) = (shadow.x, shadow.y, shadow.blur, shadow.spread);
        if dx == 0.0 && dy == 0.0 && blur == 0.0 && spread == 0.0 {
            continue;
        }
        let color = resolved_rgba(style, &shadow.color, opacity);
        let (shadow_rect, shadow_radii, clip, clip_radii) = if is_inset {
            let (clip, clip_radii) = inset(rect, radii, widths);
            let (hole, hole_radii) = inset(rect, radii, widths.map(|w| w + spread));
            (hole, hole_radii, clip, clip_radii)
        } else {
            let grow = |side: f32| {
                if spread < 0.0 {
                    spread.max(-side / 2.0)
                } else {
                    spread
                }
            };
            let (gx, gy) = (grow(rect.width), grow(rect.height));
            let shadow_rect = Rect {
                x: rect.x - gx,
                y: rect.y - gy,
                width: rect.width + 2.0 * gx,
                height: rect.height + 2.0 * gy,
            };
            let grown = radii.map(|(x, y)| {
                if x > 0.0 && y > 0.0 {
                    ((x + gx).max(0.0), (y + gy).max(0.0))
                } else {
                    (x, y)
                }
            });

            (shadow_rect, fit_radii(grown, shadow_rect), rect, radii)
        };
        let shadow = Rect {
            x: snap(shadow_rect.x + dx),
            y: snap(shadow_rect.y + dy),
            ..shadow_rect
        };
        out.push(Command::Shadow {
            rect: shadow,
            radii: shadow_radii,
            clip,
            clip_radii,
            blur,
            color,
            inset: is_inset,
        });
    }
}

fn add_box_decorations(
    style: &ComputedStyle,
    rect: Rect,
    ends: [bool; 2],
    opacity: f32,
    scale: f32,
    out: &mut Vec<Command>,
) {
    let radii = radii(style, rect, ends);
    let widths = border_widths(style, ends);
    let border_box = RoundedRect { rect, radii };
    add_shadows(style, border_box, widths, false, opacity, scale, out);
    let images = &style.background.background_image;
    let layer_box = |list: &[BackgroundBox], layer: usize| {
        background_box(style, list[layer % list.len()], rect, radii, widths)
    };
    let clips = &style.background.background_clip;

    let background = resolved_rgba(style, &style.background.background_color, opacity);
    if background[3] != 0 {
        let (rect, radii) = layer_box(clips, images.len() - 1);
        out.push(Command::Fill {
            rect,
            radii,
            fill: Fill::Color(background),
        });
    }

    for (layer, image) in images.iter().enumerate().rev() {
        let Image::Gradient(css_gradient) = image else {
            continue;
        };
        let area = layer_box(&style.background.background_origin, layer).0;
        let (clip, clip_radii) = layer_box(clips, layer);
        let fills: Vec<Command> = background_tiles(style, layer, area, clip)
            .into_iter()
            .filter_map(|tile| {
                let gradient = gradient(style, css_gradient, tile, opacity)?;
                Some(Command::Fill {
                    rect: intersection(tile, clip)?,
                    radii: [(0.0, 0.0); 4],
                    fill: Fill::Gradient(gradient),
                })
            })
            .collect();

        if !fills.is_empty() {
            out.push(Command::PushClip {
                rect: clip,
                radii: clip_radii,
                scroll: None,
            });
            out.extend(fills);
            out.push(Command::Pop);
        }
    }
    add_shadows(style, border_box, widths, true, opacity, scale, out);
    if widths == [0.0; 4] {
        return;
    }
    let collapsed = style.inherited_box.border_collapse == BorderCollapse::Collapse
        && matches!(
            style.layout.display.inside(),
            DisplayInside::Table
                | DisplayInside::TableRowGroup
                | DisplayInside::TableHeaderGroup
                | DisplayInside::TableFooterGroup
                | DisplayInside::TableRow
                | DisplayInside::TableCell
        );
    let rect = if collapsed {
        Rect {
            x: rect.x - widths[3] / 2.0,
            y: rect.y - widths[0] / 2.0,
            width: rect.width + (widths[1] + widths[3]) / 2.0,
            height: rect.height + (widths[0] + widths[2]) / 2.0,
        }
    } else {
        rect
    };
    let lines = [
        style.border.border_top_style,
        style.border.border_right_style,
        style.border.border_bottom_style,
        style.border.border_left_style,
    ]
    .map(border_line);
    let colors = [
        &style.border.border_top_color,
        &style.border.border_right_color,
        &style.border.border_bottom_color,
        &style.border.border_left_color,
    ];
    let colors = colors.map(|color| resolved_rgba(style, color, opacity));
    add_shaded_border(rect, radii, widths, lines, colors, scale, out);
}

fn add_shaded_border(
    rect: Rect,
    radii: Radii,
    widths: [f32; 4],
    lines: [BorderLine; 4],
    colors: [[u8; 4]; 4],
    scale: f32,
    out: &mut Vec<Command>,
) {
    let sides = [0, 1, 2, 3];
    let outer = sides.map(|k| shade(lines[k], k, colors[k], false));
    add_border(
        rect,
        radii,
        widths,
        outer.map(|(line, _)| line),
        outer.map(|(_, color)| color),
        scale,
        out,
    );

    let is_split = |k: usize| matches!(lines[k], BorderLine::Groove | BorderLine::Ridge);
    if !sides.iter().any(|&k| is_split(k)) {
        return;
    }

    let halves = sides.map(|k| match is_split(k) {
        true => (widths[k] / 2.0 * 64.0).floor() / 64.0,
        false => 0.0,
    });
    let (inner, inner_radii) = inset(rect, radii, halves);
    let inner_widths = sides.map(|k| match is_split(k) {
        true => widths[k] - halves[k],
        false => 0.0,
    });
    let shades = sides.map(|k| shade(lines[k], k, colors[k], true));
    add_border(
        inner,
        inner_radii,
        inner_widths,
        shades.map(|(line, _)| line),
        shades.map(|(_, color)| color),
        scale,
        out,
    );
}

fn shade(line: BorderLine, side: usize, color: [u8; 4], is_inner: bool) -> (BorderLine, [u8; 4]) {
    let is_inset = match (line, is_inner) {
        (BorderLine::Inset, _) | (BorderLine::Groove, false) | (BorderLine::Ridge, true) => true,
        (BorderLine::Outset, _) | (BorderLine::Groove, true) | (BorderLine::Ridge, false) => false,
        _ => return (line, color),
    };
    let darkens = (side == 0 || side == 3) == is_inset;
    let luminance = relative_luminance(color);

    let shaded = if luminance <= 0.014443844 {
        match darkens {
            true => lightened(color),
            false => lightened(lightened(color)),
        }
    } else if darkens {
        darkened(color)
    } else if luminance > 0.83077 {
        color
    } else {
        lightened(color)
    };
    (BorderLine::Solid, shaded)
}

fn relative_luminance(color: [u8; 4]) -> f32 {
    let linear = |byte: u8| {
        let c = byte as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color[0]) + 0.7152 * linear(color[1]) + 0.0722 * linear(color[2])
}

fn scaled(color: [u8; 4], multiplier: f32) -> [u8; 4] {
    let channel = |byte: u8| (byte as f32 * multiplier).round().min(255.0) as u8;
    [
        channel(color[0]),
        channel(color[1]),
        channel(color[2]),
        color[3],
    ]
}

fn lightened(color: [u8; 4]) -> [u8; 4] {
    let brightest = color[..3].iter().copied().max().unwrap() as f32 / 255.0;
    if brightest == 0.0 {
        return [84, 84, 84, color[3]];
    }
    scaled(color, (brightest + 0.33).min(1.0) / brightest)
}

fn darkened(color: [u8; 4]) -> [u8; 4] {
    let brightest = color[..3].iter().copied().max().unwrap() as f32 / 255.0;
    scaled(color, ((brightest - 0.33) / brightest).max(0.0))
}

fn background_box(
    style: &ComputedStyle,
    kind: BackgroundBox,
    rect: Rect,
    radii: Radii,
    widths: [f32; 4],
) -> (Rect, Radii) {
    match kind {
        BackgroundBox::BorderBox => (rect, radii),
        BackgroundBox::PaddingBox => inset(rect, radii, widths),
        BackgroundBox::ContentBox => {
            let paddings = [
                &style.padding.padding_top,
                &style.padding.padding_right,
                &style.padding.padding_bottom,
                &style.padding.padding_left,
            ]
            .map(|padding| padding.resolve(rect.width));
            inset(
                rect,
                radii,
                std::array::from_fn(|k| widths[k] + paddings[k]),
            )
        }
    }
}

fn background_tiles(style: &ComputedStyle, layer: usize, area: Rect, painted: Rect) -> Vec<Rect> {
    let pick = |count: usize| layer % count;
    let size = &style.background.background_size[pick(style.background.background_size.len())];
    let x =
        &style.background.background_position_x[pick(style.background.background_position_x.len())];
    let y =
        &style.background.background_position_y[pick(style.background.background_position_y.len())];
    let repeat =
        &style.background.background_repeat[pick(style.background.background_repeat.len())];

    let resolve = |length: &Option<LengthPercentage>, basis: f32| {
        length.map_or(basis, |length| length.resolve(basis))
    };
    let (width, height) = match size {
        BackgroundSize::Explicit(width, height) => {
            (resolve(width, area.width), resolve(height, area.height))
        }
        _ => (area.width, area.height),
    };
    let (width, height) = (
        rounded(width, area.width, repeat.0),
        rounded(height, area.height, repeat.1),
    );
    let left = area.x + x.resolve(area.width - width);
    let top = area.y + y.resolve(area.height - height);

    let columns = tile_starts(
        (left, width, repeat.0),
        (area.x, area.width),
        (painted.x, painted.x + painted.width),
    );
    let rows = tile_starts(
        (top, height, repeat.1),
        (area.y, area.height),
        (painted.y, painted.y + painted.height),
    );
    rows.iter()
        .flat_map(|&y| {
            columns.iter().map(move |&x| Rect {
                x,
                y,
                width,
                height,
            })
        })
        .collect()
}

fn rounded(size: f32, area: f32, repeat: Repeat) -> f32 {
    match repeat {
        Repeat::Round if size > 0.0 => area / (area / size).round().max(1.0),
        _ => size,
    }
}

fn tile_starts(
    (start, size, repeat): (f32, f32, Repeat),
    (area_start, area_size): (f32, f32),
    (from, to): (f32, f32),
) -> Vec<f32> {
    let fitting = || (area_size / size).floor();
    let (start, step) = match repeat {
        Repeat::NoRepeat => return vec![start],
        _ if size <= 0.0 => return vec![start],
        Repeat::Space if fitting() < 2.0 => return vec![start],
        Repeat::Space => (
            area_start,
            size + (area_size - fitting() * size) / (fitting() - 1.0),
        ),
        _ => (start, size),
    };

    let first = start - ((start - from) / step).ceil() * step;
    (0..)
        .map(|k| first + k as f32 * step)
        .take_while(|&position| position < to)
        .collect()
}

fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let (left, top) = (a.x.max(b.x), a.y.max(b.y));
    let (right, bottom) = (
        (a.x + a.width).min(b.x + b.width),
        (a.y + a.height).min(b.y + b.height),
    );

    (right > left && bottom > top).then_some(Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

fn add_outline(style: &ComputedStyle, rect: Rect, scale: f32, out: &mut Vec<Command>) {
    let width = style.outline.outline_width;

    if width == 0.0 || style.outline.outline_style == OutlineStyle::None {
        return;
    }

    let grow = style.outline.outline_offset + width / 2.0;
    let stroke_rect = Rect {
        x: rect.x - grow,
        y: rect.y - grow,
        width: rect.width + 2.0 * grow,
        height: rect.height + 2.0 * grow,
    };
    let radii = radii(style, rect, [true; 2]).map(|(x, y)| {
        if x > 0.0 && y > 0.0 {
            (x + grow, y + grow)
        } else {
            (x, y)
        }
    });

    if let Some(path) = rounded_path(stroke_rect, radii).and_then(|center_line| {
        center_line.stroke(
            &Stroke {
                width,
                ..Stroke::default()
            },
            scale,
        )
    }) {
        out.push(Command::Path {
            path: segments(&path),
            even_odd: false,
            anti_alias: true,
            color: resolved_rgba(style, &style.outline.outline_color, 1.0),
            clip: None,
        });
    }
}

fn add_image(
    document: &PopupDocument,
    popup: &Popup,
    id: usize,
    style: &ComputedStyle,
    rect: Rect,
    out: &mut Vec<Command>,
) {
    let dom = &document.dom;
    let mut link = dom.nodes[id].parent;
    while let Some(node) = link.filter(|&node| !dom.has_attribute(node, "data-path")) {
        link = dom.nodes[node].parent;
    }
    let Some(link) = link else { return };
    let attribute = |name: &str| {
        dom.nodes[link]
            .element()
            .and_then(|element| element.attribute(name))
            .unwrap_or("")
            .to_string()
    };
    let size = |name: &str| {
        dom.nodes[id]
            .element()
            .and_then(|element| element.attribute(name))
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|&value| value > 0.0)
    };
    let clip = rect;
    let rect = match (size("width"), size("height")) {
        (Some(width), Some(height)) => {
            let (contain, cover) = (
                (rect.width / width).min(rect.height / height),
                (rect.width / width).max(rect.height / height),
            );
            let scale = match style.layout.object_fit {
                ObjectFit::Fill => None,
                ObjectFit::Contain => Some(contain),
                ObjectFit::Cover => Some(cover),
                ObjectFit::None => Some(1.0),
                ObjectFit::ScaleDown => Some(contain.min(1.0)),
            };
            scale.map_or(rect, |scale| Rect {
                x: rect.x + (rect.width - width * scale) / 2.0,
                y: rect.y + (rect.height - height * scale) / 2.0,
                width: width * scale,
                height: height * scale,
            })
        }
        _ => rect,
    };
    let tint = (attribute("data-appearance") == "monochrome").then(|| {
        rgba(
            document
                .custom_color(popup, id, "--text-color")
                .unwrap_or(Rgba::BLACK),
            1.0,
        )
    });
    let pixelated = matches!(
        style.inherited_box.image_rendering,
        ImageRendering::Pixelated | ImageRendering::CrispEdges
    );
    let clip = (rect.width > clip.width || rect.height > clip.height).then_some(clip);
    out.push(Command::Image {
        dictionary: attribute("data-dictionary"),
        path: attribute("data-path"),
        rect,
        clip,
        pixelated,
        tint,
    });
}

fn transform_matrix(transforms: &[Transform], rect: Rect) -> [f32; 6] {
    let multiply = |m: [f32; 6], n: [f32; 6]| {
        [
            m[0] * n[0] + m[2] * n[1],
            m[1] * n[0] + m[3] * n[1],
            m[0] * n[2] + m[2] * n[3],
            m[1] * n[2] + m[3] * n[3],
            m[0] * n[4] + m[2] * n[5] + m[4],
            m[1] * n[4] + m[3] * n[5] + m[5],
        ]
    };
    transforms
        .iter()
        .map(|transform| match transform {
            Transform::Translate(x, y) => [
                1.0,
                0.0,
                0.0,
                1.0,
                x.resolve(rect.width),
                y.resolve(rect.height),
            ],
            Transform::Scale(x, y) => [*x, 0.0, 0.0, *y, 0.0, 0.0],
            Transform::Rotate(angle) => {
                let (sin, cos) = angle.to_radians().sin_cos();
                [cos, sin, -sin, cos, 0.0, 0.0]
            }
            Transform::Skew(x, y) => [
                1.0,
                y.to_radians().tan(),
                x.to_radians().tan(),
                1.0,
                0.0,
                0.0,
            ],
            Transform::Matrix(values) => *values,
        })
        .fold([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], multiply)
}

fn layer(style: &ComputedStyle, rect: Rect, icons: &FxHashMap<String, Arc<[u8]>>) -> Layer {
    let filters = style
        .effects
        .filter
        .iter()
        .filter_map(|css_filter| filter(style, css_filter))
        .collect();
    let mut layer = Layer {
        rect,
        opacity: style.effects.opacity,
        filters,
        clip_circle: clip_circle(style, rect),
        mask_image: None,
        transform: None,
    };

    for image in style.effects.mask_image.iter() {
        if let Image::Url(url) = image {
            let name = url
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .rsplit('/')
                .next();
            layer.mask_image = name
                .and_then(|name| icons.get(name).cloned())
                .or(layer.mask_image);
        }
    }

    if !style.effects.transform.is_empty() {
        let origin = &style.effects.transform_origin;
        let origin_x = rect.x + origin.0.resolve(rect.width);
        let origin_y = rect.y + origin.1.resolve(rect.height);
        layer.transform = Some((
            transform_matrix(&style.effects.transform, rect),
            (origin_x, origin_y),
        ));
    }

    layer
}

impl PopupLayout {
    pub fn draw_commands(
        &self,
        document: &PopupDocument,
        popup: &Popup,
        origin: (f32, f32),
    ) -> Vec<Command> {
        let everywhere = (f32::NEG_INFINITY, f32::INFINITY);
        self.draw_commands_within(document, popup, origin, everywhere)
    }

    pub fn draw_commands_within(
        &self,
        document: &PopupDocument,
        popup: &Popup,
        (left, top): (f32, f32),
        visible: (f32, f32),
    ) -> Vec<Command> {
        let scale = popup.device.scale;
        let settings = Settings {
            page_width: 1.0e6,
            page_height: 1.0e6,
            vertical_writing: false,
            ..Settings::default()
        };
        let offset = |rect: Rect| Rect {
            x: rect.x + left,
            y: rect.y + top,
            ..rect
        };
        let snap = |rect: Rect| {
            let rect = offset(rect);
            let (x, y) = (
                (rect.x * scale).round() / scale,
                (rect.y * scale).round() / scale,
            );
            Rect {
                x,
                y,
                width: ((rect.x + rect.width) * scale).round() / scale - x,
                height: ((rect.y + rect.height) * scale).round() / scale - y,
            }
        };
        let mut out = Vec::new();
        let mut moves = Vec::new();
        for paint in &self.paint {
            match *paint {
                Paint::Box(id, rect, ends, opacity) => {
                    let Some(style) = document.computed_style(id) else {
                        continue;
                    };
                    if style.layout.display.is_none() {
                        continue;
                    }

                    add_box_decorations(&style, snap(rect), ends, opacity, scale, &mut out);
                    add_outline(&style, snap(rect), scale, &mut out);
                    if document.dom.tag(id) == "canvas" {
                        add_image(document, popup, id, &style, snap(rect), &mut out);
                    }
                }
                Paint::GeneratedBox(node, pseudo, rect) => {
                    let Some(style) = document.pseudo_style(node, pseudo) else {
                        continue;
                    };

                    add_box_decorations(&style, snap(rect), [true; 2], 1.0, scale, &mut out);
                    add_outline(&style, snap(rect), scale, &mut out);
                }
                Paint::Run(k) => {
                    let (rect, run) = &self.runs[k];
                    if !moves.contains(&true) && is_outside(document, run, offset(*rect), visible) {
                        continue;
                    }
                    let is_vertical = run
                        .layout
                        .flow
                        .lines
                        .first()
                        .is_some_and(|line| line.vertical);
                    let vertical_settings = is_vertical.then(|| Settings {
                        vertical_writing: true,
                        page_width: rect.width,
                        ..settings.clone()
                    });
                    let page = display::page(
                        &run.tree,
                        &run.layout,
                        vertical_settings.as_ref().unwrap_or(&settings),
                        0,
                    );
                    let page_shift = run.layout.pages[0] - run.layout.origin;
                    let (dx, dy) = if is_vertical {
                        (rect.x + left + page_shift, top + rect.y)
                    } else {
                        (rect.x + left, top + rect.y + page_shift)
                    };

                    let glyphs: Vec<display::GlyphItem> = page
                        .glyphs
                        .into_iter()
                        .map(|glyph| display::GlyphItem {
                            x: glyph.x + dx,
                            y: glyph.y + dy,
                            line_top: glyph.line_top + dy,
                            ..glyph
                        })
                        .collect();
                    add_text_shadows(document, run, offset(*rect), &glyphs, &mut out);
                    out.push(Command::Glyphs(DisplayList {
                        rects: page
                            .rects
                            .into_iter()
                            .map(|rect_item| display::RectItem {
                                x: rect_item.x + dx,
                                y: rect_item.y + dy,
                                ..rect_item
                            })
                            .collect(),
                        glyphs,
                        images: Vec::new(),
                        reading_bars: Vec::new(),
                    }));
                }
                Paint::Bullet(k) => {
                    let (id, rect, list_style_type) = &self.bullets[k];
                    let color = rgba(
                        document
                            .marker_style(*id)
                            .or_else(|| document.computed_style(*id))
                            .unwrap()
                            .inherited_text
                            .color
                            .resolve(Rgba::BLACK),
                        1.0,
                    );
                    let shape = match list_style_type.as_str() {
                        "square" => Bullet::Square,
                        "circle" => Bullet::Circle,
                        _ => Bullet::Disc,
                    };
                    out.push(Command::Bullet {
                        shape,
                        rect: offset(*rect),
                        color,
                    });
                }
                Paint::PushLayer(id, rect) => {
                    let style = document.computed_style(id).unwrap();
                    moves.push(
                        !style.effects.transform.is_empty() || !style.effects.filter.is_empty(),
                    );
                    out.push(Command::PushLayer(layer(&style, snap(rect), &popup.icons)));
                }
                Paint::PushClip(id, rect) => {
                    let (style, rect) = (document.computed_style(id).unwrap(), snap(rect));
                    let (rect, radii) = inset(
                        rect,
                        radii(&style, rect, [true; 2]),
                        border_widths(&style, [true; 2]),
                    );
                    moves.push(false);
                    out.push(Command::PushClip {
                        rect,
                        radii,
                        scroll: self.term_scroll_of(id),
                    });
                }
                Paint::Pop => {
                    moves.pop();
                    out.push(Command::Pop);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borders_become_rectangles_and_paths() {
        let rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 50.0,
        };
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let draw =
            |radii: Radii, widths: [f32; 4], lines: [BorderLine; 4], colors: [[u8; 4]; 4]| {
                let mut out = Vec::new();
                add_border(rect, radii, widths, lines, colors, 2.0, &mut out);
                out
            };
        let square = [(0.0, 0.0); 4];
        let sides = draw(
            square,
            [2.0, 1.0, 2.0, 1.0],
            [BorderLine::Solid; 4],
            [red; 4],
        );
        let rects: Vec<_> = sides
            .iter()
            .map(|command| match command {
                Command::Fill {
                    rect,
                    fill: Fill::Color(_),
                    ..
                } => (rect.x, rect.y, rect.width, rect.height),
                _ => panic!(),
            })
            .collect();

        assert_eq!(
            rects,
            [
                (10.0, 20.0, 100.0, 2.0),
                (109.0, 22.0, 1.0, 46.0),
                (10.0, 68.0, 100.0, 2.0),
                (10.0, 22.0, 1.0, 46.0)
            ]
        );

        let double = draw(
            square,
            [3.0, 0.0, 0.0, 0.0],
            [BorderLine::Double; 4],
            [red; 4],
        );
        assert!(matches!(
            double[..],
            [
                Command::Fill {
                    rect: Rect {
                        y: 20.0,
                        height: 1.0,
                        ..
                    },
                    ..
                },
                Command::Fill {
                    rect: Rect {
                        y: 22.0,
                        height: 1.0,
                        ..
                    },
                    ..
                }
            ]
        ));

        let mitered = draw(
            square,
            [2.0, 2.0, 0.0, 0.0],
            [BorderLine::Solid; 4],
            [red, blue, red, red],
        );
        let top_wedge = |path: &[Segment]| {
            matches!(
                path,
                [
                    Segment::Move(10.0, 20.0),
                    Segment::Line(110.0, 20.0),
                    Segment::Line(108.0, 22.0),
                    Segment::Line(10.0, 22.0),
                    Segment::Close
                ]
            )
        };

        assert!(
            matches!(&mitered[..], [Command::Path { path, clip: None, anti_alias: true, .. }, Command::Path { .. }] if top_wedge(path))
        );

        let round = draw([(8.0, 8.0); 4], [2.0; 4], [BorderLine::Solid; 4], [red; 4]);
        assert!(matches!(
            round[..],
            [Command::Path {
                even_odd: true,
                clip: None,
                ..
            }]
        ));

        let dotted = draw(square, [2.0; 4], [BorderLine::Dotted; 4], [red; 4]);
        assert_eq!(dotted.len(), 8);
        assert!(dotted.iter().all(|command| matches!(
            command,
            Command::Path {
                anti_alias: false,
                clip: Some(_),
                ..
            }
        )));

        let alone = draw(
            square,
            [2.0, 0.0, 0.0, 0.0],
            [BorderLine::Dotted; 4],
            [red; 4],
        );
        assert!(
            alone
                .iter()
                .all(|command| matches!(command, Command::Path { clip: None, .. }))
        );

        let off_grid = draw(
            square,
            [0.25, 0.0, 0.0, 0.0],
            [BorderLine::Solid; 4],
            [red; 4],
        );
        assert!(matches!(
            off_grid[..],
            [Command::Path {
                even_odd: true,
                clip: None,
                ..
            }]
        ));
    }
}
