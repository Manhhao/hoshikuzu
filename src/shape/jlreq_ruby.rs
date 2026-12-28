use super::{
    Glyph, Role, Ruby, RubyPosition, ShapedParagraph, ShapedRuby, Shaper, Tree, Unit, is_western,
};
use crate::tree::Paragraph;
use std::ops::Range;

#[derive(Default)]
struct Reading {
    shaped: ShapedParagraph,
    length: f32,
    size: f32,
    offset: f32,
}

impl Reading {
    fn shape(&mut self, shaper: &mut Shaper, tree: &Tree, ruby: &Ruby, unit: &Unit, under: bool) {
        let reading = &mut self.shaped;
        reading.units.clear();
        reading.glyphs.clear();
        shaper.push_units(reading, &tree.readings, &ruby.reading, Role::Ruby);
        self.length = reading.units.iter().map(|part| part.advance).sum();
        self.size = reading
            .units
            .iter()
            .map(|part| part.size)
            .fold(0.0, f32::max);
        let face = reading.units.first().map_or(unit.face, |part| part.face);
        let bottom = shaper.fonts.faces[unit.face as usize].ideographic_bottom;
        let reading_bottom = shaper.fonts.faces[face as usize].ideographic_bottom;
        self.offset = match (shaper.vertical, under) {
            (true, false) => (unit.size + self.size) / 2.0,
            (true, true) => -(unit.size + self.size) / 2.0,
            (false, false) => (1.0 + bottom) * unit.size - reading_bottom * self.size,
            (false, true) => bottom * unit.size - (1.0 + reading_bottom) * self.size,
        };
    }

    fn push(
        &self,
        paragraph: &mut ShapedParagraph,
        text: &Range<u32>,
        mut pen: f32,
        separate: bool,
    ) {
        for part in &self.shaped.units {
            let start = paragraph.glyphs.len() as u32;
            for glyph in &self.shaped.glyphs[part.glyphs.start as usize..part.glyphs.end as usize] {
                paragraph.glyphs.push(Glyph {
                    inline_offset: glyph.inline_offset + pen,
                    block_offset: glyph.block_offset + self.offset,
                    text: text.clone(),
                    ..glyph.clone()
                });
            }
            if separate {
                paragraph.parts.push(start..paragraph.glyphs.len() as u32);
            }
            pen += part.advance;
        }
    }
}

impl Shaper {
    pub(super) fn attach_jlreq_rubies(
        &mut self,
        tree: &Tree,
        source: &Paragraph,
        paragraph: &mut ShapedParagraph,
    ) {
        if source.rubies.is_empty() {
            return;
        }

        let mut rubies = source.rubies.iter().peekable();
        let mut previous = std::mem::take(&mut paragraph.units).into_iter();
        let mut first = Reading::default();
        let mut second = Reading::default();

        while let Some(mut unit) = previous.next() {
            while rubies
                .next_if(|ruby| ruby.base.start < unit.text.start)
                .is_some()
            {}

            if let Some(ruby) =
                rubies.next_if(|ruby| ruby.base.start == unit.text.start && !unit.is_hard_break)
            {
                let start = paragraph.parts.len() as u32;
                join_parts(&mut unit, &mut previous, ruby.base.end, paragraph);
                let bases = start..paragraph.parts.len() as u32;
                let under = ruby.reading_style.ruby_position == RubyPosition::Under;
                first.shape(self, tree, ruby, &unit, under);

                // §3.3.4
                let opposite = rubies.next_if(|next| {
                    next.base == ruby.base
                        && match next.reading_style.ruby_position {
                            RubyPosition::Alternate => true,
                            RubyPosition::Under => !under,
                            RubyPosition::Over => under,
                            RubyPosition::InterCharacter => false,
                        }
                });
                let reading_glyphs = paragraph.glyphs.len() as u32;
                let (length, size) = if let Some(other) = opposite {
                    second.shape(self, tree, other, &unit, !under);
                    let length = first.length.max(second.length);
                    first.push(paragraph, &unit.text, (length - first.length) / 2.0, false);
                    second.push(paragraph, &unit.text, (length - second.length) / 2.0, false);
                    paragraph
                        .parts
                        .push(reading_glyphs..paragraph.glyphs.len() as u32);
                    (length, first.size.max(second.size))
                } else {
                    first.push(paragraph, &unit.text, 0.0, true);
                    (first.length, first.size)
                };

                let western = |text: &str, range: &Range<u32>| {
                    text[range.start as usize..range.end as usize]
                        .chars()
                        .all(is_western)
                };
                paragraph.rubies.push(ShapedRuby {
                    unit: paragraph.units.len() as u32,
                    group: ruby.group,
                    reading_length: length,
                    bases: bases.clone(),
                    readings: bases.end..paragraph.parts.len() as u32,
                    has_western_base: western(&tree.text, &unit.text),
                    has_western_reading: ruby
                        .reading
                        .iter()
                        .all(|span| western(&tree.readings, &span.text)),
                });
                unit.annotation_glyphs = reading_glyphs..paragraph.glyphs.len() as u32;
                unit.annotation_size = size;
                let other = if opposite.is_some() { second.size } else { 0.0 };
                unit.reading_extent = if under {
                    (other, first.size)
                } else {
                    (first.size, other)
                };
                unit.parent_end = ruby.parent_end;
                unit.stretch = super::Stretch::Other;
                unit.has_ruby = true;
            }

            paragraph.units.push(unit);
        }
    }
}

fn join_parts(
    unit: &mut Unit,
    rest: &mut std::vec::IntoIter<Unit>,
    end: u32,
    paragraph: &mut ShapedParagraph,
) {
    paragraph.parts.push(unit.glyphs.clone());

    while unit.text.end < end {
        let Some(next) = rest.next() else { break };

        for glyph in &mut paragraph.glyphs[next.glyphs.start as usize..next.glyphs.end as usize] {
            glyph.inline_offset += unit.advance;
        }

        if next.atom != 0 {
            unit.atom_offset = unit.advance;
        }

        paragraph.parts.push(next.glyphs.clone());
        unit.advance += next.advance;
        unit.size = unit.size.max(next.size);
        unit.text.end = next.text.end;
        unit.glyphs.end = next.glyphs.end;
        unit.atom = unit.atom.max(next.atom);
        unit.ink = (unit.ink.0.max(next.ink.0), unit.ink.1.max(next.ink.1));
    }
}
