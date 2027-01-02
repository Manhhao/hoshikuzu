pub(crate) mod composition;
#[cfg(feature = "tools")]
pub mod jlreq;
#[cfg(not(feature = "tools"))]
pub(crate) mod jlreq;
pub mod query;

use crate::css::types::{LineHeight, RubyPosition, VerticalAlign, WordBreak};
use std::ops::Range;
use std::sync::Arc;
use std::sync::OnceLock;

use crate::display::{RectItem, Shape};
use crate::font::{Face, FaceId, Fonts};
use crate::platform::FontShaping;
use crate::settings::{Reduction, Settings};
use crate::shape::{Glyph, Role, ShapedParagraph, Shaper, Stretch, Unit, opportunities};
use crate::stats::{Stage, Stats};
use crate::style::{
    Align, AlignLast, HEIGHT, Length, MAX_WIDTH, Marker, READER_TEXT, Style, WIDTH,
};
pub use crate::tree::fit_image;
use crate::tree::{
    AtomKind, BlockBox, BoxKind, Child, OBJECT_REPLACEMENT, Paragraph, Tree, TreeImage,
};
use jlreq::{ComposedLine, MonoRuby, Options};

pub struct Line {
    pub paragraph: u32,
    pub units: Range<u32>,
    pub x: f32,
    pub y: f32,
    pub top: f32,
    pub vertical: bool,
    pub expansion: f32,
    pub over: f32,
    pub under: f32,
    pub overflow: f32,
    pub composed: Option<Box<ComposedLine>>,
    pub aligned_shifts: Vec<(Range<u32>, f32)>,
    pub rubies_after_ink: Vec<u32>,
    pub rubies_before_ink: Vec<u32>,
}

impl Line {
    pub fn aligned_shift(&self, text: &Range<u32>) -> f32 {
        self.aligned_shifts
            .iter()
            .find(|(range, _)| range.start <= text.start && text.end <= range.end)
            .map_or(0.0, |entry| entry.1)
    }
}

pub struct LaidPicture {
    pub image: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy)]
pub struct BoxRect {
    pub element: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy)]
pub struct Piece {
    pub start: f32,
    pub end: f32,
    pub starts_page: bool,
    pub keeps_with_next: bool,
    pub is_blank: bool,
    pub overflow: f32,
    pub room: f32,
}

#[derive(Default)]
pub struct Flow {
    pub lines: Vec<Line>,
    pub rects: Vec<RectItem>,
    pub pictures: Vec<LaidPicture>,
    pub boxes: Vec<BoxRect>,
}

impl Flow {
    fn shift(&mut self, dx: f32, dy: f32) {
        for line in &mut self.lines {
            line.x += dx;
            line.y += dy;
            line.top += dy;
        }

        for rect in &mut self.rects {
            rect.x += dx;
            rect.y += dy;
        }

        for picture in &mut self.pictures {
            picture.x += dx;
            picture.y += dy;
        }

        for item in &mut self.boxes {
            item.x += dx;
            item.y += dy;
        }
    }

    fn append(&mut self, mut other: Flow) {
        self.lines.append(&mut other.lines);
        self.rects.append(&mut other.rects);
        self.pictures.append(&mut other.pictures);
        self.boxes.append(&mut other.boxes);
    }
}

const FLOW_INDEX_THRESHOLD: usize = 64;

struct IntervalEntry {
    start: f32,
    max_end: f32,
    index: u32,
}

pub(crate) struct IntervalIndex {
    entries: Vec<IntervalEntry>,
}

impl IntervalIndex {
    fn new(intervals: impl ExactSizeIterator<Item = (f32, f32)>) -> IntervalIndex {
        let mut entries: Vec<IntervalEntry> = intervals
            .enumerate()
            .map(|(index, (start, end))| IntervalEntry {
                start,
                max_end: end,
                index: index as u32,
            })
            .collect();
        entries.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut running_max = f32::NEG_INFINITY;
        for entry in &mut entries {
            running_max = running_max.max(entry.max_end);
            entry.max_end = running_max;
        }
        IntervalIndex { entries }
    }

    pub(crate) fn overlapping(&self, low: f32, high: f32) -> Vec<usize> {
        let upper = self.entries.partition_point(|entry| entry.start < high);
        let lower = self.entries[..upper].partition_point(|entry| entry.max_end < low);
        let mut indices: Vec<usize> = self.entries[lower..upper]
            .iter()
            .map(|entry| entry.index as usize)
            .collect();
        indices.sort_unstable();
        indices
    }
}

pub(crate) struct FlowIndex {
    vertical_writing: bool,
    page_width: u32,
    pub(crate) lines: Option<IntervalIndex>,
    pub(crate) rects: Option<IntervalIndex>,
    pub(crate) pictures: Option<IntervalIndex>,
}

impl FlowIndex {
    fn new(layout: &Layout, settings: &Settings) -> FlowIndex {
        let vertical_writing = settings.vertical_writing;
        let page_width = settings.page_width;
        let from_right = |x: f32| page_width - x;

        let lines = (layout.flow.lines.len() >= FLOW_INDEX_THRESHOLD).then(|| {
            IntervalIndex::new(layout.flow.lines.iter().map(|line| {
                let block_position = if vertical_writing {
                    from_right(line.x)
                } else {
                    line.y
                };
                let reach = if line.vertical == vertical_writing {
                    line.over + line.under
                } else {
                    layout.capacity
                };
                (
                    (block_position - line.over - reach).min(block_position),
                    (block_position + line.under + reach).max(block_position),
                )
            }))
        });
        let rects = (layout.flow.rects.len() >= FLOW_INDEX_THRESHOLD).then(|| {
            IntervalIndex::new(layout.flow.rects.iter().map(|rect| {
                if vertical_writing {
                    (from_right(rect.x + rect.width), from_right(rect.x))
                } else {
                    (rect.y, rect.y + rect.height)
                }
            }))
        });
        let pictures = (layout.flow.pictures.len() >= FLOW_INDEX_THRESHOLD).then(|| {
            IntervalIndex::new(layout.flow.pictures.iter().map(|picture| {
                if vertical_writing {
                    (from_right(picture.x + picture.width), from_right(picture.x))
                } else {
                    (picture.y, picture.y + picture.height)
                }
            }))
        });

        FlowIndex {
            vertical_writing,
            page_width: page_width.to_bits(),
            lines,
            rects,
            pictures,
        }
    }
}

pub struct Layout {
    pub paragraphs: Vec<Option<ShapedParagraph>>,
    pub flow: Flow,
    pub pages: Vec<f32>,
    pub origin: f32,
    pub extra_margin: f32,
    pub capacity: f32,
    pub extent: f32,
    pub stats: Stats,
    pub used_margins: Vec<UsedMargins>,
    flow_index: OnceLock<Box<FlowIndex>>,
}

impl Layout {
    pub(crate) fn flow_index(&self, settings: &Settings) -> Option<&FlowIndex> {
        if self.flow.lines.len() < FLOW_INDEX_THRESHOLD
            && self.flow.rects.len() < FLOW_INDEX_THRESHOLD
            && self.flow.pictures.len() < FLOW_INDEX_THRESHOLD
        {
            return None;
        }
        let index = self
            .flow_index
            .get_or_init(|| Box::new(FlowIndex::new(self, settings)));
        (index.vertical_writing == settings.vertical_writing
            && index.page_width == settings.page_width.to_bits())
        .then_some(index.as_ref())
    }

    pub fn page_of_picture(&self, picture: &LaidPicture, settings: &Settings) -> usize {
        let middle = if settings.vertical_writing {
            settings.page_width - picture.x - picture.width / 2.0
        } else {
            picture.y + picture.height / 2.0
        };

        (1..self.pages.len())
            .take_while(|&k| self.pages[k] <= middle)
            .last()
            .unwrap_or(0)
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct LineInset {
    pub start: f32,
    pub end: f32,
    pub before: f32,
}

#[derive(Clone, Copy)]
pub struct OutsideAtom {
    pub width: f32,
    pub height: f32,
    pub margin: [f32; 4],
}

#[derive(Clone, Copy, Default)]
pub struct HostLayout<'a> {
    pub line_insets: &'a [LineInset],
    pub atoms: &'a [OutsideAtom],
}

pub struct UsedMargins {
    pub element: u32,
    pub containing_size: f32,
    pub margin: [Option<f32>; 4],
}

impl UsedMargins {
    fn inline(element: u32, axes: &Axes, containing: f32, start: f32, end: f32) -> UsedMargins {
        let mut margin = [None; 4];
        (margin[axes.inline_start], margin[axes.inline_end]) = (Some(start), Some(end));
        UsedMargins {
            element,
            containing_size: containing,
            margin,
        }
    }
}

struct Axes {
    inline_start: usize,
    inline_end: usize,
    block_start: usize,
    block_end: usize,
    inline_size: usize,
    block_size: usize,
}

fn axes(vertical: bool) -> Axes {
    if vertical {
        Axes {
            inline_start: 0,
            inline_end: 2,
            block_start: 1,
            block_end: 3,
            inline_size: HEIGHT as usize,
            block_size: WIDTH as usize,
        }
    } else {
        Axes {
            inline_start: 3,
            inline_end: 1,
            block_start: 0,
            block_end: 2,
            inline_size: WIDTH as usize,
            block_size: HEIGHT as usize,
        }
    }
}

pub fn snap(value: f32) -> f32 {
    (value * 64.0).trunc() / 64.0
}

pub fn bullet_metrics(ascent: f32) -> (f32, f32) {
    let size = (ascent * 2.0 / 3.0 + 1.0) / 2.0;
    let offset = (ascent.round() as i32 * 2 / 3) as f32;
    (size, offset)
}

pub fn metrics(face: &Face, style: &Style) -> (f32, f32, f32, f32) {
    let height = face.height(style.font_size);
    let ascent = if style.vertical {
        height / 2.0
    } else {
        face.ascent_px(style.font_size)
    };

    (
        ascent,
        height - ascent,
        (snap(style.line_height_px(face.line_spacing(style.font_size))) - height) / 2.0,
        face.x_height * style.font_size,
    )
}

fn physical(
    vertical: bool,
    inline_start: f32,
    block_start: f32,
    inline_size: f32,
    block_size: f32,
) -> (f32, f32, f32, f32) {
    if vertical {
        (
            -block_start - block_size,
            inline_start,
            block_size,
            inline_size,
        )
    } else {
        (inline_start, block_start, inline_size, block_size)
    }
}

#[derive(Clone, Copy)]
struct Area {
    inline_start: f32,
    inline_size: f32,
    block_size: Option<f32>,
}

#[derive(Clone, Copy)]
struct PlacedBox {
    element: u32,
    inline_start: f32,
    inline_size: f32,
    block_start: f32,
    block_size: f32,
}

struct FormattingContext {
    vertical: bool,
    flow: Flow,
    boxes: Vec<PlacedBox>,
    unplaced: Vec<usize>,
    pieces: Vec<Piece>,
    line_keeps: Vec<usize>,
    cursor: f32,
    positive_margin: f32,
    negative_margin: f32,
    starts_page: bool,
    inline_end: f32,
    has_wrapped: bool,
    marker: Option<(f32, f32, [u8; 4], Shape)>,
    pitch: Option<f32>,
}

impl FormattingContext {
    fn new(vertical: bool, pitch: Option<f32>) -> FormattingContext {
        FormattingContext {
            vertical,
            flow: Flow::default(),
            boxes: Vec::new(),
            unplaced: Vec::new(),
            pieces: Vec::new(),
            line_keeps: Vec::new(),
            cursor: 0.0,
            positive_margin: 0.0,
            negative_margin: 0.0,
            starts_page: false,
            inline_end: 0.0,
            has_wrapped: false,
            marker: None,
            pitch,
        }
    }

    fn pending_margin(&self) -> f32 {
        let margin = self.positive_margin + self.negative_margin;
        self.pitch
            .map_or(margin, |pitch| (margin / pitch).round() * pitch)
    }

    fn collapse_margin(&mut self, margin: f32) {
        self.positive_margin = self.positive_margin.max(margin);
        self.negative_margin = self.negative_margin.min(margin);
    }

    fn commit_margin(&mut self) {
        self.cursor += self.pending_margin();
        self.positive_margin = 0.0;
        self.negative_margin = 0.0;

        for index in self.unplaced.drain(..) {
            self.boxes[index].block_start = self.cursor;
        }
    }

