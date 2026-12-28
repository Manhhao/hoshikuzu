mod annotations;
mod clreq;
mod english;
mod klreq;
mod shaping;

use super::{ComposedLine, LineInset, Piece, expands_line};
use crate::css::types::{Hyphens, LineBreak, VerticalAlign, WordBreak};
use crate::settings::{ChinesePunctuation, Composer, Settings, ZhuyinPosition};
use crate::shape::Unit;
use crate::style::{Align, AlignLast, Style, WhiteSpace};
use crate::tree::{InlineBox, Paragraph};
pub(crate) use annotations::Annotations;
use unicode_linebreak::{BreakClass, break_property, linebreaks};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;

const EPS: f32 = 0.01;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Chinese(ChinesePunctuation, ZhuyinPosition),
    Korean,
    English,
}

impl Mode {
    pub(crate) fn for_settings(settings: &Settings) -> Option<Self> {
        match settings.composer {
            Composer::Clreq => Some(Self::Chinese(
                settings.chinese.punctuation,
                settings.chinese.zhuyin,
            )),
            Composer::Klreq => Some(Self::Korean),
            Composer::English => Some(Self::English),
            Composer::Jlreq | Composer::WebKit => None,
        }
    }

    pub(crate) fn rotates(self, ch: char) -> bool {
        match self {
            Self::Chinese(..) => clreq::rotates(ch),
            Self::Korean => klreq::rotates(ch),
            Self::English => false,
        }
    }

    pub(crate) fn punctuation(self) -> Option<ChinesePunctuation> {
        match self {
            Self::Chinese(punctuation, _) => Some(punctuation),
            Self::Korean | Self::English => None,
        }
    }
}

pub(super) fn keep_lines(pieces: &mut [Piece], mut lines: &[usize], height: f32) {
    if let Some(last) = pieces.last_mut() {
        last.keeps_with_next = false;
    }
    let mut start = 0;
    let mut count = 0;
    for i in 0..pieces.len() {
        if lines.get(count) == Some(&i) {
            count += 1;
        } else if !pieces[i].keeps_with_next {
            if pieces[i].end - pieces[start].start <= height + EPS {
                for &index in &lines[..count] {
                    pieces[index].keeps_with_next = true;
                }
            }
            lines = &lines[count..];
            count = 0;
            start = i + 1;
        }
    }
}

pub(super) struct ParagraphComposer<'a> {
    pub text: &'a str,
    pub source: &'a Paragraph,
    pub units: &'a [Unit],
    pub annotations: &'a Annotations,
    pub block: &'a Style,
    pub settings: &'a Settings,
    pub vertical: bool,
    pub hanging_room: f32,
}

trait LineRules {
    fn prepare(&self, items: &mut [Item]);
    fn expand(&self, items: &mut [Item], extra: f32);
    fn reduce(&self, _items: &mut [Item], _excess: f32) {}

    fn word_break(&self, _a: char, _b: char, css: WordBreak) -> WordBreak {
        css
    }

    fn line_break(&self, css: LineBreak) -> LineBreak {
        css
    }

