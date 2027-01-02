use std::ops::Range;

use crate::font::Fonts;
use crate::geom::Rect;
use crate::layout::{Layout, Line, for_each_pen, glyph_shift, metrics};
use crate::settings::Settings;
use crate::shape::{Role, ShapedParagraph};
use crate::tree::{OBJECT_REPLACEMENT, Paragraph, Tree};

struct Cell {
    text: Range<u32>,
    along: (f32, f32),
    across: (f32, f32),
    hit_across: (f32, f32),
}

struct Row {
    page: usize,
    vertical: bool,
    across: (f32, f32),
    overflow: f32,
    cells: Range<usize>,
    visual_order: Box<[usize]>,
    segments: Box<[Range<usize>]>,
    rect: Option<Rect>,
    text: Range<u32>,
}

pub struct Hit {
    pub range: Range<u32>,
    pub rect: Rect,
}

#[cfg(feature = "tools")]
pub struct Miss {
    pub page: usize,
    pub text: Range<u32>,
    pub rect: Rect,
    pub hit: Option<Hit>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caret {
    pub offset: u32,
    pub is_line_end: bool,
}

pub struct Index {
    rows: Vec<Row>,
    cells: Vec<Cell>,
    pages: Vec<Range<usize>>,
    paragraphs: Vec<Range<u32>>,
}

pub struct View {
    pub pages: Vec<(usize, f32)>,
    pub page_width: f32,
    pub top: f32,
}

impl View {
    pub fn new(
        page: usize,
        page_count: usize,
        page_width: f32,
        is_paired: bool,
        vertical_writing: bool,
        is_image_page: bool,
        left: f32,
    ) -> View {
        if !is_paired {
            return View {
                pages: vec![(page, 0.0)],
                page_width,
                top: 0.0,
            };
        }

        if is_image_page {
            return View {
                pages: vec![(page, left)],
                page_width: 2.0 * page_width,
                top: 0.0,
            };
        }

        let first = page - page % 2;
        let mut pages = vec![(
            first,
            left + if vertical_writing { page_width } else { 0.0 },
        )];
        if first + 1 < page_count {
            pages.push((
                first + 1,
                left + if vertical_writing { 0.0 } else { page_width },
            ));
        }

        View {
            pages,
            page_width,
            top: 0.0,
        }
    }

    pub fn continuous(offset: f32, vertical_writing: bool) -> View {
        if vertical_writing {
            View {
                pages: vec![(0, offset)],
                page_width: f32::INFINITY,
                top: 0.0,
            }
        } else {
            View {
                pages: vec![(0, 0.0)],
                page_width: f32::INFINITY,
                top: -offset,
            }
        }
    }

    pub fn locate(&self, x: f32, y: f32) -> Option<(usize, f32, f32)> {
        let on_page =
            |left: f32| self.page_width.is_infinite() || x >= left && x < left + self.page_width;
        self.pages
            .iter()
            .find(|(_, left)| on_page(*left))
            .map(|&(page, left)| (page, x - left, y - self.top))
    }

    pub fn page_left(&self, page: usize) -> Option<f32> {
        self.pages
            .iter()
            .find(|(start, _)| *start == page)
            .map(|(_, left)| *left)
    }
}

impl Index {
    pub fn new(tree: &Tree, layout: &Layout, settings: &Settings, fonts: &mut Fonts) -> Index {
        let font_extents = Self::font_extents(tree, fonts);
        Self::with_extents(
            tree,
            layout,
            settings.vertical_writing,
            settings.page_width,
            &font_extents,
        )
    }