    fn shift(&mut self, from: (usize, usize, usize, usize, usize, usize), shift: f32) {
        let (dx, dy) = if self.vertical {
            (-shift, 0.0)
        } else {
            (0.0, shift)
        };

        for line in &mut self.flow.lines[from.0..] {
            (line.x, line.y) = (line.x + dx, line.y + dy);
        }

        for rect in &mut self.flow.rects[from.1..] {
            (rect.x, rect.y) = (rect.x + dx, rect.y + dy);
        }

        for picture in &mut self.flow.pictures[from.2..] {
            (picture.x, picture.y) = (picture.x + dx, picture.y + dy);
        }

        for item in &mut self.flow.boxes[from.3..] {
            (item.x, item.y) = (item.x + dx, item.y + dy);
        }

        for item in &mut self.boxes[from.4..] {
            item.block_start += shift;
        }

        for piece in &mut self.pieces[from.5..] {
            (piece.start, piece.end) = (piece.start + shift, piece.end + shift);
        }
    }

    fn push_piece(&mut self, start: f32, end: f32) {
        let starts_page = std::mem::take(&mut self.starts_page);
        self.pieces.push(Piece {
            start,
            end,
            starts_page,
            keeps_with_next: false,
            is_blank: false,
            overflow: 0.0,
            room: 0.0,
        });
    }

    fn rect(
        &self,
        inline_start: f32,
        block_start: f32,
        inline_size: f32,
        block_size: f32,
        color: [u8; 4],
    ) -> RectItem {
        let (x, y, width, height) = physical(
            self.vertical,
            inline_start,
            block_start,
            inline_size,
            block_size,
        );
        RectItem {
            x,
            y,
            width,
            height,
            color,
            shape: Shape::Rect,
        }
    }

    fn place_marker(&mut self, inline_start: f32, baseline: f32) {
        let Some((ascent, height, color, shape)) = self.marker.take() else {
            return;
        };
        let (size, offset) = bullet_metrics(ascent);
        let block_start = baseline
            + if self.vertical {
                (ascent - height) / 2.0
            } else {
                -ascent / 2.0
            };

        self.flow.rects.push(RectItem {
            shape,
            ..self.rect(inline_start - offset - 7.0, block_start, size, size, color)
        });
    }

    fn extend_pieces(&mut self, first: usize, start: f32, shift: f32) {
        if self.pieces.len() > first {
            let piece = &mut self.pieces[first];
            (piece.start, piece.overflow) = (start, (piece.overflow - shift).max(0.0));
            let last = self.pieces.last_mut().unwrap();
            (last.end, last.room) = (self.cursor, last.room + shift);
        }
    }

    fn keep_together(&mut self, first: usize, start: f32) {
        let (piece, last) = (self.pieces[first], self.pieces[self.pieces.len() - 1]);
        if self.pieces[first + 1..]
            .iter()
            .any(|piece| piece.starts_page)
        {
            return;
        }
        let is_blank = self.pieces[first..].iter().all(|piece| piece.is_blank);
        self.pieces.truncate(first);
        self.line_keeps
            .truncate(self.line_keeps.partition_point(|&k| k < first));

        let overflow = (piece.overflow - (piece.start - start)).max(0.0);
        self.pieces.push(Piece {
            start,
            end: self.cursor,
            starts_page: piece.starts_page,
            keeps_with_next: if self.pitch.is_some() {
                piece.keeps_with_next
            } else {
                last.keeps_with_next
            },
            is_blank,
            overflow,
            room: last.room + self.cursor - last.end,
        });
    }

    fn box_rects(
        &self,
        style: &Style,
        placed: PlacedBox,
        block_size: f32,
        axes: &Axes,
    ) -> Vec<RectItem> {
        let mut rects = Vec::new();
        if style.background != [0; 4] {
            rects.push(self.rect(
                placed.inline_start,
                placed.block_start,
                placed.inline_size,
                block_size,
                style.background,
            ));
        }

        for side in 0..4 {
            let width = style.border(side);

            if width > 0.0 {
                let color = style.resolve_color(style.border_color[side]);
                rects.push(if side == axes.block_start {
                    self.rect(
                        placed.inline_start,
                        placed.block_start,
                        placed.inline_size,
                        width,
                        color,
                    )
                } else if side == axes.block_end {
                    self.rect(
                        placed.inline_start,
                        placed.block_start + block_size - width,
                        placed.inline_size,
                        width,
                        color,
                    )
                } else if side == axes.inline_start {
                    self.rect(
                        placed.inline_start,
                        placed.block_start,
                        width,
                        block_size,
                        color,
                    )
                } else {
                    self.rect(
                        placed.inline_start + placed.inline_size - width,
                        placed.block_start,
                        width,
                        block_size,
                        color,
                    )
                });
            }
        }

        rects
    }

    fn finish(mut self) -> Flow {
        let vertical = self.vertical;
        self.flow.boxes.extend(
            self.boxes
                .iter()
                .filter(|placed| !placed.block_start.is_nan())
                .map(|placed| {
                    let (x, y, width, height) = physical(
                        vertical,
                        placed.inline_start,
                        placed.block_start,
                        placed.inline_size,
                        placed.block_size,
                    );
                    BoxRect {
                        element: placed.element,
                        x,
                        y,
                        width,
                        height,
                    }
                }),
        );

        self.flow
    }
}

struct BlockFrame {
    edge: [f32; 4],
    margin: [Option<f32>; 4],
    inline_edges: f32,
    inline_start: f32,
    inline_size: f32,
    min_block_size: f32,
    max_block_size: f32,
    block_size: Option<f32>,
    has_own_font_size: bool,
    is_page: bool,
    is_framed: bool,
    has_lone_picture: bool,
    interrupts_grid: bool,
    has_gyou_dori: bool,
    is_on_grid: bool,
}

struct OpenBlock {
    index: usize,
    lines: usize,
    rects: usize,
    pictures: usize,
    boxes: usize,
    pieces: usize,
}

impl OpenBlock {
    fn at(context: &FormattingContext, index: usize) -> OpenBlock {
        let flow = &context.flow;
        OpenBlock {
            index,
            lines: flow.lines.len(),
            rects: flow.rects.len(),
            pictures: flow.pictures.len(),
            boxes: flow.boxes.len(),
            pieces: context.pieces.len(),
        }
    }

    fn starts(&self, first_box: usize) -> (usize, usize, usize, usize, usize, usize) {
        (
            self.lines,
            self.rects,
            self.pictures,
            self.boxes,
            first_box,
            self.pieces,
        )
    }
}

struct LaidBox {
    flow: Flow,
    inline_size: f32,
    block_size: f32,
    margin: [f32; 4],
}

struct LayoutPass<'a> {
    tree: &'a Tree,
    shaper: &'a mut Shaper,
    settings: &'a Settings,
    paragraphs: Vec<Option<ShapedParagraph>>,
    previous: Vec<Option<ShapedParagraph>>,
    capacity: f32,
    hanging_room: f32,
    depth: u32,
    opportunities: Vec<u32>,
    jlreq: jlreq::Scratch,
    pitch: f32,
    root_font_size: f32,
    root_em: f32,
    stats: Stats,
    used_margins: Vec<UsedMargins>,
    host: HostLayout<'a>,
}

pub fn overhang(units: &[Unit], line: &Line, k: usize) -> (f32, f32) {
    let unit = &units[k];
    let is_unannotated = |at: usize| units[at].annotation_glyphs.is_empty();
    let before = k > line.units.start as usize
        && is_unannotated(k - 1)
        && unit.parent_end == u32::MAX
        && !line.rubies_after_ink.contains(&(k as u32));
    let after = k + 1 < line.units.end as usize
        && is_unannotated(k + 1)
        && units[k + 1].text.start < unit.parent_end
        && !line.rubies_before_ink.contains(&(k as u32));

    (
        if before { unit.overhang } else { 0.0 },
        if after { unit.overhang } else { 0.0 },
    )
}

fn run_end(units: &[Unit], line: &Range<usize>, start: usize) -> usize {
    (start + 1..line.end)
        .find(|&k| {
            !units[k].annotation_glyphs.is_empty()
                || units[k].stretch == Stretch::Skip
                || units[k].size != units[start].size
                || units[k].face != units[start].face
        })
        .unwrap_or(line.end)
}

pub fn glyph_shift(line: &Line, glyph: u32) -> f32 {
    line.composed
        .as_ref()
        .map_or(0.0, |composed| jlreq::glyph_shift(&composed.shifts, glyph))
}

pub fn for_each_pen(
    paragraph: &ShapedParagraph,
    line: &Line,
    opportunities: &mut Vec<u32>,
    mut each: impl FnMut(usize, f32, f32),
) {
    let units = &paragraph.units[line.units.start as usize..line.units.end as usize];
    if units.iter().all(|unit| unit.bidi_level == 0) {
        return for_each_pen_in_text_order(paragraph, line, opportunities, each);
    }

    let mut pens = Vec::with_capacity(units.len());
    for_each_pen_in_text_order(paragraph, line, opportunities, |k, pen, advance| {
        pens.push((k, pen, advance))
    });

    let widths: Vec<f32> = (0..pens.len())
        .map(|n| match pens.get(n + 1) {
            Some(&(_, next, _)) => next - pens[n].1,
            None => pens[n].2,
        })
        .collect();
    let mut x = pens.first().map_or(0.0, |&(_, pen, _)| pen);
    let mut visual = vec![0.0; pens.len()];
    let mut levels: Vec<u8> = units.iter().map(|unit| unit.bidi_level).collect();
    for (level, unit) in levels.iter_mut().zip(units).rev() {
        if !unit.is_space {
            break;
        }
        *level = 0;
    }

    for n in visual_order(&levels) {
        visual[n] = x;
        x += widths[n];
    }

    for (&(k, _, advance), pen) in pens.iter().zip(visual) {
        each(k, pen, advance);
    }
}

fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let highest = levels.iter().copied().max().unwrap_or(0);
    for level in (1..=highest).rev() {
        let mut n = 0;
        while n < order.len() {
            if levels[order[n]] < level {
                n += 1;
                continue;
            }
            let start = n;
            while n < order.len() && levels[order[n]] >= level {
                n += 1;
            }
            order[start..n].reverse();
        }
    }
    order
}

fn for_each_pen_in_text_order(
    paragraph: &ShapedParagraph,
    line: &Line,
    opportunities: &mut Vec<u32>,
    mut each: impl FnMut(usize, f32, f32),
) {
    if let Some(composed) = &line.composed {
        for (n, k) in (line.units.start as usize..line.units.end as usize).enumerate() {
            each(k, composed.pens[n], composed.advances[n]);
        }
        return;
    }

    let units = &paragraph.units;
    let range = line.units.start as usize..line.units.end as usize;

    opportunities.clear();
    opportunities.extend(crate::shape::opportunities(units, range.clone()));

    let mut pen = 0.0;
    let mut widened = 0..0;
    let mut extra_gap = 0.0;

    for k in range.clone() {
        let unit = &units[k];
        let (before, after) = overhang(units, line, k);
        let gap = line.expansion + if widened.contains(&k) { extra_gap } else { 0.0 };

        pen += opportunities[k - range.start] as f32 * gap;

        if k > range.start && units[k - 1].has_ruby {
            pen -= gap.min(units[k - 1].advance - units[k - 1].base_advance);
        }

        if line.expansion > 0.0 && after > 0.0 && units[k + 1].annotation_glyphs.is_empty() {
            widened = k + 2..(run_end(units, &range, k + 1) + 1).min(range.end);

            let count: u32 = opportunities[widened.start - range.start..widened.end - range.start]
                .iter()
                .sum();
            extra_gap = if count > 0 {
                (before + after) / count as f32
            } else {
                0.0
            };
        }

        pen -= before;
        each(k, pen, unit.advance);
        pen += unit.advance - after;
    }
}

pub fn is_ignorable(ch: char) -> bool {
    matches!(
        ch as u32,
        0xAD | 0x34F | 0x61C | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F
            | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFF8 | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF
    )
}

fn is_visible(ch: char, advance: f32) -> bool {
    !is_ignorable(ch)
        && (advance != 0.0
            || unicode_linebreak::break_property(ch as u32)
                == unicode_linebreak::BreakClass::CombiningMark)
}

