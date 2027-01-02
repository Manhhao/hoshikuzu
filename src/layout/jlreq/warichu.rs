use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use super::{
    ComposedLine, EPS, IDEOGRAPH, Item, Options, ParagraphComposer, Scratch, WARICHU_CLOSE,
    WARICHU_OPEN,
};
use crate::shape::ShapedParagraph;
use crate::tree::{Paragraph, Span};

fn is_note(source: &Paragraph, span: &Span) -> bool {
    if !span.style.is_warichu || span.atom != 0 {
        return false;
    }
    let k = source
        .rubies
        .partition_point(|ruby| ruby.base.end <= span.text.start);
    source
        .rubies
        .get(k)
        .is_none_or(|ruby| ruby.base.start >= span.text.end)
}

// §3.4.2
pub(crate) fn spans(source: &Paragraph) -> Cow<'_, [Span]> {
    let mut spans = Cow::Borrowed(source.spans.as_slice());
    for (i, span) in source.spans.iter().enumerate() {
        if is_note(source, span) {
            Arc::make_mut(&mut spans.to_mut()[i].style).font_size /= 2.0;
        }
    }
    spans
}

pub(super) struct Fragment {
    at: usize,
    rows: Vec<ComposedLine>,
}

fn brackets(before: char, after: char) -> bool {
    matches!(
        (before, after),
        ('(', ')') | ('（', '）') | ('〔', '〕') | ('[', ']') | ('［', '］')
    )
}

// §3.4.3
pub(super) fn prepare(
    paragraph: &ShapedParagraph,
    source: &Paragraph,
    items: &mut Vec<Item>,
    options: &Options,
    length: f32,
    indent: f32,
) -> Vec<Fragment> {
    let mut notes = Vec::new();
    if !source.spans.iter().any(|span| span.style.is_warichu) {
        return notes;
    }
    let in_note: Vec<_> = source
        .spans
        .iter()
        .map(|span| is_note(source, span))
        .collect();
    let mut original = std::mem::take(items);
    items.reserve(original.len());
    let mut scratch = Scratch::default();
    let mut line_start = 0;
    let mut i = 0;
    while i < original.len() {
        let unit = &paragraph.units[i];
        if unit.is_hard_break || !in_note[unit.span as usize] {
            items.push(original[i].clone());
            i += 1;
            continue;
        }
        let end = (i + 1..original.len())
            .find(|&k| {
                let next = &paragraph.units[k];
                next.is_hard_break || !in_note[next.span as usize]
            })
            .unwrap_or(original.len());
        let mut close = 0.0;
        if let (Some(before), Some(after)) = (items.last_mut(), original.get_mut(end))
            && brackets(before.last_char, after.first_char)
        {
            before.class = WARICHU_OPEN;
            after.class = WARICHU_CLOSE;
            close = after.advance;
        }
        let open = items
            .last()
            .filter(|item| item.class == WARICHU_OPEN)
            .map_or(0.0, |item| item.advance);
        let mut marker = original[i].clone();
        marker.class = IDEOGRAPH;
        marker.first_char = '\u{fffc}';
        marker.last_char = marker.first_char;
        marker.size *= 2.0;
        items.push(marker);
        let prefix =
            ParagraphComposer::with_scratch(paragraph, &items[line_start..], options, &mut scratch);
        let first_indent = if line_start == 0 { indent } else { 0.0 };
        let lines = prefix.compose_with(length, first_indent, &mut scratch);
        prefix.return_scratch(&mut scratch);
        let mut marker = items.pop().unwrap();
        let line = lines.last().unwrap();
        line_start += line.units.start;
        let mut room = length - line.pens.last().unwrap();
        let inner = Options {
            hanging: false,
            justifies: true,
            justifies_last: false,
            ..*options
        };
        let composer =
            ParagraphComposer::with_scratch(paragraph, &original[i..end], &inner, &mut scratch);
        let mut start = 0;
        while start < composer.items.len() {
            let mut rows = composer.note_rows(start, room, close, &mut scratch);
            if room + EPS < length - open && rows.is_empty() {
                room = length - open;
                continue;
            }
            if rows.is_empty() {
                let last = composer.overflow_end(start, composer.items.len(), true, room);
                rows.push(composer.note_row(start..last + 1, room, false, &mut scratch));
            }
            start = rows.last().unwrap().units.end;
            marker.advance = rows.iter().map(|row| row.width).fold(0.0, f32::max);
            if start < composer.items.len() {
                marker.advance = marker.advance.max(room);
            }
            for row in &mut rows {
                row.units = i + row.units.start..i + row.units.end;
            }
            notes.push(Fragment {
                at: items.len(),
                rows,
            });
            items.push(marker.clone());
            room = length;
        }
        composer.return_scratch(&mut scratch);
        i = end;
    }
    notes
}

