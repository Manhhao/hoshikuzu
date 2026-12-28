use super::{
    Break, EPS, Gap, Item, LineRules, Reduction, currency, digit, distribute, expand_gaps, han,
    neighbors, numeric_prefix,
};
use crate::css::types::LineBreak;
use crate::font::Fonts;
use crate::settings::{ChineseProhibition, ChinesePunctuation, ChineseSettings, MixedSpacing};
use crate::shape::{Glyph, Stretch, is_mark};
use crate::style::Orientation;
use crate::tree::{Ruby, Span};
use unicode_script::{Script, UnicodeScript};

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Han,
    Western,
    Open,
    Close,
    Pause,
    Colon,
    Period,
    Exclamation,
    Middle,
    Connector,
    Solidus,
    Dash,
    Ellipsis,
    Other,
}

fn class(ch: char) -> Class {
    match ch {
        '「' | '『' | '“' | '‘' | '（' | '《' | '〈' | '【' | '〖' | '〔' | '［' | '｛' | '〘'
        | '〚' | '〝' | '(' | '[' | '{' => Class::Open,
        '」' | '』' | '”' | '’' | '）' | '》' | '〉' | '】' | '〗' | '〕' | '］' | '｝' | '〙'
        | '〛' | '〞' | '〟' | ')' | ']' | '}' => Class::Close,
        '，' | '、' => Class::Pause,
        '：' | '；' => Class::Colon,
        '。' | '．' => Class::Period,
        '！' | '？' | '‼' | '⁇' | '⁈' | '⁉' => Class::Exclamation,
        '·' | '・' | '‧' => Class::Middle,
        '～' | '~' | '-' | '‐' | '–' | '〜' | '゠' => Class::Connector,
        '/' | '／' => Class::Solidus,
        '⸺' | '—' | '―' => Class::Dash,
        '…' | '⋯' => Class::Ellipsis,
        _ if han(ch) || matches!(ch, 'ㄅ'..='ㄯ' | 'ㆠ'..='ㆿ' | '々') => Class::Han,
        _ if ch.is_ascii_alphanumeric()
            || ch.is_alphabetic()
                && !matches!(ch,'Ａ'..='Ｚ'|'ａ'..='ｚ')
                && matches!(
                    ch.script(),
                    Script::Latin | Script::Greek | Script::Cyrillic
                ) =>
        {
            Class::Western
        }
        _ => Class::Other,
    }
}

fn centered(choice: ChinesePunctuation, locale: Option<&str>) -> bool {
    match choice {
        ChinesePunctuation::Offset => return false,
        ChinesePunctuation::Centered => return true,
        ChinesePunctuation::Auto => (),
    }
    let Some(tag) = locale else {
        return false;
    };
    let mut subtags = tag.split(['-', '_']);
    let mut fallback = subtags
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("yue"));
    for part in subtags {
        if part.len() == 1 {
            break;
        }
        if ["TW", "HK", "MO"]
            .iter()
            .any(|s| part.eq_ignore_ascii_case(s))
        {
            return true;
        }
        if ["CN", "SG", "MY"]
            .iter()
            .any(|s| part.eq_ignore_ascii_case(s))
        {
            return false;
        }
        fallback |= part.eq_ignore_ascii_case("Hant");
    }
    fallback
}

pub(super) fn rotates(ch: char) -> bool {
    matches!(
        class(ch),
        Class::Open | Class::Close | Class::Dash | Class::Ellipsis
    ) || matches!(ch, '～' | '〜' | '＿' | '﹏')
}

