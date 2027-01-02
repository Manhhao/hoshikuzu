pub(crate) mod warichu;

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::font::FaceId;
pub use crate::settings::{
    AdjacentRuby, Bracket, Jukugo, Kinsoku, LineEnd, MonoRuby, Overhang, RubyDistribution, RubyEdge,
};
use crate::shape::{ShapedParagraph, Stretch};
use crate::tree::Paragraph;

// Appendix A
pub const OPENING_BRACKET: u8 = 1;
pub const CLOSING_BRACKET: u8 = 2;
pub const HYPHEN: u8 = 3;
pub const DIVIDING_PUNCTUATION: u8 = 4;
pub const MIDDLE_DOT: u8 = 5;
pub const FULL_STOP: u8 = 6;
pub const COMMA: u8 = 7;
pub const INSEPARABLE: u8 = 8;
pub const ITERATION_MARK: u8 = 9;
pub const PROLONGED_SOUND_MARK: u8 = 10;
pub const SMALL_KANA: u8 = 11;
pub const PREFIXED_ABBREVIATION: u8 = 12;
pub const POSTFIXED_ABBREVIATION: u8 = 13;
pub const IDEOGRAPHIC_SPACE: u8 = 14;
pub const HIRAGANA: u8 = 15;
pub const KATAKANA: u8 = 16;
pub const MATH_SYMBOL: u8 = 17;
pub const MATH_OPERATOR: u8 = 18;
pub const IDEOGRAPH: u8 = 19;
pub const ORNAMENTED: u8 = 21;
pub const SIMPLE_RUBY: u8 = 22;
pub const JUKUGO_RUBY: u8 = 23;
pub const GROUPED_NUMERAL: u8 = 24;
pub const WESTERN_SPACE: u8 = 26;
pub const WESTERN: u8 = 27;
pub const WARICHU_OPEN: u8 = 28;
pub const WARICHU_CLOSE: u8 = 29;
pub const TATE_CHU_YOKO: u8 = 30;

// B.2
mod spacing_note {
    pub const RUBY_AFTER_OPENING_BRACKET: u8 = 1;
    pub const MIDDLE_DOTS: u8 = 3;
    pub const MIDDLE_DOT_AFTER_STOP_OR_COMMA: u8 = 5;
    pub const RUBY_BESIDE_KATAKANA: u8 = 7;
    pub const RUBY_BESIDE_IDEOGRAPHIC_SPACE: u8 = 8;
}

// C.2
mod break_note {
    pub const SPACE_AFTER_DIVIDING_PUNCTUATION: u8 = 4;
    pub const INSEPARABLE_PAIR: u8 = 5;
    pub const ORNAMENTED_COMPLEX: u8 = 6;
    pub const SIMPLE_RUBY_COMPLEX: u8 = 7;
    pub const JUKUGO_RUBY_BASES: u8 = 8;
    pub const ABBREVIATION_AFTER_WESTERN: u8 = 11;
    pub const WESTERN_WORD: u8 = 12;
    pub const TATE_CHU_YOKO_RUN: u8 = 13;
}

// D.2
mod reduction_note {
    pub const MIDDLE_DOTS: u8 = 1;
    pub const MIDDLE_DOT_AFTER_FULL_STOP: u8 = 2;
    pub const MIDDLE_DOT_AFTER_COMMA: u8 = 3;
}

// E.2
mod expansion_note {
    pub const INSEPARABLE: u8 = 4;
    pub const ORNAMENTED_COMPLEXES: u8 = 5;
    pub const SIMPLE_RUBY_COMPLEXES: u8 = 6;
    pub const JUKUGO_RUBY_COMPLEXES: u8 = 7;
    pub const ABBREVIATION_AFTER_NUMERAL: u8 = 8;
    pub const WESTERN_AFTER_NUMERAL: u8 = 9;
    pub const ABBREVIATION_AFTER_WESTERN: u8 = 10;
    pub const TATE_CHU_YOKO_RUNS: u8 = 12;
}

// §3.8.3, Table 3
mod reduce {
    pub const WESTERN_SPACE: u8 = 1;
    pub const LINE_END: u8 = 2;
    pub const MIDDLE_DOT_AT_LINE_END: u8 = 3;
    pub const MIDDLE_DOT: u8 = 4;
    pub const BRACKET_OR_COMMA: u8 = 5;
    pub const JAPANESE_AND_WESTERN: u8 = 6;
    // Table 5
    pub const BOOKS_COMMA: u8 = 3;
}

// §3.8.4, Table 6
mod expand {
    pub const JAPANESE_AND_WESTERN: u8 = 2;
    pub const QUARTER_EM: u8 = 3;
}
const EPS: f32 = 0.01;
const HANGING_PUNCTUATION: &[char] = &['、', '。', '，', '．', '｡', '､'];
const NUMERALS: &str = "一二三四五六七八九十百千万億兆";

#[derive(Clone, Copy, PartialEq)]
enum CellKind {
    None,
    Solid,
    Space,
    Note,
    Impossible,
    Continuous,
    AllOrNothing,
    Fixed,
    Bounded,
    Unbounded,
}

#[derive(Clone, Copy)]
struct TableCell {
    kind: CellKind,
    amount: f32,
    limit: f32,
    em_of_after: bool,
    overhang: Option<f32>,
    step: u8,
    note: u8,
}

#[derive(Clone, Copy, PartialEq)]
enum Break {
    Yes,
    No,
    Note(u8),
}

include!(concat!(env!("OUT_DIR"), "/jlreq_tables.rs"));

fn listed_classes(ch: char) -> impl Iterator<Item = u8> {
    let code_point = ch as u32;
    let start = LISTED_CLASSES.partition_point(|&(listed, _)| listed < code_point);

    LISTED_CLASSES[start..]
        .iter()
        .take_while(move |&&(listed, _)| listed == code_point)
        .map(|&(_, class)| class)
}

fn math_as_ideograph(class: u8) -> u8 {
    if class == MATH_SYMBOL || class == MATH_OPERATOR {
        IDEOGRAPH
    } else {
        class
    }
}

pub fn classify(ch: char, is_western_text: bool, has_cjk_font: bool) -> u8 {
    let code_point = ch as u32;

    if code_point < 0x80 {
        return if is_western_text {
            if ch == ' ' { WESTERN_SPACE } else { WESTERN }
        } else {
            IDEOGRAPH
        };
    }

    if (0x2000..=0x33ff).contains(&code_point) {
        let class = CJK_BLOCK_CLASSES[(code_point - 0x2000) as usize];
        if has_cjk_font && class != 0 {
            return class;
        }
        if is_western_text {
            return WESTERN;
        }
        return if class != 0 { class } else { IDEOGRAPH };
    }

    if (0x3400..=0x9fff).contains(&code_point) {
        return if is_western_text { WESTERN } else { IDEOGRAPH };
    }

    if (0xff00..=0xffef).contains(&code_point) {
        let class = FULLWIDTH_CLASSES[(code_point - 0xff00) as usize];
        if class != 0 {
            return class;
        }
        return if is_western_text { WESTERN } else { IDEOGRAPH };
    }

    if is_western_text {
        return WESTERN;
    }

    let japanese_class = listed_classes(ch).find(|&class| class <= IDEOGRAPH);
    let inferred_class = || {
        INFERRED_RANGES
            .iter()
            .find(|range| range.0 <= code_point && code_point <= range.1)
            .map(|range| range.2)
    };

    math_as_ideograph(japanese_class.or_else(inferred_class).unwrap_or(IDEOGRAPH))
}

fn listed_class(ch: char) -> Option<u8> {
    listed_classes(ch).find(|&class| class <= POSTFIXED_ABBREVIATION)
}

// C.2 notes 1 to 3, C.3
pub fn remap(class: u8, ch: char, kinsoku: Kinsoku) -> u8 {
    if kinsoku == Kinsoku::VeryStrict {
        return class;
    }

    match class {
        ITERATION_MARK if ch == '々' => IDEOGRAPH,
        PROLONGED_SOUND_MARK => KATAKANA,
        SMALL_KANA
            if ('\u{3041}'..='\u{309f}').contains(&ch)
                || ('\u{1b100}'..='\u{1b152}').contains(&ch) =>
        {
            HIRAGANA
        }
        SMALL_KANA => KATAKANA,
        _ => class,
    }
}

fn is_numeral(ch: char) -> bool {
    ch.is_numeric() || NUMERALS.contains(ch)
}

pub struct Pair {
    pub before: u8,
    pub after: u8,
    pub before_char: char,
    pub after_char: char,
    pub same_complex: bool,
    pub can_break_before: bool,
}

// C.3
pub(crate) fn splits_pair(ch: char, kinsoku: Kinsoku) -> bool {
    match kinsoku {
        Kinsoku::Newspaper => classify(ch, false, true) == INSEPARABLE,
        Kinsoku::Loose => matches!(ch, '…' | '‥'),
        _ => false,
    }
}

// §3.1.10
fn inseparable_pair(before: char, after: char) -> bool {
    before == after || matches!((before, after), ('〳' | '〴', '〵'))
}

// Table 2
pub fn can_break(pair: &Pair, kinsoku: Kinsoku) -> bool {
    let (before, after) = (pair.before, pair.after);
    let allowed = match BREAKS[before as usize * 32 + after as usize] {
        // §3.1.10
        Break::Yes => !(after == POSTFIXED_ABBREVIATION && is_numeral(pair.before_char)),
        Break::No => false,
        Break::Note(note) => match note {
            // C.2 notes 4 and 8
            break_note::SPACE_AFTER_DIVIDING_PUNCTUATION | break_note::JUKUGO_RUBY_BASES => true,
            // C.2 note 5
            break_note::INSEPARABLE_PAIR => !inseparable_pair(pair.before_char, pair.after_char),
            // C.2 notes 6, 7 and 13
            break_note::ORNAMENTED_COMPLEX
            | break_note::SIMPLE_RUBY_COMPLEX
            | break_note::TATE_CHU_YOKO_RUN => !pair.same_complex,
            // C.2 note 11
            break_note::ABBREVIATION_AFTER_WESTERN => !pair.before_char.is_ascii_digit(),
            // C.2 note 12
            break_note::WESTERN_WORD => pair.can_break_before,
            _ => false,
        },
    };

    if allowed
        || matches!(kinsoku, Kinsoku::Strict | Kinsoku::VeryStrict)
        || before == OPENING_BRACKET
        || matches!(after, CLOSING_BRACKET | FULL_STOP | COMMA)
    {
        return allowed;
    }

    // C.3
    if before == INSEPARABLE && after == INSEPARABLE {
        return pair.before_char == pair.after_char && splits_pair(pair.before_char, kinsoku);
    }

    let relaxed = |class, ch| {
        class == HYPHEN
            || matches!(ch, '・' | '%' | '％')
            || (kinsoku == Kinsoku::Newspaper
                && matches!(
                    class,
                    DIVIDING_PUNCTUATION
                        | MIDDLE_DOT
                        | ITERATION_MARK
                        | PROLONGED_SOUND_MARK
                        | SMALL_KANA
                        | PREFIXED_ABBREVIATION
                        | POSTFIXED_ABBREVIATION
                ))
    };
    relaxed(before, pair.before_char) || relaxed(after, pair.after_char)
}

#[derive(Clone, Copy, Default, Debug)]
struct Adjustment {
    amount: f32,
    step: u8,
}

