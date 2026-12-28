use super::{
    Break, Gap, Item, LineRules, Reduction, currency, digit, distribute, expand_gaps, expand_words,
    han, neighbors, numeral, numeric_pair,
};
use crate::css::types::WordBreak;
use crate::settings::{KoreanSettings, KoreanWrapping};
use unicode_script::{Script, UnicodeScript};

pub(super) fn hangul(ch: char) -> bool {
    matches!(ch, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' |
        '\u{a960}'..='\u{a97f}' | '가'..='힣' | '\u{d7b0}'..='\u{d7ff}' |
        '\u{ffa0}'..='\u{ffdc}')
}

#[derive(Default)]
pub(super) struct Context {
    local: bool,
    parentheses: Vec<bool>,
}

impl Context {
    pub(super) fn advance(&mut self, ch: char, vertical: bool) {
        match ch {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                self.local = false;
                self.parentheses.clear();
            }
            '(' | '[' | '{' | '（' | '［' | '“' | '‘' | '「' | '『' => {
                self.parentheses.push(self.local);
                self.local = false;
            }
            ')' | ']' | '}' | '）' | '］' | '”' | '’' | '」' | '』' => {
                self.local |= self.parentheses.pop().unwrap_or(false);
            }
            _ if hangul(ch) || vertical && han(ch) => self.local = true,
            _ if ch.is_ascii_alphabetic() => self.local = false,
            _ => (),
        }
    }

    pub(super) fn stop(
        &self,
        ch: char,
        before: char,
        following: &str,
        vertical: bool,
    ) -> Option<char> {
        if !vertical {
            return self.local.then_some(if ch == '。' { '.' } else { ',' });
        }
        let after = following.chars().next();
        if digit(before) {
            if after.is_some_and(digit)
                || !self.local
                    && !following
                        .trim_start_matches([' ', '\t'])
                        .starts_with(hangul)
            {
                return None;
            }
        } else if !(hangul(before)
            || han(before)
            || "）’”」』".contains(before)
            || self.local && (")]}>".contains(before) || suffix(before)))
        {
            return None;
        }
        match ch {
            '.' | '．'
                if after.is_some_and(|c| c == '.' || c == '．' || c.is_ascii_alphanumeric()) =>
            {
                None
            }
            '.' | '．' => Some('。'),
            _ => Some('、'),
        }
    }
}

pub(super) fn rotates(ch: char) -> bool {
    matches!(class(ch), Class::Open | Class::Close | Class::Hyphen) && !('︰'..='﹈').contains(&ch)
}

fn suffix(ch: char) -> bool {
    "%％℃℉‰‱°".contains(ch) || ('㎀'..='㏟').contains(&ch)
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Open,
    Close,
    LatinOpen,
    LatinClose,
    Hyphen,
    Dividing,
    Middle,
    Stop,
    Iteration,
    Prolonged,
    Kana,
    Hangul,
    Hanja,
    Math,
    Other,
}

fn class(ch: char) -> Class {
    match ch {
        '（' | '｛' | '［' | '〔' | '《' | '〈' | '「' | '『' | '‘' | '“' | '【' | '︵' | '︷'
        | '︹' | '︻' | '︽' | '︿' | '﹁' | '﹃' | '﹇' => Class::Open,
        '）' | '｝' | '］' | '〕' | '》' | '〉' | '」' | '』' | '’' | '”' | '】' | '︶' | '︸'
        | '︺' | '︼' | '︾' | '﹀' | '﹂' | '﹄' | '﹈' => Class::Close,
        '(' | '[' | '{' => Class::LatinOpen,
        ')' | ']' | '}' => Class::LatinClose,
        '‐' | '-' | '—' | '︱' | '〜' | '～' => Class::Hyphen,
        '？' | '！' | '?' | '!' => Class::Dividing,
        '·' | '・' | ':' | ';' | '：' | '；' => Class::Middle,
        '.' | '。' | '．' | ',' | '、' | '，' => Class::Stop,
        '〃' | '々' => Class::Iteration,
        'ー' => Class::Prolonged,
        '＝' | '≠' | '＜' | '＞' | '≦' | '≧' | '⊆' | '⊇' | '∪' | '∩' | '＋' | '－' | '÷' | '×'
        | '+' | '=' | '−' | '<' | '>' => Class::Math,
        _ if hangul(ch) => Class::Hangul,
        _ if han(ch) => Class::Hanja,
        _ if matches!(ch.script(), Script::Hiragana | Script::Katakana) => Class::Kana,
        _ => Class::Other,
    }
}

