use super::{Gap, Item, Mode, han, neighbors};
use crate::css::types::RubyPosition;
use crate::font::Fonts;
use crate::settings::ZhuyinPosition;
use crate::shape::{Glyph, ShapedParagraph, Unit};
use crate::style::Length;
use crate::tree::{Ruby, Tree};
use std::ops::Range;
use unicode_script::{Script, UnicodeScript};

#[derive(Default)]
pub(crate) struct Annotations {
    inter_character: bool,
    positions: Vec<u32>,
    right: f32,
    left: f32,
    romanization: Vec<(usize, f32)>,
}

pub(crate) struct Zhuyin {
    count: usize,
    tone: Option<char>,
    vertical: bool,
    under: bool,
    beside: bool,
}

impl Annotations {
    pub(crate) fn prepare(
        &mut self,
        mode: Mode,
        tree: &Tree,
        ruby: &Ruby,
        reading: &ShapedParagraph,
        index: usize,
        vertical: bool,
    ) -> Option<Zhuyin> {
        let Mode::Chinese(_, position) = mode else {
            return None;
        };
        let mut base = tree.text[ruby.base.start as usize..ruby.base.end as usize].chars();
        if !han(base.next()?) {
            return None;
        }
        let start = ruby.reading.first()?.text.start as usize;
        let end = ruby.reading.last()?.text.end as usize;
        let text = &tree.readings[start..end];
        if !vertical && text.chars().next()?.script() == Script::Latin {
            let length = reading.units.iter().map(|unit| unit.advance).sum();
            self.romanization.push((index, length));
            return None;
        }
        if base.next().is_some() {
            return None;
        }
        let mut count = 0;
        let mut tone = None;
        for ch in text.chars() {
            match ch {
                'ˊ' | 'ˇ' | 'ˋ' | '˪' | '˫' | '˙' | 'ㆴ'..='ㆷ' if tone.is_none() => {
                    tone = Some(ch)
                }
                'ㄅ'..='ㄯ' | 'ㆠ'..='ㆳ' | 'ㆸ'..='ㆿ' => count += 1,
                _ => return None,
            }
        }
        if !(1..=3).contains(&count) || reading.units.len() != count + usize::from(tone.is_some()) {
            return None;
        }
        let side = ruby.reading_style.ruby_position;
        let beside = !vertical
            && match side {
                RubyPosition::Alternate => position == ZhuyinPosition::Right,
                RubyPosition::InterCharacter => true,
                RubyPosition::Over | RubyPosition::Under => false,
            };
        self.inter_character |= beside;
        Some(Zhuyin {
            count,
            tone,
            vertical,
            beside,
            under: side == RubyPosition::Under,
        })
    }

    pub(crate) fn has_column(&self, unit: &Unit) -> bool {
        self.positions.binary_search(&unit.text.start).is_ok()
    }

    pub(crate) fn line_extent(&self, over: f32, under: f32) -> (f32, f32) {
        if self.positions.is_empty() {
            return (over, under);
        }
        let half = self.right.max(self.left);
        let padding = over.min(under) - half;
        let used = padding.min((self.right + self.left) / 2.0);
        (over + self.right - used, under + self.left - used)
    }

    pub(super) fn indent(&self, indent: Length, available: f32) -> f32 {
        match indent {
            Length::Px(value) if self.inter_character => value * 1.5,
            _ => indent.resolve(available),
        }
    }

    pub(super) fn adjust(&self, items: &mut [Item]) {
        if self.inter_character {
            let mut word = false;
            for item in items.iter_mut().rev() {
                let western = item.first.is_ascii_alphanumeric()
                    || item.first.script() == Script::Latin
                    || item.in_word;
                if !(word && western
                    || item.first.is_ascii_whitespace()
                    || item.unit.is_soft_hyphen
                    || item.unit.atom != 0)
                {
                    let lane = item.em() / 2.0;
                    item.width += lane;
                    item.minimum += lane;
                }
                word = western;
            }
        }
        for &[(i, a), (j, b)] in self.romanization.array_windows() {
            if i + 1 != j {
                continue;
            }
            let (left, right) = neighbors(items, j);
            let space = left.unit.annotation_size.max(right.unit.annotation_size) / 4.0;
            let gap = space - (left.width - a + right.width - b) / 2.0;
            if gap > right.gap.width() {
                right.gap = Gap::Expandable(gap);
            }
        }
    }
}