    fn avoid_orphan(&self, _items: &[Item], count: usize, _next_length: f32) -> usize {
        count
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Break {
    Allowed,
    Hyphen { emergency: bool },
    Emergency,
    Prohibited,
}

#[derive(Clone, Copy, PartialEq)]
enum LineEnd {
    Normal,
    Hanging,
    Hyphenated,
}

#[derive(Clone, Copy, PartialEq)]
enum Gap {
    Solid,
    Expandable(f32),
    Fixed(f32),
    Trim(f32),
    Mixed { natural: f32, width: f32 },
}

impl Gap {
    fn width(self) -> f32 {
        match self {
            Gap::Solid => 0.0,
            Gap::Trim(amount) => -amount,
            Gap::Fixed(width) | Gap::Expandable(width) | Gap::Mixed { width, .. } => width,
        }
    }

    fn minimum(self) -> f32 {
        match self {
            Gap::Mixed { natural, .. } => natural / 2.0,
            _ => self.width(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Reduction {
    None,
    Word,
    Middle,
    Bracket,
    Pause,
    Stop,
}

struct Item<'a> {
    unit: &'a Unit,
    style: &'a Style,
    text: &'a str,
    first: char,
    last: char,
    in_word: bool,
    before: Break,
    gap: Gap,
    width: f32,
    shift: f32,
    reduction: Reduction,
    minimum: f32,
    leading: f32,
    trim_head: bool,
    trim_end: bool,
    can_hang: bool,
}

impl Item<'_> {
    fn space(&self) -> bool {
        self.unit.is_space
    }

    fn trailing_space(&self) -> bool {
        self.space() || self.first == ' ' && self.unit.can_hang
    }

    fn em(&self) -> f32 {
        self.unit.size
    }

    fn single(&self) -> bool {
        self.unit.text.len() == self.first.len_utf8() && self.unit.atom == 0 && !self.unit.has_ruby
    }

    fn set_cells(&mut self, cells: f32, leading: f32) {
        let delta = cells * self.em() - (self.unit.base_advance - self.style.letter_spacing);
        self.width += delta;
        self.shift += delta * leading;
        self.minimum = self.width;
    }

    fn reduce(&mut self, amount: f32) {
        self.width -= amount;
        self.shift -= amount * self.leading;
    }

    fn trim(&mut self) {
        self.reduce(self.width - self.minimum);
    }

    fn adjustable(&mut self, reduction: Reduction, leading: f32) {
        if self.unit.atom == 0
            && !self.unit.has_ruby
            && self.width - self.style.letter_spacing >= self.em() - EPS
        {
            self.reduction = reduction;
            self.minimum = self.width - self.em() / 2.0;
            self.leading = leading;
        }
    }
}

fn han(ch: char) -> bool {
    matches!(ch, '〇' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' |
        '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{2fa1f}' | '\u{30000}'..='\u{3347f}')
}

fn numeral(ch: char) -> bool {
    digit(ch) || "零〇一二三四五六七八九十百千萬万億亿兆壹貳贰參叁肆伍陸陆柒捌玖拾佰仟".contains(ch)
}

fn digit(ch: char) -> bool {
    ch.is_ascii_digit() || ('０'..='９').contains(&ch)
}

fn currency(ch: char) -> bool {
    ch.general_category() == GeneralCategory::CurrencySymbol
}

fn numeric_prefix(ch: char) -> bool {
    currency(ch) || "+-±−＋－".contains(ch)
}

fn numeric_pair(left: char, right: char) -> bool {
    (digit(left) && (digit(right) || currency(right) || "%％‰‱°℃℉".contains(right)))
        || (digit(right) && numeric_prefix(left))
}

fn internal_punctuation(a: char, ch: char, b: char) -> bool {
    let letter =
        |ch: char| ch.is_alphabetic() && break_property(ch as u32) == BreakClass::Alphabetic;
    match ch {
        '\'' | '’' => letter(a) && letter(b) || digit(a) && digit(b),
        '.' | ',' | '，' | '．' | ':' | '：' | '/' | '／' => digit(a) && digit(b),
        _ => false,
    }
}

fn starts_annotation(left: &Item, right: &Item) -> bool {
    (left.style.vertical_align != right.style.vertical_align
        && matches!(
            right.style.vertical_align,
            VerticalAlign::Super | VerticalAlign::Sub
        ))
        || matches!(right.first, '¹' | '²' | '³' | '\u{2070}'..='\u{209f}')
}

fn no_wrap(style: &Style) -> bool {
    matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre)
}

fn word_character(ch: char, mode: WordBreak) -> bool {
    use BreakClass::*;
    let class = break_property(ch as u32);
    ch.is_alphanumeric()
        || matches!(class, Alphabetic | Numeric | Ideographic)
        || match mode {
            WordBreak::BreakAll => class == ComplexContext,
            WordBreak::KeepAll => class == Ambiguous,
            _ => false,
        }
}

fn tailored_break(a: char, b: char, line: LineBreak, word: WordBreak) -> Option<Break> {
    if !matches!(
        line,
        LineBreak::Loose | LineBreak::Normal | LineBreak::Strict
    ) {
        return None;
    }
    let loose = line == LineBreak::Loose;
    let allows = if matches!(b, '‐' | '–') {
        loose
            && (break_property(a as u32) == BreakClass::Ideographic
                || word == WordBreak::BreakAll && word_character(a, word))
    } else if matches!(b, '々' | '〻' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ')
        || break_property(b as u32) == BreakClass::ConditionalJapaneseStarter
        || (break_property(b as u32) == BreakClass::Inseparable
            && break_property(a as u32) == BreakClass::Inseparable)
    {
        loose
    } else {
        return None;
    };
    Some(if allows {
        Break::Allowed
    } else {
        Break::Prohibited
    })
}

fn glued(ch: char) -> bool {
    matches!(
        break_property(ch as u32),
        BreakClass::WordJoiner | BreakClass::NonBreakingGlue
    )
}

fn neighbors<'a, 'b>(items: &'a mut [Item<'b>], i: usize) -> (&'a mut Item<'b>, &'a mut Item<'b>) {
    let (left, right) = items.split_at_mut(i);
    (&mut left[i - 1], &mut right[0])
}

fn apply_wrapping(
    items: &mut [Item],
    source: &Paragraph,
    text: &str,
    block: &Style,
    rules: &dyn LineRules,
) {
    keep_annotations(items, &source.boxes);
    let offset = source.text.start;
    let mut graphemes = text
        .grapheme_indices(true)
        .rev()
        .map(|(at, _)| offset + at as u32)
        .peekable();
    let mut boxes = source.boxes.iter().rev().peekable();
    let mut parents: Vec<&InlineBox> = Vec::new();
    for i in (1..items.len()).rev() {
        let (left, right) = neighbors(items, i);
        let at = right.unit.text.start;
        while graphemes.next_if(|&start| start > at).is_some() {}
        if graphemes.peek() != Some(&at) {
            right.before = Break::Prohibited;
            right.gap = Gap::Solid;
            continue;
        }
        let (a, b) = (left.last, right.first);
        let style = if left.space() || left.unit.span == right.unit.span {
            left.style
        } else {
            while parents.last().is_some_and(|b| b.text.start >= at) {
                parents.pop();
            }
            while let Some(b) = boxes.next_if(|b| b.text.end > at) {
                if b.text.start < at {
                    parents.push(b);
                }
            }
            parents.last().map_or(block, |b| &b.style)
        };
        let word = rules.word_break(a, b, style.word_break);
        let atomic = left.unit.atom != 0 || right.unit.atom != 0;
        let protected = if atomic {
            glued(a) && a != '\u{a0}' || glued(b) && b != '\u{a0}' || b == '\u{200d}'
        } else {
            left.in_word
                || right.in_word
                || numeric_pair(a, b)
                || glued(a)
                || glued(b)
                || starts_annotation(left, right)
        };
        if protected || a == '\u{200d}' {
            right.before = Break::Prohibited;
            right.gap = Gap::Solid;
        } else if atomic {
            right.before = Break::Allowed;
        } else if let Some(boundary) =
            tailored_break(a, b, rules.line_break(style.line_break), word)
        {
            right.before = boundary;
        }
        if no_wrap(style) || right.trailing_space() || right.unit.is_soft_hyphen {
            right.before = Break::Prohibited;
            continue;
        }
        if style.break_anywhere || a == '\u{200b}' {
            right.before = Break::Allowed;
        } else if left.unit.is_soft_hyphen {
            right.before = if word == WordBreak::BreakAll {
                Break::Allowed
            } else if left.style.hyphens == Hyphens::None {
                Break::Prohibited
            } else {
                Break::Hyphen {
                    emergency: style.break_word,
                }
            };
        } else if !atomic
            && matches!(word, WordBreak::BreakAll | WordBreak::KeepAll)
            && word_character(a, word)
            && word_character(b, word)
        {
            if word == WordBreak::BreakAll {
                right.before = Break::Allowed;
            } else {
                right.before = Break::Prohibited;
                if matches!(right.gap, Gap::Expandable(_)) {
                    right.gap = Gap::Solid;
                }
            }
        }
        if right.before == Break::Prohibited && style.break_word {
            right.before = Break::Emergency;
        }
    }
}

fn keep_annotations(items: &mut [Item], boxes: &[InlineBox]) {
    for b in boxes {
        if !matches!(
            b.style.vertical_align,
            VerticalAlign::Super | VerticalAlign::Sub
        ) {
            continue;
        }
        let start = items.partition_point(|item| item.unit.text.start < b.text.start);
        let mut in_number = false;
        for item in items[start..]
            .iter_mut()
            .take_while(|item| item.unit.text.start < b.text.end)
        {
            if item.unit.text.start == b.text.start || in_number && numeral(item.first) {
                item.gap = Gap::Solid;
                item.before = Break::Prohibited;
            }
            in_number = numeral(item.last);
        }
    }
}

impl ParagraphComposer<'_> {
    fn items(&self, rules: &dyn LineRules) -> Vec<Item<'_>> {
        let start = self.source.text.start;
        let text = &self.text[start as usize..self.source.text.end as usize];
        let mut breaks = linebreaks(text).map(|(at, _)| start + at as u32).peekable();
        let mut items: Vec<_> = self
            .units
            .iter()
            .map(|unit| {
                let slice = &self.text[unit.text.start as usize..unit.text.end as usize];
                let first = slice.chars().next().unwrap();
                let last = if first.len_utf8() == slice.len() {
                    first
                } else {
                    let grapheme = slice.graphemes(true).next_back().unwrap();
                    grapheme.chars().next().unwrap()
                };
                while breaks.next_if(|&at| at < unit.text.start).is_some() {}
                let style = &self.source.spans[unit.span as usize].style;
                let width = if unit.is_soft_hyphen {
                    0.0
                } else if matches!(slice, " " | "\u{a0}") {
                    unit.advance + style.word_spacing
                } else {
                    unit.advance
                };
                Item {
                    unit,
                    style,
                    text: slice,
                    first,
                    last,
                    in_word: false,
                    before: if breaks.peek() == Some(&unit.text.start) {
                        Break::Allowed
                    } else {
                        Break::Prohibited
                    },
                    gap: Gap::Solid,
                    width,
                    shift: 0.0,
                    reduction: Reduction::None,
                    minimum: width,
                    leading: 0.0,
                    trim_head: false,
                    trim_end: false,
                    can_hang: false,
                }
            })
            .collect();
        for i in 1..items.len().saturating_sub(1) {
            items[i].in_word = items[i].single()
                && internal_punctuation(items[i - 1].last, items[i].first, items[i + 1].first);
        }
        rules.prepare(&mut items);
        apply_wrapping(&mut items, self.source, text, self.block, rules);
        items
    }

    pub(super) fn compose(
        &self,
        mode: Mode,
        length: f32,
        insets: &[LineInset],
    ) -> Vec<ComposedLine> {
        let rules: &dyn LineRules = match mode {
            Mode::Chinese(..) => &clreq::Clreq {
                options: self.settings.chinese,
                vertical: self.vertical,
                hanging_room: self.settings.hanging.then_some(self.hanging_room),
            },
            Mode::Korean => &self.settings.korean,
            Mode::English => &english::English,
        };
        let mut items = self.items(rules);
        self.annotations.adjust(&mut items);
        let mut lines = Vec::new();
        let mut start = 0;
        while start < items.len() {
            let end = (start..items.len())
                .find(|&i| items[i].unit.is_hard_break)
                .unwrap_or(items.len());
            let mut at = start;
            loop {
                let inset = insets.get(lines.len()).copied().unwrap_or_default();
                let available = length - inset.start - inset.end;
                let indent = if lines.is_empty() {
                    self.annotations.indent(self.block.text_indent, available)
                } else {
                    0.0
                };
                let (mut count, finish) = fit(&items[at..end], available - indent);
                if finish == LineEnd::Normal
                    && count < end - at
                    && expands_line(self.block.text_align, self.settings.expand_lines)
                {
                    let next = insets.get(lines.len() + 1).copied().unwrap_or_default();
                    count =
                        rules.avoid_orphan(&items[at..end], count, length - next.start - next.end);
                }
                let range = at..at + count;
                if finish == LineEnd::Hyphenated {
                    let last = &mut items[range.end - 1];
                    last.width = last.unit.advance;
                }
                let mut line = ComposedLine {
                    units: range.clone(),
                    length: available,
                    indent,
                    follows_break: at == start,
                    is_last: range.end == end,
                    hangs: finish == LineEnd::Hanging,
                    ..ComposedLine::default()
                };
                self.place(&mut items[range], &mut line, rules);
                lines.push(line);
                at += count;
                if at == end {
                    break;
                }
            }
            start = end + 1;
        }
        lines
    }

    fn place(&self, items: &mut [Item], line: &mut ComposedLine, rules: &dyn LineRules) {
        let end = items
            .iter()
            .rposition(|item| !item.trailing_space())
            .map_or(0, |i| i + 1);
        let mut spaces = 0.0;
        for item in &mut items[end..] {
            if item.space() {
                item.width = 0.0;
            }
            item.gap = Gap::Solid;
            spaces += item.width;
        }
        let visible = &mut items[..end];
        if let Some(first) = visible.first_mut() {
            first.gap = Gap::Solid;
            if first.trim_head {
                first.trim();
            }
        }
        for item in &mut *visible {
            if let Gap::Trim(amount) = item.gap {
                item.width -= amount;
                item.shift -= amount;
                item.gap = Gap::Solid;
            }
        }
        if let Some(last) = visible.last_mut()
            && (last.trim_end || line.hangs)
        {
            last.trim();
        }
        let content = &mut visible[..end - usize::from(line.hangs)];
        let measure = |items: &[Item]| {
            items
                .iter()
                .map(|item| item.width + item.gap.width())
                .sum::<f32>()
        };
        let width = measure(content);
        let available = line.length - line.indent;
        let hang_spaces = !line.is_last || width + spaces > available + EPS;
        let target = if hang_spaces {
            available
        } else {
            available - spaces
        };
        let justify = justifies(self.block, line.is_last, self.settings.expand_lines);
        let mut extra = target - width;
        if extra < -EPS {
            rules.reduce(content, -extra);
            if justify {
                extra = target - measure(content);
            }
        }
        if justify && extra > EPS {
            rules.expand(content, extra);
        }

        let mut pen = line.indent;
        line.pens.reserve_exact(items.len());
        line.advances.reserve_exact(items.len());
        for (i, item) in items.iter().enumerate() {
            pen += item.gap.width();
            line.pens.push(pen);
            line.advances.push(item.width);
            if item.shift != 0.0 {
                line.shifts.push((item.unit.glyphs.clone(), item.shift));
            }
            if !line.hangs || i + 1 != end {
                pen += item.width;
            }
        }
        line.width = pen - line.indent - if hang_spaces { spaces } else { 0.0 };
        line.overflows = line.width > available + EPS;
    }
}

fn justifies(block: &Style, is_last: bool, expand_lines: bool) -> bool {
    if is_last {
        block.text_align_last == AlignLast::Justify
    } else {
        expands_line(block.text_align, expand_lines)
    }
}

pub(super) fn line_align(block: &Style, line: &ComposedLine, expand_lines: bool) -> Align {
    if line.width + line.indent < line.length - EPS && justifies(block, line.is_last, expand_lines)
    {
        return match super::line_align(block, true) {
            Align::Justify => Align::Center,
            align => align,
        };
    }
    super::line_align(block, line.is_last)
}

fn fit(items: &[Item], limit: f32) -> (usize, LineEnd) {
    use LineEnd::*;
    let mut width = 0.0;
    let mut visible = 0.0;
    let mut best = None;
    let mut emergency = None;
    let mut can_hang = false;
    for (i, item) in items.iter().enumerate() {
        if i != 0 {
            let previous = &items[i - 1];
            if item.before != Break::Prohibited && !(previous.unit.is_soft_hyphen && visible == 0.0)
            {
                if visible > limit + EPS && !can_hang {
                    return best.or(emergency).unwrap_or((i, Normal));
                }
                match item.before {
                    Break::Allowed => {
                        best = Some((
                            i,
                            if visible > limit + EPS {
                                Hanging
                            } else {
                                Normal
                            },
                        ));
                    }
                    Break::Hyphen {
                        emergency: can_split,
                    } => {
                        if visible + previous.unit.advance <= limit + EPS {
                            best = Some((i, Hyphenated));
                        } else if can_split {
                            emergency = Some((i, Normal));
                        } else if best.is_none() && emergency.is_none() {
                            best = Some((i, Hyphenated));
                        }
                    }
                    Break::Emergency => emergency = Some((i, Normal)),
                    Break::Prohibited => (),
                }
            }
            width += item.gap.minimum();
        }
        width += item.minimum;
        if !item.trailing_space() {
            visible = width;
            can_hang = i > 0 && item.can_hang && width - item.minimum <= limit + EPS;
        }
        if visible > limit + EPS
            && !can_hang
            && let Some(found) = best.or(emergency)
        {
            return found;
        }
    }
    (
        items.len(),
        if can_hang && visible > limit + EPS {
            Hanging
        } else {
            Normal
        },
    )
}

fn avoid_short_last_line(
    items: &[Item],
    count: usize,
    next_length: f32,
    minimum: usize,
    letter: impl Fn(char) -> bool,
    punctuation: impl Fn(char) -> bool,
) -> usize {
    let letters = |item: &Item| {
        item.text
            .graphemes(true)
            .filter(|s| letter(s.chars().next().unwrap()))
            .count()
    };
    let mut length = 0;
    for item in &items[count..] {
        if !item.space() && !letter(item.first) && !punctuation(item.first) {
            return count;
        }
        length += letters(item);
        if length >= minimum {
            return count;
        }
    }
    if length == 0 {
        return count;
    }
    for candidate in (1..count).rev() {
        let item = &items[candidate];
        length += letters(item);
        if length < minimum || item.before != Break::Allowed || item.space() {
            continue;
        }
        let previous = items[..candidate].iter().map(letters).sum::<usize>();
        let tail = &items[candidate..];
        if previous >= minimum && fit(tail, next_length).0 == tail.len() {
            return candidate;
        }
        break;
    }
    count
}

fn expand_words(items: &mut [Item], extra: f32) -> bool {
    let count = items.iter().filter(|item| item.space()).count();
    if count == 0 {
        return false;
    }
    for item in items.iter_mut().filter(|item| item.space()) {
        item.width += extra / count as f32;
    }
    true
}

fn expand_gaps(items: &mut [Item], extra: f32) {
    let count = items
        .iter()
        .filter(|item| matches!(item.gap, Gap::Expandable(_)))
        .count();
    for item in items {
        if let Gap::Expandable(width) = &mut item.gap {
            *width += extra / count as f32;
        }
    }
}

fn distribute(
    items: &mut [Item],
    mut need: f32,
    room: impl Fn(&Item) -> f32,
    apply: impl Fn(&mut Item, f32),
) -> f32 {
    while need > EPS {
        let count = items.iter().filter(|item| room(item) > EPS).count();
        if count == 0 {
            break;
        }
        let share = need / count as f32;
        let mut used = 0.0;
        for item in items.iter_mut() {
            let available = room(item);
            if available > EPS {
                let amount = share.min(available);
                apply(item, amount);
                used += amount;
            }
        }
        need -= used;
    }
    need
}
