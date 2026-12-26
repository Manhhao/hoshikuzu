use crate::display::{DisplayList, GlyphItem};
use crate::font::Fonts;
use crate::geom::Rect;
use crate::paint::GlyphRaster;
use crate::popup::commands::{
    Bullet, Command, Files, Fill, Segment, group_end, needs_picture, split_clip,
};
use crate::popup::layout::TermScroll;
use crate::popup::render::{self, Painter, Picture};
use crate::shape::Shaper;

use super::popup::{
    HoshikuzuPopupCommand, HoshikuzuPopupCommandKind, HoshikuzuSegment, HoshikuzuSegmentKind,
};
use super::{HoshikuzuRect, glyph_item_out, rect_out, text_out};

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
    let fonts = shaper.fonts();
    let mut recorder = Recorder {
        painter: Painter::new(fonts, files, scale, raster),
        fonts,
        scale,
        commands: Vec::new(),
        paths: Vec::new(),
        pictures: Vec::new(),
        image_files: Vec::new(),
    };
    recorder.record_commands(commands);

    RecordedCommands {
        commands: recorder.commands,
        paths: recorder.paths,
        pictures: recorder.pictures,
        image_files: recorder.image_files,
    }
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

fn square_path(rect: Rect) -> Vec<Segment> {
    vec![
        Segment::Move(rect.x, rect.y),
        Segment::Line(rect.x + rect.width, rect.y),
        Segment::Line(rect.x + rect.width, rect.y + rect.height),
        Segment::Line(rect.x, rect.y + rect.height),
        Segment::Close,
    ]
}

fn oval_path(rect: Rect) -> Vec<Segment> {
    let (rx, ry, cx, cy) = (
        rect.width / 2.0,
        rect.height / 2.0,
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
    );
    let (kx, ky) = (rx * 0.552_284_8, ry * 0.552_284_8);

    vec![
        Segment::Move(cx + rx, cy),
        Segment::Cubic(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry),
        Segment::Cubic(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy),
        Segment::Cubic(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry),
        Segment::Cubic(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy),
        Segment::Close,
    ]
}

fn copy_glyph(glyph: &GlyphItem) -> GlyphItem {
    GlyphItem {
        face: glyph.face,
        id: glyph.id,
        size: glyph.size,
        x: glyph.x,
        y: glyph.y,
        line_top: glyph.line_top,
        x_scale: glyph.x_scale,
        sideways: glyph.sideways,
        vertical: glyph.vertical,
        color: glyph.color,
        text: glyph.text.clone(),
        role: glyph.role,
    }
}

struct Recorder<'a> {
    painter: Painter<'a>,
    fonts: &'a Fonts,
    scale: f32,
    commands: Vec<HoshikuzuPopupCommand>,
    paths: Vec<Vec<HoshikuzuSegment>>,
    pictures: Vec<Vec<u8>>,
    image_files: Vec<(String, String)>,
}