    pub(crate) fn with_extents(
        tree: &Tree,
        layout: &Layout,
        vertical_writing: bool,
        page_width: f32,
        font_extents: &[(f32, f32)],
    ) -> Index {
        let paragraphs = tree
            .paragraphs
            .iter()
            .map(|paragraph| paragraph.text.clone())
            .collect();
        let mut index = Index {
            rows: Vec::new(),
            cells: Vec::new(),
            pages: Vec::new(),
            paragraphs,
        };
        let block_position_of = |x: f32, y: f32| {
            if vertical_writing { page_width - x } else { y }
        };
        let mut span_offsets = Vec::with_capacity(tree.paragraphs.len());
        let mut span_offset = 0;
        for paragraph in &tree.paragraphs {
            span_offsets.push(span_offset);
            span_offset += paragraph.spans.len();
        }
        let mut opportunities = Vec::new();
        let mut pens = Vec::new();
        let mut base_cells: Vec<(u32, u32, f32)> = Vec::new();
        let mut lines: Vec<usize> = (0..layout.flow.lines.len()).collect();
        lines.sort_by_key(|&k| {
            (
                layout.flow.lines[k].paragraph,
                layout.flow.lines[k].units.start,
            )
        });

        let mut page = 0;
        for k in lines {
            let line = &layout.flow.lines[k];
            let block_position = block_position_of(line.x, line.y);

            while page + 1 < layout.pages.len() && block_position >= layout.pages[page + 1] {
                page += 1;
            }

            while page > 0 && block_position < layout.pages[page] {
                page -= 1;
            }

            let page_shift = layout.pages[page] - layout.origin - layout.extra_margin;
            let (x, y) = if vertical_writing {
                (line.x + page_shift, line.y)
            } else {
                (line.x, line.y - page_shift)
            };

            let paragraph = layout.paragraphs[line.paragraph as usize].as_ref().unwrap();
            let source = &tree.paragraphs[line.paragraph as usize];
            let start = span_offsets[line.paragraph as usize];
            let font_extents = &font_extents[start..start + source.spans.len()];
            let first = index.cells.len();

            pens.clear();
            for_each_pen(paragraph, line, &mut opportunities, |k, pen, advance| {
                pens.push((k, pen, advance))
            });

            let mut segments = Vec::new();
            let mut visual_order = Box::default();
            for run in line.pen_runs(paragraph, &pens) {
                let start = index.cells.len();
                for &unit in run {
                    index.add_unit_cells(
                        line,
                        paragraph,
                        (source, font_extents),
                        unit,
                        (x, y),
                        &mut base_cells,
                    );
                }

                let cells = &mut index.cells[start..];
                visual_order = along_order(cells);
                let at = |i: usize| visual_order.get(i).copied().unwrap_or(i);
                for i in 1..cells.len() {
                    let next = cells[at(i)].along.0;
                    let cell = &mut cells[at(i - 1)];
                    cell.along.1 = next.max(cell.along.0);
                }

                if !cells.is_empty() && run.len() < pens.len() {
                    segments.push(start..index.cells.len());
                }
            }
            let across = if line.vertical {
                (x - line.under, x + line.over)
            } else {
                (y - line.over, y + line.under)
            };
            let cells = &index.cells[first..];
            let start = cells
                .iter()
                .map(|cell| cell.text.start)
                .fold(u32::MAX, u32::min);
            let end = cells.iter().map(|cell| cell.text.end).fold(0, u32::max);
            let text = start..end;
            let mut row = Row {
                page,
                vertical: line.vertical,
                across,
                overflow: line.overflow,
                cells: first..index.cells.len(),
                visual_order,
                segments: segments.into_boxed_slice(),
                rect: None,
                text,
            };
            row.rect = (!row.cells.is_empty()).then(|| index.rect(&row, row.cells.clone()));
            index.rows.push(row);
        }

        index.rows.sort_by_key(|row| (row.page, row.text.start));

        for page in 0..layout.pages.len() {
            let start = index.rows.partition_point(|row| row.page < page);
            let end = index.rows.partition_point(|row| row.page <= page);
            index.pages.push(start..end);
        }

        index.cells.shrink_to_fit();
        index.rows.shrink_to_fit();

        index
    }

