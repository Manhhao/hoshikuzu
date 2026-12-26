use crate::paint::GlyphRaster;
use crate::popup::commands::{Command, Files, Segment};
use crate::popup::record::{self, Primitive};
use crate::shape::Shaper;

use super::popup::{
    HoshikuzuPopupCommand, HoshikuzuPopupCommandKind, HoshikuzuSegment, HoshikuzuSegmentKind,
};
use super::{glyph_item_out, rect_out, text_out};

#[derive(Default)]
pub(super) struct RecordedCommands {
    pub commands: Vec<HoshikuzuPopupCommand>,
    pub paths: Vec<Vec<HoshikuzuSegment>>,
    pub pictures: Vec<Vec<u8>>,
    pub image_files: Vec<(String, String)>,
}

pub(super) fn record<'a>(
    commands: &[Command],
    shaper: &'a Shaper,
    files: &'a dyn Files,
    scale: f32,
    raster: Option<&'a mut dyn GlyphRaster>,
) -> RecordedCommands {
    let mut out = RecordedCommands::default();
    record::record(commands, shaper, files, scale, raster, |primitive| {
        out.commands.push(match primitive {
            Primitive::Glyph(glyph) => HoshikuzuPopupCommand {
                kind: HoshikuzuPopupCommandKind::Glyph,
                glyph: glyph_item_out(glyph, 0.0, 0.0),
                ..HoshikuzuPopupCommand::default()
            },
            Primitive::Fill { rect, radii, color } => HoshikuzuPopupCommand {
                kind: HoshikuzuPopupCommandKind::Fill,
                rect: rect_out(rect),
                radii,
                color,
                ..HoshikuzuPopupCommand::default()
            },
            Primitive::Path {
                path,
                even_odd,
                color,
            } => {
                let segments: Vec<_> = path.iter().map(segment_out).collect();
                let result = HoshikuzuPopupCommand {
                    kind: HoshikuzuPopupCommandKind::Path,
                    color,
                    segments: segments.as_ptr(),
                    segment_count: segments.len(),
                    even_odd,
                    ..HoshikuzuPopupCommand::default()
                };
                out.paths.push(segments);
                result
            }
            Primitive::Picture { rect, picture } => {
                let result = HoshikuzuPopupCommand {
                    kind: HoshikuzuPopupCommandKind::Picture,
                    rect: rect_out(rect),
                    pixels: picture.pixels.as_ptr(),
                    pixel_width: picture.width,
                    pixel_height: picture.height,
                    ..HoshikuzuPopupCommand::default()
                };
                out.pictures.push(picture.pixels);
                result
            }
            Primitive::Image {
                dictionary,
                path,
                rect,
                clip,
                pixelated,
                tint,
            } => {
                let (dictionary, path) = (dictionary.to_string(), path.to_string());
                let result = HoshikuzuPopupCommand {
                    kind: HoshikuzuPopupCommandKind::Image,
                    rect: rect_out(rect),
                    clip: rect_out(clip),
                    color: tint.unwrap_or([0; 4]),
                    dictionary: text_out(Some(&dictionary)),
                    path: text_out(Some(&path)),
                    pixelated,
                    ..HoshikuzuPopupCommand::default()
                };
                out.image_files.push((dictionary, path));
                result
            }
            Primitive::PushClip {
                rect,
                radii,
                scroll,
            } => {
                let mut clip = HoshikuzuPopupCommand {
                    kind: HoshikuzuPopupCommandKind::PushClip,
                    rect: rect_out(rect),
                    radii,
                    ..HoshikuzuPopupCommand::default()
                };
                if let Some(scroll) = scroll {
                    clip.scroll_offset = scroll.offset;
                    clip.max_scroll_offset = scroll.max_offset;
                }
                clip
            }
            Primitive::PopClip => HoshikuzuPopupCommand {
                kind: HoshikuzuPopupCommandKind::PopClip,
                ..HoshikuzuPopupCommand::default()
            },
        });
    });
    out
}

fn segment_out(segment: &Segment) -> HoshikuzuSegment {
    let (kind, points) = match *segment {
        Segment::Move(x, y) => (HoshikuzuSegmentKind::Move, [x, y, 0.0, 0.0, 0.0, 0.0]),
        Segment::Line(x, y) => (HoshikuzuSegmentKind::Line, [x, y, 0.0, 0.0, 0.0, 0.0]),
        Segment::Quad(ax, ay, x, y) => (HoshikuzuSegmentKind::Quad, [ax, ay, x, y, 0.0, 0.0]),
        Segment::Cubic(ax, ay, bx, by, x, y) => {
            (HoshikuzuSegmentKind::Cubic, [ax, ay, bx, by, x, y])
        }
        Segment::Close => (HoshikuzuSegmentKind::Close, [0.0; 6]),
    };

    HoshikuzuSegment { kind, points }
}