fn break_lines(
    units: &[Unit],
    length: f32,
    indent: f32,
    break_word: bool,
    insets: &[LineInset],
    lines: &mut Vec<(Range<usize>, bool)>,
) {
    lines.clear();

    let length_at = |line: usize| {
        let inset = insets.get(line).copied().unwrap_or_default();
        length - inset.start - inset.end
    };
    let mut start = 0;
    let mut width = 0.0;
    let mut limit = length_at(0) - indent;
    let mut k = 0;

    while k < units.len() {
        let unit = &units[k];

        if unit.is_hard_break {
            lines.push((start..k, true));
            (start, width, limit) = (k + 1, 0.0, length_at(lines.len()));
            k += 1;
            continue;
        }

        if !unit.is_space && width + unit.advance > limit + 1.0 / 64.0 && k > start {
            let end = (k + 1..units.len())
                .find(|&j| !units[j].can_hang || units[j].can_break_before)
                .unwrap_or(units.len());
            let next = units.get(end);

            if unit.can_hang
                && width <= limit + 1.0 / 64.0
                && next.is_none_or(|n| n.can_break_before || n.is_hard_break)
            {
                lines.push((start..end, next.is_none()));
                (start, width, limit) = (end, 0.0, length_at(lines.len()));
                k = end;
                continue;
            }

            let at = (start + 1..=k)
                .rev()
                .find(|&break_at| units[break_at].can_break_before)
                .or(break_word.then_some(k));

            if let Some(at) = at {
                lines.push((start..at, false));
                width = units[at..k]
                    .iter()
                    .map(|wrapped_unit| wrapped_unit.advance)
                    .sum();
                (start, limit) = (at, length_at(lines.len()));
                continue;
            }
        }

        width += unit.advance;
        k += 1;
    }

    if start < units.len() {
        lines.push((start..units.len(), true));
    }
}

fn contain(image: &TreeImage, x: f32, y: f32, width: f32, height: f32) -> (f32, f32, f32, f32) {
    if !image.is_svg {
        return (x, y, width, height);
    }

    let scale = (width / image.width).min(height / image.height);
    let (image_width, image_height) = (image.width * scale, image.height * scale);

    (
        x + (width - image_width) / 2.0,
        y + (height - image_height) / 2.0,
        image_width,
        image_height,
    )
}

fn find_image(node: &BlockBox, tree: &Tree) -> Option<(Arc<Style>, u32, u32)> {
    if let BoxKind::Image(index) = node.kind
        && !tree.images[index as usize].is_inline()
    {
        return Some((node.style.clone(), index, node.element));
    }

    node.children.iter().find_map(|child| match child {
        Child::Block(block) => find_image(block, tree),
        Child::Paragraph(paragraph) => {
            tree.paragraphs[*paragraph as usize]
                .atoms
                .iter()
                .find_map(|atom| match &atom.kind {
                    AtomKind::Image(index) if !tree.images[*index as usize].is_inline() => {
                        Some((atom.style.clone(), *index, atom.element))
                    }
                    AtomKind::Block(block) => find_image(block, tree),
                    AtomKind::Image(_) | AtomKind::Outside(_) => None,
                })
        }
    })
}