    fn add_unit_cells(
        &mut self,
        line: &Line,
        paragraph: &ShapedParagraph,
        (source, font_extents): (&Paragraph, &[(f32, f32)]),
        (k, pen, advance): (usize, f32, f32),
        (x, y): (f32, f32),
        base_cells: &mut Vec<(u32, u32, f32)>,
    ) {
        let unit = &paragraph.units[k];
        if unit.is_hard_break {
            return;
        }

        let span = &source.spans[unit.span as usize];
        let shift = span.shift + span.relative_offset.1 + line.aligned_shift(&unit.text);
        let across = if line.vertical {
            (x + shift - unit.size / 2.0, x + shift + unit.size / 2.0)
        } else {
            (y - shift - unit.size * 0.88, y - shift + unit.size * 0.12)
        };
        let (ascent, descent) = font_extents[unit.span as usize];
        let font_box = if line.vertical {
            (x + shift - descent, x + shift + ascent)
        } else {
            (y - shift - ascent, y - shift + descent)
        };
        let hit_across = if line.subline(&unit.text).is_some() {
            across
        } else {
            (across.0.min(font_box.0), across.1.max(font_box.1))
        };
        let line_start = if line.vertical { y } else { x };
        let (start, end) = (
            line_start + pen + span.relative_offset.0,
            line_start + pen + span.relative_offset.0 + advance,
        );

        base_cells.clear();
        for glyph_index in unit.glyphs.clone() {
            let glyph = &paragraph.glyphs[glyph_index as usize];
            if glyph.role == Role::Base
                && base_cells
                    .last()
                    .is_none_or(|base_cell| base_cell.0 != glyph.text.start)
            {
                base_cells.push((
                    glyph.text.start,
                    glyph.text.end,
                    line_start + pen + glyph.inline_offset - glyph.shaped_offset
                        + glyph_shift(line, glyph_index),
                ));
            }
        }

        if base_cells.len() < 2 {
            self.cells.push(Cell {
                text: unit.text.clone(),
                along: (start, end),
                across,
                hit_across,
            });
            return;
        }

        for (n, base_cell) in base_cells.iter().enumerate() {
            let low = if n == 0 { start } else { base_cell.2 };
            let high = base_cells.get(n + 1).map_or(end, |next| next.2);
            self.cells.push(Cell {
                text: base_cell.0..base_cell.1,
                along: (low, high),
                across,
                hit_across,
            });
        }
    }

    fn font_extents(tree: &Tree, fonts: &mut Fonts) -> Vec<(f32, f32)> {
        let count = tree
            .paragraphs
            .iter()
            .map(|paragraph| paragraph.spans.len())
            .sum();
        let mut extents = Vec::with_capacity(count);
        for span in tree
            .paragraphs
            .iter()
            .flat_map(|paragraph| &paragraph.spans)
        {
            let stack = fonts.stack_id_arc(&span.style.family, span.style.weight);
            let face = &fonts.faces[fonts.primary_face(stack) as usize];
            let (ascent, descent, _, _) = metrics(face, &span.style);
            extents.push((ascent, descent));
        }
        extents
    }

    #[cfg(feature = "tools")]
    pub fn misses(&self, tree: &Tree) -> (usize, Vec<Miss>) {
        let (mut count, mut misses) = (0, Vec::new());
        for row in &self.rows {
            for cell in &self.cells[row.cells.clone()] {
                if cell.along.1 - cell.along.0 < 0.01 || cell.hit_across.0 == cell.hit_across.1 {
                    continue;
                }

                count += 1;

                let (along, across) = (
                    (cell.along.0 + cell.along.1) / 2.0,
                    (cell.across.0 + cell.across.1) / 2.0,
                );
                let (x, y) = if row.vertical {
                    (across, along)
                } else {
                    (along, across)
                };

                let inside = |rect: &Rect| {
                    let (x_range, y_range) = (
                        (rect.x, rect.x + rect.width),
                        (rect.y, rect.y + rect.height),
                    );
                    let (along, across) = if row.vertical {
                        (y_range, x_range)
                    } else {
                        (x_range, y_range)
                    };
                    along.0 >= cell.along.0 - 0.01
                        && along.1 <= cell.along.1 + 0.01
                        && across.0 >= cell.across.0 - 0.01
                        && across.1 <= cell.across.1 + 0.01
                };
                let is_object =
                    || tree.text[cell.text.start as usize..].starts_with(OBJECT_REPLACEMENT);
                let is_own_content = |hit: &Hit| {
                    tree.inline_block_text(cell.text.start)
                        .is_some_and(|content| {
                            content.start <= hit.range.start && hit.range.end <= content.end
                        })
                };

                let hit = self.hit_at(row.page, x, y);
                if hit.as_ref().is_none_or(|hit| {
                    hit.range != cell.text
                        && !(is_object() && (inside(&hit.rect) || is_own_content(hit)))
                }) {
                    let (x_range, y_range) = if row.vertical {
                        (cell.across, cell.along)
                    } else {
                        (cell.along, cell.across)
                    };
                    misses.push(Miss {
                        page: row.page,
                        text: cell.text.clone(),
                        rect: Rect {
                            x: x_range.0,
                            y: y_range.0,
                            width: x_range.1 - x_range.0,
                            height: y_range.1 - y_range.0,
                        },
                        hit,
                    });
                }
            }
        }

        (count, misses)
    }

