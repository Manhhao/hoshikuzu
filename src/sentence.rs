use std::ops::Range;

use crate::tree::OBJECT_REPLACEMENT;

const SCAN_DELIMITERS: &str = "。、！？…‥「」『』（）()【】〈〉《》〔〕｛｝{}［］[]：；:;，,.─\n\r";
pub const SENTENCE_ENDS: &str = "。！？.!?\n\r";
pub const TRAILING: &str = "。、！？」』）)】〉》〕｝}］]";
pub const BRACKETS: [(char, char); 12] = [
    ('「', '」'),
    ('『', '』'),
    ('（', '）'),
    ('(', ')'),
    ('【', '】'),
    ('〈', '〉'),
    ('《', '》'),
    ('〔', '〕'),
    ('｛', '｝'),
    ('{', '}'),
    ('［', '］'),
    ('[', ']'),
];
const JAPANESE: [(u32, u32); 26] = [
    (0x3040, 0x309f),
    (0x30a0, 0x30ff),
    (0x4e00, 0x9fff),
    (0x3400, 0x4dbf),
    (0x20000, 0x2a6df),
    (0x2a700, 0x2b73f),
    (0x2b740, 0x2b81f),
    (0x2b820, 0x2ceaf),
    (0x2ceb0, 0x2ebef),
    (0x30000, 0x3134f),
    (0x31350, 0x323af),
    (0x2ebf0, 0x2ee5f),
    (0xf900, 0xfaff),
    (0x2f800, 0x2fa1f),
    (0xff66, 0xff9f),
    (0x30fb, 0x30fc),
    (0xff61, 0xff65),
    (0x3000, 0x303f),
    (0xff10, 0xff19),
    (0xff21, 0xff3a),
    (0xff41, 0xff5a),
    (0xff01, 0xff0f),
    (0xff1a, 0xff1f),
    (0xff3b, 0xff3f),
    (0xff5b, 0xff60),
    (0xffe0, 0xffee),
];

pub struct Scan {
    pub word: String,
    pub sentence: String,
    pub cloze_offset: usize,
}

pub fn is_scan_boundary(ch: char, scan_non_japanese_text: bool) -> bool {
    ch.is_whitespace()
        || ch == OBJECT_REPLACEMENT
        || SCAN_DELIMITERS.contains(ch)
        || (!scan_non_japanese_text
            && !JAPANESE
                .iter()
                .any(|&(start, end)| (start..=end).contains(&(ch as u32))))
}

pub fn scan(
    before: &str,
    after: &str,
    scan_length: usize,
    scan_non_japanese_text: bool,
) -> Option<Scan> {
    let is_boundary = |ch: char| is_scan_boundary(ch, scan_non_japanese_text);
    if after.chars().next().is_none_or(is_boundary) {
        return None;
    }

    let word = after
        .chars()
        .take_while(|&ch| !is_boundary(ch))
        .take(scan_length)
        .collect();
    let (sentence, cloze_offset) = sentence(before, after);

    Some(Scan {
        word,
        sentence,
        cloze_offset,
    })
}

pub fn sentence(before: &str, after: &str) -> (String, usize) {
    let text: Vec<char> = before.chars().collect();
    let after: Vec<char> = after
        .chars()
        .filter(|&ch| ch != OBJECT_REPLACEMENT)
        .collect();
    let whole: Vec<char> = text.iter().chain(&after).copied().collect();
    let ends = sentence_ends(&whole, text.len());
    let (ends_before, ends_after) = ends.split_at(text.len());
    let start = ends_before
        .iter()
        .rposition(|&ends| ends)
        .map_or(0, |end| end + 1);

    let mut end = after.len();
    if let Some(found) = ends_after.iter().position(|&ends| ends) {
        end = found + 1;
        while end < after.len() && TRAILING.contains(after[end]) {
            end += 1;
        }
    }

    let raw: Vec<char> = text[start..].iter().chain(&after[..end]).copied().collect();
    let lead = raw.iter().take_while(|ch| ch.is_whitespace()).count();
    let trail = raw.iter().rev().take_while(|ch| ch.is_whitespace()).count();
    let sentence = &raw[lead..raw.len() - trail.min(raw.len() - lead)];

    let mut open = Vec::new();
    let mut unmatched = Vec::new();
    for &ch in sentence {
        if BRACKETS.iter().any(|&(bracket, _)| bracket == ch) {
            open.push(ch);
        } else if let Some(&(bracket, _)) = BRACKETS.iter().find(|&&(_, close)| close == ch) {
            match open.last() == Some(&bracket) {
                true => _ = open.pop(),
                false => unmatched.push(ch),
            }
        }
    }

    let mut from = 0;
    while !open.is_empty() && from + 1 < sentence.len() && open[0] == sentence[from] {
        open.remove(0);
        from += 1;
    }

    let mut to = sentence.len();
    let mut k = sentence.len();
    while !unmatched.is_empty() && k > from + 1 {
        if unmatched.last() == Some(&sentence[k - 1]) {
            unmatched.pop();
            to = k - 1;
        } else if !SENTENCE_ENDS.contains(sentence[k - 1]) {
            break;
        }
        k -= 1;
    }

    let sliced = &sentence[from..to.max(from)];
    let inner = sliced.iter().take_while(|ch| ch.is_whitespace()).count();
    let units = |chars: &[char]| chars.iter().map(|ch| ch.len_utf16()).sum::<usize>();
    let cloze_offset = units(&text[start..]) - units(&raw[..(lead + from + inner).min(raw.len())]);

    (
        sliced.iter().collect::<String>().trim().to_string(),
        cloze_offset,
    )
}

