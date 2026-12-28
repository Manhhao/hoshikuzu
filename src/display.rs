use std::ops::Range;

use rustc_hash::FxHashSet;

use crate::font::FaceId;
use crate::layout::{Layout, Line, composition, for_each_pen, glyph_shift};
use crate::settings::{Composer, FuriganaMode, Settings};
use crate::shape::{Role, ShapedParagraph, Unit};
use crate::style::{LINE_THROUGH, OVERLINE, READER_TEXT, UNDERLINE};
use crate::tree::{InlineBox, Span, Tree};

#[derive(Clone)]
pub struct GlyphItem {
    pub face: FaceId,
    pub id: u32,
    pub size: f32,
    pub x: f32,
    pub y: f32,
    pub line_top: f32,
    pub x_scale: f32,
    pub sideways: bool,
    pub vertical: bool,
    pub color: [u8; 4],
    pub text: Range<u32>,
    pub role: Role,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Shape {
    Rect,
    Disc,
    Circle,
}

#[derive(Clone, Copy)]
pub struct RectItem {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color: [u8; 4],
    pub shape: Shape,
}

pub struct ImageItem {
    pub image: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub is_blurred: bool,
    pub is_gaiji: bool,
}

#[derive(Default)]
pub struct DisplayList {
    pub glyphs: Vec<GlyphItem>,
    pub rects: Vec<RectItem>,
    pub images: Vec<ImageItem>,
    pub reading_bars: Vec<(Range<u32>, RectItem)>,
}

pub fn page(tree: &Tree, layout: &Layout, settings: &Settings, page: usize) -> DisplayList {
    let low = if page == 0 {
        f32::NEG_INFINITY
    } else {
        layout.pages[page]
    };
    let high = layout.pages.get(page + 1).copied().unwrap_or(f32::INFINITY);

    slice(
        tree,
        layout,
        settings,
        (low, high),
        layout.pages[page] - layout.origin - layout.extra_margin,
        Some(page),
    )
}

pub fn range(
    tree: &Tree,
    layout: &Layout,
    settings: &Settings,
    start: f32,
    length: f32,
    spine_item_start: f32,
) -> DisplayList {
    let page_shift = layout.pages[0] - layout.origin;

    slice(
        tree,
        layout,
        settings,
        (start + page_shift, start + page_shift + length),
        page_shift - spine_item_start,
        None,
    )
}

fn slice(
    tree: &Tree,
    layout: &Layout,
    settings: &Settings,
    range: (f32, f32),
    page_shift: f32,
    page: Option<usize>,
) -> DisplayList {
    let mut list = DisplayList::default();
    let includes_overlapping = page.is_none();
    let shift = if settings.vertical_writing {
        (page_shift, 0.0)
    } else {
        (0.0, -page_shift)
    };

    let index = layout.flow_index(settings);
    add_rects(
        &mut list,
        layout,
        settings,
        range,
        shift,
        index.and_then(|index| index.rects.as_ref()),
    );
    add_pictures(
        &mut list,
        layout,
        settings,
        range,
        shift,
        page,
        index.and_then(|index| index.pictures.as_ref()),
    );

    let mut opportunities = Vec::new();
    let mut pens = Vec::new();
    let indexed_lines = index
        .and_then(|index| index.lines.as_ref())
        .map(|lines| lines.overlapping(range.0, range.1));
    let mut push_line = |line: &Line| {
        if is_line_outside(line, layout, settings, range, includes_overlapping) {
            return;
        }

        let source = &tree.paragraphs[line.paragraph as usize];
        let paragraph = layout.paragraphs[line.paragraph as usize].as_ref().unwrap();
        let origin = (line.x + shift.0, line.y + shift.1);

        pens.clear();
        for_each_pen(paragraph, line, &mut opportunities, |k, pen, advance| {
            pens.push((k, pen, advance))
        });

        let mut kerning = 0.0;
        for (n, &(k, pen, advance)) in pens.iter().enumerate() {
            let unit = &paragraph.units[k];
            if unit.is_soft_hyphen && advance == 0.0 {
                continue;
            }
            if let Some(&(previous, _, _)) = n.checked_sub(1).and_then(|m| pens.get(m)) {
                let before = &paragraph.units[previous];
                kerning = match before.span == unit.span {
                    true if unit.has_soft_wrap => kerning + before.paint_kerning,
                    true => kerning,
                    false => 0.0,
                };
            }

            if let Some(bar) =
                add_unit_glyphs(&mut list, line, paragraph, unit, origin, pen + kerning)
            {
                list.reading_bars.push((unit.text.clone(), bar));
            }

            let span = &source.spans[unit.span as usize];
            let underline =
                if settings.composer == Composer::Clreq && span.decoration & UNDERLINE != 0 {
                    composition::underline(source, &paragraph.units, &pens, n)
                } else {
                    Some((pen, advance))
                };
            add_decorations(
                &mut list,
                line,
                unit,
                span,
                origin,
                (pen, advance),
                underline,
            );
        }

        for inline_box in &source.boxes {
            add_inline_box(&mut list, line, paragraph, inline_box, origin, &pens);
        }
    };

    match &indexed_lines {
        Some(indices) => {
            for &k in indices {
                push_line(&layout.flow.lines[k]);
            }
        }
        None => {
            for line in &layout.flow.lines {
                push_line(line);
            }
        }
    }

    for color in list
        .glyphs
        .iter_mut()
        .map(|glyph| &mut glyph.color)
        .chain(list.rects.iter_mut().map(|rect| &mut rect.color))
        .filter(|color| **color == READER_TEXT)
    {
        *color = settings.text_color;
    }

    list
}

fn add_rects(
    list: &mut DisplayList,
    layout: &Layout,
    settings: &Settings,
    (low, high): (f32, f32),
    (dx, dy): (f32, f32),
    index: Option<&crate::layout::IntervalIndex>,
) {
    let vertical_writing = settings.vertical_writing;
    let from_right = |x: f32| settings.page_width - x;
    let mut push_rect = |rect: &RectItem| {
        let (start, end) = if vertical_writing {
            (from_right(rect.x + rect.width), from_right(rect.x))
        } else {
            (rect.y, rect.y + rect.height)
        };
        let (from, to) = (start.max(low), end.min(high));

        if to <= from {
            return;
        }

        let mut item = RectItem {
            x: rect.x + dx,
            y: rect.y + dy,
            ..*rect
        };

        if vertical_writing {
            item.x = settings.page_width - to + dx;
            item.width = to - from;
        } else {
            item.y = from + dy;
            item.height = to - from;
        }

        list.rects.push(item);
    };

    match index {
        Some(index) => {
            for k in index.overlapping(low, high) {
                push_rect(&layout.flow.rects[k]);
            }
        }
        None => {
            for rect in &layout.flow.rects {
                push_rect(rect);
            }
        }
    }
}

fn add_pictures(
    list: &mut DisplayList,
    layout: &Layout,
    settings: &Settings,
    (low, high): (f32, f32),
    (dx, dy): (f32, f32),
    page: Option<usize>,
    index: Option<&crate::layout::IntervalIndex>,
) {
    let vertical_writing = settings.vertical_writing;
    let from_right = |x: f32| settings.page_width - x;
    let mut push_picture = |picture: &crate::layout::LaidPicture| {
        let (start, end) = if vertical_writing {
            (from_right(picture.x + picture.width), from_right(picture.x))
        } else {
            (picture.y, picture.y + picture.height)
        };
        let is_shown = match page {
            Some(page) => layout.page_of_picture(picture, settings) == page,
            None => end > low && start < high,
        };

        if is_shown {
            list.images.push(ImageItem {
                image: picture.image,
                x: picture.x + dx,
                y: picture.y + dy,
                width: picture.width,
                height: picture.height,
                is_blurred: false,
                is_gaiji: false,
            });
        }
    };

    match index {
        Some(index) => {
            for k in index.overlapping(low, high) {
                push_picture(&layout.flow.pictures[k]);
            }
        }
        None => {
            for picture in &layout.flow.pictures {
                push_picture(picture);
            }
        }
    }
}

fn is_line_outside(
    line: &Line,
    layout: &Layout,
    settings: &Settings,
    (low, high): (f32, f32),
    includes_overlapping: bool,
) -> bool {
    let block_position = if settings.vertical_writing {
        settings.page_width - line.x
    } else {
        line.y
    };
    let reach = if line.vertical == settings.vertical_writing {
        line.over + line.under
    } else {
        layout.capacity
    };

    if includes_overlapping {
        block_position + line.under + reach <= low || block_position - line.over - reach >= high
    } else {
        block_position < low || block_position >= high
    }
}

fn rect_on_line(
    line: &Line,
    (x, y): (f32, f32),
    (pen, advance): (f32, f32),
    low: f32,
    high: f32,
    color: [u8; 4],
) -> RectItem {
    if line.vertical {
        RectItem {
            x: x + low,
            y: y + pen,
            width: high - low,
            height: advance,
            color,
            shape: Shape::Rect,
        }
    } else {
        RectItem {
            x: x + pen,
            y: y - high,
            width: advance,
            height: high - low,
            color,
            shape: Shape::Rect,
        }
    }
}

fn add_unit_glyphs(
    list: &mut DisplayList,
    line: &Line,
    paragraph: &ShapedParagraph,
    unit: &Unit,
    (x, y): (f32, f32),
    pen: f32,
) -> Option<RectItem> {
    let mut reading: Option<(f32, f32, f32, f32)> = None;
    let mut base_edge = if line.vertical {
        f32::NEG_INFINITY
    } else {
        f32::INFINITY
    };

    for glyph_index in unit.glyphs.clone().chain(unit.annotation_glyphs.clone()) {
        let glyph = &paragraph.glyphs[glyph_index as usize];
        let along = pen + glyph.inline_offset + glyph_shift(line, glyph_index);
        let across = glyph.block_offset + line.aligned_shift(&unit.text);
        let (glyph_x, glyph_y) = if line.vertical {
            (x + across, y + along)
        } else {
            (x + along, y - across)
        };

        match (glyph.role, line.vertical) {
            (Role::Base, true) => base_edge = base_edge.max(glyph_x + glyph.size),
            (Role::Base, false) => base_edge = base_edge.min(glyph_y - glyph.size * 0.88),
            (Role::Ruby, _) => {
                let (start, end) = (
                    along - glyph.shaped_offset,
                    along - glyph.shaped_offset + glyph.size,
                );
                let edge = if line.vertical {
                    glyph_x
                } else {
                    glyph_y + glyph.size * 0.12
                };
                let merge =
                    |(merged_start, merged_end, merged_edge, merged_size): (f32, f32, f32, f32)| {
                        let edge = if line.vertical {
                            merged_edge.min(edge)
                        } else {
                            merged_edge.max(edge)
                        };
                        (
                            merged_start.min(start),
                            merged_end.max(end),
                            edge,
                            merged_size.max(glyph.size),
                        )
                    };
                reading = Some(reading.map_or((start, end, edge, glyph.size), merge));
            }
            _ => {}
        }

        for pass in 0..1 + glyph.is_emboldened as u8 {
            let bold_offset = pass as f32 * glyph.size / 36.0;
            list.glyphs.push(GlyphItem {
                face: glyph.face,
                id: glyph.id,
                size: glyph.size,
                x: glyph_x + if line.vertical { 0.0 } else { bold_offset },
                y: glyph_y + if line.vertical { bold_offset } else { 0.0 },
                line_top: line.top + y - line.y,
                x_scale: glyph.x_scale,
                sideways: glyph.sideways,
                vertical: line.vertical,
                color: glyph.color,
                text: glyph.text.clone(),
                role: glyph.role,
            });
        }
    }

    let (start, end, edge, size) = reading?;
    if let Some(bar) = paragraph.annotations.bar(unit) {
        let along = pen + unit.outer_edges.0;
        let across = line.aligned_shift(&unit.text);
        return Some(RectItem {
            x: x + bar.x + if line.vertical { across } else { along },
            y: y + bar.y + if line.vertical { along } else { -across },
            width: bar.width,
            height: bar.height,
            color: BAR_COLOR,
            shape: Shape::Rect,
        });
    }
    let (center, width) = ((base_edge + edge) / 2.0, size * 0.14);

    Some(if line.vertical {
        RectItem {
            x: center - width / 2.0,
            y: y + start,
            width,
            height: end - start,
            color: BAR_COLOR,
            shape: Shape::Rect,
        }
    } else {
        RectItem {
            x: x + start,
            y: center - width / 2.0,
            width: end - start,
            height: width,
            color: BAR_COLOR,
            shape: Shape::Rect,
        }
    })
}

fn add_decorations(
    list: &mut DisplayList,
    line: &Line,
    unit: &Unit,
    span: &Span,
    origin: (f32, f32),
    extent: (f32, f32),
    underline: Option<(f32, f32)>,
) {
    if span.decoration == 0 || unit.is_hard_break || unit.atom != 0 {
        return;
    }

    let thickness = (unit.size / 16.0).max(1.0);
    let underline_thickness = span.decoration_thickness.unwrap_or(thickness);
    let half = unit.size / 2.0;
    let (under, over, through) = if line.vertical {
        (
            -half - span.underline_offset.unwrap_or(0.0) - underline_thickness,
            half,
            -thickness / 2.0,
        )
    } else {
        (
            -span.underline_offset.unwrap_or(unit.size * 0.1) - underline_thickness,
            unit.size * 0.88,
            unit.size * 0.3,
        )
    };

    for (bit, low, thickness, range) in [
        (UNDERLINE, under, underline_thickness, underline),
        (OVERLINE, over, thickness, Some(extent)),
        (LINE_THROUGH, through, thickness, Some(extent)),
    ] {
        if span.decoration & bit != 0
            && let Some((pen, advance)) = range
        {
            let low = low + span.shift + span.relative_offset.1 + line.aligned_shift(&unit.text);
            list.rects.push(rect_on_line(
                line,
                origin,
                (pen + span.relative_offset.0, advance),
                low,
                low + thickness,
                span.decoration_color,
            ));
        }
    }
}

fn add_inline_box(
    list: &mut DisplayList,
    line: &Line,
    paragraph: &ShapedParagraph,
    inline_box: &InlineBox,
    origin: (f32, f32),
    pens: &[(usize, f32, f32)],
) {
    let inside = |k: usize| {
        paragraph.units[k].text.start >= inline_box.text.start
            && paragraph.units[k].text.end <= inline_box.text.end
    };

    let Some(&(first, start, _)) = pens.iter().find(|(k, _, _)| inside(*k)) else {
        return;
    };

    let &(last, end, advance) = pens.iter().rev().find(|(k, _, _)| inside(*k)).unwrap();
    let (start, end) = (
        start + inline_box.relative_offset.0,
        end + advance + inline_box.relative_offset.0,
    );

    let style = &inline_box.style;
    let (inline_start, inline_end, block_start, block_end) = if line.vertical {
        (0, 2, 1, 3)
    } else {
        (3, 1, 0, 2)
    };
    let edge = |side: usize| style.padding[side].resolve(0.0) + style.border(side);
    let half = style.font_size / 2.0;
    let (low, high) = if line.vertical {
        (-half - edge(block_end), half + edge(block_start))
    } else {
        (
            -style.font_size * 0.12 - edge(block_end),
            style.font_size * 0.88 + edge(block_start),
        )
    };
    let shift =
        inline_box.shift + inline_box.relative_offset.1 + line.aligned_shift(&inline_box.text);
    let (low, high) = (low + shift, high + shift);

    if style.background != [0; 4] {
        list.rects.push(rect_on_line(
            line,
            origin,
            (start, end - start),
            low,
            high,
            style.background,
        ));
    }

    let opens = paragraph.units[first].text.start == inline_box.text.start;
    let closes = paragraph.units[last].text.end == inline_box.text.end;
    let color = |side: usize| style.resolve_color(style.border_color[side]);

    if style.border(block_start) > 0.0 {
        list.rects.push(rect_on_line(
            line,
            origin,
            (start, end - start),
            high - style.border(block_start),
            high,
            color(block_start),
        ));
    }

    if style.border(block_end) > 0.0 {
        list.rects.push(rect_on_line(
            line,
            origin,
            (start, end - start),
            low,
            low + style.border(block_end),
            color(block_end),
        ));
    }

    if opens && style.border(inline_start) > 0.0 {
        list.rects.push(rect_on_line(
            line,
            origin,
            (start, style.border(inline_start)),
            low,
            high,
            color(inline_start),
        ));
    }

    if closes && style.border(inline_end) > 0.0 {
        list.rects.push(rect_on_line(
            line,
            origin,
            (end - style.border(inline_end), style.border(inline_end)),
            low,
            high,
            color(inline_end),
        ));
    }
}

const BAR_COLOR: [u8; 4] = [150, 150, 150, 191];

pub fn apply_furigana(
    list: &mut DisplayList,
    tree: &Tree,
    furigana_mode: FuriganaMode,
    revealed_readings: &FxHashSet<u32>,
    vertical_writing: bool,
) {
    match furigana_mode {
        FuriganaMode::Dimmed => {
            for glyph in list
                .glyphs
                .iter_mut()
                .filter(|glyph| glyph.role == Role::Ruby)
            {
                glyph.color[3] = (glyph.color[3] as f32 * 0.4).round() as u8;
            }
        }
        FuriganaMode::Toggle => {
            let mut hidden: Vec<(Range<u32>, usize)> = Vec::new();
            let mut group = 0;
            for paragraph in &tree.paragraphs {
                for (k, ruby) in paragraph.rubies.iter().enumerate() {
                    if k == 0 || paragraph.rubies[k - 1].base.end != ruby.base.start {
                        group += 1;
                    }

                    if !revealed_readings.contains(&ruby.base.start) {
                        hidden.push((ruby.base.clone(), group));
                    }
                }
            }

            let mut hidden_by_start = hidden.clone();
            hidden_by_start.sort_by_key(|(base, _)| base.start);
            let is_disjoint = hidden_by_start
                .windows(2)
                .all(|pair| pair[0].0.end <= pair[1].0.start);
            let find_hidden = |start: u32| match is_disjoint {
                true => hidden_by_start
                    [..hidden_by_start.partition_point(|(base, _)| base.start <= start)]
                    .last()
                    .filter(|(base, _)| base.contains(&start)),
                false => hidden.iter().find(|(base, _)| base.contains(&start)),
            };
            list.glyphs.retain(|glyph| {
                glyph.role != Role::Ruby || find_hidden(glyph.text.start).is_none()
            });

            let mut bars: Vec<(usize, RectItem)> = Vec::new();
            for (text, rect) in &list.reading_bars {
                let Some(&(_, ruby_group)) = find_hidden(text.start) else {
                    continue;
                };

                match bars.iter_mut().find(|(bar_group, bar)| {
                    *bar_group == ruby_group
                        && if vertical_writing {
                            bar.x == rect.x
                        } else {
                            bar.y == rect.y && bar.width >= bar.height && rect.width >= rect.height
                        }
                }) {
                    Some((_, bar)) => {
                        let (x, y) = (bar.x.min(rect.x), bar.y.min(rect.y));
                        (bar.width, bar.height) = (
                            (bar.x + bar.width).max(rect.x + rect.width) - x,
                            (bar.y + bar.height).max(rect.y + rect.height) - y,
                        );
                        (bar.x, bar.y) = (x, y);
                    }
                    None => bars.push((ruby_group, *rect)),
                }
            }

            list.rects.extend(bars.into_iter().map(|(_, bar)| bar));
        }
        FuriganaMode::Off | FuriganaMode::Hidden => {}
    }
}