    fn rect(&self, row: &Row, cells: Range<usize>) -> Rect {
        let first = &self.cells[cells.start];
        let mut along = first.along;
        let mut across = first.across;
        for cell in &self.cells[cells] {
            along = (along.0.min(cell.along.0), along.1.max(cell.along.1));
            across = (across.0.min(cell.across.0), across.1.max(cell.across.1));
        }

        if row.vertical {
            Rect {
                x: across.0,
                y: along.0,
                width: across.1 - across.0,
                height: along.1 - along.0,
            }
        } else {
            Rect {
                x: along.0,
                y: across.0,
                width: along.1 - along.0,
                height: across.1 - across.0,
            }
        }
    }

    fn coordinates(row: &Row, x: f32, y: f32) -> (f32, f32) {
        if row.vertical { (y, x) } else { (x, y) }
    }

    pub fn hit_at(&self, page: usize, x: f32, y: f32) -> Option<Hit> {
        let rows = &self.rows[self.pages.get(page)?.clone()];
        let (row, k) = rows
            .iter()
            .filter_map(|row| {
                let (along, across) = Self::coordinates(row, x, y);
                let cell = row.cells.clone().find(|&k| {
                    let cell = &self.cells[k];
                    cell.along.0 <= along
                        && along < cell.along.1
                        && cell.hit_across.0 <= across
                        && across < cell.hit_across.1
                })?;

                Some((row, cell))
            })
            .min_by(|&(row, k), &(other, j)| {
                let size = |row: &Row, k: usize| {
                    let along = self.cells[k].along;
                    (row.across.1 - row.across.0, along.1 - along.0)
                };
                let (thickness, length) = size(row, k);
                let (other_thickness, other_length) = size(other, j);
                thickness
                    .total_cmp(&other_thickness)
                    .then(length.total_cmp(&other_length))
            })?;

        Some(Hit {
            range: self.cells[k].text.clone(),
            rect: self.rect(row, k..k + 1),
        })
    }