fn sentence_ends(text: &[char], word: usize) -> Vec<bool> {
    let quotes = quotes(text);
    let mut innermost = vec![None; text.len()];
    for (index, quote) in quotes.iter().enumerate() {
        innermost[quote.start + 1..quote.end].fill(Some(index));
    }

    let mut around_word = Vec::new();
    let mut next = innermost.get(word).copied().flatten();
    while let Some(index) = next {
        around_word.insert(0, index);
        next = innermost[quotes[index].start];
    }

    let ends_within = |entered: &[usize], at: usize| {
        SENTENCE_ENDS.contains(text[at])
            && innermost[at].is_none_or(|index| entered.contains(&index))
    };
    let standalone = around_word
        .iter()
        .enumerate()
        .take_while(|&(depth, &index)| {
            !has_text_around(text, &quotes[index], |at| {
                ends_within(&around_word[..depth], at)
            })
        });
    let entered = &around_word[..standalone.count()];

    (0..text.len()).map(|at| ends_within(entered, at)).collect()
}

fn quotes(text: &[char]) -> Vec<Range<usize>> {
    let mut open: Vec<usize> = Vec::new();
    let mut quotes = Vec::new();
    for (at, &ch) in text.iter().enumerate() {
        if ch == '\n' || ch == '\r' {
            open.clear();
        } else if BRACKETS.iter().any(|&(bracket, _)| bracket == ch) {
            open.push(at);
        } else if let Some(&start) = open.last()
            && BRACKETS.contains(&(text[start], ch))
        {
            open.pop();
            quotes.push(start..at);
        }
    }

    quotes.sort_by_key(|quote| quote.start);
    quotes
}

fn has_text_around(text: &[char], quote: &Range<usize>, ends: impl Fn(usize) -> bool) -> bool {
    let start = (0..quote.start)
        .rfind(|&at| ends(at))
        .map_or(0, |at| at + 1);
    let end = (quote.end + 1..text.len())
        .find(|&at| ends(at))
        .unwrap_or(text.len());

    (start..quote.start)
        .chain(quote.end + 1..end)
        .any(|at| text[at].is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_takes_the_word_up_to_a_boundary_and_its_sentence_without_outer_brackets() {
        let found = scan("前の文。「彼は", "本を読んだ」と言った。次", 3, false).unwrap();

        assert_eq!(found.word, "本を読");
        assert_eq!(found.sentence, "「彼は本を読んだ」と言った。");
        assert_eq!(found.cloze_offset, 3);
        assert!(scan("", "、本", 3, false).is_none());
        assert!(scan("", "abc", 3, false).is_none());
        assert_eq!(scan("", "abc", 3, true).unwrap().word, "abc");
        assert_eq!(sentence("「彼は", "本だ"), ("彼は本だ".to_string(), 2));
    }

    #[test]
    fn a_sentence_end_inside_a_quote_does_not_end_the_sentence_around_the_quote() {
        let whole = "彼は「待って。今行く。」と言った。";
        let of = |before: &str, after: &str| sentence(before, after).0;

        assert_eq!(
            of("前の文。彼は「待って。今行く。」と", "言った。次"),
            whole
        );
        assert_eq!(
            of("前の文。彼は「待って。今", "行く。」と言った。次"),
            whole
        );
        assert_eq!(
            of("前の文。彼は「", "待って。今行く。」と言った。次"),
            whole
        );
        assert_eq!(of("", "彼は「待って。今行く。」と言った。"), whole);
        assert_eq!(
            sentence("彼は「待って。今", "行く。」と言った。"),
            (whole.to_string(), 8)
        );
    }

    #[test]
    fn a_quote_with_no_sentence_around_it_keeps_its_own_sentences() {
        let of = |before: &str, after: &str| sentence(before, after).0;

        assert_eq!(of("前の文。「待って。今", "行く。」"), "今行く。");
        assert_eq!(of("前の文。「", "待って。今行く。」"), "待って。");
        assert_eq!(of("「", "きゃー！」"), "「きゃー！」");
        assert_eq!(
            of("「彼は『だめ！』と", "聞いた。今行く」"),
            "彼は『だめ！』と聞いた。"
        );
        assert_eq!(
            of("「彼は『", "だめ！』と聞いた。今行く」"),
            "彼は『だめ！』と聞いた。"
        );
        assert_eq!(of("「待って。\n今", "行く。」と言った。"), "今行く。");
    }

    #[test]
    fn an_image_ends_a_scan_and_is_left_out_of_the_sentence() {
        let found = scan("文", "前\u{fffc}後。", 3, false).unwrap();

        assert_eq!(found.word, "前");
        assert_eq!(found.sentence, "文前後。");
        assert!(scan("前", "\u{fffc}後", 3, false).is_none());
    }
}