#[derive(Clone, Copy, Default, Debug)]
struct Glue {
    natural: f32,
    reduction: [Adjustment; 2],
    expansion: Adjustment,
    expandable: bool,
    breakable: bool,
    after_pair: bool,
    after_dividing_punctuation: bool,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub class: u8,
    pub first_char: char,
    pub last_char: char,
    pub char_count: u32,
    pub size: f32,
    pub annotation_size: f32,
    pub advance: f32,
    pub is_hard_break: bool,
    pub can_break_before: bool,
    pub has_emphasis: bool,
    pub complex_id: u32,
    pub reading_length: f32,
    pub bases: Range<u32>,
    pub readings: Range<u32>,
    pub has_western_base: bool,
    pub has_western_reading: bool,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub kinsoku: Kinsoku,
    pub is_books_reduction: bool,
    pub line_end: LineEnd,
    pub hanging: bool,
    pub bracket: Bracket,
    pub overhang: Overhang,
    pub mono_ruby: MonoRuby,
    pub ruby_distribution: RubyDistribution,
    pub ruby_edge: RubyEdge,
    pub jukugo: Jukugo,
    pub justifies: bool,
    pub justifies_last: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ComposedLine {
    pub units: Range<usize>,
    pub is_last: bool,
    pub pens: Vec<f32>,
    pub advances: Vec<f32>,
    pub shifts: Vec<(Range<u32>, f32)>,
    pub sublines: Box<[(Range<u32>, f32)]>,
    pub width: f32,
    pub length: f32,
    pub indent: f32,
    pub follows_break: bool,
    pub hangs: bool,
    pub overflows: bool,
    pub audit: LineAudit,
}

impl ComposedLine {
    pub fn misses_length(&self) -> bool {
        (self.width - (self.length - self.indent)).abs() > EPS
    }
}

#[cfg(feature = "tools")]
#[derive(Clone, Copy, Default, Debug)]
pub struct LineAudit {
    pub prohibited_start: bool,
    pub prohibited_end: bool,
    pub broken_sequence: bool,
    pub justified: bool,
    pub has_no_gap: bool,
}

#[cfg(feature = "tools")]
impl LineAudit {
    fn new(justified: bool, has_no_gap: bool) -> LineAudit {
        LineAudit {
            justified,
            has_no_gap,
            ..LineAudit::default()
        }
    }
}

#[cfg(not(feature = "tools"))]
#[derive(Clone, Copy, Default, Debug)]
pub struct LineAudit {}

#[cfg(not(feature = "tools"))]
impl LineAudit {
    fn new(_: bool, _: bool) -> LineAudit {
        LineAudit {}
    }
}

fn group_sizes(
    text: &str,
    paragraph: &ShapedParagraph,
    groups: &[u32],
) -> FxHashMap<u32, (u32, bool)> {
    let mut sizes: FxHashMap<u32, (u32, bool)> = FxHashMap::default();

    let mut previous = None;
    for (ruby, &group) in paragraph.rubies.iter().zip(groups) {
        let unit = &paragraph.units[ruby.unit as usize];
        let entry = sizes.entry(group).or_insert((0, true));
        entry.0 += 1;
        let (over, under) = unit.reading_extent;
        let is_under = under > 0.0;
        let same_side = previous.is_none_or(|(last, side)| last != group || side == is_under);
        entry.1 &= same_side && !(is_under && over > 0.0);
        previous = Some((group, is_under));
        entry.1 &= text[unit.text.start as usize..unit.text.end as usize]
            .chars()
            .all(|ch| classify(ch, false, true) == IDEOGRAPH);
    }

    sizes
}

// §3.3.1
fn join_adjacent_single_kanji(
    text: &str,
    paragraph: &ShapedParagraph,
    sizes: &FxHashMap<u32, (u32, bool)>,
) -> Vec<u32> {
    let mut run = None;

    paragraph
        .rubies
        .iter()
        .map(|ruby| {
            let unit = &paragraph.units[ruby.unit as usize];
            let base = &text[unit.text.start as usize..unit.text.end as usize];
            let single_kanji = sizes[&ruby.group] == (1, true) && base.chars().count() == 1;
            let under = unit.reading_extent.1 > 0.0;
            let group = match run {
                Some((group, end, side))
                    if single_kanji && end == unit.text.start && side == under =>
                {
                    group
                }
                _ => ruby.group,
            };
            run = single_kanji.then_some((group, unit.text.end, under));
            group
        })
        .collect()
}

#[derive(Default)]
pub struct Scratch {
    pub items: Vec<Item>,
    glue: Vec<Glue>,
    floors: Vec<f32>,
    gaps: Vec<f32>,
}

pub fn items_into(
    text: &str,
    source: &Paragraph,
    paragraph: &ShapedParagraph,
    is_cjk_face: &dyn Fn(FaceId) -> bool,
    kinsoku: Kinsoku,
    adjacent_ruby: AdjacentRuby,
    out: &mut Vec<Item>,
) {
    out.clear();
    let (groups, sizes) = if paragraph.rubies.is_empty() {
        (Vec::new(), FxHashMap::default())
    } else {
        let mut groups: Vec<u32> = paragraph.rubies.iter().map(|ruby| ruby.group).collect();
        let mut sizes = group_sizes(text, paragraph, &groups);

        if adjacent_ruby == AdjacentRuby::Jukugo {
            groups = join_adjacent_single_kanji(text, paragraph, &sizes);
            sizes = group_sizes(text, paragraph, &groups);
        }

        (groups, sizes)
    };

    let mut rubies = paragraph.rubies.iter().zip(&groups).peekable();

    out.extend(paragraph.units.iter().enumerate().map(|(k, unit)| {
        let slice = &text[unit.text.start as usize..unit.text.end as usize];
        let mut chars = slice.chars();
        let first = chars.next().unwrap_or(' ');
        let (last, char_count) = match chars.next() {
            None => (first, !slice.is_empty() as u32),
            Some(second) => {
                let mut last = second;
                let mut count = 2u32;
                for ch in chars {
                    last = ch;
                    count += 1;
                }
                (last, count)
            }
        };
        let span = &source.spans[unit.span as usize];
        let ruby = rubies.next_if(|(ruby, _)| ruby.unit as usize == k);

        let mut item = Item {
            class: IDEOGRAPH,
            first_char: first,
            last_char: last,
            char_count,
            size: unit.size,
            annotation_size: unit.annotation_size,
            advance: unit.advance,
            is_hard_break: unit.is_hard_break,
            can_break_before: unit.can_break_before,
            has_emphasis: !unit.annotation_glyphs.is_empty() && ruby.is_none(),
            complex_id: 0,
            reading_length: 0.0,
            bases: 0..0,
            readings: 0..0,
            has_western_base: false,
            has_western_reading: false,
        };
        if let Some((ruby, &group)) = ruby {
            let (count, ideographic) = sizes[&group];
            let is_jukugo = count > 1 && ideographic;

            item.class = if is_jukugo { JUKUGO_RUBY } else { SIMPLE_RUBY };
            item.complex_id = if is_jukugo {
                group + 1
            } else {
                unit.text.start + 1
            };
            item.reading_length = ruby.reading_length;
            item.bases = ruby.bases.clone();
            item.readings = ruby.readings.clone();
            (item.has_western_base, item.has_western_reading) =
                (ruby.has_western_base, ruby.has_western_reading);
        } else if unit.stretch == Stretch::Skip {
            item.class = TATE_CHU_YOKO;
        } else if unit.atom != 0 {
            item.class = IDEOGRAPH;
        } else if span.shift != 0.0 {
            item.class = ORNAMENTED;
            item.complex_id = 0x8000_0000 | unit.span;
        } else {
            let is_western_text = unit.stretch == Stretch::Other;
            item.class = remap(
                classify(
                    first,
                    is_western_text,
                    is_western_text && is_cjk_face(unit.face),
                ),
                first,
                kinsoku,
            );
        }

        item
    }));
    group_numerals(out);
}

// §3.2.6, A.24
fn group_numerals(items: &mut [Item]) {
    let digit = |item: &Item| {
        is_western(item)
            && item.first_char.is_ascii_digit()
            && item.char_count == 1
            && item.advance < item.size - EPS
    };
    let mut i = 0;
    while i < items.len() {
        if !digit(&items[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < items.len() && digit(&items[i]) {
            i += 1;
        }
        let first = i;
        while first - start <= 3
            && i + 3 < items.len()
            && !items[i].is_hard_break
            && matches!(
                items[i].first_char,
                ' ' | ',' | '\u{2009}' | '\u{00a0}' | '\u{202f}'
            )
            && matches!(items[i].class, WESTERN_SPACE | WESTERN | IDEOGRAPH)
            && items[i + 1..i + 4].iter().all(digit)
            && !items.get(i + 4).is_some_and(digit)
        {
            i += 4;
        }
        if i == first && (items[start].advance - items[start].size / 2.0).abs() > EPS {
            continue;
        }
        if i + 1 < items.len()
            && is_western(&items[i])
            && items[i].first_char == '.'
            && digit(&items[i + 1])
        {
            i += 1;
            while i < items.len() && digit(&items[i]) {
                i += 1;
            }
        }
        for item in &mut items[start..i] {
            if item.first_char.is_whitespace() {
                item.advance = item.size / 4.0;
            }
            item.class = GROUPED_NUMERAL;
        }
    }
}

fn is_ruby(item: &Item) -> bool {
    item.class == SIMPLE_RUBY || item.class == JUKUGO_RUBY
}

fn is_western(item: &Item) -> bool {
    matches!(item.class, GROUPED_NUMERAL | WESTERN | WESTERN_SPACE)
        || item.class == IDEOGRAPH && (item.first_char as u32) < 0x100
}

// Appendix A
#[inline(always)]
fn classes_beside(item: &Item, ch: char, neighbor: &Item, kinsoku: Kinsoku) -> (u8, u8) {
    if !matches!(
        item.class,
        TATE_CHU_YOKO | SIMPLE_RUBY | JUKUGO_RUBY | WESTERN | WESTERN_SPACE
    ) && (item.class != IDEOGRAPH || (item.first_char as u32) >= 0x100)
    {
        return (item.class, item.class);
    }

    classes_beside_special(item, ch, neighbor, kinsoku)
}

fn classes_beside_special(item: &Item, ch: char, neighbor: &Item, kinsoku: Kinsoku) -> (u8, u8) {
    let appendix_a = match item.class {
        TATE_CHU_YOKO => listed_class(item.first_char)
            .filter(|&class| listed_class(item.last_char) == Some(class)),
        SIMPLE_RUBY | JUKUGO_RUBY => listed_class(ch)
            .map(|class| remap(class, ch, kinsoku))
            .filter(|&class| class <= POSTFIXED_ABBREVIATION),
        _ if is_western(item)
            && (is_western(item) != is_western(neighbor) || item.class == IDEOGRAPH) =>
        {
            listed_class(ch)
        }
        _ => None,
    };
    let spacing = if is_western(item) && appendix_a == Some(DIVIDING_PUNCTUATION) {
        DIVIDING_PUNCTUATION
    } else {
        item.class
    };

    (appendix_a.unwrap_or(item.class), spacing)
}

fn glue_between(before: &Item, after: &Item, options: &Options) -> Glue {
    if matches!(before.class, HIRAGANA | KATAKANA | IDEOGRAPH)
        && matches!(after.class, HIRAGANA | KATAKANA | IDEOGRAPH)
        && (before.class != IDEOGRAPH || (before.first_char as u32) >= 0x100)
        && (after.class != IDEOGRAPH || (after.first_char as u32) >= 0x100)
    {
        return Glue {
            expansion: Adjustment {
                amount: 0.25 * before.size.min(after.size),
                step: expand::QUARTER_EM,
            },
            expandable: true,
            breakable: true,
            ..Glue::default()
        };
    }

    // §3.7.1
    if after.class == ORNAMENTED && before.class != WESTERN_SPACE {
        return Glue::default();
    }

    let (before_break, before_class) =
        classes_beside(before, before.last_char, after, options.kinsoku);
    let (after_break, after_class) =
        classes_beside(after, after.first_char, before, options.kinsoku);
    let (before_class, after_class) = (before_class as usize, after_class as usize);
    let same_complex = before.complex_id != 0 && before.complex_id == after.complex_id;
    let inseparable = before_class == INSEPARABLE as usize
        && after_class == INSEPARABLE as usize
        && inseparable_pair(before.last_char, after.first_char);
    let cell_index = before_class * 32 + after_class;
    let cell = SPACING[cell_index];
    let quarter = |item: &Item| item.size / 4.0;
    let half = |item: &Item| item.size / 2.0;
    let mut glue = Glue::default();

    // Table 1
    glue.natural = match (cell.kind, cell.note) {
        (CellKind::Space, _) => {
            cell.amount
                * if cell.em_of_after {
                    after.size
                } else {
                    before.size
                }
        }
        // B.2 note 3
        (CellKind::Note, spacing_note::MIDDLE_DOTS) => quarter(before) + quarter(after),
        // B.2 note 5
        (CellKind::Note, spacing_note::MIDDLE_DOT_AFTER_STOP_OR_COMMA) => {
            half(before) + quarter(after)
        }
        _ => 0.0,
    };

    glue.reduction = reductions(before, after, glue.natural, cell_index, options);

    let expansion_cell = EXPANSION[cell_index];
    glue.expansion = expansion(
        before,
        after,
        after_class,
        &expansion_cell,
        glue.natural,
        (same_complex, inseparable),
        options,
    );
    glue.expandable =
        expansion_cell.kind == CellKind::Unbounded || glue.expansion.step == expand::QUARTER_EM;

    let pair = Pair {
        before: before_break,
        after: after_break,
        before_char: before.last_char,
        after_char: after.first_char,
        same_complex,
        can_break_before: after.can_break_before,
    };

    glue.breakable = can_break(&pair, options.kinsoku);
    glue.after_pair = inseparable && before.last_char == after.first_char;
    glue.after_dividing_punctuation = pair.before == DIVIDING_PUNCTUATION;

    glue
}

// Tables 3 and 5
fn reductions(
    before: &Item,
    after: &Item,
    natural: f32,
    cell_index: usize,
    options: &Options,
) -> [Adjustment; 2] {
    let reduction_cell = REDUCTION[options.is_books_reduction as usize][cell_index];
    let quarter = |item: &Item| item.size / 4.0;
    let half = |item: &Item| item.size / 2.0;
    let first = match (
        reduction_cell.kind,
        reduction_cell.note,
        options.is_books_reduction,
    ) {
        (CellKind::Continuous, _, _) => Adjustment {
            amount: natural * (1.0 - reduction_cell.limit / reduction_cell.amount),
            step: reduction_cell.step,
        },
        // D.2 note 1
        (CellKind::Note, reduction_note::MIDDLE_DOTS, false) => Adjustment {
            amount: natural,
            step: reduce::MIDDLE_DOT,
        },
        // D.2 notes 2 and 3
        (
            CellKind::Note,
            reduction_note::MIDDLE_DOT_AFTER_FULL_STOP | reduction_note::MIDDLE_DOT_AFTER_COMMA,
            false,
        ) => Adjustment {
            amount: quarter(after),
            step: reduce::MIDDLE_DOT,
        },
        _ => Adjustment::default(),
    };
    // D.2 note 3
    let second = match (
        reduction_cell.kind == CellKind::Note
            && reduction_cell.note == reduction_note::MIDDLE_DOT_AFTER_COMMA,
        options.is_books_reduction,
    ) {
        (true, true) => Adjustment {
            amount: half(before) / 2.0,
            step: reduce::BOOKS_COMMA,
        },
        (true, false) => Adjustment {
            amount: half(before),
            step: reduce::BRACKET_OR_COMMA,
        },
        (false, _) => Adjustment::default(),
    };

    [first, second]
}

// Table 6
fn expansion(
    before: &Item,
    after: &Item,
    after_class: usize,
    expansion_cell: &TableCell,
    natural: f32,
    (same_complex, inseparable): (bool, bool),
    options: &Options,
) -> Adjustment {
    let em = before.size.min(after.size);
    let books_space = options.is_books_reduction && expansion_cell.amount > 0.0;
    let numeral_abbreviation =
        after_class == POSTFIXED_ABBREVIATION as usize && is_numeral(before.last_char);
    let bounded = Adjustment {
        amount: if expansion_cell.amount > 0.0 {
            natural * (expansion_cell.limit / expansion_cell.amount - 1.0)
        } else {
            expansion_cell.limit * em
        },
        step: expansion_cell.step,
    };
    let quarter_em = Adjustment {
        amount: 0.25 * em,
        step: expand::QUARTER_EM,
    };

    match (expansion_cell.kind, expansion_cell.note) {
        (CellKind::Bounded, _) if !books_space && !numeral_abbreviation => bounded,
        // E.2 notes 4 to 7 and 12
        (
            CellKind::Note,
            expansion_note::INSEPARABLE
            | expansion_note::ORNAMENTED_COMPLEXES
            | expansion_note::SIMPLE_RUBY_COMPLEXES
            | expansion_note::JUKUGO_RUBY_COMPLEXES
            | expansion_note::TATE_CHU_YOKO_RUNS,
        ) if !same_complex && !inseparable => quarter_em,
        // C.2 note 9, E.2 note 8
        (
            CellKind::Note,
            expansion_note::ABBREVIATION_AFTER_NUMERAL | expansion_note::WESTERN_AFTER_NUMERAL,
        ) if matches!(after.first_char, '%' | '％')
            && matches!(options.kinsoku, Kinsoku::Loose | Kinsoku::Newspaper) =>
        {
            quarter_em
        }
        // E.2 note 10
        (CellKind::Note, expansion_note::ABBREVIATION_AFTER_WESTERN)
            if !before.last_char.is_ascii_digit() =>
        {
            quarter_em
        }
        _ => Adjustment::default(),
    }
}

// §3.1.5
fn line_head_spacing(item: &Item, follows_break: bool, options: &Options) -> f32 {
    if item.class != OPENING_BRACKET {
        return 0.0;
    }

    match options.bracket {
        Bracket::FullWidth => item.size / 2.0,
        Bracket::Novel if follows_break => item.size / 2.0,
        _ => 0.0,
    }
}

// §3.1.9
fn line_end_spacing(item: &Item, options: &Options) -> Adjustment {
    match (options.line_end, item.class) {
        // D.1, Table 4
        (LineEnd::Jis4051, FULL_STOP) => Adjustment {
            amount: item.size / 2.0,
            step: 0,
        },
        (LineEnd::Jis4051, _) | (LineEnd::Solid, CLOSING_BRACKET | FULL_STOP | COMMA) => {
            Adjustment::default()
        }
        // §3.8.3 b
        (_, CLOSING_BRACKET | FULL_STOP | COMMA) => Adjustment {
            amount: item.size / 2.0,
            step: reduce::LINE_END,
        },
        // §3.8.3 c
        (_, MIDDLE_DOT) => Adjustment {
            amount: item.size / 4.0,
            step: if options.is_books_reduction {
                0
            } else {
                reduce::MIDDLE_DOT_AT_LINE_END
            },
        },
        _ => Adjustment::default(),
    }
}

// §3.3.8
fn overhang_limit(
    neighbor: &Item,
    ruby: &Item,
    gap: f32,
    cell: &TableCell,
    options: &Options,
) -> f32 {
    if neighbor.has_emphasis || neighbor.is_hard_break || neighbor.complex_id != 0 {
        return 0.0;
    }

    if options.overhang == Overhang::HalfRuby
        && neighbor.first_char != crate::tree::OBJECT_REPLACEMENT
        && matches!(
            neighbor.class,
            IDEOGRAPH | HIRAGANA | KATAKANA | PROLONGED_SOUND_MARK | SMALL_KANA
        )
    {
        return (ruby.annotation_size / 2.0).min(neighbor.advance + gap);
    }

    let limit = match (cell.kind, cell.note) {
        // B.2 note 1
        (CellKind::Note, spacing_note::RUBY_AFTER_OPENING_BRACKET) => 0.5,
        // B.2 notes 7 and 8
        (
            CellKind::Note,
            spacing_note::RUBY_BESIDE_KATAKANA | spacing_note::RUBY_BESIDE_IDEOGRAPHIC_SPACE,
        ) => 1.0,
        _ => cell.overhang.unwrap_or(0.0),
    } * ruby.annotation_size;

    match (cell.kind, cell.note, options.overhang) {
        (CellKind::Space, _, Overhang::Jlreq | Overhang::HalfRuby)
            if neighbor.class == MIDDLE_DOT =>
        {
            ruby.annotation_size.min(gap + ruby.annotation_size / 2.0)
        }
        (CellKind::Space, _, _) => limit.min(gap),
        (CellKind::Note, spacing_note::RUBY_BESIDE_IDEOGRAPHIC_SPACE, _) => {
            limit.min(neighbor.advance + gap)
        }
        (_, _, Overhang::Spaces) => 0.0,
        _ => limit.min(neighbor.advance + gap),
    }
}

struct PlacedItem {
    width: f32,
    shifts: Vec<(Range<u32>, f32)>,
}

struct RubyPlacement {
    items: Vec<PlacedItem>,
    overhang_before: f32,
    overhang_after: f32,
}

// §3.3.5 to §3.3.8
fn place_ruby(
    paragraph: &ShapedParagraph,
    items: &[Item],
    complex: Range<usize>,
    line: &Range<usize>,
    glue: &[Glue],
    options: &Options,
    after_overhang: bool,
) -> RubyPlacement {
    let at_start = complex.start == line.start;
    let at_end = complex.end == line.end && (complex.end < items.len() || options.justifies_last);
    let allowance = overhang_allowances(
        items,
        &complex,
        glue,
        options,
        (at_start || after_overhang, at_end),
    );
    let edges = match options.ruby_edge {
        RubyEdge::Base => (at_start, at_end),
        RubyEdge::Reading => (false, false),
    };
    let group = &items[complex];
    let grouped =
        options.jukugo == Jukugo::Group && group.iter().any(|item| item.readings.len() >= 3);
    if group.len() > 1 && !grouped {
        return place_jukugo(&paragraph.parts, group, edges, allowance, options.mono_ruby);
    }
    let mut placement = place_group(&paragraph.parts, group, edges, allowance, options);
    if let [item] = group
        && !paragraph.opposite_readings.is_empty()
    {
        place_opposite_reading(paragraph, item, options, &mut placement);
    }
    placement
}

// §3.3.4
fn place_opposite_reading(
    paragraph: &ShapedParagraph,
    item: &Item,
    options: &Options,
    placement: &mut RubyPlacement,
) {
    let readings = &paragraph.opposite_readings;
    let Ok(index) = readings.binary_search_by_key(&item.bases.start, |r| r.bases) else {
        return;
    };
    let reading = &readings[index];
    let other = Item {
        readings: reading.parts.clone(),
        annotation_size: reading.size,
        has_western_reading: reading.western,
        reading_length: reading.length,
        ..item.clone()
    };
    let placed = &mut placement.items[0];
    let space = placed.width - reading.length;
    let (start, interval) = if space >= 0.0 {
        reading_spacing(
            std::slice::from_ref(&other),
            item.bases.len(),
            space,
            options,
        )
    } else {
        let before = (-space / 2.0)
            .min(placement.overhang_before)
            .max(-space - placement.overhang_after);
        (-before, 0.0)
    };
    placed
        .shifts
        .extend(reading_shifts(&paragraph.parts, &other, start, interval));
}

fn overhang_allowances(
    items: &[Item],
    complex: &Range<usize>,
    glue: &[Glue],
    options: &Options,
    (closed_before, closed_after): (bool, bool),
) -> (f32, f32) {
    let spacing = &SPACING;
    let class = items[complex.start].class as usize;
    let before = if closed_before {
        0.0
    } else {
        let k = complex.start - 1;
        overhang_limit(
            &items[k],
            &items[complex.start],
            glue[complex.start].natural,
            &spacing[items[k].class as usize * 32 + class],
            options,
        )
    };
    let after = if closed_after || complex.end == items.len() {
        0.0
    } else {
        let k = complex.end;
        overhang_limit(
            &items[k],
            &items[complex.end - 1],
            glue[k].natural,
            &spacing[class * 32 + items[k].class as usize],
            options,
        )
    };

    (before, after)
}

fn reading_shifts(
    parts: &[Range<u32>],
    item: &Item,
    start: f32,
    interval: f32,
) -> Vec<(Range<u32>, f32)> {
    item.readings
        .clone()
        .enumerate()
        .map(|(j, part)| (parts[part as usize].clone(), start + interval * j as f32))
        .collect()
}

// §3.3.5
fn shoulder_aligned(item: &Item, alignment: MonoRuby) -> bool {
    alignment != MonoRuby::Nakatsuki
        && item.bases.len() == 1
        && item.readings.len() == 1
        && !item.has_western_reading
}

// §3.3.5, §3.3.8
fn mono_gaps(
    item: &Item,
    excess: f32,
    (at_start, at_end): (bool, bool),
    (before, after): (f32, f32),
    alignment: MonoRuby,
) -> (f32, f32) {
    if at_start {
        return (0.0, excess);
    }
    if at_end {
        return (excess, 0.0);
    }
    if alignment == MonoRuby::KatatsukiPreferAfter
        && item.bases.len() == 1
        && item.readings.len() >= 3
        && !item.has_western_reading
    {
        let following = excess.min(after);
        let preceding = (excess - following).min(before);
        let half = (excess - following - preceding) / 2.0;
        return (preceding + half, following + half);
    }
    (excess / 2.0, excess / 2.0)
}

// §3.3.6
fn reading_spacing(items: &[Item], bases: usize, space: f32, options: &Options) -> (f32, f32) {
    if items.len() == 1 && shoulder_aligned(&items[0], options.mono_ruby) {
        return (0.0, 0.0);
    }
    let count: usize = items.iter().map(|item| item.readings.len()).sum();
    if bases == 1 || count < 2 || items.iter().any(|item| item.has_western_reading) {
        return (space / 2.0, 0.0);
    }
    let edge = match options.ruby_distribution {
        RubyDistribution::SpaceAround => (space / (2 * count) as f32).min(items[0].annotation_size),
        RubyDistribution::SpaceBetween => 0.0,
    };
    (edge, (space - 2.0 * edge) / (count - 1) as f32)
}

// §3.3.6, §3.3.8
fn base_spacing(
    items: &[Item],
    count: usize,
    spare: f32,
    leading: f32,
    (at_start, at_end): (bool, bool),
    distribution: RubyDistribution,
) -> (f32, f32) {
    if count == 1 || items.iter().any(|item| item.has_western_base) {
        return (leading, 0.0);
    }
    if distribution == RubyDistribution::SpaceBetween {
        return (0.0, spare / (count - 1) as f32);
    }
    let interval = spare / count as f32;
    let lead = if at_start {
        0.0
    } else if at_end {
        interval
    } else {
        interval / 2.0
    };
    (lead, interval)
}

// §3.3.5 to §3.3.8
fn place_group(
    parts: &[Range<u32>],
    items: &[Item],
    edges: (bool, bool),
    allowance: (f32, f32),
    options: &Options,
) -> RubyPlacement {
    let base: f32 = items.iter().map(|item| item.advance).sum();
    let length: f32 = items.iter().map(|item| item.reading_length).sum();
    let bases = items
        .iter()
        .map(|item| item.bases.len())
        .sum::<usize>()
        .max(1);
    let excess = length - base;
    let mut placed = Vec::with_capacity(items.len());

    if excess <= 0.0 {
        let (mut start, interval) = reading_spacing(items, bases, -excess, options);
        for item in items {
            placed.push(PlacedItem {
                width: item.advance,
                shifts: reading_shifts(parts, item, start, interval),
            });
            start += item.reading_length + item.readings.len() as f32 * interval - item.advance;
        }
        return RubyPlacement {
            items: placed,
            overhang_before: 0.0,
            overhang_after: 0.0,
        };
    }

    let alignment = if items.len() == 1 {
        options.mono_ruby
    } else {
        MonoRuby::Nakatsuki
    };
    let (before, after) = mono_gaps(&items[0], excess, edges, allowance, alignment);
    let overhang_before = before.min(allowance.0);
    let overhang_after = after.min(allowance.1);
    let spare = excess - overhang_before - overhang_after;
    let (mut base_start, interval) = base_spacing(
        items,
        bases,
        spare,
        before - overhang_before,
        edges,
        options.ruby_distribution,
    );
    let mut reading_start = -overhang_before;
    for item in items {
        let mut shifts: Vec<_> = item
            .bases
            .clone()
            .enumerate()
            .map(|(i, part)| {
                (
                    parts[part as usize].clone(),
                    base_start + i as f32 * interval,
                )
            })
            .collect();
        shifts.extend(reading_shifts(parts, item, reading_start, 0.0));
        let extra = spare * item.bases.len().max(1) as f32 / bases as f32;
        let width = item.advance + extra;
        placed.push(PlacedItem { width, shifts });
        base_start += interval * item.bases.len() as f32 - extra;
        reading_start += item.reading_length - width;
    }
    RubyPlacement {
        items: placed,
        overhang_before,
        overhang_after,
    }
}

struct RubyCell {
    position: f32,
    width: f32,
    base: f32,
    earliest: f32,
    latest: f32,
    expanded: bool,
}

fn arrange_cells(
    cells: &mut Vec<RubyCell>,
    items: &[Item],
    (at_start, at_end): (bool, bool),
    (allowance_before, allowance_after): (f32, f32),
    spare: f32,
    wide_length: f32,
) -> bool {
    cells.clear();
    let n = items.len();
    let mut x = 0.0;
    let mut earliest = -allowance_before;

    for (i, item) in items.iter().enumerate() {
        let extra = if spare > 0.0 && item.reading_length > item.advance {
            spare * item.reading_length / wide_length
        } else {
            0.0
        };
        let lead = if i == 0 && at_start {
            0.0
        } else if i == n - 1 && at_end {
            extra
        } else {
            extra / 2.0
        };

        let base = x + lead;
        let width = item.advance + extra;
        cells.push(RubyCell {
            position: x,
            width,
            base,
            earliest,
            latest: 0.0,
            expanded: extra > 0.0,
        });
        if i + 1 < n {
            earliest = (base + item.advance - items[i + 1].annotation_size)
                .max(earliest + item.reading_length);
        }
        x += width;
    }

    let mut latest = x + allowance_after;
    let mut fits = true;
    for i in (0..n).rev() {
        cells[i].latest = latest;
        fits &= cells[i].earliest + items[i].reading_length <= latest + 1e-4;
        if i > 0 {
            latest = (cells[i].base + items[i - 1].annotation_size)
                .min(latest - items[i].reading_length);
        }
    }
    fits
}

fn place_jukugo(
    parts: &[Range<u32>],
    items: &[Item],
    edges: (bool, bool),
    allowance: (f32, f32),
    alignment: MonoRuby,
) -> RubyPlacement {
    // §3.3.7
    let per_character = items
        .iter()
        .all(|item| item.readings.len() <= 2 && item.reading_length <= item.advance);

    if per_character {
        let placed = items
            .iter()
            .map(|item| {
                let start = if shoulder_aligned(item, alignment) {
                    0.0
                } else {
                    (item.advance - item.reading_length) / 2.0
                };
                PlacedItem {
                    width: item.advance,
                    shifts: reading_shifts(parts, item, start, 0.0),
                }
            })
            .collect();
        return RubyPlacement {
            items: placed,
            overhang_before: 0.0,
            overhang_after: 0.0,
        };
    }

    // F.2
    let mut cells = Vec::with_capacity(items.len());
    let mut fits = |room| arrange_cells(&mut cells, items, edges, room, 0.0, 0.0);
    let enough = fits((0.0, 0.0))
        || (allowance.1 > 0.0 && fits((0.0, allowance.1)))
        || (allowance.0 > 0.0 && fits(allowance));

    // F.3
    if !enough {
        let wide_length = items
            .iter()
            .filter(|item| item.reading_length > item.advance)
            .map(|item| item.reading_length)
            .sum();
        let mut fits =
            |spare| arrange_cells(&mut cells, items, edges, allowance, spare, wide_length);
        let (mut low, mut high) = (
            0.0,
            items.iter().map(|item| item.reading_length).sum::<f32>(),
        );
        for _ in 0..30 {
            let mid = (low + high) / 2.0;
            if mid == low || mid == high {
                break;
            }
            if fits(mid) { high = mid } else { low = mid }
        }
        fits(high);
    }

    let mut placed = Vec::with_capacity(items.len());
    let mut total_width = 0.0;
    let mut end = f32::MIN;
    let mut first = 0.0;

    for (i, (item, cell)) in items.iter().zip(cells).enumerate() {
        let RubyCell {
            base,
            position,
            width,
            ..
        } = cell;
        total_width = position + width;
        let preferred = if item.reading_length > item.advance && !cell.expanded {
            base
        } else {
            base + (item.advance - item.reading_length) / 2.0
        };
        let start = preferred
            .min(cell.latest - item.reading_length)
            .max(cell.earliest)
            .max(end);
        end = start + item.reading_length;

        if i == 0 {
            first = start;
        }

        let mut shifts: Vec<(Range<u32>, f32)> = item
            .bases
            .clone()
            .map(|part| (parts[part as usize].clone(), base - position))
            .collect();
        shifts.extend(reading_shifts(parts, item, start - position, 0.0));
        placed.push(PlacedItem { width, shifts });
    }

    RubyPlacement {
        items: placed,
        overhang_before: (-first).max(0.0),
        overhang_after: (end - total_width).max(0.0),
    }
}

fn complex(items: &[Item], k: usize, line: &Range<usize>) -> Range<usize> {
    let item = &items[k];

    if item.class != JUKUGO_RUBY {
        return k..k + 1;
    }

    let mut start = k;
    while start > line.start && items[start - 1].complex_id == item.complex_id {
        start -= 1;
    }

    let mut end = k + 1;
    while end < line.end && items[end].complex_id == item.complex_id {
        end += 1;
    }

    start..end
}

type PlacementKey = (usize, usize, bool, bool, bool);

type LineEnds = (
    Option<(usize, f32)>,
    Option<usize>,
    Option<usize>,
    Option<usize>,
);

pub(super) fn compose(
    paragraph: &ShapedParagraph,
    source: &Paragraph,
    options: &Options,
    length: f32,
    indent: f32,
    vertical: bool,
    scratch: &mut Scratch,
) -> Vec<ComposedLine> {
    let mut items = std::mem::take(&mut scratch.items);
    let notes = warichu::prepare(paragraph, source, &mut items, options, length, indent);
    let composer = ParagraphComposer::with_scratch(paragraph, &items, options, scratch);
    let mut lines = composer.compose_with(length, indent, scratch);
    composer.audit(&mut lines);
    composer.return_scratch(scratch);
    scratch.items = items;
    if !notes.is_empty() {
        warichu::restore(paragraph, &mut lines, notes, vertical);
    }
    lines
}

pub struct ParagraphComposer<'a> {
    paragraph: &'a ShapedParagraph,
    items: &'a [Item],
    options: &'a Options,
    glue: Vec<Glue>,
    has_ruby: bool,
    placements: RefCell<FxHashMap<PlacementKey, Rc<RubyPlacement>>>,
}

impl<'a> ParagraphComposer<'a> {
    #[cfg(test)]
    pub fn new(
        paragraph: &'a ShapedParagraph,
        items: &'a [Item],
        options: &'a Options,
    ) -> ParagraphComposer<'a> {
        ParagraphComposer::with_glue(paragraph, items, options, Vec::new())
    }

    pub fn with_scratch(
        paragraph: &'a ShapedParagraph,
        items: &'a [Item],
        options: &'a Options,
        scratch: &mut Scratch,
    ) -> ParagraphComposer<'a> {
        ParagraphComposer::with_glue(paragraph, items, options, std::mem::take(&mut scratch.glue))
    }