impl ChinesePunctuation {
    pub(crate) fn combined_marks(
        self,
        text: &str,
        start: u32,
        spans: &[Span],
        rubies: &[Ruby],
        vertical: bool,
        covers: impl Fn(char) -> bool,
    ) -> Option<(u32, u8)> {
        let span = &spans[0];
        let style = &span.style;
        let mut chars = text[start as usize..].chars();
        let first = chars.next()?;
        if !matches!(first, '！' | '？')
            || vertical && style.orientation == Orientation::Sideways
            || !vertical && centered(self, style.locale.as_deref())
        {
            return None;
        }
        let second = chars.next()?;
        if !matches!(second, '！' | '？') || !covers(second) {
            return None;
        }
        let third = chars.next();
        if third.is_some_and(is_mark) {
            return None;
        }
        let fits = |end| {
            let i = rubies.partition_point(|ruby| ruby.base.end <= start);
            if rubies.get(i).is_some_and(|ruby| {
                ruby.base.start < end && !(ruby.base.start <= start && end <= ruby.base.end)
            }) {
                return false;
            }
            if end <= span.text.end {
                return true;
            }
            if span.trail != 0.0 || end > spans.last().unwrap().text.end {
                return false;
            }
            spans[1..]
                .iter()
                .take_while(|next| next.text.start < end)
                .all(|next| {
                    next.lead == 0.0
                        && next.trail == 0.0
                        && next.tcy == 0
                        && next.atom == 0
                        && next.shift == span.shift
                        && next.relative_offset == span.relative_offset
                        && next.decoration == span.decoration
                        && next.style.background == style.background
                        && next.style.inherited() == style.inherited()
                })
        };
        let end = start + (first.len_utf8() + second.len_utf8()) as u32;
        if !vertical
            && second == first
            && third == Some(first)
            && !chars.next().is_some_and(is_mark)
        {
            let triple = end + first.len_utf8() as u32;
            if fits(triple) {
                return Some((triple, 2));
            }
        }
        fits(end).then_some((end, 1))
    }

    pub(crate) fn position_glyph(
        self,
        fonts: &mut Fonts,
        glyph: &mut Glyph,
        text: &str,
        advance: f32,
        vertical: bool,
        locale: Option<&str>,
    ) {
        let range = glyph.text.start as usize..glyph.text.end as usize;
        let mark = &text[range.clone()];
        let half = matches!(mark, "／" | "/" | "-" | "‐" | "–");
        if matches!(mark, "…" | "⋯" | "……" | "⋯⋯")
            && let Some([left, low, right, high]) = fonts.glyph_bounds_em(glyph.face, glyph.id)
        {
            let x = (left + right) / 2.0;
            let y = (low + high) / 2.0;
            if vertical && !glyph.sideways {
                glyph.inline_offset = advance / 2.0 + y * glyph.size;
                glyph.block_offset = -x * glyph.size;
            } else {
                let center = if vertical {
                    0.0
                } else {
                    fonts.faces[glyph.face as usize].ideographic_bottom + 0.5
                };
                glyph.inline_offset = advance / 2.0 - x * glyph.size;
                glyph.block_offset = (center - y) * glyph.size;
            }
            glyph.shaped_offset = glyph.inline_offset;
            return;
        }
        if glyph.id == 0
            || !half
                && (glyph.sideways
                    || advance < glyph.size - EPS
                    || !matches!(mark, "、" | "，" | "。" | "．" | "：" | "；" | "？" | "！"))
        {
            return;
        }
        let center = centered(self, locale);
        if half {
            let a = text[..range.start].chars().next_back();
            let b = text[range.end..].chars().next();
            if center
                || a.is_some_and(digit) && b.is_some_and(digit)
                || mark != "／"
                    && !(b.is_some_and(han) || a.is_some_and(han) && !b.is_some_and(digit))
            {
                return;
            }
        }
        let Some([left, low, right, high]) = fonts.glyph_bounds_em(glyph.face, glyph.id) else {
            return;
        };
        if half {
            let upright = vertical && !glyph.sideways;
            let (start, end) = if upright {
                (-high, -low)
            } else {
                (left, right)
            };
            let bold = if glyph.is_emboldened { 1.0 / 36.0 } else { 0.0 };
            let extent = end - start;
            let scale = if extent + bold > 0.5 {
                (0.5 - bold) / extent.max(1.0)
            } else {
                1.0
            };
            let size = glyph.size;
            if upright {
                glyph.size *= scale;
                glyph.x_scale /= scale;
            } else if glyph.sideways {
                glyph.size *= scale;
                glyph.block_offset *= scale;
            } else {
                glyph.x_scale *= scale;
            }
            glyph.inline_offset =
                (advance - bold * glyph.size - (start + end) * size * scale) / 2.0;
            glyph.shaped_offset = glyph.inline_offset;
            return;
        }
        let bias = |extent: f32| {
            if center {
                0.0
            } else {
                ((1.0 - extent) / 2.0).clamp(0.0, 0.25)
            }
        };
        let x = (left + right) / 2.0;
        let y = (low + high) / 2.0;
        let dx = bias(right - left);
        let dy = bias(high - low);
        let (inline, block) = if vertical {
            (0.5 - dy + y, dx - x)
        } else {
            let bottom = fonts.faces[glyph.face as usize].ideographic_bottom;
            (0.5 - dx - x, bottom + 0.5 - dy - y)
        };
        glyph.inline_offset = inline * glyph.size;
        glyph.shaped_offset = glyph.inline_offset;
        glyph.block_offset = block * glyph.size;
    }
}