    pub fn caret_at(&self, page: usize, x: f32, y: f32) -> Option<Caret> {
        let rows = &self.rows[self.pages.get(page)?.clone()];
        let distance = |row: &Row| {
            let (_, across) = Self::coordinates(row, x, y);
            (row.across.0 - across).max(across - row.across.1).max(0.0)
        };
        let row = rows
            .iter()
            .filter(|row| !row.cells.is_empty())
            .min_by(|row, other| distance(row).total_cmp(&distance(other)))?;
        let (along, _) = Self::coordinates(row, x, y);
        let distance = |range: &Range<usize>| {
            let rect = self.rect(row, range.clone());
            let dx = (rect.x - x).max(x - rect.x - rect.width).max(0.0);
            let dy = (rect.y - y).max(y - rect.y - rect.height).max(0.0);
            dx * dx + dy * dy
        };
        let segment = row
            .segments
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)));
        let range = segment.unwrap_or(&row.cells);
        let cells = &self.cells[range.clone()];
        let before = |cell: &Cell| (cell.along.0 + cell.along.1) / 2.0 <= along;
        let order = segment.map(|_| along_order(cells));
        let order = order.as_ref().unwrap_or(&row.visual_order);
        let n = if order.is_empty() {
            cells.partition_point(before)
        } else {
            order.partition_point(|&k| before(&cells[k]))
        };
        let is_line_end = n == cells.len() && range.end == row.cells.end;
        let i = n.min(cells.len() - 1);
        let cell = &cells[order.get(i).copied().unwrap_or(i)];
        let offset = if n == cells.len() {
            cell.text.end
        } else {
            cell.text.start
        };

        Some(Caret {
            offset,
            is_line_end,
        })
    }

    pub fn rects(&self, range: Range<u32>) -> Vec<(usize, Rect)> {
        let mut out = Vec::new();

        if range.is_empty() {
            return out;
        }

        for row in self
            .rows
            .iter()
            .filter(|row| row.text.end > range.start && row.text.start < range.end)
        {
            let segments = if row.segments.is_empty() {
                std::slice::from_ref(&row.cells)
            } else {
                &row.segments
            };
            for segment in segments {
                let cells = &self.cells[segment.clone()];
                let start = cells
                    .iter()
                    .position(|cell| cell.text.end > range.start && cell.text.start < range.end);
                let Some(start) = start else { continue };
                let end = start
                    + cells[start..]
                        .iter()
                        .take_while(|cell| cell.text.start < range.end)
                        .count();

                out.push((
                    row.page,
                    self.rect(row, segment.start + start..segment.start + end),
                ));
            }
        }

        out
    }

    pub fn view_rects(&self, view: &View, range: Range<u32>) -> Vec<Rect> {
        self.rects(range)
            .into_iter()
            .filter_map(|(page, rect)| {
                Some(Rect {
                    x: rect.x + view.page_left(page)?,
                    y: rect.y + view.top,
                    ..rect
                })
            })
            .collect()
    }

    pub fn view_hit_at(&self, view: &View, x: f32, y: f32) -> Option<Hit> {
        let (page, page_x, page_y) = view.locate(x, y)?;
        let hit = self.hit_at(page, page_x, page_y)?;

        Some(Hit {
            rect: Rect {
                x: hit.rect.x + x - page_x,
                y: hit.rect.y + y - page_y,
                ..hit.rect
            },
            ..hit
        })
    }

    pub fn view_caret_at(&self, view: &View, x: f32, y: f32) -> Option<Caret> {
        let (page, page_x, page_y) = view.locate(x, y)?;
        self.caret_at(page, page_x, page_y)
    }

    pub fn page_of(&self, offset: u32) -> usize {
        self.row_at(offset)
            .map_or(self.pages.len().saturating_sub(1), |row| row.page)
    }

    fn row_at(&self, offset: u32) -> Option<&Row> {
        let mut best: Option<(u32, &Row)> = None;
        for row in &self.rows {
            if row.text.end <= offset {
                continue;
            }

            for cell in &self.cells[row.cells.clone()] {
                if cell.text.end > offset && best.is_none_or(|(start, _)| cell.text.start < start) {
                    best = Some((cell.text.start, row));
                }
            }

            if best.is_some_and(|(start, _)| start <= offset) {
                break;
            }
        }

        best.map(|(_, row)| row)
    }

    pub fn first_offset_on(&self, page: usize) -> Option<u32> {
        self.rows[self.pages.get(page)?.clone()]
            .iter()
            .find(|row| !row.cells.is_empty())
            .map(|row| row.text.start)
    }

    pub fn line_rect(&self, offset: u32) -> Option<Rect> {
        let row = self.row_at(offset)?;
        let rect = row.rect?;
        let (start, end) = row.across;

        Some(if row.vertical {
            Rect {
                x: start,
                width: end - start + row.overflow,
                ..rect
            }
        } else {
            Rect {
                y: start - row.overflow,
                height: end - start + row.overflow,
                ..rect
            }
        })
    }

    pub fn first_offset_where(&self, page: usize, keep: impl Fn(&Rect) -> bool) -> Option<u32> {
        self.rows[self.pages.get(page)?.clone()]
            .iter()
            .find(|row| row.rect.as_ref().is_some_and(&keep))
            .map(|row| row.text.start)
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn paragraph_at(&self, offset: u32) -> Range<u32> {
        let k = self
            .paragraphs
            .partition_point(|paragraph| paragraph.end <= offset);
        self.paragraphs.get(k).cloned().unwrap_or(offset..offset)
    }

    pub fn text_before(&self, tree: &Tree, offset: u32) -> String {
        let paragraph = self.paragraph_at(offset);
        tree.text[paragraph.start.min(offset) as usize..offset as usize]
            .chars()
            .filter(|&c| c != OBJECT_REPLACEMENT)
            .collect()
    }

    pub fn text_from(&self, tree: &Tree, offset: u32) -> String {
        let paragraph = self.paragraph_at(offset);
        let start = offset.max(paragraph.start);

        tree.text[start as usize..paragraph.end as usize]
            .char_indices()
            .filter(|&(at, c)| c != OBJECT_REPLACEMENT || tree.is_image_at(start + at as u32))
            .map(|(_, c)| c)
            .collect()
    }

    pub fn text(&self, tree: &Tree, range: Range<u32>) -> String {
        tree.selection_text(range, false)
    }
}

fn along_order(cells: &[Cell]) -> Box<[usize]> {
    if cells.is_sorted_by(|a, b| a.along.0.total_cmp(&b.along.0).is_le()) {
        return Box::default();
    }

    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by(|&a, &b| cells[a].along.0.total_cmp(&cells[b].along.0));
    order.into_boxed_slice()
}
