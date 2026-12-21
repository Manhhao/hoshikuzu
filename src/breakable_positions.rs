const AL: u16 = 1;
const ID: u16 = 1 << 1;
const CM: u16 = 1 << 2;
const OP: u16 = 1 << 3;
const CP: u16 = 1 << 4;
const CL: u16 = 1 << 5;
const GL: u16 = 1 << 6;
const QU: u16 = 1 << 7;
const SP: u16 = 1 << 8;
const PI: u16 = 1 << 9;
const PF: u16 = 1 << 10;
const WEIRD: u16 = 1 << 15;

pub struct Boundary {
    pub before: char,
    pub after: char,
    pub icu_allows: bool,
    pub is_scanned: bool,
    pub has_normal_rules: bool,
}

enum Step {
    Break,
    Continue(u16),
    AskIcu(u16),
}

pub fn breakable_positions(boundaries: &[Boundary]) -> Vec<bool> {
    let mut breaks: Vec<bool> = boundaries.iter().map(|b| b.icu_allows).collect();
    let mut before: Option<(char, u16)> = None;
    let mut next_break: Option<usize> = None;
    let mut i = 0;

    while i < boundaries.len() {
        let boundary = &boundaries[i];
        if !boundary.is_scanned {
            (before, next_break) = (None, None);
            i += 1;
            continue;
        }

        let (before_character, before_class) =
            before.unwrap_or((boundary.before, classify(boundary.before)));
        let after = boundary.after;

        match step(before_character, before_class, boundary) {
            Step::Break => {
                breaks[i] = true;
                (before, next_break) = (None, None);
            }
            Step::Continue(after_class) => {
                breaks[i] = false;
                before = Some((after, after_class));
            }
            Step::AskIcu(after_class) => {
                let following = match next_break {
                    Some(position) if position >= i => position,
                    _ => (i..boundaries.len())
                        .find(|&k| boundaries[k].icu_allows)
                        .unwrap_or(boundaries.len()),
                };
                next_break = Some(following);

                let mut last = before_character;
                let end = following.min(boundaries.len() - 1);
                while i < end && boundaries[i + 1].is_scanned {
                    let lookahead = boundaries[i + 1].after;
                    if lookahead <= '\u{ff}' && !lookahead.is_ascii_alphabetic() {
                        break;
                    }
                    breaks[i] = false;
                    last = after;
                    i += 1;
                }

                if i == following && !is_breakable_space(last) {
                    breaks[i] = true;
                    (before, next_break) = (None, None);
                } else {
                    breaks[i] = false;
                    before = Some((after, after_class));
                }
            }
        }
        i += 1;
    }
    breaks
}

fn step(before_character: char, before: u16, boundary: &Boundary) -> Step {
    let after_character = boundary.after;
    let after = classify(after_character);

    if boundary.has_normal_rules && before_character <= '\u{ff}' && after_character <= '\u{ff}' {
        let printable = before_character >= '!' && after_character >= '!';
        return if printable && boundary.icu_allows {
            Step::Break
        } else {
            Step::Continue(after)
        };
    }

    let pair = before | after;
    if pair & !(SP | AL | QU | PI | PF) == 0 {
        return Step::Continue(after);
    }
    if pair | AL == ID | AL {
        return Step::Break;
    }
    if pair & (GL | QU) != 0 && pair & WEIRD == 0 {
        let opens_or_closes = after & PI != 0 || before & PF != 0;
        return if pair & ID != 0 && pair & QU != 0 && opens_or_closes {
            Step::Break
        } else {
            Step::Continue(after)
        };
    }
    if after == CM {
        return Step::Continue(before);
    }
    if boundary.has_normal_rules && pair & WEIRD == 0 && pair & (CL | CP | OP) != 0 {
        if after == CL || after == CP || before == OP {
            return Step::Continue(after);
        }
        if pair & ID != 0 {
            return Step::Break;
        }
    }
    Step::AskIcu(after)
}

fn is_breakable_space(character: char) -> bool {
    matches!(character, ' ' | '\n' | '\t' | '\u{2028}' | '\u{2029}')
}

fn classify(character: char) -> u16 {
    let code = character as u32;
    match code {
        0x00..=0x7f => classify_ascii(code),
        0x80..=0xff => classify_latin1(code),
        0x100..=0x5ff => classify_alphabets(code),
        0x2000..=0x207f => match code {
            0x2018 | 0x201c => QU | PI,
            0x2019 | 0x201d => QU | PF,
            _ => WEIRD,
        },
        0x2e80..=0xa4cf => classify_cjk(code),
        0xac00..=0xd7af | 0xf900..=0xfaff => ID,
        _ => WEIRD,
    }
}

fn classify_ascii(code: u32) -> u16 {
    match code {
        0x10..=0x1f => CM,
        0x20 => SP,
        0x22 | 0x27 => QU,
        0x28 | 0x5b | 0x7b => OP,
        0x29 | 0x5d => CP,
        0x7d => CL,
        0x30..=0x39 | 0x40..=0x5a | 0x60..=0x7a => AL,
        _ => WEIRD,
    }
}

fn classify_latin1(code: u32) -> u16 {
    match code {
        0xa0 => GL,
        0xc1..=0xff => AL,
        0xa1 | 0xbf => OP,
        0xab => QU | PI,
        0xbb => QU | PF,
        _ => WEIRD,
    }
}

fn classify_alphabets(code: u32) -> u16 {
    match code {
        0x2c8 | 0x2cc | 0x2df | 0x37e => WEIRD,
        0x34f | 0x35c..=0x362 => GL,
        0x300..=0x36f | 0x483..=0x489 => CM,
        0x591..=0x5bd | 0x5bf | 0x5c1 | 0x5c2 | 0x5c4 | 0x5c5 | 0x5c7 => CM,
        0x589..=0x5c7 => WEIRD,
        _ => AL,
    }
}

fn classify_cjk(code: u32) -> u16 {
    match code {
        0x3000..=0x303f => match code & 0x1f {
            0x01 | 0x02 | 0x09 | 0x0b | 0x0d | 0x0f | 0x11 | 0x15 | 0x17 | 0x19 | 0x1b | 0x1e
            | 0x1f => CL,
            0x08 | 0x0a | 0x0c | 0x0e | 0x10 | 0x16 | 0x14 | 0x18 | 0x1a | 0x1d => OP,
            _ => WEIRD,
        },
        0x3040..=0x30ff | 0x31f0..=0x31ff | 0xa015 => WEIRD,
        0x3248..=0x324f | 0x4dc0..=0x4dff => AL,
        _ => ID,
    }
}