fn widths(item: &mut Item, vertical: bool, punctuation: ChinesePunctuation, beside_han: bool) {
    use Class::*;
    if item.space() {
        item.reduction = Reduction::Word;
        item.minimum = item.width.min(item.em() / 4.0);
        return;
    }
    if item.in_word
        || item.unit.atom != 0
        || item.unit.has_ruby
        || item.unit.stretch == Stretch::Skip
    {
        return;
    }
    let mark = class(item.first);
    if matches!(mark, Dash | Ellipsis) && item.text.chars().all(|ch| ch == item.first) {
        let cells = if item.first == '⸺' { 2.0 } else { 1.0 };
        item.set_cells(cells * item.text.chars().count() as f32, 0.5);
        return;
    }
    if !item.single() || matches!(mark, Han | Western | Other) {
        return;
    }
    let centered = centered(punctuation, item.style.locale.as_deref());
    let leading = if centered { 0.5 } else { 0.0 };
    if beside_han && matches!(item.first, '“' | '”' | '‘' | '’') {
        let advance = item.unit.base_advance - item.style.letter_spacing;
        if advance < item.em() - EPS {
            item.set_cells(1.0, 0.5);
            let bias = (item.em() * 0.25).min((item.em() - advance) * 0.5);
            item.shift += if mark == Open { bias } else { -bias };
        }
    }
    match mark {
        Open => {
            item.adjustable(Reduction::Bracket, 1.0);
            item.trim_head = true;
        }
        Close => item.adjustable(Reduction::Bracket, 0.0),
        Middle => {
            item.set_cells(if centered { 1.0 } else { 0.5 }, 0.5);
            if centered {
                item.adjustable(Reduction::Middle, 0.5);
            }
        }
        Solidus if !centered && (item.first == '／' || beside_han) => item.set_cells(0.5, 0.5),
        Connector if !centered && beside_han && matches!(item.first, '-' | '‐' | '–') => {
            item.set_cells(0.5, 0.5);
        }
        Pause => item.adjustable(Reduction::Pause, leading),
        Colon if !vertical => item.adjustable(Reduction::Pause, leading),
        Period => item.adjustable(Reduction::Stop, leading),
        Exclamation if matches!(item.first, '‼' | '⁇' | '⁈' | '⁉') => {
            item.set_cells(1.0, 0.5)
        }
        Exclamation if !centered && !vertical => item.adjustable(Reduction::Stop, 0.0),
        _ => (),
    }
    item.trim_end = !centered && matches!(mark, Close | Pause | Colon | Period | Exclamation);
}