impl ParagraphComposer<'_> {
    fn note_end(&self, start: usize, room: f32) -> usize {
        if start == self.items.len() {
            return start;
        }
        let (best, _, pull, _) = self.line_ends(start, self.items.len(), true, room);
        pull.or_else(|| best.map(|(k, _)| k))
            .map_or(start, |k| k + 1)
    }

    fn note_row(
        &self,
        units: Range<usize>,
        room: f32,
        full: bool,
        scratch: &mut Scratch,
    ) -> ComposedLine {
        self.adjust(
            units,
            None,
            !full,
            room,
            0.0,
            true,
            false,
            &mut scratch.floors,
            &mut scratch.gaps,
        )
    }

    // §3.4.2
    fn balance(&self, start: usize, end: usize, room: f32) -> usize {
        let width = |range: Range<usize>| {
            let (natural, minimum) = self.measure(&range, true);
            natural.min(room).max(minimum)
        };
        let (mut low, mut high) = (start + 1, end);
        while low < high {
            let mid = (low + high) / 2;
            let a = width(start..mid);
            let b = width(mid..end);
            if a + EPS < b {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        (low..end)
            .find(|&k| self.breakable_after(k - 1))
            .unwrap_or(end)
    }

    fn note_rows(
        &self,
        start: usize,
        room: f32,
        close: f32,
        scratch: &mut Scratch,
    ) -> Vec<ComposedLine> {
        let mut mid = self.note_end(start, room);
        if mid == start {
            return Vec::new();
        }
        let mut end = self.note_end(mid, room);
        let n = self.items.len();
        if end == n {
            let available = room - close;
            let split = self.balance(start, end, available);
            let first = self.note_row(start..split, available, false, scratch);
            if first.width <= available + EPS {
                if split == end {
                    return vec![first];
                }
                let second = self.note_row(split..end, available, false, scratch);
                if second.width <= first.width + EPS {
                    return vec![first, second];
                }
            }
            let mut breaks = (start + 1..end)
                .rev()
                .filter(|&k| self.breakable_after(k - 1));
            let last = breaks.next().unwrap_or(start);
            end = breaks.next().filter(|&k| k > start + 1).unwrap_or(last);
            if end <= start + 1 {
                return Vec::new();
            }
            mid = self.balance(start, end, room).min(mid);
        }
        if mid >= end {
            return Vec::new();
        }
        vec![
            self.note_row(start..mid, room, true, scratch),
            self.note_row(mid..end, room, true, scratch),
        ]
    }
}

pub(super) fn restore(
    paragraph: &ShapedParagraph,
    lines: &mut [ComposedLine],
    notes: Vec<Fragment>,
    vertical: bool,
) {
    let mut notes = notes.into_iter().peekable();
    let mut offset = 0;
    for line in lines {
        let units = line.units.clone();
        line.units.start += offset;
        if notes.peek().is_some_and(|note| note.at < units.end) {
            let mut sublines = Vec::new();
            let pens = std::mem::take(&mut line.pens);
            let advances = std::mem::take(&mut line.advances);
            for (k, (pen, advance)) in units.zip(pens.into_iter().zip(advances)) {
                let Some(note) = notes.next_if(|note| note.at == k) else {
                    line.pens.push(pen);
                    line.advances.push(advance);
                    continue;
                };
                let size = note
                    .rows
                    .iter()
                    .flat_map(|row| &paragraph.units[row.units.clone()])
                    .map(|unit| unit.size)
                    .fold(0.0, f32::max);
                let center = if vertical { 0.0 } else { 0.38 * size };
                let mut shift = center + (note.rows.len() - 1) as f32 * size / 2.0;
                for row in note.rows {
                    let text = paragraph.units[row.units.start].text.start
                        ..paragraph.units[row.units.end - 1].text.end;
                    sublines.push((text, shift));
                    shift -= size;
                    line.pens.extend(row.pens.into_iter().map(|p| p + pen));
                    line.advances.extend(row.advances);
                    offset += row.units.len();
                }
                offset -= 1;
            }
            line.sublines = sublines.into_boxed_slice();
        }
        line.units.end += offset;
    }
}