impl LayoutPass<'_> {
    fn block_break(&self, context: &mut FormattingContext, forced: bool, avoid: bool) {
        context.starts_page |= forced;
        if self.shaper.composition.is_some()
            && let Some(previous) = context.pieces.last_mut()
        {
            previous.keeps_with_next = !context.starts_page && (previous.keeps_with_next || avoid);
        }
    }

    fn lay_out_block(
        &mut self,
        context: &mut FormattingContext,
        node: &BlockBox,
        area: Area,
        is_root: bool,
        inline_size: Option<f32>,
    ) {
        let style = &*node.style;
        let axes = axes(context.vertical);
        self.block_break(context, style.break_before, style.avoid_break_before);

        if let BoxKind::Image(index) = node.kind {
            return self.lay_out_image(context, node, index, area);
        }

        if !is_root && style.vertical != context.vertical {
            return self.lay_out_orthogonal(context, node, area);
        }

        let frame = self.block_frame(node, area, is_root, inline_size, &axes);
        let (edge, margin) = (frame.edge, frame.margin);

        if !is_root {
            let end = margin[axes.inline_end].unwrap_or(
                area.inline_size - frame.inline_size - frame.inline_edges - frame.inline_start,
            );
            self.used_margins.push(UsedMargins::inline(
                node.element,
                &axes,
                area.inline_size,
                frame.inline_start,
                end,
            ));
        }

        context.collapse_margin(margin[axes.block_start].unwrap_or(0.0));

        let index = context.boxes.len();
        context.boxes.push(PlacedBox {
            element: node.element,
            inline_start: area.inline_start + frame.inline_start,
            inline_size: frame.inline_size + frame.inline_edges,
            block_start: f32::NAN,
            block_size: 0.0,
        });
        context.unplaced.push(index);

        if is_root || edge[axes.block_start] > 0.0 || frame.has_gyou_dori || frame.is_page {
            context.commit_margin();
        }

        context.starts_page |= frame.is_page;
        context.cursor += edge[axes.block_start];

        let open_block = OpenBlock::at(context, index);
        let inner = Area {
            inline_start: area.inline_start + frame.inline_start + edge[axes.inline_start],
            inline_size: frame.inline_size,
            block_size: frame.block_size,
        };
        let outer_end = std::mem::replace(&mut context.inline_end, inner.inline_start);

        if style.is_list_item
            && matches!(style.marker, Marker::Disc | Marker::Circle | Marker::Square)
        {
            context.marker = Some(self.marker(style));
        }

        self.lay_out_children(context, node, inner);

        if style.is_list_item {
            context.marker = None;
        }

        context.inline_end = outer_end.max(if is_root {
            context.inline_end
        } else {
            context.inline_end + edge[axes.inline_end] + margin[axes.inline_end].unwrap_or(0.0)
        });

        if is_root
            || edge[axes.block_end] > 0.0
            || frame.block_size.is_some()
            || frame.min_block_size > 0.0
            || frame.has_gyou_dori
            || frame.is_page
        {
            self.close_content(context, &frame, &open_block, &axes);
        }

        if frame.has_own_font_size && !context.boxes[index].block_start.is_nan() {
            self.center_in_lines(context, &open_block, style);
        }

        if frame.is_page
            && !context.boxes[index].block_start.is_nan()
            && context.pieces.len() > open_block.pieces
        {
            self.center_on_page(context, &open_block);
        }

        let block_start = context.boxes[index].block_start;
        let extent = context.cursor - block_start;
        let on_gyou_dori = frame.interrupts_grid
            && (frame.is_framed || frame.has_lone_picture)
            && !block_start.is_nan();
        let gyou_dori_shift = if on_gyou_dori {
            self.gyou_dori_extent(extent, frame.is_framed)
                .map(|gyou_dori_extent| (gyou_dori_extent - extent) / 2.0)
        } else {
            None
        };

        if let Some(shift) = gyou_dori_shift {
            context.shift(open_block.starts(index), shift);
            context.cursor += shift;
        }

        if context.unplaced == [index] {
            context.unplaced.clear();
            context.boxes[index].block_start = context.cursor + context.pending_margin();
        }

        self.close_box(context, style, &open_block, &axes);

        if let Some(shift) = gyou_dori_shift {
            context.cursor += shift;
            context.extend_pieces(open_block.pieces, block_start, shift);
        }

        self.block_break(context, style.break_after, style.avoid_break_after);
        context.collapse_margin(margin[axes.block_end].unwrap_or(0.0));
    }

    fn block_frame(
        &self,
        node: &BlockBox,
        area: Area,
        is_root: bool,
        inline_size: Option<f32>,
        axes: &Axes,
    ) -> BlockFrame {
        let style = &*node.style;
        let has_paragraphs = node
            .children
            .iter()
            .any(|child| matches!(child, Child::Paragraph(_)));
        let has_own_font_size = self.settings.is_jlreq()
            && !is_root
            && (style.font_size - self.root_font_size).abs() > 0.5
            && has_paragraphs;
        let is_page =
            self.settings.is_paragraph_mode() && self.tree.page_elements.contains(&node.element);
        let pitch = self.pitch;
        let padding = |side: usize| snap(style.padding[side].resolve(area.inline_size));
        let has_lone_picture = node
            .children
            .iter()
            .any(|child| self.is_picture_only(child));
        let is_padded = padding(axes.block_start) + padding(axes.block_end) > 0.0;
        let is_framed = style.border(axes.block_start) + style.border(axes.block_end) > 0.0
            || is_padded && style.background != [0; 4];
        let interrupts_grid = self.settings.is_jlreq()
            && !is_root
            && !has_own_font_size
            && !is_page
            && self.depth == 0
            && (is_framed || is_padded || has_lone_picture);
        let is_on_grid = self.settings.is_jlreq() && !is_root && self.depth == 0;
        let edge = |side: usize| {
            let on_grid =
                is_on_grid && !is_framed && (side == axes.block_start || side == axes.block_end);
            (if on_grid {
                (padding(side) / pitch).round() * pitch
            } else {
                padding(side)
            }) + snap(style.border(side))
        };
        let margin = |side: usize| {
            if is_root || (is_page && side == axes.block_start) {
                Some(0.0)
            } else {
                style.margin[side].map(|margin| snap(margin.resolve(area.inline_size)))
            }
        };
        let inline_edges = edge(axes.inline_start) + edge(axes.inline_end);
        let block_edges = edge(axes.block_start) + edge(axes.block_end);
        let size = |which: usize, containing: Option<f32>, extra: f32| {
            let value = match style.size[which]? {
                Length::Px(px) => Some(px),
                Length::Percent(percent) => {
                    containing.map(|containing| containing * percent / 100.0)
                }
            };
            value.map(|value| {
                if style.is_border_box {
                    (snap(value) - extra).max(0.0)
                } else {
                    snap(value)
                }
            })
        };
        let min_inline_size =
            size(axes.inline_size + 2, Some(area.inline_size), inline_edges).unwrap_or(0.0);
        let max_inline_size = size(axes.inline_size + 4, Some(area.inline_size), inline_edges)
            .unwrap_or(f32::INFINITY);
        let fixed = margin(axes.inline_start).unwrap_or(0.0)
            + margin(axes.inline_end).unwrap_or(0.0)
            + inline_edges;
        let used_inline_size = inline_size
            .or(size(axes.inline_size, Some(area.inline_size), inline_edges))
            .unwrap_or(area.inline_size - fixed)
            .min(max_inline_size)
            .max(min_inline_size)
            .max(0.0);
        let free = (area.inline_size - used_inline_size - fixed).max(0.0);
        let start = match (margin(axes.inline_start), margin(axes.inline_end)) {
            (None, None) => free / 2.0,
            (None, Some(_)) => free,
            (Some(start), _) => start,
        };
        let min_block_size = size(axes.block_size + 2, area.block_size, block_edges).unwrap_or(0.0);
        let max_block_size =
            size(axes.block_size + 4, area.block_size, block_edges).unwrap_or(f32::INFINITY);
        let block_size = size(axes.block_size, area.block_size, block_edges)
            .map(|block_size| block_size.min(max_block_size).max(min_block_size));

        BlockFrame {
            edge: [0, 1, 2, 3].map(edge),
            margin: [0, 1, 2, 3].map(margin),
            inline_edges,
            inline_start: start,
            inline_size: used_inline_size,
            min_block_size,
            max_block_size,
            block_size,
            has_own_font_size,
            is_page,
            is_framed,
            has_lone_picture,
            interrupts_grid,
            has_gyou_dori: has_own_font_size || interrupts_grid,
            is_on_grid,
        }
    }

    fn is_picture_only(&self, child: &Child) -> bool {
        match child {
            Child::Block(block) => matches!(block.kind, BoxKind::Image(_)),
            Child::Paragraph(index) => {
                let paragraph = &self.tree.paragraphs[*index as usize];
                let text =
                    &self.tree.text[paragraph.text.start as usize..paragraph.text.end as usize];
                paragraph
                    .atoms
                    .iter()
                    .any(|atom| matches!(atom.kind, AtomKind::Image(_)))
                    && text
                        .chars()
                        .all(|ch| ch == OBJECT_REPLACEMENT || ch.is_whitespace())
            }
        }
    }

    fn marker(&mut self, style: &Style) -> (f32, f32, [u8; 4], Shape) {
        let fonts = &mut self.shaper.fonts;
        let stack = fonts.stack_id_arc(&style.family, style.weight);
        let face = &fonts.faces[fonts.primary_face(stack) as usize];
        let shape = match style.marker {
            Marker::Disc => Shape::Disc,
            Marker::Circle => Shape::Circle,
            _ => Shape::Rect,
        };

        (
            face.ascent_px(style.font_size),
            face.height(style.font_size),
            style.color,
            shape,
        )
    }

    fn lay_out_children(&mut self, context: &mut FormattingContext, node: &BlockBox, inner: Area) {
        let block_area = if self.settings.is_jlreq() && self.depth == 0 && node.element != 0 {
            let (_, reserve, length, start_offset) = self.grid(inner, &node.style);
            Area {
                inline_start: inner.inline_start + start_offset,
                inline_size: length + reserve,
                ..inner
            }
        } else {
            inner
        };

        for child in &node.children {
            match child {
                Child::Block(block) => {
                    self.lay_out_block(context, block, block_area, node.element == 0, None)
                }
                Child::Paragraph(paragraph) => {
                    let center_text = self.settings.is_paragraph_mode()
                        && self.settings.center_text
                        && self.tree.page_elements.contains(&node.element);
                    self.lay_out_paragraph(context, *paragraph, &node.style, inner, center_text)
                }
            }
        }
    }

    fn close_content(
        &self,
        context: &mut FormattingContext,
        frame: &BlockFrame,
        open_block: &OpenBlock,
        axes: &Axes,
    ) {
        if frame.block_size.is_some() && !context.boxes[open_block.index].block_start.is_nan() {
            context.positive_margin = 0.0;
            context.negative_margin = 0.0;
        } else {
            context.commit_margin();
        }

        let pitch = self.pitch;
        let top = context.boxes[open_block.index].block_start + frame.edge[axes.block_start];
        let content = frame
            .block_size
            .unwrap_or(context.cursor - top)
            .min(frame.max_block_size)
            .max(frame.min_block_size);
        let content = if frame.is_on_grid && context.pieces.len() == open_block.pieces {
            (content / pitch).round() * pitch
        } else {
            content
        };

        context.cursor = top + content + frame.edge[axes.block_end];
    }

    fn center_in_lines(
        &self,
        context: &mut FormattingContext,
        open_block: &OpenBlock,
        style: &Style,
    ) {
        let pitch = self.pitch;
        let start = context.boxes[open_block.index].block_start;
        let extent = context.cursor - start;
        let shift = ((extent / pitch - 0.01).ceil().max(1.0) * pitch - extent) / 2.0;

        context.shift(open_block.starts(open_block.index + 1), shift);

        let keeps_with_next = style.font_size > self.root_font_size;
        for piece in &mut context.pieces[open_block.pieces..] {
            piece.keeps_with_next = keeps_with_next;
        }

        context.cursor += 2.0 * shift;
        context.extend_pieces(open_block.pieces, start, shift);
    }

    fn center_on_page(&self, context: &mut FormattingContext, open_block: &OpenBlock) {
        let block_start = context.boxes[open_block.index].block_start;
        let shift = ((self.capacity - (context.cursor - block_start)) / 2.0).max(0.0);
        context.shift(open_block.starts(open_block.index + 1), shift);
        context.pieces[open_block.pieces].start = block_start;
        context.cursor += shift;
    }

    fn close_box(
        &self,
        context: &mut FormattingContext,
        style: &Style,
        open_block: &OpenBlock,
        axes: &Axes,
    ) {
        let placed = context.boxes[open_block.index];

        if placed.block_start.is_nan() {
            return;
        }

        let block_size = (context.cursor - placed.block_start).max(0.0);
        context.boxes[open_block.index].block_size = block_size;

        let rects = context.box_rects(style, placed, block_size, axes);
        if rects
            .iter()
            .any(|r| r.color[3] != 0 || r.color == READER_TEXT)
        {
            if context.pieces.len() == open_block.pieces && block_size > 0.0 {
                context.push_piece(placed.block_start, context.cursor);
            }
            for piece in &mut context.pieces[open_block.pieces..] {
                piece.is_blank = false;
            }
        }
        context
            .flow
            .rects
            .splice(open_block.rects..open_block.rects, rects);

        if style.avoid_break_inside
            && context.pieces.len() > open_block.pieces
            && block_size <= self.capacity
        {
            context.keep_together(open_block.pieces, placed.block_start);
        }
    }

    fn page_fill(&self) -> f32 {
        (self.capacity / self.pitch + 0.001).floor() * self.pitch
    }

    fn gyou_dori_extent(&self, extent: f32, is_framed: bool) -> Option<f32> {
        let gap = if is_framed {
            self.pitch - self.root_font_size
        } else {
            0.0
        };
        let gyou_dori_extent = ((extent + gap) / self.pitch - 0.01).ceil() * self.pitch;

        let fits = self.settings.continuous_mode || gyou_dori_extent <= self.page_fill() + 0.01;

        (extent > 0.0 && fits).then_some(gyou_dori_extent)
    }

    fn grid(&mut self, area: Area, style: &Style) -> (f32, f32, f32, f32) {
        let stack = self.shaper.fonts.stack_id_arc(&style.family, style.weight);
        let em = style.font_size
            * self
                .shaper
                .ideographic_advance(self.shaper.fonts.primary_face(stack), style.font_size);
        let grid_em = if self.depth == 0 { self.root_em } else { em };
        let (reserve, room, count) =
            self.settings
                .fit_line(area.inline_size, self.hanging_room, grid_em);
        let length = if self.settings.snap_line_length {
            count * grid_em
        } else {
            room
        };
        let start_offset = if self.settings.align_head {
            0.0
        } else {
            (room - length) / 2.0
        };

        (em, reserve, length, start_offset)
    }

    fn containing_size(
        &self,
        context: &FormattingContext,
        area: Area,
    ) -> (Option<f32>, Option<f32>) {
        if context.vertical {
            (area.block_size, Some(area.inline_size))
        } else {
            (Some(area.inline_size), area.block_size)
        }
    }

    fn lay_out_image(
        &mut self,
        context: &mut FormattingContext,
        node: &BlockBox,
        index: u32,
        area: Area,
    ) {
        let style = &*node.style;
        let axes = axes(context.vertical);
        let image = &self.tree.images[index as usize];
        let is_on_grid = self.settings.is_jlreq() && self.depth == 0;
        let area = if is_on_grid {
            let (_, _, length, start_offset) = self.grid(area, style);
            Area {
                inline_start: area.inline_start + start_offset,
                inline_size: length,
                ..area
            }
        } else {
            area
        };
        let (containing_width, containing_height) = self.containing_size(context, area);
        let (width, height) = fit_image(style, image, containing_width, containing_height);
        let (inline_size, block_size) = if context.vertical {
            (height, width)
        } else {
            (width, height)
        };
        let scale = if is_on_grid {
            (area.inline_size / inline_size).min(1.0)
        } else {
            1.0
        };
        let (inline_size, block_size) = (inline_size * scale, block_size * scale);
        let gyou_dori_extent = is_on_grid.then(|| {
            self.gyou_dori_extent(block_size, true)
                .unwrap_or(self.page_fill())
        });
        let margin =
            |side: usize| style.margin[side].map(|margin| margin.resolve(area.inline_size));
        let free = (area.inline_size
            - inline_size
            - margin(axes.inline_start).unwrap_or(0.0)
            - margin(axes.inline_end).unwrap_or(0.0))
        .max(0.0);
        let start = match (margin(axes.inline_start), margin(axes.inline_end)) {
            (None, None) => free / 2.0,
            (None, Some(_)) => free,
            (Some(start), _) => start,
        };

        self.used_margins.push(UsedMargins::inline(
            node.element,
            &axes,
            area.inline_size,
            start,
            margin(axes.inline_end).unwrap_or(area.inline_size - inline_size - start),
        ));
        context.collapse_margin(margin(axes.block_start).unwrap_or(0.0));
        context.commit_margin();

        let extent = gyou_dori_extent.unwrap_or(block_size);
        let (x, y, width, height) = physical(
            context.vertical,
            area.inline_start + start,
            context.cursor + (extent - block_size) / 2.0,
            inline_size,
            block_size,
        );

        context.flow.boxes.push(BoxRect {
            element: node.element,
            x,
            y,
            width,
            height,
        });

        let (x, y, width, height) = contain(image, x, y, width, height);
        context.flow.pictures.push(LaidPicture {
            image: index,
            x,
            y,
            width,
            height,
        });
        context.push_piece(context.cursor, context.cursor + extent);
        context.pieces.last_mut().unwrap().room = (extent - block_size) / 2.0;
        context.inline_end = context.inline_end.max(
            area.inline_start
                + margin(axes.inline_start).unwrap_or(0.0)
                + inline_size
                + margin(axes.inline_end).unwrap_or(0.0),
        );
        context.cursor += extent;
        self.block_break(context, style.break_after, style.avoid_break_after);
        context.collapse_margin(margin(axes.block_end).unwrap_or(0.0));
    }

    fn lay_out_orthogonal(&mut self, context: &mut FormattingContext, node: &BlockBox, area: Area) {
        let style = &*node.style;
        let axes = axes(context.vertical);
        let (vw, vh) = self.settings.viewport();
        let viewport = if context.vertical { vw } else { vh };
        let margin =
            |side: usize| style.margin[side].map(|margin| margin.resolve(area.inline_size));

        context.collapse_margin(margin(axes.block_start).unwrap_or(0.0));
        context.commit_margin();

        let block_margins =
            margin(axes.block_start).unwrap_or(0.0) + margin(axes.block_end).unwrap_or(0.0);
        let laid_box = self.lay_out_independent(
            node,
            !context.vertical,
            (area.block_size.unwrap_or(viewport).min(viewport) - block_margins).max(0.0),
            Some(area.inline_size),
            true,
        );
        let free = (area.inline_size
            - laid_box.block_size
            - margin(axes.inline_start).unwrap_or(0.0)
            - margin(axes.inline_end).unwrap_or(0.0))
        .max(0.0);
        let start = match (margin(axes.inline_start), margin(axes.inline_end)) {
            (None, None) => free / 2.0,
            (None, Some(_)) => free,
            (Some(start), _) => start,
        };

        self.used_margins.push(UsedMargins::inline(
            node.element,
            &axes,
            area.inline_size,
            start,
            margin(axes.inline_end).unwrap_or(area.inline_size - laid_box.block_size - start),
        ));

        let (x, y, _, _) = physical(
            context.vertical,
            area.inline_start + start,
            context.cursor,
            laid_box.block_size,
            laid_box.inline_size,
        );
        let mut flow = laid_box.flow;
        flow.shift(x, y);
        context.flow.append(flow);
        context.push_piece(context.cursor, context.cursor + laid_box.inline_size);
        context.inline_end = context.inline_end.max(
            area.inline_start
                + margin(axes.inline_start).unwrap_or(0.0)
                + laid_box.block_size
                + margin(axes.inline_end).unwrap_or(0.0),
        );
        context.cursor += laid_box.inline_size;
        self.block_break(context, style.break_after, style.avoid_break_after);
        context.collapse_margin(margin(axes.block_end).unwrap_or(0.0));
    }

    fn lay_out_independent(
        &mut self,
        node: &BlockBox,
        vertical: bool,
        available: f32,
        block_size: Option<f32>,
        shrinks_to_fit: bool,
    ) -> LaidBox {
        let axes = axes(vertical);
        let area = Area {
            inline_start: 0.0,
            inline_size: available,
            block_size,
        };
        let mut context = FormattingContext::new(vertical, None);

        self.depth += 1;
        self.lay_out_block(&mut context, node, area, true, None);

        if shrinks_to_fit && !context.has_wrapped && node.style.size[axes.inline_size].is_none() {
            let style = &node.style;
            let edge = |side: usize| style.padding[side].resolve(available) + style.border(side);
            let content_size = context.inline_end - edge(axes.inline_start);

            if content_size
                < context.boxes[0].inline_size
                    - edge(axes.inline_start)
                    - edge(axes.inline_end)
                    - 0.01
            {
                context = FormattingContext::new(vertical, None);
                self.lay_out_block(&mut context, node, area, true, Some(content_size.max(0.0)));
            }
        }

        self.depth -= 1;

        let root_box = context.boxes[0];
        let mut flow = context.finish();
        if vertical {
            flow.shift(root_box.block_size, 0.0);
        }

        LaidBox {
            flow,
            inline_size: root_box.inline_size,
            block_size: root_box.block_size,
            margin: [0.0; 4],
        }
    }

    fn lay_out_atom(
        &mut self,
        context: &FormattingContext,
        atom: &crate::tree::Atom,
        area: Area,
    ) -> LaidBox {
        let axes = axes(context.vertical);
        let style = &*atom.style;
        let margin = |side: usize| match atom.kind {
            AtomKind::Outside(index) => self.host.atoms[index as usize].margin[side],
            _ => style.margin[side].map_or(0.0, |margin| margin.resolve(area.inline_size)),
        };
        let margins = [
            margin(axes.inline_start),
            margin(axes.inline_end),
            margin(axes.block_start),
            margin(axes.block_end),
        ];

        self.used_margins.push(UsedMargins::inline(
            atom.element,
            &axes,
            area.inline_size,
            margins[0],
            margins[1],
        ));

        let mut laid_box = match &atom.kind {
            AtomKind::Image(index) => {
                let image = &self.tree.images[*index as usize];
                let (containing_width, containing_height) = self.containing_size(context, area);
                let (width, height) = fit_image(style, image, containing_width, containing_height);
                let mut flow = Flow::default();
                flow.boxes.push(BoxRect {
                    element: atom.element,
                    x: 0.0,
                    y: 0.0,
                    width,
                    height,
                });

                let (x, y, image_width, image_height) = contain(image, 0.0, 0.0, width, height);
                flow.pictures.push(LaidPicture {
                    image: *index,
                    x,
                    y,
                    width: image_width,
                    height: image_height,
                });

                let (inline_size, block_size) = if context.vertical {
                    (height, width)
                } else {
                    (width, height)
                };
                LaidBox {
                    flow,
                    inline_size,
                    block_size,
                    margin: margins,
                }
            }
            AtomKind::Outside(index) => {
                let outside = self.host.atoms[*index as usize];
                let (width, height) = (snap(outside.width), snap(outside.height));
                let mut flow = Flow::default();
                flow.boxes.push(BoxRect {
                    element: atom.element,
                    x: 0.0,
                    y: 0.0,
                    width,
                    height,
                });

                let (inline_size, block_size) = if context.vertical {
                    (height, width)
                } else {
                    (width, height)
                };
                LaidBox {
                    flow,
                    inline_size,
                    block_size,
                    margin: margins,
                }
            }
            AtomKind::Block(block) if block.style.vertical != context.vertical => {
                let (vw, vh) = self.settings.viewport();
                let viewport = if context.vertical { vw } else { vh };
                let laid_box = self.lay_out_independent(
                    block,
                    !context.vertical,
                    area.block_size.unwrap_or(viewport).min(viewport),
                    Some(area.inline_size),
                    true,
                );
                LaidBox {
                    inline_size: laid_box.block_size,
                    block_size: laid_box.inline_size,
                    ..laid_box
                }
            }
            AtomKind::Block(block) => self.lay_out_independent(
                block,
                context.vertical,
                (area.inline_size - margins[0] - margins[1]).max(0.0),
                area.block_size,
                true,
            ),
        };
        laid_box.margin = margins;
        laid_box
    }

    fn lay_out_paragraph(
        &mut self,
        context: &mut FormattingContext,
        index: u32,
        block: &Arc<Style>,
        area: Area,
        center_text: bool,
    ) {
        let tree = self.tree;
        let source = &tree.paragraphs[index as usize];
        let vertical = context.vertical;
        let mut atoms: Vec<Option<LaidBox>> = source
            .atoms
            .iter()
            .map(|atom| Some(self.lay_out_atom(context, atom, area)))
            .collect();
        let paragraph = self.shape_paragraph(vertical, index, source, block, &atoms);
        let units = &paragraph.units;
        let stack = self.shaper.fonts.stack_id_arc(&block.family, block.weight);
        let settings = self.settings;
        let indent = block.text_indent.resolve(area.inline_size);
        let first_line = context.flow.lines.len().min(self.host.line_insets.len());
        let insets = &self.host.line_insets[first_line..];
        let (lines, grid) = self.break_paragraph(&paragraph, source, block, area, insets, vertical);
        let metrics = LineMetrics::new(
            &mut self.shaper.fonts,
            settings,
            &tree.text,
            source,
            block,
            stack,
            vertical,
        );
        let faces = &self.shaper.fonts.faces;
        let top = context.cursor + context.positive_margin + context.negative_margin;
        let is_unwrapped = center_text
            && lines
                .iter()
                .all(|(range, is_last, _)| *is_last || units[range.end - 1].is_hard_break);
        let widest = is_unwrapped.then(|| {
            lines
                .iter()
                .enumerate()
                .map(|(n, (range, _, composed))| match composed {
                    Some(composed) => composed.indent + composed.width,
                    None => {
                        let indent = if n == 0 { indent } else { 0.0 };
                        plain_start(units, range.clone(), Align::Start, area, indent).2
                            - area.inline_start
                    }
                })
                .fold(0.0, f32::max)
        });

        let line_count = lines.len();
        for (n, (range, is_last, composed)) in lines.into_iter().enumerate() {
            context.has_wrapped |= !is_last && !units[range.end - 1].is_hard_break;

            let line_units = &units[range.clone()];
            let inset = insets.get(n).copied().unwrap_or_default();
            let (over, under, inks) = metrics.extent(
                faces,
                &paragraph,
                &atoms,
                line_units,
                n == 0 && inset.before == 0.0,
            );
            let align = match &composed {
                Some(line) if !settings.is_jlreq() => {
                    composition::line_align(block, line, settings.expand_lines)
                }
                _ => line_align(block, is_last),
            };
            let (inline_start, expansion, extent) = match (&composed, widest) {
                (Some(composed), Some(widest)) => {
                    let width = composed.indent + composed.width;
                    let offset = match align {
                        Align::End => widest - width,
                        Align::Center => (widest - width) / 2.0,
                        Align::Start | Align::Justify => 0.0,
                    };
                    let inline_start = area.inline_start
                        + grid.start_offset
                        + (composed.length - widest).max(0.0) / 2.0
                        + offset;
                    (inline_start, 0.0, inline_start + width)
                }
                (Some(composed), None) => {
                    let area = if settings.is_jlreq() {
                        area
                    } else {
                        Area {
                            inline_start: area.inline_start + inset.start,
                            inline_size: composed.length,
                            ..area
                        }
                    };
                    composed_start(
                        composed,
                        align,
                        area,
                        grid,
                        settings.is_jlreq() && settings.snap_line_length,
                    )
                }
                (None, widest) => {
                    let area = Area {
                        inline_start: area.inline_start + inset.start,
                        inline_size: area.inline_size - inset.start - inset.end,
                        ..area
                    };

                    plain_start(
                        units,
                        range.clone(),
                        align,
                        widest.map_or(area, |widest| Area {
                            inline_start: area.inline_start
                                + (area.inline_size - widest).max(0.0) / 2.0,
                            inline_size: widest.min(area.inline_size),
                            ..area
                        }),
                        if n == 0 { indent } else { 0.0 },
                    )
                }
            };
            let overflow = if settings.is_jlreq() {
                ruby_overflow(&paragraph, faces, line_units, vertical, over)
            } else {
                0.0
            };

            context.commit_margin();
            context.cursor += inset.before;

            if let Some(previous) = context.pieces.last() {
                context.cursor += (overflow - (context.cursor - previous.end + previous.room))
                    .clamp(0.0, overflow);
            }

            let baseline = context.cursor + over;
            let (x, y) = if vertical {
                (-baseline, inline_start)
            } else {
                (inline_start, baseline)
            };
            let aligned_shifts = metrics.aligned_shifts(&inks, line_units, over, under);
            let (rubies_after_ink, rubies_before_ink) = if settings.is_jlreq() {
                (Vec::new(), Vec::new())
            } else {
                (
                    metrics.rubies_after_ink(&paragraph, &atoms, range.clone(), over),
                    metrics.rubies_before_ink(&paragraph, &atoms, range.clone(), over),
                )
            };
            let units = range.start as u32..range.end as u32;
            let line = Line {
                paragraph: index,
                units,
                x,
                y,
                top: if vertical {
                    area.inline_start
                } else {
                    baseline - over
                },
                vertical,
                expansion,
                over,
                under,
                overflow,
                composed: composed.map(Box::new),
                aligned_shifts,
                rubies_after_ink,
                rubies_before_ink,
            };
            let atoms_end = metrics.place_atoms(
                context,
                &paragraph,
                &line,
                &mut atoms,
                &mut self.opportunities,
                (inline_start, baseline),
            );

            context.flow.lines.push(line);
            let is_blank = context.marker.is_none() && line_units.iter().all(|u| u.is_hard_break);
            context.place_marker(area.inline_start, baseline);
            context.push_piece(context.cursor, context.cursor + over + under);

            if self.shaper.composition.is_some()
                && n + 1 < line_count
                && (n + 1 < block.orphans || line_count - n - 1 < block.widows)
            {
                context.line_keeps.push(context.pieces.len() - 1);
            }
            let piece = context.pieces.last_mut().unwrap();
            piece.is_blank = is_blank;
            (piece.overflow, piece.room) = (overflow, piece.end - atoms_end);
            context.inline_end = context.inline_end.max(extent);
            context.cursor += over + under;
        }

        if context.positive_margin == 0.0 && context.negative_margin == 0.0 {
            context.cursor = top + snap(context.cursor - top);
        }

        self.paragraphs[index as usize] = Some(paragraph);
    }

    fn shape_paragraph(
        &mut self,
        vertical: bool,
        index: u32,
        source: &Paragraph,
        block: &Arc<Style>,
        atoms: &[Option<LaidBox>],
    ) -> ShapedParagraph {
        if let Some(paragraph) = self.paragraphs[index as usize].take() {
            return paragraph;
        }

        let tree = self.tree;
        let timer = Stats::start();

        self.shaper.vertical = vertical;
        self.shaper.atom_sizes.clear();
        self.shaper
            .atom_sizes
            .extend(atoms.iter().flatten().map(|laid_box| {
                (
                    laid_box.inline_size + laid_box.margin[0] + laid_box.margin[1],
                    laid_box.block_size + laid_box.margin[2] + laid_box.margin[3],
                )
            }));

        let previous = self.previous.get_mut(index as usize).and_then(Option::take);
        let paragraph = self
            .shaper
            .shape_paragraph(tree, source, block, previous, &mut self.stats);
        self.stats.stop(Stage::Shape, timer);
        self.stats.add(&std::mem::take(&mut self.shaper.stats));

        paragraph
    }

    fn break_paragraph(
        &mut self,
        paragraph: &ShapedParagraph,
        source: &Paragraph,
        block: &Style,
        area: Area,
        insets: &[LineInset],
        vertical: bool,
    ) -> (Vec<BrokenLine>, Grid) {
        let settings = self.settings;
        let indent = block.text_indent.resolve(area.inline_size);
        let mut lines: Vec<BrokenLine> = Vec::new();
        let (mut start_offset, mut em, mut reserve) = (0.0, 0.0, 0.0);

        if settings.is_jlreq() {
            let length;
            (em, reserve, length, start_offset) = self.grid(area, block);

            let faces = &self.shaper.fonts.faces;
            let is_cjk_face = |face: FaceId| faces[face as usize].is_cjk;
            jlreq::items_into(
                &self.tree.text,
                source,
                paragraph,
                &is_cjk_face,
                settings.kinsoku,
                settings.adjacent_ruby,
                &mut self.jlreq.items,
            );
            let options = Options {
                kinsoku: settings.kinsoku,
                line_end: settings.line_end,
                is_books_reduction: settings.reduction == Reduction::Books,
                hanging: settings.hanging,
                bracket: settings.bracket,
                overhang: settings.overhang,
                ruby_distribution: settings.ruby_distribution,
                ruby_edge: settings.ruby_edge,
                jukugo: settings.jukugo,
                mono_ruby: if vertical {
                    settings.mono_ruby
                } else {
                    MonoRuby::Nakatsuki
                },
                justifies: expands_line(block.text_align, settings.expand_lines),
                justifies_last: block.text_align_last == AlignLast::Justify,
            };
            let items = std::mem::take(&mut self.jlreq.items);
            let composer = jlreq::ParagraphComposer::with_scratch(
                paragraph,
                &items,
                &options,
                &mut self.jlreq,
            );
            let mut composed = composer.compose_with(length, indent, &mut self.jlreq);

            composer.audit(&mut composed);
            composer.return_scratch(&mut self.jlreq);
            self.jlreq.items = items;
            lines.extend(
                composed
                    .into_iter()
                    .map(|line| (line.units.clone(), line.is_last, Some(line))),
            );
        } else if let Some(mode) = self.shaper.composition {
            let composer = composition::ParagraphComposer {
                text: &self.tree.text,
                source,
                units: &paragraph.units,
                annotations: &paragraph.annotations,
                block,
                settings,
                vertical,
                hanging_room: self.hanging_room,
            };
            lines.extend(
                composer
                    .compose(mode, area.inline_size, insets)
                    .into_iter()
                    .map(|line| (line.units.clone(), line.is_last, Some(line))),
            );
        } else {
            let mut plain = Vec::new();
            let break_word = block.break_word && block.word_break != WordBreak::BreakAll;

            break_lines(
                &paragraph.units,
                area.inline_size,
                indent,
                break_word,
                insets,
                &mut plain,
            );
            lines.extend(
                plain
                    .into_iter()
                    .map(|(range, is_last)| (range, is_last, None)),
            );
        }

        (
            lines,
            Grid {
                start_offset,
                em,
                reserve,
            },
        )
    }
}