fn boundary(
    left: &Item,
    right: &Item,
    repeated: usize,
    next: Option<char>,
    level: ChineseProhibition,
) -> Break {
    use Class::*;
    let (a, b) = (left.last, right.first);
    let (before, after) = (class(a), class(b));
    let css = if level == ChineseProhibition::Auto {
        right.style.line_break
    } else {
        LineBreak::Auto
    };
    let strict = level == ChineseProhibition::Strict || css == LineBreak::Strict;
    let loose = css == LineBreak::Loose;
    if a == b && b != '⸺' && repeated % 2 == 1 {
        return Break::Prohibited;
    }
    if level == ChineseProhibition::None {
        return if matches!(before, Open | Close | Solidus | Dash | Ellipsis)
            || !matches!(after, Han | Western | Other)
            || matches!(b, ',' | '.' | '!' | '?' | ':' | ';')
        {
            Break::Allowed
        } else {
            right.before
        };
    }
    if before == Open
        || after == Close
        || (strict || level == ChineseProhibition::Gb) && before == Solidus
        || matches!(b, ',' | '.' | '!' | '?' | ':' | ';')
    {
        return Break::Prohibited;
    }
    if before == Han && numeric_prefix(b) && next.is_some_and(digit) {
        return Break::Allowed;
    }
    if matches!(b, '〜' | '゠') && matches!(css, LineBreak::Normal | LineBreak::Loose) {
        return Break::Allowed;
    }
    if matches!(after, Dash | Ellipsis) {
        if strict || b == '—' && a != b && next != Some(b) && right.single() {
            return Break::Prohibited;
        }
        return Break::Allowed;
    }
    if matches!(
        after,
        Pause | Colon | Period | Exclamation | Middle | Connector | Solidus
    ) {
        return if loose
            && matches!(
                b,
                '：' | '；' | '・' | '！' | '？' | '‼' | '⁇' | '⁈' | '⁉' | '‐' | '–' | '〜'
            ) {
            Break::Allowed
        } else {
            Break::Prohibited
        };
    }
    if matches!(before, Close | Dash | Ellipsis | Solidus) || after == Open {
        return Break::Allowed;
    }
    if before == Han && (after == Western || digit(b))
        || after == Han && (before == Western || digit(a) || currency(a))
    {
        return Break::Allowed;
    }
    right.before
}

pub(super) struct Clreq {
    pub options: ChineseSettings,
    pub vertical: bool,
    pub hanging_room: Option<f32>,
}

impl LineRules for Clreq {
    fn line_break(&self, css: LineBreak) -> LineBreak {
        if self.options.prohibition == ChineseProhibition::Auto {
            css
        } else {
            LineBreak::Auto
        }
    }