impl Recorder<'_> {
    fn record_picture(&mut self, picture: Option<Picture>, (width, height): (u32, u32)) {
        let Some(picture) = picture else { return };

        self.commands.push(HoshikuzuPopupCommand {
            kind: HoshikuzuPopupCommandKind::Picture,
            rect: HoshikuzuRect {
                x: picture.x as f32 / self.scale,
                y: picture.y as f32 / self.scale,
                width: width as f32 / self.scale,
                height: height as f32 / self.scale,
            },
            pixels: picture.pixels.as_ptr(),
            pixel_width: picture.width,
            pixel_height: picture.height,
            ..HoshikuzuPopupCommand::default()
        });
        self.pictures.push(picture.pixels);
    }

    fn record_as_picture(&mut self, commands: &[Command]) {
        let picture = self.painter.picture(commands);
        let size = picture
            .as_ref()
            .map_or((0, 0), |picture| (picture.width, picture.height));
        self.record_picture(picture, size);
    }

    fn record_image(
        &mut self,
        (dictionary, path): (&str, &str),
        rect: Rect,
        clip: Option<Rect>,
        pixelated: bool,
        tint: Option<[u8; 4]>,
    ) {
        let (dictionary, path) = (dictionary.to_string(), path.to_string());

        self.commands.push(HoshikuzuPopupCommand {
            kind: HoshikuzuPopupCommandKind::Image,
            rect: rect_out(rect),
            clip: rect_out(clip.unwrap_or(rect)),
            color: tint.unwrap_or([0; 4]),
            dictionary: text_out(Some(&dictionary)),
            path: text_out(Some(&path)),
            pixelated,
            ..HoshikuzuPopupCommand::default()
        });
        self.image_files.push((dictionary, path));
    }

    fn record_path(&mut self, path: &[Segment], even_odd: bool, color: [u8; 4]) {
        let segments: Vec<HoshikuzuSegment> = path.iter().map(segment_out).collect();

        self.commands.push(HoshikuzuPopupCommand {
            kind: HoshikuzuPopupCommandKind::Path,
            color,
            segments: segments.as_ptr(),
            segment_count: segments.len(),
            even_odd,
            ..HoshikuzuPopupCommand::default()
        });
        self.paths.push(segments);
    }

    fn record_fill(&mut self, rect: Rect, radii: [f32; 4], color: [u8; 4]) {
        self.commands.push(HoshikuzuPopupCommand {
            kind: HoshikuzuPopupCommandKind::Fill,
            rect: rect_out(rect),
            radii,
            color,
            ..HoshikuzuPopupCommand::default()
        });
    }

    fn record_clip(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        scroll: Option<TermScroll>,
        commands: &[Command],
    ) {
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

        self.commands.push(clip);
        self.record_commands(commands);
        self.commands.push(HoshikuzuPopupCommand {
            kind: HoshikuzuPopupCommandKind::PopClip,
            ..HoshikuzuPopupCommand::default()
        });
    }

    fn record_glyphs(&mut self, list: &DisplayList) {
        let scale = self.scale;
        let round_to_pixel = |value: f32| (value * scale).round() / scale;
        for rect in &list.rects {
            let (x, y) = (round_to_pixel(rect.x), round_to_pixel(rect.y));
            let (width, height) = (
                (round_to_pixel(rect.x + rect.width) - x).max(1.0 / scale),
                (round_to_pixel(rect.y + rect.height) - y).max(1.0 / scale),
            );
            self.record_fill(
                Rect {
                    x,
                    y,
                    width,
                    height,
                },
                [0.0; 4],
                rect.color,
            );
        }

        for glyph in &list.glyphs {
            if self
                .fonts
                .has_color_bitmap(glyph.face, glyph.id, glyph.size * self.scale)
            {
                self.record_as_picture(&[Command::Glyphs(DisplayList {
                    glyphs: vec![copy_glyph(glyph)],
                    ..DisplayList::default()
                })]);
            } else {
                self.commands.push(HoshikuzuPopupCommand {
                    kind: HoshikuzuPopupCommandKind::Glyph,
                    glyph: glyph_item_out(glyph, 0.0, 0.0),
                    ..HoshikuzuPopupCommand::default()
                });
            }
        }
    }

    fn record_commands(&mut self, commands: &[Command]) {
        let mut k = 0;
        while k < commands.len() {
            let end = group_end(commands, k);
            let group = &commands[k..end];

            match &commands[k] {
                command if needs_picture(command) => self.record_as_picture(group),
                Command::PushClip {
                    rect,
                    radii,
                    scroll,
                } if radii.iter().all(|radius| radius.0 == radius.1) => self.record_clip(
                    *rect,
                    radii.map(|radius| radius.0),
                    *scroll,
                    &group[1..group.len() - 1],
                ),
                Command::PushClip { .. } => {
                    let (bands, corners) = split_clip(group, self.scale);
                    for band in bands {
                        self.record_clip(band, [0.0; 4], None, &group[1..group.len() - 1]);
                    }
                    for corner in corners {
                        let picture = self.painter.corner_picture(group, corner);
                        let size = picture
                            .as_ref()
                            .map_or((0, 0), |picture| (picture.width, picture.height));
                        self.record_picture(picture, size);
                    }
                }
                Command::PushLayer(_) => self.record_commands(&group[1..group.len() - 1]),
                Command::Fill {
                    rect,
                    radii,
                    fill: Fill::Color(color),
                } if radii.iter().all(|radius| radius.0 == radius.1) => {
                    self.record_fill(*rect, radii.map(|radius| radius.0), *color)
                }
                Command::Path {
                    path,
                    even_odd,
                    anti_alias: true,
                    color,
                    ..
                } => self.record_path(path, *even_odd, *color),
                Command::Glyphs(list) => self.record_glyphs(list),
                Command::Bullet {
                    shape: Bullet::Square,
                    rect,
                    color,
                } => self.record_path(&square_path(*rect), false, *color),
                Command::Bullet {
                    shape: Bullet::Disc,
                    rect,
                    color,
                } => self.record_path(&oval_path(*rect), false, *color),
                Command::Bullet { rect, color, .. } => {
                    let mut path = oval_path(Rect {
                        x: rect.x - 0.5,
                        y: rect.y - 0.5,
                        width: rect.width + 1.0,
                        height: rect.height + 1.0,
                    });
                    path.extend(oval_path(Rect {
                        x: rect.x + 0.5,
                        y: rect.y + 0.5,
                        width: rect.width - 1.0,
                        height: rect.height - 1.0,
                    }));
                    self.record_path(&path, true, *color);
                }
                command @ Command::Shadow { .. } => {
                    for (piece, width, height) in self.painter.shadow_pieces(command) {
                        self.record_picture(Some(piece), (width, height));
                    }
                }
                Command::Image {
                    dictionary,
                    path,
                    rect,
                    clip,
                    pixelated,
                    tint,
                } if !render::is_svg(path) => {
                    self.record_image((dictionary, path), *rect, *clip, *pixelated, *tint)
                }
                Command::Fill { .. } | Command::Path { .. } | Command::Image { .. } => {
                    self.record_as_picture(group)
                }
                Command::Pop => {}
            }

            k = end;
        }
    }
}