type BrokenLine = (Range<usize>, bool, Option<ComposedLine>);

#[derive(Clone, Copy)]
struct Grid {
    start_offset: f32,
    em: f32,
    reserve: f32,
}

type InlineMetrics = (f32, f32, f32, f32);
type EdgeAligned = (Range<u32>, bool, Option<(f32, f32)>);

struct LineMetrics<'a> {
    text: &'a str,
    paragraph: &'a Paragraph,
    vertical: bool,
    is_jlreq: bool,
    honor_annotation_position: bool,
    contains_glyphs: bool,
    primary_faces: Vec<FaceId>,
    edge_aligned: Vec<EdgeAligned>,
    span_metrics: Vec<InlineMetrics>,
    box_metrics: Vec<(Range<u32>, f32, VerticalAlign, InlineMetrics)>,
    strut: (f32, f32),
}

impl<'a> LineMetrics<'a> {
    fn new(
        fonts: &mut Fonts,
        settings: &Settings,
        text: &'a str,
        paragraph: &'a Paragraph,
        block: &Style,
        stack: u16,
        vertical: bool,
    ) -> LineMetrics<'a> {
        let is_jlreq = settings.is_jlreq();
        let primary_faces: Vec<_> = if is_jlreq || vertical {
            Vec::new()
        } else {
            paragraph
                .spans
                .iter()
                .map(|span| {
                    let stack = fonts.stack_id_arc(&span.style.family, span.style.weight);
                    fonts.primary_face(stack)
                })
                .collect()
        };
        let contains_glyphs = is_jlreq || block.contains_glyphs;
        let mut metrics = |style: &Style| {
            let stack = fonts.stack_id_arc(&style.family, style.weight);
            metrics(&fonts.faces[fonts.primary_face(stack) as usize], style)
        };
        let edge_aligned: Vec<_> = paragraph
            .boxes
            .iter()
            .filter(|inline_box| {
                matches!(
                    inline_box.style.vertical_align,
                    VerticalAlign::Top | VerticalAlign::Bottom
                )
            })
            .map(|inline_box| {
                let extent = (!contains_glyphs).then(|| metrics(&inline_box.style)).map(
                    |(ascent, descent, half_leading, _)| {
                        (
                            ascent + half_leading + inline_box.shift,
                            descent + half_leading - inline_box.shift,
                        )
                    },
                );
                (
                    inline_box.text.clone(),
                    inline_box.style.vertical_align == VerticalAlign::Top,
                    extent,
                )
            })
            .collect();
        let span_metrics: Vec<_> = if is_jlreq {
            Vec::new()
        } else {
            paragraph
                .spans
                .iter()
                .map(|span| metrics(&span.style))
                .collect()
        };
        let box_metrics: Vec<_> = if contains_glyphs {
            Vec::new()
        } else {
            paragraph
                .boxes
                .iter()
                .map(|inline_box| {
                    (
                        inline_box.text.clone(),
                        inline_box.shift,
                        inline_box.style.vertical_align,
                        metrics(&inline_box.style),
                    )
                })
                .collect()
        };
        let strut_face = &fonts.faces[fonts.primary_face(stack) as usize];
        let strut = strut(strut_face, block, is_jlreq, vertical);