impl Zhuyin {
    pub(crate) fn height(&self, size: f32) -> f32 {
        if self.beside {
            0.0
        } else if self.vertical || matches!(self.tone, Some(ch) if ch != '˙') {
            size / 2.0
        } else {
            size * 0.3
        }
    }

    fn center(&self, ch: char, index: &mut usize) -> (f32, f32, f32) {
        let straight = self.vertical || self.beside;
        let (first, step) = match self.count {
            1 => (15.5, 0.0),
            2 => (10.5, 11.0),
            _ => (6.5, 9.0),
        };
        let first = if straight {
            first
        } else {
            match (self.count, self.tone) {
                (3, Some('˙')) => 7.5,
                (3, Some(_)) => 5.0,
                _ => first - 0.5,
            }
        };
        let last = first + (self.count - 1) as f32 * step;
        match ch {
            '˙' if !straight => (5.5, first - 6.0, 3.0),
            '˙' => (5.5, first - if self.count == 3 { 5.5 } else { 6.5 }, 2.0),
            'ㆴ'..='ㆷ' => (
                if straight { 12.5 } else { 2.5 },
                last + if straight { 2.0 } else { 4.5 },
                5.0,
            ),
            'ˊ' | 'ˇ' | 'ˋ' | '˪' | '˫' => {
                (12.5, last + if straight { -4.0 } else { 4.5 }, 5.0)
            }
            _ => {
                let y = first + *index as f32 * step;
                *index += 1;
                let x = if !straight && matches!(self.tone, Some('ㆴ'..='ㆷ')) {
                    9.5
                } else {
                    5.5
                };
                (x, y, 9.0)
            }
        }
    }

    pub(crate) fn place(
        &self,
        fonts: &mut Fonts,
        paragraph: &mut ShapedParagraph,
        reading: &ShapedParagraph,
        text: &str,
        unit: &Unit,
    ) -> (Range<u32>, (f32, f32)) {
        if self.vertical {
            let annotations = &mut paragraph.annotations;
            annotations.positions.push(unit.text.start);
            let lane = if self.under {
                &mut annotations.left
            } else {
                &mut annotations.right
            };
            *lane = lane.max(unit.annotation_size);
        }
        let first = paragraph.glyphs.len() as u32;
        let scale = unit.size / 30.0;
        let top = (1.0 + fonts.faces[unit.face as usize].ideographic_bottom) * unit.size;
        let mut index = 0;
        for part in &reading.units {
            let ch = text[part.text.start as usize..].chars().next().unwrap();
            let (across, along, cell) = self.center(ch, &mut index);
            let (x, y) = if self.vertical {
                let edge = if self.under { -30.0 } else { 15.0 };
                ((edge + across) * scale, along * scale)
            } else if self.beside {
                (unit.advance + across * scale, along * scale)
            } else {
                let edge = if self.under {
                    unit.size + unit.annotation_size
                } else {
                    0.0
                };
                (
                    unit.advance / 2.0 + (along - 15.0) * scale,
                    edge - across * scale,
                )
            };
            for glyph in &reading.glyphs[part.glyphs.start as usize..part.glyphs.end as usize] {
                let [left, low, right, high] = fonts
                    .glyph_bounds_em(glyph.face, glyph.id)
                    .unwrap_or([0.0, 0.0, 1.0, 1.0]);
                let size = (9.0 * scale).min(cell * scale / (right - left).max(high - low));
                let x = x - size * (left + right) / 2.0;
                let y = y + size * (low + high) / 2.0;
                let (inline_offset, block_offset) =
                    if self.vertical { (y, x) } else { (x, top - y) };
                paragraph.glyphs.push(Glyph {
                    inline_offset,
                    block_offset,
                    shaped_offset: inline_offset,
                    text: unit.text.clone(),
                    size,
                    sideways: false,
                    ..glyph.clone()
                });
            }
        }
        (
            first..paragraph.glyphs.len() as u32,
            (unit.annotation_size, 0.0),
        )
    }
}