    pub fn return_scratch(self, scratch: &mut Scratch) {
        scratch.glue = self.glue;
    }

    fn with_glue(
        paragraph: &'a ShapedParagraph,
        items: &'a [Item],
        options: &'a Options,
        mut glue: Vec<Glue>,
    ) -> ParagraphComposer<'a> {
        glue.clear();
        glue.reserve(items.len());
        let mut has_ruby = false;
        if let Some(first) = items.first() {
            glue.push(Glue::default());
            has_ruby = is_ruby(first);
        }
        let mut run = 0;

        for k in 1..items.len() {
            let before = &items[k - 1];
            let after = &items[k];
            has_ruby |= is_ruby(after);

            let mut entry = if !before.is_hard_break && !after.is_hard_break {
                glue_between(before, after, options)
            } else {
                Glue::default()
            };

            run = if entry.after_pair {
                run + before.char_count
            } else {
                0
            };
            entry.after_pair &= run % 2 == 0;
            glue.push(entry);
        }

        ParagraphComposer {
            paragraph,
            items,
            options,
            glue,
            has_ruby,
            placements: RefCell::default(),
        }
    }

    // B.2 note 13, §3.1.6
    fn drops_space(&self, k: usize, line: &Range<usize>) -> bool {
        let item = &self.items[k];
        let western_at_edge = item.class == WESTERN_SPACE && (k == line.start || k + 1 == line.end);

        western_at_edge
            || (k == line.start
                && item.class == IDEOGRAPHIC_SPACE
                && self.glue[k].after_dividing_punctuation)
    }

    fn arrange(
        &self,
        line: &Range<usize>,
        floors: &mut Vec<f32>,
    ) -> (Vec<f32>, Vec<(Range<u32>, f32)>) {
        let mut widths = Vec::with_capacity(line.len());
        let mut shifts = Vec::new();
        floors.clear();
        floors.resize(line.len(), 0.0);
        self.for_each_item(line, |k, width, floor, item_shifts| {
            widths.push(width);
            floors[k - line.start] = floor;
            shifts.extend(item_shifts.iter().cloned());
        });

        for k in line.clone() {
            if self.drops_space(k, line) {
                widths[k - line.start] = 0.0;
            }
        }

        (widths, shifts)
    }

    fn for_each_item(
        &self,
        line: &Range<usize>,
        mut visit: impl FnMut(usize, f32, f32, &[(Range<u32>, f32)]),
    ) {
        let (items, glue) = (self.items, &self.glue);
        let mut overhung_item: Option<usize> = None;
        let mut next_floor = 0.0;
        let mut k = line.start;

        while k < line.end {
            let complex = complex(items, k, line);

            if is_ruby(&items[k]) {
                let after_overhang = k > 0 && overhung_item == Some(k - 1);
                let placement = self.placement(complex.clone(), line, after_overhang);
                let floor_before = placement.overhang_before.min(glue[complex.start].natural);

                for (j, placed) in complex.clone().zip(&placement.items) {
                    let floor = if j == complex.start {
                        floor_before
                    } else {
                        0.0
                    };
                    visit(j, placed.width, floor, &placed.shifts);
                }

                next_floor = if complex.end < line.end {
                    placement.overhang_after.min(glue[complex.end].natural)
                } else {
                    0.0
                };
                overhung_item = (placement.overhang_after > 0.0 && complex.end < line.end)
                    .then_some(complex.end);
            } else {
                visit(k, items[k].advance, std::mem::take(&mut next_floor), &[]);
                if overhung_item.is_some_and(|index| index < k) {
                    overhung_item = None;
                }
            }

            k = complex.end;
        }
    }

    fn placement(
        &self,
        complex: Range<usize>,
        line: &Range<usize>,
        after_overhang: bool,
    ) -> Rc<RubyPlacement> {
        let key = (
            complex.start,
            complex.end,
            complex.start == line.start,
            complex.end == line.end,
            after_overhang,
        );
        self.placements
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                Rc::new(place_ruby(
                    self.paragraph,
                    self.items,
                    complex,
                    line,
                    &self.glue,
                    self.options,
                    after_overhang,
                ))
            })
            .clone()
    }

    fn measure(&self, line: &Range<usize>, follows_break: bool) -> (f32, f32) {
        let mut sum = (
            line_head_spacing(&self.items[line.start], follows_break, self.options),
            0.0,
        );
        self.for_each_item(line, |k, width, floor, _| {
            self.add(&mut sum, k, line, (width, floor))
        });

        self.line_widths(sum, line)
    }

    #[inline(always)]
    fn add(
        &self,
        (natural, shrink): &mut (f32, f32),
        k: usize,
        line: &Range<usize>,
        (width, floor): (f32, f32),
    ) {
        let item = &self.items[k];
        let width = if self.drops_space(k, line) {
            0.0
        } else {
            width
        };
        *natural += width;

        if k == line.start {
            return;
        }

        *natural += self.glue[k].natural;

        let reduction_sum = self.glue[k].reduction[0].amount + self.glue[k].reduction[1].amount;
        *shrink += reduction_sum.min(self.glue[k].natural - floor).max(0.0);

        if item.class == WESTERN_SPACE && k + 1 != line.end {
            *shrink += (width - item.size / 4.0).max(0.0);
        }
    }

    fn line_widths(&self, (natural, shrink): (f32, f32), line: &Range<usize>) -> (f32, f32) {
        let end = line_end_spacing(&self.items[line.end - 1], self.options);
        let fixed = if end.step == 0 { end.amount } else { 0.0 };
        (natural + end.amount, natural - shrink + fixed)
    }

    fn breakable_after(&self, last: usize) -> bool {
        last + 1 >= self.items.len()
            || self.items[last + 1].is_hard_break
            || self.glue[last + 1].breakable
            || self.glue[last + 1].after_pair
    }

    // §3.1.8
    fn line_end_prohibited(&self, item: &Item) -> bool {
        let pair = Pair {
            before: item.class,
            after: IDEOGRAPH,
            before_char: item.last_char,
            after_char: '一',
            same_complex: false,
            can_break_before: false,
        };

        item.complex_id == 0 && !can_break(&pair, self.options.kinsoku)
    }

    // §3.1.7
    fn line_start_prohibited(&self, item: &Item) -> bool {
        let pair = Pair {
            before: IDEOGRAPH,
            after: item.class,
            before_char: '木',
            after_char: item.first_char,
            same_complex: false,
            can_break_before: false,
        };

        item.complex_id == 0 && !can_break(&pair, self.options.kinsoku)
    }

    fn allows_break(&self, last: usize) -> bool {
        !self.line_end_prohibited(&self.items[last])
            && !self.line_start_prohibited(&self.items[last + 1])
    }

    fn is_in_run(&self, last: usize) -> bool {
        self.items
            .get(last + 1)
            .is_some_and(|next| next.class == self.items[last].class)
    }

    // §3.8.2
    fn hangable(&self, k: usize) -> bool {
        self.options.hanging
            && matches!(self.items[k].class, FULL_STOP | COMMA)
            && HANGING_PUNCTUATION.contains(&self.items[k].first_char)
    }

    #[cfg(test)]
    pub fn compose(&self, length: f32, indent: f32) -> Vec<ComposedLine> {
        let mut floors = Vec::new();
        let mut gaps = Vec::new();
        self.compose_into(length, indent, &mut floors, &mut gaps)
    }

    pub fn compose_with(
        &self,
        length: f32,
        indent: f32,
        scratch: &mut Scratch,
    ) -> Vec<ComposedLine> {
        self.compose_into(length, indent, &mut scratch.floors, &mut scratch.gaps)
    }

    fn compose_into(
        &self,
        length: f32,
        indent: f32,
        floors: &mut Vec<f32>,
        gaps: &mut Vec<f32>,
    ) -> Vec<ComposedLine> {
        let items = self.items;
        let n = items.len();
        let mut lines = Vec::new();
        let mut start = 0;
        let mut follows_break = true;
        let mut first_line = true;
        let mut next_break = 0;

        while start < n {
            if items[start].is_hard_break {
                if follows_break {
                    lines.push(ComposedLine {
                        units: start..start,
                        is_last: true,
                        length,
                        follows_break,
                        ..ComposedLine::default()
                    });
                }

                start += 1;
                follows_break = true;
                continue;
            }

            let line_indent = if !first_line
                || (items[start].class == OPENING_BRACKET && self.options.bracket == Bracket::Novel)
            {
                0.0
            } else {
                indent
            };
            let available = length - line_indent;

            if next_break <= start {
                next_break = (start..n).find(|&k| items[k].is_hard_break).unwrap_or(n);
            }

            let (best, hang, pull_in, reduced_hang) =
                self.line_ends(start, next_break, follows_break, available);
            let best = best.filter(|&(best, natural)| natural > EPS || best + 1 == next_break);

            let (range, hanging_mark, overflows) = match (best, hang, pull_in, reduced_hang) {
                (Some((best, natural)), ..)
                    if best + 1 == next_break || (natural - available).abs() <= EPS =>
                {
                    (start..best + 1, None, false)
                }
                (_, Some(hang), ..) if best.is_none_or(|(best, _)| hang > best) => {
                    let end = line_end_spacing(&items[hang], self.options);
                    let trim = if end.step == 0 { 0.0 } else { end.amount };
                    let fits_trimmed =
                        self.measure(&(start..hang + 1), follows_break).0 - trim <= available + EPS;
                    (start..hang + 1, (!fits_trimmed).then_some(hang), false)
                }
                (_, _, Some(pull_in), _) => (start..pull_in + 1, None, false),
                (_, _, _, Some(reduced_hang))
                    if best.is_none_or(|(best, _)| reduced_hang > best) =>
                {
                    (start..reduced_hang + 1, Some(reduced_hang), false)
                }
                (Some((best, _)), ..) => (start..best + 1, None, false),
                _ => (
                    start..self.overflow_end(start, next_break, follows_break, available) + 1,
                    None,
                    true,
                ),
            };

            let fill_end = if hanging_mark.is_none() && !overflows && range.end < next_break {
                self.fill(
                    start,
                    range.end,
                    next_break,
                    follows_break,
                    length,
                    available,
                )
            } else {
                None
            };
            let (range, overflows) =
                fill_end.map_or((range, overflows), |last| (start..last + 1, true));
            let overflows =
                overflows && (range.end == next_break || !self.glue[range.end].after_pair);
            let range = if range.end + 1 == next_break && items[range.end].class == WESTERN_SPACE {
                range.start..next_break
            } else {
                range
            };
            let is_last = range.end == next_break;

            lines.push(self.adjust(
                range.clone(),
                hanging_mark,
                is_last,
                length,
                line_indent,
                follows_break,
                overflows,
                floors,
                gaps,
            ));

            start = range.end;
            follows_break = false;
            first_line = false;
        }

        self.adjust_widow(&mut lines, floors, gaps);

        lines
    }

    fn line_ends(
        &self,
        start: usize,
        next_break: usize,
        follows_break: bool,
        available: f32,
    ) -> LineEnds {
        let (mut best, mut hang, mut pull_in, mut reduced_hang, mut has_overflowed) =
            (None, None, None, None, false);
        let mut running = (
            line_head_spacing(&self.items[start], follows_break, self.options),
            0.0,
        );
        let mut next_floor = 0.0;
        let mut overhung_item: Option<usize> = None;
        let mut prev_minimum = 0.0;

        for last in start..next_break {
            let (natural, minimum) = if !self.has_ruby || !is_ruby(&self.items[last]) {
                let mut sum = running;
                let width = (self.items[last].advance, next_floor);
                self.add(&mut sum, last, &(start..last + 1), width);
                self.add(&mut running, last, &(start..usize::MAX), width);
                next_floor = 0.0;
                if overhung_item.is_some_and(|index| index < last) {
                    overhung_item = None;
                }
                self.line_widths(sum, &(start..last + 1))
            } else {
                let mut complex_start = last;
                if self.items[last].class == JUKUGO_RUBY {
                    let id = self.items[last].complex_id;
                    while complex_start > start && self.items[complex_start - 1].complex_id == id {
                        complex_start -= 1;
                    }
                }
                let after_overhang = complex_start > 0 && overhung_item == Some(complex_start - 1);
                let line = start..last + 1;
                let placement = self.placement(complex_start..last + 1, &line, after_overhang);
                let floor_before = placement
                    .overhang_before
                    .min(self.glue[complex_start].natural);
                let mut sum = running;
                for (j, placed) in (complex_start..last + 1).zip(&placement.items) {
                    let floor = if j == complex_start {
                        floor_before
                    } else {
                        0.0
                    };
                    self.add(&mut sum, j, &line, (placed.width, floor));
                }

                let complex_ends = last + 1 < next_break
                    && (self.items[last].class != JUKUGO_RUBY
                        || self.items[last + 1].complex_id != self.items[last].complex_id);
                if complex_ends {
                    let interior = self.placement(
                        complex_start..last + 1,
                        &(start..usize::MAX),
                        after_overhang,
                    );
                    let floor_before = interior
                        .overhang_before
                        .min(self.glue[complex_start].natural);
                    for (j, placed) in (complex_start..last + 1).zip(&interior.items) {
                        let floor = if j == complex_start {
                            floor_before
                        } else {
                            0.0
                        };
                        self.add(&mut running, j, &(start..usize::MAX), (placed.width, floor));
                    }
                    next_floor = interior.overhang_after.min(self.glue[last + 1].natural);
                    overhung_item = (interior.overhang_after > 0.0).then_some(last + 1);
                }

                self.line_widths(sum, &line)
            };

            // C.2 note 5
            let splits_run = self.options.kinsoku != Kinsoku::VeryStrict
                && last + 1 < next_break
                && self.glue[last + 1].after_pair;

            if last + 1 == next_break || self.glue[last + 1].breakable || splits_run {
                if natural <= available + EPS {
                    best = Some((last, natural));
                } else if !has_overflowed {
                    has_overflowed = true;
                    if minimum <= available + EPS {
                        pull_in = Some(last);
                    }
                }
            }

            if last + 1 < next_break
                && natural <= available + EPS
                && self.hangable(last + 1)
                && self.breakable_after(last + 1)
            {
                hang = Some(last + 1);
            }

            if last > start
                && natural > available + EPS
                && self.hangable(last)
                && self.breakable_after(last)
                && prev_minimum <= available + EPS
            {
                reduced_hang = Some(last);
            }

            prev_minimum = minimum;

            if minimum > available + EPS && last > start {
                break;
            }
        }

        (best, hang, pull_in, reduced_hang)
    }

    fn overflow_end(
        &self,
        start: usize,
        next_break: usize,
        follows_break: bool,
        available: f32,
    ) -> usize {
        let mut fit = start;
        while fit + 1 < next_break
            && (self.measure(&(start..fit + 1), follows_break).0 <= EPS
                || self.measure(&(start..fit + 2), follows_break).0 <= available + EPS)
        {
            fit += 1;
        }

        let has_width = |last: usize| self.measure(&(start..last + 1), follows_break).0 > EPS;
        let last_fitting = (start..=fit)
            .rev()
            .find(|&last| (last + 1 == next_break || self.allows_break(last)) && has_width(last));

        last_fitting
            .or_else(|| (start..=fit).rev().find(|&last| self.is_in_run(last)))
            .or_else(|| (fit + 1..next_break).find(|&last| self.breakable_after(last)))
            .unwrap_or(next_break - 1)
    }

    fn fill(
        &self,
        start: usize,
        end: usize,
        next_break: usize,
        follows_break: bool,
        length: f32,
        available: f32,
    ) -> Option<usize> {
        let breaks_after = |last: usize| last + 1 == next_break || self.glue[last + 1].breakable;
        let from = (start..end)
            .rev()
            .find(|&last| breaks_after(last))
            .map_or(start, |last| last + 1);
        let to = (end..next_break).find(|&last| breaks_after(last)).unwrap();

        if self.measure(&(from..to + 1), false).1 <= length + EPS
            || (from < to
                && self.hangable(to)
                && self.measure(&(from..to), false).1 <= length + EPS)
        {
            return None;
        }

        let mut fit = end - 1;
        while fit + 2 < next_break
            && self.measure(&(start..fit + 2), follows_break).0 <= available + EPS
        {
            fit += 1;
        }

        (end..=fit)
            .rev()
            .find(|&last| self.allows_break(last))
            .or_else(|| (end..=fit).rev().find(|&last| self.is_in_run(last)))
    }

    // §3.5.4
    fn adjust_widow(
        &self,
        lines: &mut Vec<ComposedLine>,
        floors: &mut Vec<f32>,
        gaps: &mut Vec<f32>,
    ) {
        let n = lines.len();

        if n < 2 {
            return;
        }

        let (previous, last) = (&lines[n - 2], &lines[n - 1]);

        if last.units.len() != 1
            || !last.is_last
            || previous.units.is_empty()
            || previous.hangs
            || previous.overflows
            || previous.units.end != last.units.start
        {
            return;
        }

        let range = previous.units.start..last.units.end;

        if self.measure(&range, previous.follows_break).1 <= previous.length - previous.indent + EPS
        {
            let merged = self.adjust(
                range,
                None,
                true,
                previous.length,
                previous.indent,
                previous.follows_break,
                false,
                floors,
                gaps,
            );
            lines.truncate(n - 2);
            lines.push(merged);
        }
    }

    // §3.8.1
    #[allow(clippy::too_many_arguments)]
    fn adjust(
        &self,
        line: Range<usize>,
        hanging_mark: Option<usize>,
        is_last: bool,
        length: f32,
        indent: f32,
        follows_break: bool,
        overflows: bool,
        floors: &mut Vec<f32>,
        gaps: &mut Vec<f32>,
    ) -> ComposedLine {
        let items = self.items;
        let content = line.start..hanging_mark.unwrap_or(line.end);
        let (mut widths, shifts) = self.arrange(&content, floors);

        gaps.clear();
        gaps.extend(content.clone().map(|k| {
            if k == content.start {
                line_head_spacing(&items[k], follows_break, self.options)
            } else {
                self.glue[k].natural
            }
        }));

        let line_end = if hanging_mark.is_some() {
            Adjustment::default()
        } else {
            line_end_spacing(&items[content.end - 1], self.options)
        };
        let excess = widths.iter().sum::<f32>() + gaps.iter().sum::<f32>() + line_end.amount
            - (length - indent);
        let (excess, line_end) = self.reduce(&content, &mut widths, gaps, floors, line_end, excess);

        let justifies = if is_last {
            self.options.justifies_last
        } else {
            self.options.justifies
        };

        let need = if excess < -EPS && justifies {
            self.expand(&content, &mut widths, gaps, -excess)
        } else {
            0.0
        };

        let mut pens = Vec::with_capacity(line.len());
        let mut pen = indent;

        for (gap, width) in gaps.iter().zip(&widths) {
            pen += gap;
            pens.push(pen);
            pen += width;
        }

        let mut advances = widths;
        if let Some(hanging_mark) = hanging_mark {
            pens.push(pen);
            advances.push(items[hanging_mark].advance);
            if hanging_mark + 1 < line.end {
                pens.push(pen + items[hanging_mark].advance);
                advances.push(0.0);
            }
        }

        ComposedLine {
            units: line,
            is_last,
            pens,
            advances,
            shifts,
            sublines: Box::default(),
            width: pen + line_end - indent,
            length,
            indent,
            follows_break,
            hangs: hanging_mark.is_some(),
            overflows,
            audit: LineAudit::new(justifies, need > EPS),
        }
    }

    // §3.8.3
    fn reduce(
        &self,
        content: &Range<usize>,
        widths: &mut [f32],
        gaps: &mut [f32],
        floors: &[f32],
        line_end: Adjustment,
        mut excess: f32,
    ) -> (f32, f32) {
        let items = self.items;
        let count = content.len();
        let last = content.end - 1;
        let mut end_spacing = line_end.amount;
        let mut trimmed_before_dot = 0.0;

        for step in reduce::WESTERN_SPACE..=reduce::JAPANESE_AND_WESTERN {
            if excess <= EPS {
                break;
            }

            if step == line_end.step && end_spacing > 0.0 {
                end_spacing = 0.0;
                let mut removed = line_end.amount;

                // D.2 note 5
                if items[last].class == MIDDLE_DOT && count > 1 {
                    let i = count - 1;
                    trimmed_before_dot = (items[last].size / 4.0).min(gaps[i] - floors[i]).max(0.0);
                    gaps[i] -= trimmed_before_dot;
                    removed += trimmed_before_dot;
                }

                excess -= removed;
                continue;
            }

            let reducible = |i: usize, gap: f32| {
                let k = content.start + i;
                let used = if k == last && step == reduce::MIDDLE_DOT {
                    trimmed_before_dot
                } else {
                    0.0
                };
                self.glue[k]
                    .reduction
                    .iter()
                    .find(|adjustment| adjustment.step == step)
                    .map_or(0.0, |adjustment| {
                        (adjustment.amount - used).min(gap - floors[i]).max(0.0)
                    })
            };
            let mut total = 0.0f32;
            for i in 1..count {
                let k = content.start + i;

                // §3.8.3 a
                if step == reduce::WESTERN_SPACE && items[k].class == WESTERN_SPACE && i + 1 < count
                {
                    total += (widths[i] - items[k].size / 4.0).max(0.0);
                }

                total += reducible(i, gaps[i]);
            }

            if total > 0.0 {
                let fraction = (excess / total).min(1.0);

                for i in 1..count {
                    let k = content.start + i;

                    if step == reduce::WESTERN_SPACE
                        && items[k].class == WESTERN_SPACE
                        && i + 1 < count
                    {
                        widths[i] -= (widths[i] - items[k].size / 4.0).max(0.0) * fraction;
                    }

                    gaps[i] -= reducible(i, gaps[i]) * fraction;
                }

                excess -= total * fraction;
            }
        }

        (excess, end_spacing)
    }

    // §3.8.4
    fn expand(
        &self,
        content: &Range<usize>,
        widths: &mut [f32],
        gaps: &mut [f32],
        mut need: f32,
    ) -> f32 {
        let items = self.items;
        let count = content.len();
        let mut natural: Option<(Vec<f32>, Vec<f32>)> = None;

        let is_space = |i: usize| items[content.start + i].class == WESTERN_SPACE;
        let glue = |i: usize| &self.glue[content.start + i];

        // §3.8.4 a
        if need > EPS {
            let mut total = 0.0f32;
            for i in 1..count.saturating_sub(1) {
                if is_space(i) {
                    total += (items[content.start + i].size / 2.0 - widths[i]).max(0.0);
                }
            }
            if total > 0.0 {
                natural.get_or_insert_with(|| (widths.to_vec(), gaps.to_vec()));
                let fraction = (need / total).min(1.0);
                for i in 1..count.saturating_sub(1) {
                    if is_space(i) {
                        widths[i] +=
                            (items[content.start + i].size / 2.0 - widths[i]).max(0.0) * fraction;
                    }
                }
                need -= total * fraction;
            }
        }

        // §3.8.4 b and c
        for step in [expand::JAPANESE_AND_WESTERN, expand::QUARTER_EM] {
            if need <= EPS {
                break;
            }
            let mut total = 0.0f32;
            for i in 1..count {
                if glue(i).expansion.step == step {
                    total += glue(i).expansion.amount;
                }
            }
            if total > 0.0 {
                natural.get_or_insert_with(|| (widths.to_vec(), gaps.to_vec()));
                let fraction = (need / total).min(1.0);
                for (i, gap) in gaps.iter_mut().enumerate().take(count).skip(1) {
                    if glue(i).expansion.step == step {
                        *gap += glue(i).expansion.amount * fraction;
                    }
                }
                need -= total * fraction;
            }
        }

        // §3.8.4 d, E.1
        if need > EPS {
            let beside_space = |i: usize| {
                (i < count.saturating_sub(1) && is_space(i))
                    || (i > 1 && i - 1 < count.saturating_sub(1) && is_space(i - 1))
            };
            let expands = |i: usize| {
                glue(i).expandable || glue(i).expansion.step == expand::JAPANESE_AND_WESTERN
            };
            let is_expandable_gap = |i: usize| {
                !beside_space(i) && !self.drops_space(content.start + i, content) && expands(i)
            };

            let mut n = 0usize;
            for i in 1..count.saturating_sub(1) {
                if is_space(i) {
                    n += 1;
                }
            }
            for i in 1..count {
                if is_expandable_gap(i) {
                    n += 1;
                }
            }

            if n > 0 {
                if let Some((natural_widths, natural_gaps)) = &natural {
                    let mut added = 0.0f32;
                    for i in 1..count.saturating_sub(1) {
                        if is_space(i) {
                            added += widths[i] - natural_widths[i];
                        }
                    }
                    for i in 1..count {
                        if is_expandable_gap(i) {
                            added += gaps[i] - natural_gaps[i];
                        }
                    }
                    let each = (added + need) / n as f32;
                    for i in 1..count.saturating_sub(1) {
                        if is_space(i) {
                            widths[i] = natural_widths[i] + each;
                        }
                    }
                    for i in 1..count {
                        if is_expandable_gap(i) {
                            gaps[i] = natural_gaps[i] + each;
                        }
                    }
                } else {
                    let each = need / n as f32;
                    for (i, width) in widths
                        .iter_mut()
                        .enumerate()
                        .take(count.saturating_sub(1))
                        .skip(1)
                    {
                        if is_space(i) {
                            *width += each;
                        }
                    }
                    for (i, gap) in gaps.iter_mut().enumerate().take(count).skip(1) {
                        if is_expandable_gap(i) {
                            *gap += each;
                        }
                    }
                }

                need = 0.0;
            }
        }

        need
    }

    #[cfg(feature = "tools")]
    pub fn audit(&self, lines: &mut [ComposedLine]) {
        let items = self.items;

        for line in lines.iter_mut().filter(|line| !line.units.is_empty()) {
            let (first, last) = (&items[line.units.start], &items[line.units.end - 1]);
            let follows_hard_break =
                line.units.start == 0 || items[line.units.start - 1].is_hard_break;

            line.audit.prohibited_start = !follows_hard_break && self.line_start_prohibited(first);
            line.audit.prohibited_end = !line.is_last && self.line_end_prohibited(last);
            line.audit.broken_sequence =
                !line.is_last && !line.overflows && !self.breakable_after(line.units.end - 1);
        }
    }

    #[cfg(not(feature = "tools"))]
    pub fn audit(&self, _: &mut [ComposedLine]) {}
}