        LineMetrics {
            text,
            paragraph,
            vertical,
            is_jlreq,
            honor_annotation_position: composition::Mode::for_settings(settings).is_some(),
            contains_glyphs,
            primary_faces,
            edge_aligned,
            span_metrics,
            box_metrics,
            strut,
        }
    }

    fn atom_align(&self, unit: &Unit) -> VerticalAlign {
        self.paragraph.atoms[unit.atom as usize - 1]
            .style
            .vertical_align
    }

    fn aligned_index(&self, unit: &Unit) -> Option<usize> {
        self.edge_aligned
            .iter()
            .position(|(text, _, _)| text.start <= unit.text.start && unit.text.end <= text.end)
    }

    fn middle_shift(&self, unit: &Unit, extent: f32) -> f32 {
        let centered = (!self.contains_glyphs || !self.vertical && !self.is_jlreq)
            && self.atom_align(unit) == VerticalAlign::Middle;
        if centered {
            (self.span_metrics[unit.span as usize].3 - extent) / 2.0
        } else {
            0.0
        }
    }

    fn used_align(&self, unit: &Unit) -> VerticalAlign {
        if self.vertical || self.is_jlreq {
            VerticalAlign::Baseline
        } else {
            self.atom_align(unit)
        }
    }

    fn half_extent(&self, unit: &Unit, extent: f32) -> f32 {
        if self.atom_align(unit) == VerticalAlign::Middle {
            extent / 2.0
        } else {
            (extent / 2.0).round()
        }
    }

    fn is_visible(&self, unit: &Unit, letter_spacing: f32) -> bool {
        is_visible(
            self.text[unit.text.start as usize..]
                .chars()
                .next()
                .unwrap(),
            unit.advance - letter_spacing,
        )
    }

    fn extent(
        &self,
        faces: &[Face],
        paragraph: &ShapedParagraph,
        atoms: &[Option<LaidBox>],
        line: &[Unit],
        is_first_line: bool,
    ) -> (f32, f32, Vec<(f32, f32)>) {
        let vertical = self.vertical;
        let (mut over, mut under) = self.strut;
        let (mut top, mut bottom) = (0.0f32, 0.0f32);
        let mut inks = vec![(f32::NEG_INFINITY, f32::NEG_INFINITY); self.edge_aligned.len()];
        let on_line = |text: &Range<u32>| {
            line.first().is_some_and(|unit| text.end > unit.text.start)
                && line.last().is_some_and(|unit| text.start < unit.text.end)
        };

        for (_, shift, align, (ascent, descent, half_leading, _)) in self
            .box_metrics
            .iter()
            .filter(|(text, _, _, _)| on_line(text))
        {
            match align {
                VerticalAlign::Top => top = top.max(ascent + descent + 2.0 * half_leading),
                VerticalAlign::Bottom => bottom = bottom.max(ascent + descent + 2.0 * half_leading),
                _ => {
                    over = over.max(ascent + half_leading + shift);
                    under = under.max(descent + half_leading - shift);
                }
            }
        }

        for unit in line {
            let span = &self.paragraph.spans[unit.span as usize];
            let face = &faces[match self.primary_faces.get(unit.span as usize) {
                Some(&primary)
                    if unit.atom == 0 && !self.is_visible(unit, span.style.letter_spacing) =>
                {
                    primary
                }
                _ => unit.face,
            } as usize];

            if unit.atom != 0 {
                let laid_box = atoms[unit.atom as usize - 1].as_ref().unwrap();
                let extent = laid_box.block_size + laid_box.margin[2] + laid_box.margin[3];
                let (above, below) = if vertical {
                    (
                        self.half_extent(unit, extent),
                        extent - self.half_extent(unit, extent),
                    )
                } else {
                    (extent, 0.0)
                };
                let shift = span.shift + self.middle_shift(unit, extent);

                match self.used_align(unit) {
                    VerticalAlign::Top => top = top.max(extent),
                    VerticalAlign::Bottom => bottom = bottom.max(extent),
                    _ => {
                        over = over.max(above + shift);
                        under = under.max(below - shift);
                    }
                }
            } else if let Some(k) = self.aligned_index(unit) {
                inks[k] = (
                    inks[k].0.max(unit.ink.0 + span.shift),
                    inks[k].1.max(unit.ink.1 - span.shift),
                );
            } else if !self.is_jlreq
                && (self.contains_glyphs
                    || !matches!(
                        span.style.vertical_align,
                        VerticalAlign::Top | VerticalAlign::Bottom
                    ))
            {
                (over, under) = self.glyph_extent(unit, face, over, under);
            }

            if self.is_jlreq {
                continue;
            }

            if !unit.annotation_glyphs.is_empty() && !paragraph.annotations.has_column(unit) {
                let (above, below) =
                    self.annotation_extent(faces, paragraph, unit, face, is_first_line);
                over = over.max(above + span.shift);

                if let Some(below) = below {
                    under = under.max(below - span.shift);
                }
            }
        }

        for ((_, at_top, extent), ink) in self.edge_aligned.iter().zip(&inks) {
            if let (None, true) = (extent, ink.0.is_finite()) {
                let height = ink.0 + ink.1;
                if *at_top {
                    top = top.max(height)
                } else {
                    bottom = bottom.max(height)
                }
            }
        }

        let height = over + under;

        if bottom > top.max(height) {
            over += bottom - height;
        } else if top > height {
            under += top - height;
        }

        let (over, under) = paragraph.annotations.line_extent(over, under);
        (over, under, inks)
    }

    fn rubies_before_ink(
        &self,
        paragraph: &ShapedParagraph,
        atoms: &[Option<LaidBox>],
        range: Range<usize>,
        over: f32,
    ) -> Vec<u32> {
        if self.vertical {
            return Vec::new();
        }

        let units = &paragraph.units;
        range
            .clone()
            .filter(|&k| units[k].overhang > 0.0)
            .filter(|&k| {
                let top = self.content_top(&units[k], atoms, over);
                let mut reach = 0.0;
                (k + 1..range.end)
                    .take_while(|&next| {
                        let is_reached = reach < units[k].overhang;
                        reach += units[next].advance;
                        is_reached
                    })
                    .any(|next| self.content_top(&units[next], atoms, over) > top)
            })
            .map(|k| k as u32)
            .collect()
    }

    fn rubies_after_ink(
        &self,
        paragraph: &ShapedParagraph,
        atoms: &[Option<LaidBox>],
        range: Range<usize>,
        over: f32,
    ) -> Vec<u32> {
        if self.vertical {
            return Vec::new();
        }

        range
            .skip(1)
            .filter(|&k| paragraph.units[k].overhang > 0.0)
            .filter(|&k| {
                let before = self.content_top(&paragraph.units[k - 1], atoms, over);
                before > self.content_top(&paragraph.units[k], atoms, over)
            })
            .map(|k| k as u32)
            .collect()
    }

    fn content_top(&self, unit: &Unit, atoms: &[Option<LaidBox>], over: f32) -> f32 {
        let span = &self.paragraph.spans[unit.span as usize];
        if unit.atom == 0 {
            return self.span_metrics[unit.span as usize].0 + span.shift;
        }

        let laid_box = atoms[unit.atom as usize - 1].as_ref().unwrap();
        let extent = laid_box.block_size + laid_box.margin[2] + laid_box.margin[3];
        match self.used_align(unit) {
            VerticalAlign::Top => over,
            VerticalAlign::Bottom => extent - laid_box.margin[2],
            _ => extent - laid_box.margin[2] + span.shift + self.middle_shift(unit, extent),
        }
    }

    fn glyph_extent(&self, unit: &Unit, face: &Face, mut over: f32, mut under: f32) -> (f32, f32) {
        let span = &self.paragraph.spans[unit.span as usize];
        let (above, below) = if self.contains_glyphs {
            unit.ink
        } else {
            let (ascent, descent, half_leading, _) = self.span_metrics[unit.span as usize];
            (ascent + half_leading, descent + half_leading)
        };

        over = over.max(above + span.shift);
        under = under.max(below - span.shift);

        let has_normal_line_height = !self.vertical && span.style.line_height == LineHeight::Normal;

        if has_normal_line_height
            && unit.face != self.primary_faces[unit.span as usize]
            && self.is_visible(unit, span.style.letter_spacing)
        {
            let ascent = face.ascent_px(unit.size);
            let descent = face.height(unit.size) - ascent;
            let half_leading = (snap(face.line_spacing(unit.size)) - ascent - descent) / 2.0;

            over = over.max(ascent + half_leading + span.shift);
            under = under.max(descent + half_leading - span.shift);
        }

        (over, under)
    }

    fn annotation_extent(
        &self,
        faces: &[Face],
        paragraph: &ShapedParagraph,
        unit: &Unit,
        face: &Face,
        is_first_line: bool,
    ) -> (f32, Option<f32>) {
        let vertical = self.vertical;
        let span = &self.paragraph.spans[unit.span as usize];
        let face = self
            .primary_faces
            .get(unit.span as usize)
            .map_or(face, |&primary| &faces[primary as usize]);
        let is_ruby = paragraph.glyphs[unit.annotation_glyphs.start as usize].role == Role::Ruby;
        let boxed_ruby = self
            .paragraph
            .rubies
            .iter()
            .find(|ruby| ruby.has_box && ruby.base.start == unit.text.start);
        let (style, size) = boxed_ruby.map_or((&span.style, unit.size), |ruby| {
            (&ruby.style, ruby.style.font_size)
        });
        let annotation = if vertical || self.is_jlreq || !is_ruby {
            face.height(unit.annotation_size)
        } else {
            unit.reading_extent.0 + unit.reading_extent.1
        };
        let annotation = match is_ruby || vertical || self.is_jlreq {
            true => snap(annotation),
            false => annotation,
        };
        let base = face.height(size);
        let ascent = if vertical {
            base / 2.0
        } else {
            face.ascent_px(size)
        };
        let half_leading = (style.line_height_px(face.line_spacing(size)) - base) / 2.0;
        let (base_above, base_below) = if self.contains_glyphs && unit.ink.0.is_finite() {
            (unit.ink.0.max(0.0), unit.ink.1.max(0.0))
        } else {
            (ascent + half_leading, base - ascent + half_leading)
        };
        let is_under = if is_ruby {
            !self.is_jlreq
                && (!vertical || self.honor_annotation_position)
                && self.paragraph.rubies.iter().any(|ruby| {
                    ruby.base.start == unit.text.start
                        && ruby.position(self.honor_annotation_position) == RubyPosition::Under
                })
        } else {
            self.honor_annotation_position && style.emphasis_position.after(vertical)
        };
        let (near, far) = if is_under && !is_ruby {
            (
                span.emphasis_edge(size, vertical, base - ascent),
                base_below,
            )
        } else if is_under {
            (base - ascent, base_below)
        } else {
            (ascent, base_above)
        };
        let extent = match (is_ruby && !is_first_line, style.line_height) {
            (false, _) => (near + annotation).max(far),
            (true, LineHeight::Normal) => (near + annotation - half_leading.max(0.0)).max(far),
            (true, _) => far + (base + annotation - base_above - base_below).max(0.0),
        };

        if is_under {
            (base_above, Some(extent))
        } else {
            (extent, (is_ruby && is_first_line).then_some(base - ascent))
        }
    }

    fn aligned_shifts(
        &self,
        inks: &[(f32, f32)],
        line: &[Unit],
        over: f32,
        under: f32,
    ) -> Vec<(Range<u32>, f32)> {
        let on_line = |text: &Range<u32>| {
            line[0].text.start < text.end && text.start < line[line.len() - 1].text.end
        };
        self.edge_aligned
            .iter()
            .zip(inks)
            .filter(|((text, _, _), _)| on_line(text))
            .filter_map(|((text, at_top, extent), ink)| {
                let (above, below) = extent.or(ink.0.is_finite().then_some(*ink))?;
                Some((
                    text.clone(),
                    if *at_top { over - above } else { below - under },
                ))
            })
            .collect()
    }

    fn place_atoms(
        &self,
        context: &mut FormattingContext,
        paragraph: &ShapedParagraph,
        line: &Line,
        atoms: &mut [Option<LaidBox>],
        opportunities: &mut Vec<u32>,
        (inline_start, baseline): (f32, f32),
    ) -> f32 {
        let units = &paragraph.units;
        let mut atoms_end = f32::NEG_INFINITY;

        let has_reading_atoms = paragraph
            .reading_atoms
            .iter()
            .any(|(unit, _, _)| line.units.contains(unit));
        if !has_reading_atoms
            && !units[line.units.start as usize..line.units.end as usize]
                .iter()
                .any(|unit| unit.atom != 0)
        {
            return atoms_end;
        }

        let mut placed = Vec::new();
        let mut reading_pens = Vec::new();
        for_each_pen(paragraph, line, opportunities, |k, pen, _| {
            if units[k].atom != 0 {
                placed.push((k, pen));
            }
            if has_reading_atoms {
                reading_pens.extend(
                    paragraph
                        .reading_atoms
                        .iter()
                        .filter(|&&(unit, _, _)| unit as usize == k)
                        .map(|&(_, glyph, atom)| (glyph, atom, pen)),
                );
            }
        });

        for (glyph, atom, pen) in reading_pens {
            let end = self.place_reading_atom(
                context,
                &paragraph.glyphs[glyph as usize],
                atoms[atom as usize - 1].take(),
                (inline_start + pen, baseline),
            );
            atoms_end = atoms_end.max(end);
        }

        for (k, pen) in placed {
            let unit = &units[k];
            let Some(laid_box) = atoms[unit.atom as usize - 1].take() else {
                continue;
            };
            let extent = laid_box.block_size + laid_box.margin[2] + laid_box.margin[3];
            let span = &self.paragraph.spans[unit.span as usize];
            let shift = span.shift + self.middle_shift(unit, extent);
            let block_start = laid_box.margin[2]
                + match self.used_align(unit) {
                    VerticalAlign::Top => baseline - line.over,
                    VerticalAlign::Bottom => baseline + line.under - extent,
                    _ => {
                        baseline
                            - shift
                            - if self.vertical {
                                self.half_extent(unit, extent)
                            } else {
                                extent
                            }
                    }
                };

            atoms_end = atoms_end.max(block_start + laid_box.block_size);

            let relative_offset = span.relative_offset;
            let (x, y, _, _) = physical(
                self.vertical,
                inline_start + pen + unit.atom_offset + laid_box.margin[0] + relative_offset.0,
                block_start - relative_offset.1 - line.aligned_shift(&unit.text),
                laid_box.inline_size,
                laid_box.block_size,
            );
            let mut flow = laid_box.flow;
            flow.shift(x, y);
            context.flow.append(flow);
        }

        atoms_end
    }

    fn place_reading_atom(
        &self,
        context: &mut FormattingContext,
        glyph: &Glyph,
        laid_box: Option<LaidBox>,
        (unit_start, baseline): (f32, f32),
    ) -> f32 {
        let Some(laid_box) = laid_box else {
            return f32::NEG_INFINITY;
        };
        let extent = laid_box.block_size + laid_box.margin[2] + laid_box.margin[3];
        let block_start = baseline - glyph.block_offset - extent + laid_box.margin[2];

        let (x, y, _, _) = physical(
            self.vertical,
            unit_start + glyph.inline_offset + laid_box.margin[0],
            block_start,
            laid_box.inline_size,
            laid_box.block_size,
        );
        let mut flow = laid_box.flow;
        flow.shift(x, y);
        context.flow.append(flow);
        block_start + laid_box.block_size
    }
}