fn western(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch.script() == Script::Latin
}

fn inseparable(a: char, b: char) -> bool {
    a == b && "—―…‥︰︱".contains(a)
        || numeric_pair(a, b)
        || currency(a) && numeral(b)
        || numeral(a) && suffix(b)
}

impl LineRules for KoreanSettings {
    fn word_break(&self, a: char, b: char, css: WordBreak) -> WordBreak {
        if hangul(a) || han(a) || hangul(b) || han(b) {
            match self.wrapping {
                KoreanWrapping::Character => return WordBreak::Normal,
                KoreanWrapping::Word => return WordBreak::KeepAll,
                KoreanWrapping::Auto => (),
            }
        }
        css
    }

    fn prepare(&self, items: &mut [Item]) {
        use Class::*;
        for i in 0..items.len() {
            let ch = items[i].first;
            if items[i].space() {
                let item = &mut items[i];
                let space =
                    item.unit.base_advance - item.style.letter_spacing + item.style.word_spacing;
                item.minimum = item.width - space.max(0.0) * (1.0 - self.minimum_word_spacing);
            } else if items[i].single()
                && !items[i].in_word
                && matches!(class(ch), Open | Close | Middle)
            {
                let before = i > 0
                    && matches!(
                        class(items[i - 1].last),
                        Close | Open | Hangul | Hanja | Middle
                    );
                let after = items
                    .get(i + 1)
                    .is_some_and(|next| matches!(class(next.first), Open | Close | Hangul | Hanja));
                if before || after {
                    let leading = match class(ch) {
                        Open => 1.0,
                        Close => 0.0,
                        _ => 0.5,
                    };
                    items[i].set_cells(1.0, leading);
                }
            }
        }
        for i in 1..items.len() {
            let (left, right) = neighbors(items, i);
            let (a, b) = (left.last, right.first);
            let pair = (class(a), class(b));

            let joined = inseparable(a, b)
                || self.wrapping == KoreanWrapping::Word
                    && (hangul(a) || han(a) || hangul(b) || han(b))
                    && !a.is_whitespace()
                    && !b.is_whitespace();
            if joined
                || matches!(pair.0, Open | LatinOpen)
                || matches!(
                    pair.1,
                    Close | LatinClose | Hyphen | Dividing | Middle | Stop | Iteration | Prolonged
                )
            {
                right.before = Break::Prohibited;
            } else if matches!(
                pair,
                (Hangul | Hanja, Hangul | Hanja) | (Close, _) | (_, Open)
            ) {
                right.before = Break::Allowed;
            }

            if left.in_word || right.in_word {
                continue;
            }
            match pair {
                (Open | Close | Middle, Open) if right.single() => {
                    right.gap = Gap::Trim(right.em() / 2.0);
                }
                (Close, Close | Middle) => {
                    left.adjustable(Reduction::Bracket, 0.0);
                    left.trim();
                }
                _ => (),
            }

            if matches!(pair, (Math, Hangul) | (Hangul, Math)) {
                right.gap = Gap::Fixed(
                    if pair.0 == Hangul {
                        left.em()
                    } else {
                        right.em()
                    } * self.symbol_spacing,
                );
            } else if !joined
                && (matches!(pair, (Hangul | Hanja | Kana, Hangul | Hanja | Kana))
                    || matches!(pair.0, Hangul | Hanja) && western(b)
                    || pair.1 == Hanja && western(a))
            {
                right.gap = Gap::Expandable(0.0);
            }
        }
    }

    fn avoid_orphan(&self, items: &[Item], count: usize, next_length: f32) -> usize {
        super::avoid_short_last_line(
            items,
            count,
            next_length,
            self.minimum_last_line as usize,
            char::is_alphanumeric,
            |ch| !matches!(class(ch), Class::Other | Class::Math) || "—―…‥︰︱".contains(ch),
        )
    }

    fn reduce(&self, items: &mut [Item], excess: f32) {
        distribute(
            items,
            excess,
            |item| item.width - item.minimum,
            |item, amount| item.width -= amount,
        );
    }

    fn expand(&self, items: &mut [Item], extra: f32) {
        if !expand_words(items, extra) {
            expand_gaps(items, extra);
        }
    }
}
