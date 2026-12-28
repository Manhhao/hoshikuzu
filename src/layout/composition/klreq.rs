use super::{
    Break, Gap, Item, LineRules, Reduction, currency, digit, expand_gaps, expand_words, han,
    neighbors, numeric_pair,
};
use crate::css::types::WordBreak;
use crate::settings::KoreanWrapping;

pub(super) fn hangul(ch: char) -> bool {
    matches!(ch, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' |
        '\u{a960}'..='\u{a97f}' | '가'..='힣' | '\u{d7b0}'..='\u{d7ff}' |
        '\u{ffa0}'..='\u{ffdc}')
}

pub(super) fn vertical_stop(
    ch: char,
    before: char,
    after: Option<char>,
    local: bool,
) -> Option<char> {
    if !(hangul(before)
        || han(before)
        || "）’”」』".contains(before)
        || local && (")]}>℃℉%％".contains(before) || digit(before)))
    {
        return None;
    }
    if digit(before) && after.is_some_and(digit) {
        return None;
    }
    match ch {
        '.' | '．' if after.is_some_and(|c| c == '.' || c == '．' || c.is_ascii_alphanumeric()) => {
            None
        }
        '.' | '．' => Some('。'),
        _ => Some('、'),
    }
}

fn numeral(ch: char) -> bool {
    digit(ch) || "零〇一二三四五六七八九十百千萬億兆壹貳參肆伍陸柒捌玖拾佰仟".contains(ch)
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
    Space,
    Hangul,
    Hanja,
    Math,
    Other,
}

fn class(ch: char) -> Class {
    match ch {
        '（' | '｛' | '［' | '〔' | '《' | '〈' | '「' | '『' | '‘' | '“' | '【' => {
            Class::Open
        }
        '）' | '｝' | '］' | '〕' | '》' | '〉' | '」' | '』' | '’' | '”' | '】' => {
            Class::Close
        }
        '(' | '[' | '{' => Class::LatinOpen,
        ')' | ']' | '}' => Class::LatinClose,
        '‐' | '-' | '—' | '〜' | '～' => Class::Hyphen,
        '？' | '！' | '?' | '!' => Class::Dividing,
        '·' | '・' | ':' | ';' | '：' | '；' => Class::Middle,
        '.' | '。' | '．' | ',' | '、' | '，' => Class::Stop,
        '〃' | '々' => Class::Iteration,
        'ー' => Class::Prolonged,
        '\u{3000}' | '\u{2002}' => Class::Space,
        '＝' | '≠' | '＜' | '＞' | '≦' | '≧' | '⊆' | '⊇' | '∪' | '∩' | '＋' | '－' | '÷' | '×'
        | '+' | '=' | '−' | '<' | '>' => Class::Math,
        _ if hangul(ch) => Class::Hangul,
        _ if han(ch) => Class::Hanja,
        _ => Class::Other,
    }
}

fn inseparable(a: char, b: char) -> bool {
    a == b && "—―…‥".contains(a)
        || numeric_pair(a, b)
        || currency(a) && numeral(b)
        || numeral(a) && "%％℃℉".contains(b)
}

pub(super) struct Klreq(pub KoreanWrapping);

impl LineRules for Klreq {
    fn word_break(&self, a: char, b: char, css: WordBreak) -> WordBreak {
        if hangul(a) || han(a) || hangul(b) || han(b) {
            match self.0 {
                KoreanWrapping::Character => return WordBreak::Normal,
                KoreanWrapping::Word => return WordBreak::KeepAll,
                KoreanWrapping::Auto => (),
            }
        }
        css
    }

    fn prepare(&self, items: &mut [Item]) {
        use Class::*;
        for i in 1..items.len() {
            let (left, right) = neighbors(items, i);
            let (a, b) = (left.last, right.first);
            let pair = (class(a), class(b));

            let joined = inseparable(a, b);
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

            match pair {
                (Close | Open | Middle, Open) => {
                    right.adjustable(Reduction::Bracket, 1.0);
                    right.trim();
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
                    } / 8.0,
                );
            } else if !joined && matches!(pair, (Hangul | Hanja, Hangul | Hanja)) {
                right.gap = Gap::Expandable;
            }
        }
    }

    fn avoid_orphan(&self, items: &[Item], count: usize, next_length: f32) -> usize {
        super::avoid_single_character(
            items,
            count,
            next_length,
            |ch| hangul(ch) || han(ch),
            |ch| {
                matches!(
                    class(ch),
                    Class::Close | Class::LatinClose | Class::Dividing | Class::Stop
                )
            },
        )
    }

    fn expand(&self, items: &mut [Item], extra: f32) {
        if !expand_words(items, extra) {
            expand_gaps(items, extra);
        }
    }
}