    fn prepare(&self, items: &mut [Item]) {
        use Class::*;
        for i in 0..items.len() {
            let next = items.get(i + 1).map(|item| item.first);
            let quote = matches!(items[i].first, '“' | '”' | '‘' | '’');
            let local = |ch| han(ch) || quote && "「」『』《》。，、！？：；（）…".contains(ch);
            let beside_han = next.is_some_and(local)
                || i > 0 && local(items[i - 1].last) && (quote || !next.is_some_and(digit));
            widths(
                &mut items[i],
                self.vertical,
                self.options.punctuation,
                beside_han,
            );
        }
        let mut repeated = 0;
        for i in 1..items.len() {
            let next = items.get(i + 1).map(|item| item.first);
            let previous = i.checked_sub(2).map(|j| items[j].last);
            let (left, right) = neighbors(items, i);
            let (a, b) = (left.last, right.first);
            let pair = (class(a), class(b));
            if a == b && matches!(pair.0, Dash | Ellipsis) {
                repeated += left.text.chars().rev().take_while(|&ch| ch == a).count();
            } else {
                repeated = 0;
            }
            right.before = boundary(left, right, repeated, next, self.options.prohibition);
            if left.in_word || right.in_word {
                continue;
            }

            match pair {
                (Open | Close | Pause | Colon | Period | Exclamation, Open) => right.trim(),
                (
                    Close | Pause | Colon | Period | Exclamation,
                    Close | Pause | Colon | Period | Exclamation,
                ) => {
                    if left.reduction == Reduction::None {
                        right.trim();
                    } else {
                        left.trim();
                    }
                }
                _ => (),
            }

            if matches!(pair, (Han, Western) | (Western, Han))
                && left.unit.stretch != Stretch::Skip
                && right.unit.stretch != Stretch::Skip
            {
                let em = if pair.0 == Han { left.em() } else { right.em() };
                right.gap = match self.options.mixed_spacing {
                    MixedSpacing::Flexible => Gap::Mixed {
                        natural: em / 4.0,
                        width: em / 4.0,
                    },
                    MixedSpacing::Fixed => Gap::Fixed(em / 4.0),
                    MixedSpacing::None => Gap::Solid,
                };
            } else if !a.is_whitespace()
                && !b.is_whitespace()
                && !matches!(pair.0, Open | Connector | Solidus)
                && !matches!(pair.1, Close | Connector | Solidus)
                && !(a == '—' && left.single() && previous != Some(a))
                && !(b == '—' && right.single() && next != Some(b))
                && (pair.0 == Han || pair.1 == Han)
            {
                right.gap = Gap::Expandable(0.0);
            }

            right.can_hang = matches!(pair.0, Han | Western)
                && matches!(pair.1, Pause | Period)
                && self
                    .hanging_room
                    .is_some_and(|room| right.single() && room + EPS >= right.minimum)
                && (self.vertical
                    || !centered(self.options.punctuation, right.style.locale.as_deref()));
        }
    }

    fn avoid_orphan(&self, items: &[Item], count: usize, next_length: f32) -> usize {
        if !self.options.avoid_orphan || !han(items[count - 1].first) {
            return count;
        }
        super::avoid_short_last_line(items, count, next_length, 2, han, |ch| {
            matches!(
                class(ch),
                Class::Open
                    | Class::Close
                    | Class::Period
                    | Class::Exclamation
                    | Class::Pause
                    | Class::Colon
                    | Class::Ellipsis
                    | Class::Dash
                    | Class::Middle
            )
        })
    }

    fn reduce(&self, items: &mut [Item], mut excess: f32) {
        if let Some(last) = items.last_mut()
            && matches!(
                last.reduction,
                Reduction::Bracket | Reduction::Pause | Reduction::Stop
            )
        {
            excess -= last.width - last.minimum;
            last.trim();
        }
        for kind in [
            Reduction::Word,
            Reduction::Middle,
            Reduction::Bracket,
            Reduction::Pause,
            Reduction::Stop,
        ] {
            if kind == Reduction::Stop {
                excess = distribute(
                    items,
                    excess,
                    |item| match item.gap {
                        Gap::Mixed { natural, width } => width - natural / 2.0,
                        _ => 0.0,
                    },
                    |item, amount| {
                        if let Gap::Mixed { width, .. } = &mut item.gap {
                            *width -= amount;
                        }
                    },
                );
            }
            excess = distribute(
                items,
                excess,
                |item| {
                    if item.reduction == kind {
                        item.width - item.minimum
                    } else {
                        0.0
                    }
                },
                |item, amount| item.reduce(amount),
            );
        }
    }

    fn expand(&self, items: &mut [Item], extra: f32) {
        let extra = distribute(
            items,
            extra,
            |item| {
                if item.space() {
                    item.em() / 2.0 - item.width
                } else {
                    0.0
                }
            },
            |item, amount| item.width += amount,
        );
        let extra = distribute(
            items,
            extra,
            |item| match item.gap {
                Gap::Mixed { natural, width } => 2.0 * natural - width,
                _ => 0.0,
            },
            |item, amount| {
                if let Gap::Mixed { width, .. } = &mut item.gap {
                    *width += amount;
                }
            },
        );
        if extra > EPS {
            expand_gaps(items, extra);
        }
    }
}