fn strut(face: &Face, block: &Style, is_jlreq: bool, vertical: bool) -> (f32, f32) {
    let strut = if is_jlreq {
        block.line_height_px(face.normal_line_height(block.font_size))
    } else {
        snap(block.line_height_px(face.line_spacing(block.font_size)))
    };

    if vertical {
        return (strut / 2.0, strut / 2.0);
    }

    let size = block.font_size;
    let ascent = face.ascent_px(size);
    let (ascent, descent) = if is_jlreq {
        (
            (1.0 + face.ideographic_bottom) * size,
            -face.ideographic_bottom * size,
        )
    } else {
        (ascent, face.height(size) - ascent)
    };
    let half_leading = (strut - ascent - descent) / 2.0;

    (ascent + half_leading, descent + half_leading)
}

fn expands_line(align: Align, expand_lines: bool) -> bool {
    expand_lines && matches!(align, Align::Start | Align::Justify)
}

fn line_align(block: &Style, is_last: bool) -> Align {
    match (block.text_align_last, block.text_align, is_last) {
        (_, align, false)
        | (AlignLast::Auto, align @ (Align::Start | Align::End | Align::Center), true) => align,
        (AlignLast::Auto | AlignLast::Start, _, true) => Align::Start,
        (AlignLast::End, _, true) => Align::End,
        (AlignLast::Center, _, true) => Align::Center,
        (AlignLast::Justify, _, true) => Align::Justify,
    }
}

fn composed_start(
    line: &ComposedLine,
    align: Align,
    area: Area,
    grid: Grid,
    snap_line_length: bool,
) -> (f32, f32, f32) {
    let free = (line.length - line.indent - line.width).max(0.0);
    let offset = match align {
        Align::Start | Align::Justify => 0.0,
        Align::End => free,
        Align::Center => free / 2.0,
    };
    let content = if snap_line_length {
        ((line.indent + line.width) / grid.em - 0.001)
            .ceil()
            .max(0.0)
            * grid.em
    } else {
        line.indent + line.width
    };
    let start = area.inline_start
        + (grid.start_offset + offset).min((area.inline_size - line.indent - line.width).max(0.0));

    (start, 0.0, area.inline_start + content + grid.reserve)
}

fn plain_start(
    units: &[Unit],
    range: Range<usize>,
    align: Align,
    area: Area,
    indent: f32,
) -> (f32, f32, f32) {
    let limit = area.inline_size - indent;
    let trailing_space = units[range.clone()]
        .iter()
        .rev()
        .take_while(|unit| unit.is_space)
        .map(|unit| unit.advance)
        .sum::<f32>();
    let mut width = units[range.clone()]
        .iter()
        .map(|unit| unit.advance)
        .sum::<f32>()
        - trailing_space;
    if units[range.clone()]
        .last()
        .is_some_and(|unit| unit.can_hang)
    {
        width = width.min(limit);
    }

    let slack = (limit - width).max(0.0);
    let gaps: u32 = opportunities(units, range).sum();
    let (offset, expansion) = match align {
        Align::Start => (0.0, 0.0),
        Align::End => (slack, 0.0),
        Align::Center => (slack / 2.0, 0.0),
        Align::Justify if gaps > 0 => (0.0, slack / gaps as f32),
        Align::Justify => (0.0, 0.0),
    };
    let start = area.inline_start + indent;

    (start + offset, expansion, start + width)
}

fn ruby_overflow(
    paragraph: &ShapedParagraph,
    faces: &[Face],
    line: &[Unit],
    vertical: bool,
    over: f32,
) -> f32 {
    let rubies = line
        .iter()
        .flat_map(|unit| unit.annotation_glyphs.clone())
        .map(|index| &paragraph.glyphs[index as usize])
        .filter(|glyph| glyph.role == Role::Ruby);
    rubies
        .map(|glyph| {
            glyph.block_offset
                + if vertical {
                    glyph.size
                } else {
                    (1.0 + faces[glyph.face as usize].ideographic_bottom) * glyph.size
                }
                - over
        })
        .fold(0.0, f32::max)
}

pub fn lay_out(tree: &Tree, shaper: &mut Shaper, settings: &Settings) -> Layout {
    relayout(tree, shaper, settings, Vec::new(), HostLayout::default())
}

pub fn relayout(
    tree: &Tree,
    shaper: &mut Shaper,
    settings: &Settings,
    previous: Vec<Option<ShapedParagraph>>,
    host: HostLayout,
) -> Layout {
    let [top, right, bottom, left] = settings.effective_margins();
    let [_, right_inset, bottom_inset, _] = settings.insets();
    let hanging_room = if settings.vertical_writing {
        bottom_inset
    } else {
        right_inset
    };
    let block_margin = if settings.vertical_writing {
        right
    } else {
        top
    };

    if [top, right, bottom, left] == [0.0; 4] {
        return lay_out_area(
            tree,
            shaper,
            settings,
            previous,
            host,
            hanging_room,
            block_margin,
        );
    }

    let inner = Settings {
        page_width: settings.page_width - left - right,
        page_height: settings.page_height - top - bottom,
        margin: [0.0; 4],
        ..settings.clone()
    };
    let mut layout = lay_out_area(
        tree,
        shaper,
        &inner,
        previous,
        host,
        hanging_room,
        block_margin,
    );
    layout.flow.shift(left, top);
    layout.origin += block_margin;

    for page in &mut layout.pages {
        *page += block_margin;
    }

    layout
}