pub fn glyph_shift(shifts: &[(Range<u32>, f32)], glyph: u32) -> f32 {
    shifts
        .iter()
        .find(|(range, _)| range.contains(&glyph))
        .map_or(0.0, |entry| entry.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Options {
        Options {
            kinsoku: Kinsoku::VeryStrict,
            is_books_reduction: false,
            line_end: LineEnd::Standard,
            hanging: true,
            bracket: Bracket::Novel,
            overhang: Overhang::Jlreq,
            mono_ruby: MonoRuby::Nakatsuki,
            ruby_distribution: RubyDistribution::SpaceAround,
            ruby_edge: RubyEdge::Base,
            jukugo: Jukugo::Contextual,
            justifies: true,
            justifies_last: false,
        }
    }

    fn item(ch: char, kinsoku: Kinsoku) -> Item {
        let class = remap(classify(ch, false, true), ch, kinsoku);
        let advance = if matches!(
            class,
            OPENING_BRACKET | CLOSING_BRACKET | MIDDLE_DOT | FULL_STOP | COMMA
        ) {
            0.5
        } else {
            1.0
        };

        Item {
            class,
            first_char: ch,
            last_char: ch,
            char_count: 1,
            size: 1.0,
            annotation_size: 0.5,
            advance,
            is_hard_break: false,
            can_break_before: false,
            has_emphasis: false,
            complex_id: 0,
            reading_length: 0.0,
            bases: 0..0,
            readings: 0..0,
            has_western_base: false,
            has_western_reading: false,
        }
    }

    struct Sample {
        paragraph: ShapedParagraph,
        items: Vec<Item>,
    }

    impl Sample {
        fn new(text: &str, kinsoku: Kinsoku) -> Sample {
            Sample {
                paragraph: ShapedParagraph::default(),
                items: text.chars().map(|ch| item(ch, kinsoku)).collect(),
            }
        }

        fn ruby(
            &mut self,
            at: usize,
            bases: usize,
            readings: &[usize],
            class: u8,
            complex_id: u32,
        ) {
            for (n, &count) in readings.iter().enumerate() {
                let base_count = if readings.len() > 1 { 1 } else { bases };
                let first = self.paragraph.parts.len() as u32;

                for _ in 0..base_count + count {
                    let part = self.paragraph.parts.len() as u32;
                    self.paragraph.parts.push(part * 100..part * 100 + 1);
                }

                let k = at + n;
                let merged: Vec<Item> = self.items.drain(k..k + base_count).collect();
                let advance = merged.iter().map(|i| i.advance).sum();
                let split = first + base_count as u32;
                let reading_parts = split..self.paragraph.parts.len() as u32;

                self.items.insert(
                    k,
                    Item {
                        class,
                        advance,
                        complex_id,
                        reading_length: count as f32 * 0.5,
                        bases: first..split,
                        readings: reading_parts,
                        ..merged[0].clone()
                    },
                );
            }
        }

        fn compose(&self, length: f32, indent: f32, options: &Options) -> Vec<ComposedLine> {
            ParagraphComposer::new(&self.paragraph, &self.items, options).compose(length, indent)
        }

        fn part(&self, line: &ComposedLine, k: usize, part: u32) -> f32 {
            line.pens[k - line.units.start]
                + glyph_shift(&line.shifts, self.paragraph.parts[part as usize].start)
        }
    }

    fn assert_close(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?} {expected:?}");
        for (x, y) in actual.iter().zip(expected) {
            assert!((x - y).abs() < 1e-3, "{actual:?} {expected:?}");
        }
    }

    fn units(lines: &[ComposedLine]) -> Vec<Range<usize>> {
        lines.iter().map(|line| line.units.clone()).collect()
    }

    fn breaks(before: char, after: char, kinsoku: Kinsoku) -> bool {
        let (before_item, after_item) = (item(before, kinsoku), item(after, kinsoku));

        can_break(
            &Pair {
                before: before_item.class,
                after: after_item.class,
                before_char: before,
                after_char: after,
                same_complex: false,
                can_break_before: false,
            },
            kinsoku,
        )
    }

    #[test]
    fn classes_depend_on_context() {
        assert_eq!(classify('(', false, true), IDEOGRAPH);
        assert_eq!(classify('(', true, true), WESTERN);
        assert_eq!(classify('（', false, true), OPENING_BRACKET);
        assert_eq!(classify('「', false, true), OPENING_BRACKET);
        assert_eq!(classify('」', false, true), CLOSING_BRACKET);
        assert_eq!(classify('、', false, true), COMMA);
        assert_eq!(classify('。', false, true), FULL_STOP);
        assert_eq!(classify('・', false, true), MIDDLE_DOT);
        assert_eq!(classify('―', false, true), INSEPARABLE);
        assert_eq!(classify('─', true, true), INSEPARABLE);
        assert_eq!(classify('─', true, false), WESTERN);
        assert_eq!(classify('ー', false, true), PROLONGED_SOUND_MARK);
        assert_eq!(classify('っ', false, true), SMALL_KANA);
        assert_eq!(classify('漢', false, true), IDEOGRAPH);
        assert_eq!(classify('＝', false, true), IDEOGRAPH);
        assert_eq!(classify('　', false, true), IDEOGRAPHIC_SPACE);
        assert_eq!(classify(' ', true, true), WESTERN_SPACE);
        assert_eq!(classify('“', false, true), OPENING_BRACKET);
        assert_eq!(classify('“', true, false), WESTERN);
    }

    #[test]
    fn example_01_brackets_and_punctuation_set_solid_with_half_em_glue() {
        let text = Sample::new("「あ」、「い」。", Kinsoku::VeryStrict);
        let lines = text.compose(
            20.0,
            0.0,
            &Options {
                bracket: Bracket::Book,
                ..options()
            },
        );

        assert_eq!(lines.len(), 1);
        assert_close(&lines[0].pens, &[0.0, 0.5, 1.5, 2.0, 3.0, 3.5, 4.5, 5.0]);
        assert_close(&[lines[0].width], &[6.0]);
    }

    #[test]
    fn example_02_pull_in_reduces_bracket_glue_equally() {
        let text = Sample::new("あ、「い」うえお", Kinsoku::VeryStrict);
        let lines = text.compose(6.0, 0.0, &options());
        assert_eq!(units(&lines), [0..7, 7..8]);
        assert_close(&lines[0].pens, &[0.0, 1.0, 1.75, 2.25, 3.25, 4.0, 5.0]);
        assert_close(&[lines[0].width], &[6.0]);
    }

    #[test]
    fn example_03_line_end_half_em_is_removed_first() {
        let text = Sample::new("あいう、「えお」かき", Kinsoku::VeryStrict);
        let lines = text.compose(7.0, 0.0, &options());
        assert_eq!(units(&lines), [0..8, 8..10]);
        assert_close(&[lines[0].pens[7] + 0.5, lines[0].width], &[7.0, 7.0]);
    }

    #[test]
    fn example_04_a_full_stop_hangs_when_it_would_start_a_line() {
        let text = Sample::new("あいうえお。かき", Kinsoku::VeryStrict);
        let lines = text.compose(5.0, 0.0, &options());
        assert_eq!(units(&lines), [0..6, 6..8]);
        assert!(lines[0].hangs);
        assert_close(&lines[0].pens, &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
    }

    #[test]
    fn example_05_without_hanging_the_line_is_pushed_out_and_expanded() {
        let text = Sample::new("あいうえお。かき", Kinsoku::VeryStrict);
        let lines = text.compose(
            5.0,
            0.0,
            &Options {
                hanging: false,
                ..options()
            },
        );

        assert_eq!(units(&lines), [0..4, 4..8]);

        let third = 1.0 / 3.0;
        assert_close(&lines[0].pens, &[0.0, 1.0 + third, 2.0 + 2.0 * third, 4.0]);
    }

    #[test]
    fn example_06_a_full_stop_that_fits_does_not_hang() {
        let text = Sample::new("あいうえ。", Kinsoku::VeryStrict);
        let lines = text.compose(5.0, 0.0, &options());
        assert_eq!(units(&lines), vec![0..5]);
        assert!(!lines[0].hangs);
        assert_close(&[lines[0].pens[4], lines[0].width], &[4.0, 5.0]);
    }

    #[test]
    fn a_comma_hangs_after_a_reduced_line_rather_than_expand_the_line_before_it() {
        let text = Sample::new("木木木木木木木木「木」、木木木", Kinsoku::VeryStrict);
        let lines = text.compose(10.0, 0.0, &options());

        assert_eq!(units(&lines), [0..12, 12..15]);
        assert!(lines[0].hangs);
        assert_close(&lines[0].pens[7..], &[7.0, 8.0, 8.5, 9.5, 10.0]);

        let text = Sample::new(
            "木木木木木木木木木木「木木木木木木木木木」、木木",
            Kinsoku::VeryStrict,
        );
        let lines = text.compose(10.0, 0.0, &options());

        assert_eq!(units(&lines), [0..10, 10..22, 22..24]);
        assert!(lines[1].hangs);
        assert_close(&lines[1].pens[..2], &[0.0, 0.5]);
        assert_close(&lines[1].pens[9..], &[8.5, 9.5, 10.0]);
    }

    #[test]
    fn a_superscript_stays_solid_with_the_character_before_it() {
        let ornamented = |text: &str, at: usize| {
            let mut text = Sample::new(text, Kinsoku::VeryStrict);
            text.items[at] = Item {
                class: ORNAMENTED,
                complex_id: 0x8000_0001,
                ..text.items[at].clone()
            };
            text.compose(10.0, 0.0, &options())
        };
        let lines = ornamented("木木木木木木木木木木注木木", 10);

        assert_eq!(units(&lines), [0..9, 9..13]);
        assert_close(&lines[1].pens[..2], &[0.0, 1.0]);

        let lines = ornamented("木木注木木木木木木木木", 2);

        assert_eq!(units(&lines), [0..9, 9..11]);
        assert_close(
            &[lines[0].pens[2] - lines[0].pens[1], lines[0].width],
            &[1.0, 10.0],
        );
    }

    #[test]
    fn example_07_middle_dot_takes_a_quarter_em_each_side() {
        let text = Sample::new("ア・イ", Kinsoku::VeryStrict);
        let lines = text.compose(20.0, 0.0, &options());
        assert_close(&lines[0].pens, &[0.0, 1.25, 2.0]);
        assert_close(&[lines[0].width], &[3.0]);
    }

    #[test]
    fn example_08_nested_brackets_are_solid() {
        let text = Sample::new("「『あ』」", Kinsoku::VeryStrict);
        let lines = text.compose(
            20.0,
            0.0,
            &Options {
                bracket: Bracket::Book,
                ..options()
            },
        );

        assert_close(&lines[0].pens, &[0.0, 0.5, 1.0, 2.0, 2.5]);
        assert_close(&[lines[0].width], &[3.5]);
    }

    #[test]
    fn example_09_the_space_after_a_dividing_mark_is_dropped_at_a_break() {
        let text = Sample::new("えっ！　本当？", Kinsoku::VeryStrict);
        let lines = text.compose(3.0, 0.0, &options());
        assert_eq!(units(&lines), [0..3, 3..7]);
        assert_close(&lines[1].pens, &[0.0, 0.0, 1.0, 2.0]);
    }

    #[test]
    fn the_space_after_a_tate_chu_yoko_or_western_dividing_mark_is_dropped_at_a_break() {
        for class in [TATE_CHU_YOKO, WESTERN] {
            let mut text = Sample::new("あいう!\u{3000}えお", Kinsoku::VeryStrict);
            text.items[3].class = class;
            let lines = text.compose(4.5, 0.0, &options());

            assert_eq!(units(&lines), [0..4, 4..7]);
            assert_close(&lines[1].pens, &[0.0, 0.0, 1.0]);

            let pens = text.compose(20.0, 0.0, &options()).remove(0).pens;
            assert_close(&[pens[5] - pens[4]], &[1.0]);
        }
    }

    #[test]
    fn example_10_small_kana_follow_the_kinsoku_level() {
        let strict = Sample::new("あのちょっと", Kinsoku::Strict);
        let lines = strict.compose(
            3.0,
            0.0,
            &Options {
                kinsoku: Kinsoku::Strict,
                ..options()
            },
        );

        assert_eq!(units(&lines)[0], 0..3);

        let very_strict = Sample::new("あのちょっと", Kinsoku::VeryStrict);
        let lines = very_strict.compose(3.0, 0.0, &options());

        assert_eq!(units(&lines), [0..2, 2..5, 5..6]);
        assert_close(&lines[0].pens, &[0.0, 2.0]);
    }

    #[test]
    fn example_11_and_12_prolonged_sound_and_iteration_marks_follow_the_level() {
        assert!(!breaks('コ', 'ー', Kinsoku::VeryStrict));
        assert!(breaks('コ', 'ー', Kinsoku::Strict));
        assert!(!breaks('人', '々', Kinsoku::VeryStrict));
        assert!(breaks('人', '々', Kinsoku::Strict));

        let text = Sample::new("コーヒー", Kinsoku::VeryStrict);
        assert_eq!(units(&text.compose(3.0, 0.0, &options())), [0..2, 2..4]);
    }

    #[test]
    fn example_13_identical_inseparable_characters_never_break() {
        assert!(!breaks('…', '…', Kinsoku::VeryStrict));
        assert!(!breaks('―', '―', Kinsoku::VeryStrict));
        assert!(breaks('…', '―', Kinsoku::VeryStrict));
    }

    #[test]
    fn only_the_very_strict_level_keeps_a_run_of_pairs_whole() {
        for (kinsoku, first_end) in [
            (Kinsoku::Loose, 5),
            (Kinsoku::Strict, 5),
            (Kinsoku::VeryStrict, 3),
        ] {
            let options = Options {
                kinsoku,
                ..options()
            };
            let text = Sample::new("あいう――――――え", kinsoku);
            let lines = text.compose(6.0, 0.0, &options);
            assert_eq!(lines[0].units, 0..first_end, "{kinsoku:?}");
        }
    }

    #[test]
    fn kana_repeat_halves_never_break_and_loose_breaks_only_leaders() {
        for level in [Kinsoku::VeryStrict, Kinsoku::Loose] {
            assert!(!breaks('〳', '〵', level) && !breaks('〴', '〵', level));
            assert!(!breaks('―', '―', level) && !breaks('—', '—', level));
        }

        assert!(breaks('…', '…', Kinsoku::Loose) && breaks('‥', '‥', Kinsoku::Loose));
        assert!(breaks('…', '―', Kinsoku::Loose) && breaks('〵', '〳', Kinsoku::VeryStrict));
    }

    #[test]
    fn a_ruby_annotated_character_keeps_its_line_start_rule() {
        for pair in ["人々", "アッ", "コー"] {
            let ruby = |level| {
                let mut text = Sample::new(&format!("木木木{pair}木"), level);
                text.ruby(3, 1, &[2], SIMPLE_RUBY, 1);
                text.ruby(4, 1, &[2], SIMPLE_RUBY, 2);
                units(&text.compose(
                    4.0,
                    0.0,
                    &Options {
                        kinsoku: level,
                        ..options()
                    },
                ))
            };

            assert_eq!(ruby(Kinsoku::VeryStrict), [0..3, 3..6], "{pair}");
            assert_eq!(ruby(Kinsoku::Strict), [0..4, 4..6], "{pair}");
        }
    }

    #[test]
    fn a_postfixed_abbreviation_stays_with_the_numeral_before_it() {
        for (before, after) in [
            ('五', '％'),
            ('５', '％'),
            ('〇', '％'),
            ('五', '℃'),
            ('十', '℃'),
        ] {
            assert!(
                !breaks(before, after, Kinsoku::VeryStrict)
                    && !breaks(before, after, Kinsoku::Strict),
                "{before}{after}"
            );
        }

        assert!(breaks('五', '％', Kinsoku::Loose) && !breaks('五', '℃', Kinsoku::Loose));
        assert!(breaks('木', '％', Kinsoku::VeryStrict) && breaks('木', '℃', Kinsoku::VeryStrict));

        let text = Sample::new("木木木木木木木木木五％木木", Kinsoku::VeryStrict);
        assert_eq!(units(&text.compose(10.0, 0.0, &options())), [0..9, 9..13]);

        let text = Sample::new("木木木木木木木木木木％木", Kinsoku::VeryStrict);
        let mut lines = text.compose(10.0, 0.0, &options());

        assert_eq!(units(&lines), [0..10, 10..12]);

        ParagraphComposer::new(&text.paragraph, &text.items, &options()).audit(&mut lines);
        #[cfg(feature = "tools")]
        assert!(lines.iter().all(|line| !line.audit.prohibited_start));

        let text = Sample::new("あ五％いうえお", Kinsoku::VeryStrict);
        let lines = text.compose(5.5, 0.0, &options());

        assert_close(
            &[lines[0].pens[2] - lines[0].pens[1], lines[0].width],
            &[1.0, 5.5],
        );
    }

    #[test]
    fn the_loose_level_breaks_after_a_middle_dot_or_percent_sign_as_after_a_hyphen() {
        for mark in ['〜', '・', '％', '%'] {
            assert!(
                breaks(mark, '！', Kinsoku::Loose) && !breaks(mark, '！', Kinsoku::Strict),
                "{mark}"
            );
            assert!(
                !breaks(mark, '」', Kinsoku::Loose)
                    && !breaks(mark, '。', Kinsoku::Loose)
                    && !breaks('「', mark, Kinsoku::Loose),
                "{mark}"
            );
        }

        let text = Sample::new("木木木木木木木木木％！木木", Kinsoku::Loose);

        assert_eq!(
            units(&text.compose(
                10.0,
                0.0,
                &Options {
                    kinsoku: Kinsoku::Loose,
                    ..options()
                }
            )),
            [0..10, 10..13]
        );
    }

    #[test]
    fn a_space_with_no_width_at_a_line_end_takes_no_expansion_before_it() {
        let mut text = Sample::new("木木木木木木ab cdefghijk木", Kinsoku::VeryStrict);

        for (item, k) in text.items[6..18].iter_mut().zip(6..) {
            item.class = if k == 8 { WESTERN_SPACE } else { WESTERN };
        }

        let lines = text.compose(10.0, 0.0, &options());

        assert_eq!(units(&lines)[0], 0..9);
        assert_close(&[lines[0].pens[7] + 1.0, lines[0].width], &[10.0, 10.0]);
    }

    fn compose_mono_ruby(line_text: &str, at: usize, overhang: Overhang) -> (Sample, ComposedLine) {
        let mut text = Sample::new(line_text, Kinsoku::VeryStrict);
        text.ruby(at, 1, &[4], SIMPLE_RUBY, 1);
        let line = text
            .compose(
                20.0,
                0.0,
                &Options {
                    overhang,
                    ..options()
                },
            )
            .remove(0);

        (text, line)
    }

    #[test]
    fn long_vertical_mono_ruby_prefers_the_following_kana_in_figure_122() {
        for (body, base, reading, width) in [
            ("の木に", 1.0, 1.0, 3.0),
            ("字木に", 1.0, 1.0, 3.0),
            ("の木字", 1.0, 0.5, 3.0),
            ("字木字", 1.25, 1.0, 3.5),
        ] {
            let mut text = Sample::new(body, Kinsoku::VeryStrict);
            text.ruby(1, 1, &[3], SIMPLE_RUBY, 1);
            let line = text
                .compose(
                    20.0,
                    0.0,
                    &Options {
                        mono_ruby: MonoRuby::KatatsukiPreferAfter,
                        ..options()
                    },
                )
                .remove(0);
            assert_close(
                &[text.part(&line, 1, 0), text.part(&line, 1, 1), line.width],
                &[base, reading, width],
            );
        }

        let mut text = Sample::new("の木に", Kinsoku::VeryStrict);
        text.ruby(1, 1, &[1], SIMPLE_RUBY, 1);
        let line = text
            .compose(
                20.0,
                0.0,
                &Options {
                    mono_ruby: MonoRuby::KatatsukiPreferAfter,
                    ..options()
                },
            )
            .remove(0);
        assert_close(&[text.part(&line, 1, 1)], &[1.0]);
    }

    #[test]
    fn the_two_group_distributions_follow_figures_124_to_128() {
        for (distribution, head, step, short_base, long_base) in [
            (
                RubyDistribution::SpaceAround,
                1.0 / 12.0,
                1.0 / 6.0,
                1.125,
                2.375,
            ),
            (RubyDistribution::SpaceBetween, 0.0, 0.25, 1.0, 2.5),
        ] {
            let options = Options {
                ruby_distribution: distribution,
                ..options()
            };
            let mut text = Sample::new("木木", Kinsoku::VeryStrict);
            text.ruby(0, 2, &[3], SIMPLE_RUBY, 1);
            let line = text.compose(20.0, 0.0, &options).remove(0);
            assert_close(
                &[
                    text.part(&line, 0, 2),
                    text.part(&line, 0, 3),
                    text.part(&line, 0, 4),
                ],
                &[head, head + step, head + 2.0 * step],
            );

            let mut text = Sample::new("字木木字", Kinsoku::VeryStrict);
            text.ruby(1, 2, &[5], SIMPLE_RUBY, 1);
            let line = text.compose(20.0, 0.0, &options).remove(0);
            assert_close(
                &[
                    text.part(&line, 1, 0),
                    text.part(&line, 1, 1) + 1.0,
                    line.width,
                ],
                &[short_base, long_base, 4.5],
            );
        }

        let mut text = Sample::new("木木木木木木木", Kinsoku::VeryStrict);
        text.ruby(0, 7, &[2], SIMPLE_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options()).remove(0);
        assert_close(
            &[text.part(&line, 0, 7), text.part(&line, 0, 8) + 1.0],
            &[0.5, 6.5],
        );
    }

    #[test]
    fn half_a_ruby_em_can_extend_over_ideographs_and_kana_in_figure_139() {
        for body in ["字木字", "の木に", "カ木ナ"] {
            let (text, line) = compose_mono_ruby(body, 1, Overhang::HalfRuby);
            assert_close(
                &[text.part(&line, 1, 0), text.part(&line, 1, 1), line.width],
                &[1.25, 0.75, 3.5],
            );
        }
    }

    #[test]
    fn the_two_line_edge_alignments_follow_figures_141_and_142() {
        for (ruby_edge, head, tail) in [(RubyEdge::Base, 0.0, 0.5), (RubyEdge::Reading, 0.25, 0.25)]
        {
            let options = Options {
                ruby_edge,
                ..options()
            };
            let mut text = Sample::new("木字", Kinsoku::VeryStrict);
            text.ruby(0, 1, &[3], SIMPLE_RUBY, 1);
            let line = text.compose(20.0, 0.0, &options).remove(0);
            assert_close(
                &[text.part(&line, 0, 0), text.part(&line, 0, 1)],
                &[head, 0.0],
            );

            let mut text = Sample::new("字木字字", Kinsoku::VeryStrict);
            text.ruby(1, 1, &[3], SIMPLE_RUBY, 1);
            let line = text.compose(2.5, 0.0, &options).remove(0);
            assert_eq!(line.units, 0..2);
            assert_close(
                &[text.part(&line, 1, 0), text.part(&line, 1, 1)],
                &[1.0 + tail, 1.0],
            );
        }
    }

    #[test]
    fn a_compound_can_use_group_placement_for_long_readings_as_in_figure_130() {
        let options = Options {
            jukugo: Jukugo::Group,
            ..options()
        };
        let mut text = Sample::new("字木木字", Kinsoku::VeryStrict);
        text.ruby(1, 2, &[1, 4], JUKUGO_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options).remove(0);
        assert_close(
            &[
                text.part(&line, 1, 0),
                text.part(&line, 2, 2),
                text.part(&line, 1, 1),
                text.part(&line, 2, 3),
                line.width,
            ],
            &[1.125, 2.375, 1.0, 1.5, 4.5],
        );
        let mut text = Sample::new("木木木", Kinsoku::VeryStrict);
        text.ruby(0, 3, &[1, 3, 1], JUKUGO_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options).remove(0);
        assert_close(
            &[
                text.part(&line, 0, 1),
                text.part(&line, 1, 3),
                text.part(&line, 2, 7),
                line.width,
            ],
            &[0.05, 0.65, 2.45, 3.0],
        );

        let mut text = Sample::new("木木", Kinsoku::VeryStrict);
        text.ruby(0, 2, &[1, 2], JUKUGO_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options).remove(0);
        assert_close(
            &[text.part(&line, 0, 1), text.part(&line, 1, 3)],
            &[0.25, 1.0],
        );
    }

    #[test]
    fn example_14_ruby_overhangs_kana_on_both_sides() {
        let (text, line) = compose_mono_ruby("の掌に", 1, Overhang::Jlreq);

        assert_close(&line.pens, &[0.0, 1.0, 2.0]);
        assert_close(
            &[text.part(&line, 1, 0), text.part(&line, 1, 1)],
            &[1.0, 0.5],
        );
    }

    #[test]
    fn ruby_overhangs_a_middle_dot_by_its_space_and_half_a_ruby_em() {
        let mut text = Sample::new("あ・漢・い", Kinsoku::VeryStrict);
        text.ruby(2, 1, &[4], SIMPLE_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options()).remove(0);
        assert_close(&line.pens, &[0.0, 1.25, 2.0, 3.25, 4.0]);
        assert_close(&[text.part(&line, 2, 1)], &[1.5]);
    }

    #[test]
    fn katatsuki_puts_a_short_mono_ruby_reading_at_the_head_of_its_base_and_leaves_the_rest_centered()
     {
        let katatsuki = Options {
            mono_ruby: MonoRuby::Katatsuki,
            ..options()
        };
        let mut text = Sample::new("あ木い木う漢字え", Kinsoku::VeryStrict);
        text.ruby(5, 2, &[1], SIMPLE_RUBY, 3);
        text.ruby(3, 1, &[4], SIMPLE_RUBY, 2);
        text.ruby(1, 1, &[1], SIMPLE_RUBY, 1);

        let reading = |text: &Sample, line: &ComposedLine, k: usize| {
            text.part(line, k, text.items[k].readings.start)
        };
        let centered = text.compose(20.0, 0.0, &options()).remove(0);
        let line = text.compose(20.0, 0.0, &katatsuki).remove(0);

        assert_close(&line.pens, &centered.pens);
        assert_close(
            &[reading(&text, &centered, 1), reading(&text, &line, 1)],
            &[1.25, 1.0],
        );
        assert_close(
            &[reading(&text, &centered, 3), reading(&text, &line, 3)],
            &[2.5, 2.5],
        );
        assert_close(
            &[reading(&text, &centered, 5), reading(&text, &line, 5)],
            &[5.75, 5.75],
        );
    }

    #[test]
    fn short_jukugo_readings_follow_mono_alignment_even_across_a_break() {
        let shoulder = Options {
            mono_ruby: MonoRuby::Katatsuki,
            ..options()
        };
        for (word, second) in [("畏怖", 1), ("杞憂", 2)] {
            let mut text = Sample::new(word, Kinsoku::VeryStrict);
            text.ruby(0, 2, &[1, second], JUKUGO_RUBY, 9);
            for width in [2.0, 1.0] {
                let middle = text.compose(width, 0.0, &options());
                let top = text.compose(width, 0.0, &shoulder);
                assert_eq!(units(&top), units(&middle));
                assert_eq!(top.len(), (2.0 / width) as usize);
                for (a, b) in middle.iter().zip(&top) {
                    assert_close(&a.pens, &b.pens);
                    for i in a.units.clone() {
                        let base = text.items[i].bases.start;
                        let reading = text.items[i].readings.start;
                        let inset = (1.0 - text.items[i].reading_length) / 2.0;
                        assert_close(
                            &[
                                text.part(a, i, reading) - text.part(a, i, base),
                                text.part(b, i, reading) - text.part(b, i, base),
                            ],
                            &[inset, 0.0],
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn example_15_ruby_does_not_overhang_kanji() {
        let (text, line) = compose_mono_ruby("右掌に", 1, Overhang::Jlreq);

        assert_close(&line.pens, &[0.0, 1.0, 2.5]);
        assert_close(
            &[text.part(&line, 1, 0), text.part(&line, 1, 1)],
            &[1.5, 1.0],
        );
    }

    #[test]
    fn example_16_spaces_only_overhang_adds_room_on_both_sides() {
        let (text, line) = compose_mono_ruby("の掌に", 1, Overhang::Spaces);

        assert_close(&line.pens, &[0.0, 1.0, 3.0]);
        assert_close(
            &[text.part(&line, 1, 0), text.part(&line, 1, 1)],
            &[1.5, 1.0],
        );
    }

    #[test]
    fn example_17_short_group_ruby_is_spread_one_two_one() {
        let mut text = Sample::new("明日", Kinsoku::VeryStrict);
        text.ruby(0, 2, &[3], SIMPLE_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options()).remove(0);
        let at: Vec<f32> = (0..3)
            .map(|j| text.part(&line, 0, 2 + j) + 0.5 * j as f32)
            .collect();

        assert_close(
            &at,
            &[
                1.0 / 12.0,
                1.0 / 12.0 + 0.5 + 1.0 / 6.0,
                1.0 / 12.0 + 1.0 + 1.0 / 3.0,
            ],
        );
        assert_close(&[at[2] + 0.5], &[2.0 - 1.0 / 12.0]);
    }

    #[test]
    fn a_western_reading_or_base_is_set_solid_inside_its_ruby() {
        let mut text = Sample::new("東京都", Kinsoku::VeryStrict);
        text.ruby(0, 3, &[3], SIMPLE_RUBY, 1);
        text.items[0].has_western_reading = true;
        let line = text.compose(20.0, 0.0, &options()).remove(0);
        let at: Vec<f32> = (0..3)
            .map(|j| text.part(&line, 0, 3 + j) + 0.5 * j as f32)
            .collect();

        assert_close(&at, &[0.75, 1.25, 1.75]);

        let mut text = Sample::new("一ABC二", Kinsoku::VeryStrict);
        text.ruby(1, 3, &[9], SIMPLE_RUBY, 1);
        text.items[1].has_western_base = true;
        let line = text.compose(20.0, 0.0, &options()).remove(0);
        let at: Vec<f32> = (0..3)
            .map(|j| text.part(&line, 1, j as u32) + j as f32)
            .collect();

        assert_close(&at, &[1.75, 2.75, 3.75]);
    }

    #[test]
    fn a_long_group_ruby_at_a_line_edge_puts_its_end_base_on_the_edge_and_spaces_the_bases_equally()
    {
        let mut text = Sample::new("明日一", Kinsoku::VeryStrict);
        text.ruby(0, 2, &[6], SIMPLE_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options()).remove(0);

        assert_close(
            &[
                text.part(&line, 0, 0),
                text.part(&line, 0, 1) + 1.0,
                line.pens[1],
            ],
            &[0.0, 1.5, 3.0],
        );

        let mut text = Sample::new("一明日二三四", Kinsoku::VeryStrict);
        text.ruby(1, 2, &[6], SIMPLE_RUBY, 1);
        let lines = text.compose(4.0, 0.0, &options());

        assert_eq!(units(&lines)[0], 0..2);
        assert_close(
            &[text.part(&lines[0], 1, 0), text.part(&lines[0], 1, 1) + 1.0],
            &[1.5, 3.0],
        );
    }

    #[test]
    fn a_short_last_line_s_end_is_not_a_line_end_for_ruby() {
        let mut text = Sample::new("あ漢", Kinsoku::VeryStrict);
        text.ruby(1, 1, &[3], SIMPLE_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options()).remove(0);

        assert_close(
            &[text.part(&line, 1, 0), text.part(&line, 1, 1)],
            &[1.0, 0.75],
        );

        let line = text
            .compose(
                20.0,
                0.0,
                &Options {
                    justifies_last: true,
                    ..options()
                },
            )
            .remove(0);

        assert_close(&[text.part(&line, 1, 1) - text.part(&line, 1, 0)], &[-0.5]);
    }

    #[test]
    fn example_18_long_group_ruby_overhangs_kana_or_spreads_its_base() {
        let mut text = Sample::new("我が相棒だ", Kinsoku::VeryStrict);
        text.ruby(2, 2, &[5], SIMPLE_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options()).remove(0);

        assert_close(&line.pens, &[0.0, 1.0, 2.0, 4.0]);
        assert_close(
            &[
                text.part(&line, 2, 0),
                text.part(&line, 2, 1) + 1.0,
                text.part(&line, 2, 2),
            ],
            &[2.0, 3.0, 1.75],
        );

        let mut text = Sample::new("我相棒我", Kinsoku::VeryStrict);
        text.ruby(1, 2, &[5], SIMPLE_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options()).remove(0);

        assert_close(&line.pens, &[0.0, 1.0, 3.5]);
        assert_close(
            &[
                text.part(&line, 1, 0),
                text.part(&line, 1, 1) + 1.0,
                text.part(&line, 1, 2),
            ],
            &[1.125, 2.375, 1.0],
        );
    }

    #[test]
    fn example_19_ruby_at_line_start_keeps_its_base_on_the_edge() {
        let (text, line) = compose_mono_ruby("掌に", 0, Overhang::Jlreq);

        assert_close(&line.pens, &[0.0, 1.5]);
        assert_close(
            &[text.part(&line, 0, 0), text.part(&line, 0, 1)],
            &[0.0, 0.0],
        );

        let (_, line) = compose_mono_ruby("掌漢", 0, Overhang::Jlreq);
        assert_close(&line.pens, &[0.0, 2.0]);
    }

    #[test]
    fn example_20_jukugo_reading_overhangs_the_next_base_of_its_compound() {
        let mut text = Sample::new("凝視", Kinsoku::VeryStrict);
        text.ruby(0, 2, &[3, 1], JUKUGO_RUBY, 9);
        let line = text.compose(20.0, 0.0, &options()).remove(0);

        assert_close(&line.pens, &[0.0, 1.0]);
        assert_close(
            &[text.part(&line, 0, 1), text.part(&line, 1, 5)],
            &[0.0, 1.5],
        );

        let lines = text.compose(1.0, 0.0, &options());

        assert_eq!(units(&lines), [0..1, 1..2]);
        assert_close(
            &[text.part(&lines[0], 0, 1), text.part(&lines[1], 1, 5)],
            &[0.0, 0.25],
        );
    }

    #[test]
    fn a_jukugo_reading_overhangs_the_next_base_by_one_ruby_em_and_expands_for_the_rest() {
        let mut text = Sample::new("一承知字二", Kinsoku::VeryStrict);
        text.ruby(1, 3, &[4, 1, 1], JUKUGO_RUBY, 9);
        let line = text.compose(20.0, 0.0, &options()).remove(0);

        assert_close(&line.pens, &[0.0, 1.0, 2.5, 3.5, 4.5]);
        assert_close(
            &[
                text.part(&line, 1, 0),
                text.part(&line, 1, 1),
                text.part(&line, 2, 6),
                text.part(&line, 3, 8),
            ],
            &[1.25, 1.0, 3.0, 3.75],
        );

        let mut text = Sample::new("一境界の", Kinsoku::VeryStrict);
        text.ruby(1, 2, &[3, 2], JUKUGO_RUBY, 9);
        let line = text.compose(20.0, 0.0, &options()).remove(0);

        assert_close(&line.pens, &[0.0, 1.0, 2.0, 3.0]);
        assert_close(
            &[text.part(&line, 1, 1), text.part(&line, 2, 5)],
            &[1.0, 2.5],
        );
    }

    #[test]
    fn example_21_tate_chu_yoko_is_one_solid_em() {
        let mut text = Sample::new("第x回", Kinsoku::VeryStrict);
        text.items[1].class = TATE_CHU_YOKO;
        let line = text.compose(20.0, 0.0, &options()).remove(0);
        assert_close(&line.pens, &[0.0, 1.0, 2.0]);
    }

    #[test]
    fn example_22_western_words_get_an_adjustable_quarter_em() {
        let mut text = Sample::new("これはWebの話", Kinsoku::VeryStrict);

        for item in &mut text.items[3..6] {
            item.class = classify(item.first_char, true, false);
            item.advance = 0.6;
        }

        let line = text.compose(20.0, 0.0, &options()).remove(0);
        assert_close(&line.pens, &[0.0, 1.0, 2.0, 3.25, 3.85, 4.45, 5.3, 6.3]);

        let glue = glue_between(&text.items[2], &text.items[3], &options());
        assert_close(
            &[glue.reduction[0].amount, glue.expansion.amount],
            &[0.125, 0.25],
        );

        assert_eq!(
            (glue.reduction[0].step, glue.expansion.step),
            (reduce::JAPANESE_AND_WESTERN, expand::JAPANESE_AND_WESTERN)
        );

        let lines = text.compose(3.0, 0.0, &options());
        assert_eq!(lines[1].units.start, 3);
        assert_close(&[lines[1].pens[0]], &[0.0]);
    }

    #[test]
    fn a_western_dividing_mark_beside_japanese_text_takes_no_quarter_em() {
        let mut text = Sample::new("まさか!?」とWeb?", Kinsoku::VeryStrict);

        for k in [3, 4, 7, 8, 9, 10] {
            text.items[k].class = WESTERN;
            text.items[k].advance = 0.5;
        }

        let line = text.compose(20.0, 0.0, &options()).remove(0);
        assert_close(
            &line.pens,
            &[0.0, 1.0, 2.0, 3.0, 3.5, 4.0, 5.0, 6.25, 6.75, 7.25, 7.75],
        );

        let glue = glue_between(&text.items[2], &text.items[3], &options());
        assert_close(
            &[glue.reduction[0].amount, glue.expansion.amount],
            &[0.0, 0.0],
        );
    }

    #[test]
    fn example_24_paragraph_start_bracket_follows_the_bracket_setting() {
        let text = Sample::new("「おはよう」", Kinsoku::VeryStrict);

        for (bracket, at) in [
            (Bracket::Novel, 0.5),
            (Bracket::Book, 1.0),
            (Bracket::FullWidth, 1.5),
        ] {
            let line = text
                .compose(
                    20.0,
                    1.0,
                    &Options {
                        bracket,
                        ..options()
                    },
                )
                .remove(0);
            assert_close(&[line.pens[0], line.pens[1]], &[at, at + 0.5]);
        }

        let text = Sample::new("あいう「おはよう」", Kinsoku::VeryStrict);

        for (bracket, at) in [
            (Bracket::Novel, 0.0),
            (Bracket::Book, 0.0),
            (Bracket::FullWidth, 0.5),
        ] {
            let lines = text.compose(
                3.0,
                0.0,
                &Options {
                    bracket,
                    ..options()
                },
            );
            assert_close(&[lines[1].pens[0]], &[at]);
        }
    }

    #[test]
    fn example_25_an_ideographic_space_indent_is_content() {
        let text = Sample::new("　あいう", Kinsoku::VeryStrict);
        let line = text.compose(4.0, 0.0, &options()).remove(0);
        assert_close(&line.pens, &[0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn touching_readings_do_not_share_a_kana() {
        let mut text = Sample::new("掌の掌", Kinsoku::VeryStrict);
        text.ruby(2, 1, &[4], SIMPLE_RUBY, 2);
        text.ruby(0, 1, &[4], SIMPLE_RUBY, 1);
        let line = text.compose(20.0, 0.0, &options()).remove(0);

        assert_close(&line.pens, &[0.0, 1.5, 2.5]);
        assert_close(
            &[text.part(&line, 2, 0), text.part(&line, 2, 1)],
            &[3.0, 2.5],
        );
    }

    #[test]
    fn a_one_character_last_line_is_pulled_back_when_reduction_absorbs_it() {
        let text = Sample::new("あ、「い」うえお", Kinsoku::VeryStrict);
        let lines = text.compose(6.5, 0.0, &options());
        assert_eq!(units(&lines), vec![0..8]);
        assert_close(&[lines[0].width], &[6.5]);
    }

    #[test]
    fn the_four_levels_relax_only_the_pairs_in_appendix_c3() {
        let levels = [
            Kinsoku::Newspaper,
            Kinsoku::Loose,
            Kinsoku::Strict,
            Kinsoku::VeryStrict,
        ];
        for (before, after, last) in [
            ('木', '々', 3),
            ('カ', 'ー', 3),
            ('木', 'ぁ', 3),
            ('木', 'ッ', 3),
            ('木', '・', 2),
            ('五', '％', 2),
            ('…', '…', 2),
            ('‥', '‥', 2),
            ('木', '‐', 2),
            ('木', '！', 1),
            ('木', '？', 1),
            ('木', '：', 1),
            ('木', 'ゝ', 1),
            ('五', '℃', 1),
            ('￥', '五', 1),
            ('―', '―', 1),
            ('—', '—', 1),
            ('木', '。', 0),
            ('木', '、', 0),
            ('木', '」', 0),
            ('「', '木', 0),
            ('「', '！', 0),
            ('・', '。', 0),
            ('・', '、', 0),
            ('・', '」', 0),
            ('〳', '〵', 0),
            ('〴', '〵', 0),
        ] {
            for (i, level) in levels.into_iter().enumerate() {
                assert_eq!(
                    breaks(before, after, level),
                    i < last,
                    "{before}{after} {level:?}"
                );
            }
        }
    }

    #[test]
    fn turning_off_expansion_preserves_legal_compression() {
        let text = Sample::new("あ、「い」うえお", Kinsoku::VeryStrict);
        let lines = text.compose(
            6.0,
            0.0,
            &Options {
                justifies: false,
                ..options()
            },
        );
        assert_eq!(units(&lines), [0..7, 7..8]);
        assert_close(&lines[0].pens, &[0.0, 1.0, 1.75, 2.25, 3.25, 4.0, 5.0]);
    }

    #[test]
    fn punctuation_at_line_end_matches_figures_76_to_79() {
        for (mark, standard, jis, solid) in [
            ('。', 2.0, 2.0, 1.5),
            ('、', 2.0, 1.5, 1.5),
            ('」', 2.0, 1.5, 1.5),
            ('・', 2.0, 1.75, 2.0),
        ] {
            let text = Sample::new(&format!("木{mark}"), Kinsoku::VeryStrict);
            for (line_end, width) in [
                (LineEnd::Standard, standard),
                (LineEnd::Jis4051, jis),
                (LineEnd::Solid, solid),
            ] {
                let line = text
                    .compose(
                        5.0,
                        0.0,
                        &Options {
                            line_end,
                            ..options()
                        },
                    )
                    .remove(0);
                assert_close(&[line.width], &[width]);
            }
        }
        let text = Sample::new("木木。木木", Kinsoku::VeryStrict);
        for (line_end, end) in [
            (LineEnd::Standard, 3),
            (LineEnd::Jis4051, 1),
            (LineEnd::Solid, 3),
        ] {
            let lines = text.compose(
                2.5,
                0.0,
                &Options {
                    line_end,
                    hanging: false,
                    ..options()
                },
            );
            assert_eq!(lines[0].units.end, end, "{line_end:?}");
            assert!(lines[0].width <= 2.5 + EPS);
        }
    }

    #[test]
    fn jukugo_fills_internal_room_before_using_adjacent_kana() {
        for (counts, expected) in [
            (vec![1, 3], vec![1.0, 1.5]),
            (vec![3, 1], vec![1.0, 2.5]),
            (vec![3, 2, 1], vec![1.0, 2.5, 3.5]),
            (vec![1, 2, 3], vec![1.0, 1.5, 2.5]),
            (vec![3, 2], vec![1.0, 2.5]),
            (vec![2, 3], vec![1.0, 2.0]),
            (vec![3, 3], vec![0.5, 2.0]),
        ] {
            let mut text = Sample::new(
                &format!("の{}に", "木".repeat(counts.len())),
                Kinsoku::VeryStrict,
            );
            text.ruby(1, counts.len(), &counts, JUKUGO_RUBY, 1);
            let line = text.compose(20.0, 0.0, &options()).remove(0);
            let positions: Vec<f32> = (1..=counts.len())
                .map(|k| text.part(&line, k, text.items[k].readings.start))
                .collect();
            assert_close(&positions, &expected);
            assert_close(&[line.width], &[2.0 + counts.len() as f32]);
        }
    }

    #[test]
    fn only_long_jukugo_bases_gain_space_in_figures_328_to_333() {
        for (input, counts, expected) in [
            ("花木木花", vec![3, 2], vec![1.25, 2.5]),
            ("の木木花", vec![1, 4], vec![1.0, 2.25]),
            ("の木木花", vec![3, 3], vec![1.125, 2.375]),
            ("花木木の", vec![4, 2], vec![1.25, 2.5]),
            ("花木木木花", vec![2, 3, 3], vec![1.0, 2.25, 3.75]),
            ("花木木木花", vec![3, 2, 3], vec![1.25, 2.5, 3.75]),
            (
                "の木木木花",
                vec![3, 3, 3],
                vec![7.0 / 6.0, 2.5, 23.0 / 6.0],
            ),
            ("花木木木花", vec![3, 3, 3], vec![1.25, 2.75, 4.25]),
        ] {
            let mut text = Sample::new(input, Kinsoku::VeryStrict);
            text.ruby(1, counts.len(), &counts, JUKUGO_RUBY, 1);
            let line = text.compose(20.0, 0.0, &options()).remove(0);
            let positions: Vec<f32> = (1..=counts.len())
                .map(|k| text.part(&line, k, text.items[k].bases.start))
                .collect();
            assert_close(&positions, &expected);
        }
    }

    #[test]
    fn unjustified_lines_are_never_expanded() {
        let text = Sample::new("あのちょっと", Kinsoku::VeryStrict);
        let lines = text.compose(
            3.0,
            0.0,
            &Options {
                justifies: false,
                ..options()
            },
        );

        assert_eq!(units(&lines)[0], 0..2);
        assert_close(&lines[0].pens, &[0.0, 1.0]);

        let text = Sample::new("あいうえお。かき", Kinsoku::VeryStrict);
        let lines = text.compose(
            5.0,
            0.0,
            &Options {
                justifies: false,
                ..options()
            },
        );

        assert!(lines[0].hangs);
    }

    #[test]
    fn a_trailing_space_never_makes_a_line_of_its_own() {
        let mut text = Sample::new("あいうえお。 ", Kinsoku::VeryStrict);
        text.items[6].class = WESTERN_SPACE;
        let lines = text.compose(5.0, 0.0, &options());

        assert_eq!(units(&lines), vec![0..7]);
        assert!(lines[0].hangs);
        assert_close(&lines[0].pens, &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 5.5]);
    }

    #[test]
    fn nothing_with_width_never_makes_a_line_of_its_own_before_an_overfull_item() {
        let mut text = Sample::new("漢漢あ", Kinsoku::VeryStrict);
        (text.items[0].advance, text.items[1].advance) = (0.0, 6.0);
        let lines = text.compose(5.0, 0.0, &options());
        assert_eq!(units(&lines), [0..2, 2..3]);
        assert!(lines[0].overflows);
    }

    #[test]
    fn an_overfull_line_keeps_its_brackets_rather_than_break_a_line_start_or_end_rule() {
        let mut text = Sample::new("あ「漢」い", Kinsoku::VeryStrict);
        text.items[2].advance = 6.0;
        let lines = text.compose(5.0, 0.0, &options());
        assert_eq!(units(&lines), [0..1, 1..4, 4..5]);
        assert!(lines[1].overflows);
    }

    #[test]
    fn justification_adds_no_space_inside_an_inseparable_sequence() {
        for pair in ["……", "‥‥", "――"] {
            let text = Sample::new(&format!("あ{pair}いうえお"), Kinsoku::VeryStrict);
            let lines = text.compose(5.5, 0.0, &options());

            assert_eq!(units(&lines)[0], 0..5);
            assert!((lines[0].width - 5.5).abs() < 1e-3);
            assert!(
                (lines[0].pens[2] - lines[0].pens[1] - 1.0).abs() < 1e-3,
                "{pair}: {:?}",
                lines[0].pens
            );
        }
    }

    #[test]
    fn the_fourth_expansion_step_evens_out_every_expandable_gap_and_adds_nothing_where_none_may_grow()
     {
        let mut text = Sample::new("あい」う漢", Kinsoku::VeryStrict);
        text.items[4].advance = 4.0;
        let lines = text.compose(6.0, 0.0, &options());

        assert_eq!(units(&lines)[0], 0..4);

        let pens = &lines[0].pens;
        let added = |k: usize, natural: f32| pens[k] - pens[k - 1] - natural;

        assert!((lines[0].width - 6.0).abs() < 1e-3);
        assert!(
            (added(1, 1.0) - added(3, 1.0)).abs() < 1e-3 && added(2, 1.0).abs() < 1e-3,
            "{pens:?}"
        );

        let mut text = Sample::new("あ」』〉漢", Kinsoku::VeryStrict);
        text.items[4].advance = 4.0;
        let lines = text.compose(6.0, 0.0, &options());

        assert_eq!(units(&lines)[0], 0..4);
        assert_close(&lines[0].pens, &[0.0, 1.0, 1.5, 2.0]);
    }

    #[test]
    fn the_fourth_expansion_step_adds_to_a_word_space_what_it_adds_to_any_other_gap() {
        let mut text = Sample::new("あいうえab cd漢", Kinsoku::VeryStrict);

        for (item, k) in text.items[4..9].iter_mut().zip(4..) {
            item.class = if k == 6 { WESTERN_SPACE } else { WESTERN };
            item.advance = 0.5;
        }

        text.items[9].advance = 9.0;
        let lines = text.compose(9.0, 0.0, &options());

        assert_eq!(units(&lines)[0], 0..9);
        assert_close(
            &lines[0].pens,
            &[0.0, 1.45, 2.9, 4.35, 6.05, 6.55, 7.05, 8.0, 8.5],
        );
    }

    #[test]
    fn the_books_reduction_keeps_the_quarter_em_between_japanese_and_western_text() {
        let mut text = Sample::new("あaいうえっ", Kinsoku::VeryStrict);
        text.items[1].class = classify('a', true, false);
        let lines = text.compose(5.0, 0.0, &options());

        assert_eq!(units(&lines)[0], 0..4);
        assert_close(&lines[0].pens, &[0.0, 1.5, 3.0, 4.0]);

        let lines = text.compose(
            5.0,
            0.0,
            &Options {
                is_books_reduction: true,
                ..options()
            },
        );

        assert_eq!(units(&lines)[0], 0..4);
        assert_close(&lines[0].pens, &[0.0, 1.25, 2.5, 4.0]);
    }

    #[test]
    fn a_run_longer_than_the_line_breaks_after_a_pair_and_is_not_overfull() {
        let text = Sample::new("あ………………い", Kinsoku::VeryStrict);
        let options = options();
        let composer = ParagraphComposer::new(&text.paragraph, &text.items, &options);
        let mut lines = composer.compose(5.0, 0.0);

        assert_eq!(units(&lines), [0..5, 5..8]);
        assert!(lines.iter().all(|line| !line.overflows));

        composer.audit(&mut lines);
        #[cfg(feature = "tools")]
        assert!(lines.iter().all(|line| !line.audit.broken_sequence));
    }

    #[test]
    fn a_sequence_longer_than_the_line_fills_the_line_it_starts_on_and_is_counted_as_overfull() {
        let text = Sample::new("あ…………………い", Kinsoku::VeryStrict);
        let options = options();
        let composer = ParagraphComposer::new(&text.paragraph, &text.items, &options);
        let mut lines = composer.compose(6.0, 0.0);

        assert_eq!(units(&lines), [0..6, 6..9]);
        assert_eq!(lines.iter().filter(|line| line.overflows).count(), 1);

        composer.audit(&mut lines);
        #[cfg(feature = "tools")]
        assert!(lines.iter().all(|line| !line.audit.broken_sequence));

        let text = Sample::new("あ………………い", Kinsoku::VeryStrict);
        assert_eq!(units(&text.compose(6.0, 0.0, &options)), [0..1, 1..7, 7..8]);
    }

    #[test]
    fn a_long_run_that_may_not_start_a_line_still_breaks_inside_the_line() {
        for run in ["！", "！？", "〜", "～", "ー", "。", "、", "」"] {
            for before in ["あ", "あいう"] {
                let run = run.repeat(24);
                let text = Sample::new(&format!("{before}{run}え"), Kinsoku::VeryStrict);
                for line in text.compose(5.0, 0.0, &options()) {
                    let end = line.pens.last().unwrap() + text.items[line.units.end - 1].advance;
                    assert!(end <= 5.5 + EPS, "{run} {line:?}");
                }
            }
        }
    }
}