fn lay_out_area(
    tree: &Tree,
    shaper: &mut Shaper,
    settings: &Settings,
    previous: Vec<Option<ShapedParagraph>>,
    host: HostLayout,
    hanging_room: f32,
    block_margin: f32,
) -> Layout {
    let vertical_writing = settings.vertical_writing;
    let (vw, vh) = settings.viewport();
    let [top, _, _, side] = settings.insets();
    let (origin, capacity) = if vertical_writing {
        (side, settings.page_width - 2.0 * side)
    } else {
        (top, settings.page_height - 2.0 * top)
    };

    shaper.is_jlreq = settings.is_jlreq();
    shaper.composition = composition::Mode::for_settings(settings);
    shaper.split_pairs = match settings.kinsoku {
        jlreq::Kinsoku::Newspaper | jlreq::Kinsoku::Loose if shaper.is_jlreq => {
            Some(settings.kinsoku)
        }
        _ => None,
    };
    let timer = Stats::start();
    if FontShaping::SHAPES_IN_BATCHES {
        shaper.vertical = vertical_writing;
        shaper.shape_tree(tree, &previous);
    }

    let (pitch, root_font_size, root_em) = root_metrics(tree, shaper, settings);
    let paged = settings.is_jlreq() && !settings.continuous_mode && !settings.split_paragraphs;
    let gap = if paged { pitch - root_font_size } else { 0.0 };
    let capacity = capacity + gap;
    let fill = if paged {
        (capacity / pitch + 0.001).floor() * pitch
    } else {
        capacity
    };
    let extra_margin = if paged {
        (capacity - fill - gap) / 2.0
    } else {
        0.0
    };
    let mut engine = LayoutPass {
        tree,
        shaper,
        settings,
        paragraphs: tree.paragraphs.iter().map(|_| None).collect(),
        previous,
        capacity,
        hanging_room,
        depth: 0,
        opportunities: Vec::new(),
        jlreq: jlreq::Scratch::default(),
        pitch,
        root_font_size,
        root_em,
        stats: Stats::default(),
        used_margins: Vec::new(),
        host,
    };
    engine.stats.stop(Stage::Shape, timer);
    engine.stats.add(&std::mem::take(&mut engine.shaper.stats));

    let Some(root) = &tree.root else {
        return engine.into_single_page(Flow::default(), origin, 0.0);
    };

    if tree.is_image_page
        && !settings.continuous_mode
        && let Some((style, index, element)) = find_image(root, tree)
    {
        let flow = engine.lay_out_image_page(&style, index, element, (side, top));
        return engine.into_single_page(flow, origin, capacity);
    }

    let mut context =
        FormattingContext::new(vertical_writing, settings.is_jlreq().then_some(pitch));
    engine.lay_out_block(
        &mut context,
        root,
        Area {
            inline_start: 0.0,
            inline_size: if vertical_writing { vh } else { vw },
            block_size: Some(if vertical_writing { vw } else { vh }),
        },
        true,
        None,
    );

    let timer = Stats::start();
    let mut pieces = std::mem::take(&mut context.pieces);
    let end_slack = if paged {
        (capacity - fill) / 2.0 + if settings.is_paired { 0.0 } else { origin }
    } else {
        0.0
    };
    if engine.shaper.composition.is_some() && !settings.continuous_mode {
        composition::keep_lines(&mut pieces, &context.line_keeps, fill);
    }
    let mut pages = paginate(
        &pieces,
        settings,
        origin,
        fill,
        (block_margin, extra_margin, end_slack),
    );
    engine.stats.stop(Stage::Paginate, timer);

    let mut flow = context.finish();
    if vertical_writing {
        flow.shift(settings.page_width, 0.0);
    }
    if !settings.continuous_mode && !settings.split_paragraphs {
        centre_lone_pictures(&mut flow, &mut pieces, &mut pages, fill, settings);
    }
    let extent = pieces
        .iter()
        .map(|piece| piece.end)
        .fold(pages[0], f32::max)
        - pages[0];

    Layout {
        paragraphs: engine.paragraphs,
        flow,
        pages,
        origin,
        extra_margin,
        capacity,
        extent,
        stats: engine.stats,
        used_margins: engine.used_margins,
        flow_index: OnceLock::new(),
    }
}

fn root_metrics(tree: &Tree, shaper: &mut Shaper, settings: &Settings) -> (f32, f32, f32) {
    let body = tree.root.as_ref().and_then(|root| {
        root.children.iter().find_map(|child| {
            if let Child::Block(block) = child {
                Some(block.style.clone())
            } else {
                None
            }
        })
    });

    match &body {
        Some(style) => {
            let stack = shaper.fonts.stack_id_arc(&style.family, style.weight);
            let primary = shaper.fonts.primary_face(stack);
            let pitch = style.line_height_px(
                shaper.fonts.faces[primary as usize].normal_line_height(style.font_size),
            );
            (
                pitch,
                style.font_size,
                style.font_size * shaper.ideographic_advance(primary, style.font_size),
            )
        }
        None => (settings.font_size, settings.font_size, settings.font_size),
    }
}

fn centre_lone_pictures(
    flow: &mut Flow,
    pieces: &mut [Piece],
    pages: &mut [f32],
    fill: f32,
    settings: &Settings,
) {
    let vertical = settings.vertical_writing;
    let block_start = |x: f32, y: f32, width: f32| {
        if vertical {
            settings.page_width - x - width
        } else {
            y
        }
    };
    let line_start = |line: &Line| {
        if vertical {
            settings.page_width - line.x
        } else {
            line.y
        }
    };

    for k in 0..pages.len() {
        let (page, next) = (pages[k], pages.get(k + 1).copied().unwrap_or(f32::INFINITY));
        let on_page = |piece: &&Piece| piece.start >= page - 0.01 && piece.start < next - 0.01;
        let [&piece] = pieces.iter().filter(on_page).collect::<Vec<_>>()[..] else {
            continue;
        };

        let in_piece = |start: f32| start >= piece.start - 0.01 && start < piece.end + 0.01;
        let pictures = flow
            .pictures
            .iter()
            .filter(|picture| in_piece(block_start(picture.x, picture.y, picture.width)))
            .count();
        let has_text = flow.lines.iter().any(|line| in_piece(line_start(line)));
        let has_rect = flow
            .rects
            .iter()
            .any(|rect| in_piece(block_start(rect.x, rect.y, rect.width)));
        let shift = page + fill / 2.0 - (piece.start + piece.end) / 2.0;
        if pictures != 1 || has_text || has_rect || shift <= 0.0 {
            continue;
        }

        let after = |start: f32| start >= piece.start - 0.01;
        let (dx, dy) = if vertical {
            (-shift, 0.0)
        } else {
            (0.0, shift)
        };
        for line in &mut flow.lines {
            if after(line_start(line)) {
                (line.x, line.y) = (line.x + dx, line.y + dy);
                line.top += dy;
            }
        }
        for rect in &mut flow.rects {
            if after(block_start(rect.x, rect.y, rect.width)) {
                (rect.x, rect.y) = (rect.x + dx, rect.y + dy);
            }
        }
        for picture in &mut flow.pictures {
            if after(block_start(picture.x, picture.y, picture.width)) {
                (picture.x, picture.y) = (picture.x + dx, picture.y + dy);
            }
        }
        for item in &mut flow.boxes {
            if after(block_start(item.x, item.y, item.width)) {
                (item.x, item.y) = (item.x + dx, item.y + dy);
            }
        }
        for later in pieces.iter_mut().filter(|later| after(later.start)) {
            (later.start, later.end) = (later.start + shift, later.end + shift);
        }
        for later in &mut pages[k + 1..] {
            *later += shift;
        }
    }
}

fn paginate(
    pieces: &[Piece],
    settings: &Settings,
    origin: f32,
    fill: f32,
    (block_margin, extra_margin, end_slack): (f32, f32, f32),
) -> Vec<f32> {
    let page_start = |page: f32, piece: &Piece| {
        let excess = if piece.overflow > 0.0 {
            (piece.overflow - (piece.start - page + origin + block_margin + extra_margin)).max(0.0)
        } else {
            0.0
        };
        (page - excess, excess.min(end_slack))
    };
    let (first, mut allowance) = pieces
        .first()
        .map_or((origin, 0.0), |piece| page_start(origin, piece));
    let mut pages = vec![first];
    let breakable: &[Piece] = if settings.continuous_mode {
        &[]
    } else {
        pieces
    };

    let mut has_content = false;
    for (k, piece) in breakable.iter().enumerate() {
        let page = *pages.last().unwrap();
        let limit = page + fill + allowance;
        let overflows = |piece: &Piece| piece.end > limit + 0.01;

        let breaks_group = piece.keeps_with_next
            && (k == 0 || !pieces[k - 1].keeps_with_next)
            && pieces[k..]
                .iter()
                .find(|later| !later.keeps_with_next)
                .is_some_and(|next| !next.starts_page && overflows(next));
        if piece.start > page + 0.01
            && ((k > 0 && piece.starts_page) || overflows(piece) || breaks_group)
        {
            let (start, next_allowance) = page_start(piece.start, piece);
            if has_content {
                pages.push(start);
            } else {
                *pages.last_mut().unwrap() = start;
            }
            allowance = next_allowance;
            has_content = false;
        }
        has_content |= !piece.is_blank;
    }
    if !has_content && pages.len() > 1 {
        pages.pop();
    }

    pages
}

impl LayoutPass<'_> {
    fn lay_out_image_page(
        &mut self,
        style: &Style,
        index: u32,
        element: u32,
        (side, top): (f32, f32),
    ) -> Flow {
        let (settings, vertical_writing) = (self.settings, self.settings.vertical_writing);
        let image = &self.tree.images[index as usize];
        let (mut side, mut top) = (side, top);
        let spread_width = if settings.is_paired {
            2.0 * settings.page_width
        } else {
            settings.page_width
        };
        let (mut width, mut height) = (spread_width - 2.0 * side, settings.page_height - 2.0 * top);

        if settings.is_jlreq() {
            let (_, _, length, start_offset) = self.grid(
                Area {
                    inline_start: 0.0,
                    inline_size: if vertical_writing { height } else { width },
                    block_size: None,
                },
                style,
            );

            if vertical_writing {
                (top, height) = (top + start_offset, length)
            } else {
                (side, width) = (side + start_offset, length)
            }
        }

        let mut style = style.clone();

        if image.width > image.height {
            style.size[MAX_WIDTH as usize] = Some(Length::Px(width));
        }

        let (image_width, image_height) = fit_image(&style, image, Some(width), Some(height));
        let scale = if settings.is_jlreq() {
            (if vertical_writing {
                height / image_height
            } else {
                width / image_width
            })
            .min(1.0)
        } else {
            1.0
        };
        let (image_width, image_height) = (image_width * scale, image_height * scale);
        let (x, y) = (
            side + (width - image_width) / 2.0,
            top + (height - image_height) / 2.0,
        );
        let (free_x, free_y) = (
            ((width - image_width) / 2.0).max(0.0),
            ((height - image_height) / 2.0).max(0.0),
        );

        self.used_margins.push(UsedMargins {
            element,
            containing_size: if vertical_writing { height } else { width },
            margin: [Some(free_y), Some(free_x), Some(free_y), Some(free_x)],
        });

        let mut flow = Flow::default();
        flow.boxes.push(BoxRect {
            element,
            x,
            y,
            width: image_width,
            height: image_height,
        });

        let (x, y, width, height) = contain(image, x, y, image_width, image_height);
        flow.pictures.push(LaidPicture {
            image: index,
            x,
            y,
            width,
            height,
        });

        flow
    }

    fn into_single_page(self, flow: Flow, origin: f32, extent: f32) -> Layout {
        Layout {
            paragraphs: self.paragraphs,
            flow,
            pages: vec![origin],
            origin,
            extra_margin: 0.0,
            capacity: self.capacity,
            extent,
            stats: Stats::default(),
            used_margins: self.used_margins,
            flow_index: OnceLock::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_right_to_left_stretch_is_reversed() {
        assert_eq!(visual_order(&[0, 0, 1, 1, 1, 0]), [0, 1, 4, 3, 2, 5]);
    }

    #[test]
    fn numbers_inside_right_to_left_text_keep_their_order() {
        assert_eq!(visual_order(&[0, 1, 2, 2, 1]), [0, 4, 2, 3, 1]);
    }

    #[test]
    fn text_without_levels_stays_in_order() {
        assert_eq!(visual_order(&[0, 0, 0]), [0, 1, 2]);
    }
}
