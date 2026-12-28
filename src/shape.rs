use crate::css::types::{FontVariantNumeric, LineBreak, RubyPosition, VerticalAlign, WordBreak};
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use unicode_bidi::{BidiClass, BidiInfo, Level, bidi_class};
use unicode_linebreak::{BreakClass, break_property, linebreaks};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
use unicode_width::UnicodeWidthChar;

use crate::breakable_positions::{Boundary, breakable_positions};
use crate::font::{FaceId, Fonts};
use crate::layout::{composition, jlreq};
use crate::platform::{FontShaping, TextRun};
use crate::stats::{Stage, Stats};
use crate::style::{Orientation, Style, WhiteSpace};
use crate::tree::{InlineBox, OBJECT_REPLACEMENT, Paragraph, Ruby, Span, Tree};

const MARK_SIZE: f32 = 0.5;
const SMALL_KANA_AND_LONG_MARK: &[char] = &[
    'ー', 'ぁ', 'ぃ', 'ぅ', 'ぇ', 'ぉ', 'っ', 'ゃ', 'ゅ', 'ょ', 'ゎ', 'ゕ', 'ゖ', 'ァ', 'ィ', 'ゥ',
    'ェ', 'ォ', 'ッ', 'ャ', 'ュ', 'ョ', 'ヮ', 'ヵ', 'ヶ',
];

fn is_no_line_start(ch: char) -> bool {
    matches!(
        ch,
        '、' | '。'
            | '，'
            | '．'
            | '・'
            | '：'
            | '；'
            | '？'
            | '！'
            | '‼'
            | '⁇'
            | '⁈'
            | '⁉'
            | '）'
            | '］'
            | '｝'
            | '〕'
            | '〉'
            | '》'
            | '」'
            | '』'
            | '】'
            | '〙'
            | '〗'
            | '〟'
            | '’'
            | '”'
            | '»'
            | ','
            | '.'
            | '!'
            | '?'
            | ')'
            | ']'
            | '}'
    )
}

fn is_no_line_end(ch: char) -> bool {
    matches!(
        ch,
        '（' | '［'
            | '｛'
            | '〔'
            | '〈'
            | '《'
            | '「'
            | '『'
            | '【'
            | '〘'
            | '〖'
            | '〝'
            | '‘'
            | '“'
            | '«'
            | '('
            | '['
            | '{'
    )
}
const HANGING_PUNCTUATION: &[char] = &['、', '。', '，', '．'];
const LOOSE_BEFORE: &[char] = &[
    '・', '：', '；', '･', '‼', '⁇', '⁈', '⁉', '！', '？', '°', '′', '″', '℃', '％', '‰', '￠',
    '‐', '–',
];
const LOOSE_AFTER: &[char] = &['＄', '￡', '￥', '±', '№'];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
    Base,
    Ruby,
    Mark,
}

#[derive(Clone, Debug)]
pub struct Glyph {
    pub face: FaceId,
    pub id: u32,
    pub text: Range<u32>,
    pub inline_offset: f32,
    pub block_offset: f32,
    pub shaped_offset: f32,
    pub size: f32,
    pub x_scale: f32,
    pub sideways: bool,
    pub role: Role,
    pub color: [u8; 4],
    pub is_emboldened: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stretch {
    Cjk,
    Other,
    Skip,
}

#[derive(Clone, Debug)]
pub struct Unit {
    pub text: Range<u32>,
    pub glyphs: Range<u32>,
    pub annotation_glyphs: Range<u32>,
    pub advance: f32,
    pub size: f32,
    pub annotation_size: f32,
    pub reading_extent: (f32, f32),
    pub face: FaceId,
    pub span: u32,
    pub overhang: f32,
    pub parent_end: u32,
    pub can_break_before: bool,
    pub has_soft_wrap: bool,
    pub stretch: Stretch,
    pub is_hard_break: bool,
    pub is_soft_hyphen: bool,
    pub atom: u32,
    pub atom_offset: f32,
    pub reach: f32,
    pub is_space: bool,
    pub can_hang: bool,
    pub has_ruby: bool,
    pub expands: bool,
    pub base_advance: f32,
    pub ink: (f32, f32),
    pub bidi_level: u8,
    pub paint_kerning: f32,
    pub outer_edges: (f32, f32),
}

#[derive(Clone, Debug)]
pub struct ShapedRuby {
    pub unit: u32,
    pub group: u32,
    pub reading_length: f32,
    pub bases: Range<u32>,
    pub readings: Range<u32>,
    pub has_western_base: bool,
    pub has_western_reading: bool,
}

enum ParagraphRuns {
    Small(Vec<(RunHeader, Arc<str>, SharedRun)>),
    Large(ShapedRuns),
}

impl Default for ParagraphRuns {
    fn default() -> Self {
        ParagraphRuns::Small(Vec::new())
    }
}

impl ParagraphRuns {
    fn is_empty(&self) -> bool {
        match self {
            ParagraphRuns::Small(entries) => entries.is_empty(),
            ParagraphRuns::Large(runs) => runs.len == 0,
        }
    }

    fn contains(&self, header: &RunHeader, text: &str) -> bool {
        match self {
            ParagraphRuns::Small(entries) => {
                entries.iter().any(|(h, t, _)| h == header && &**t == text)
            }
            ParagraphRuns::Large(runs) => runs.contains(header, text),
        }
    }

    fn remove(&mut self, header: &RunHeader, text: &str) -> Option<(Arc<str>, SharedRun)> {
        match self {
            ParagraphRuns::Small(entries) => {
                let pos = entries
                    .iter()
                    .position(|(h, t, _)| h == header && &**t == text)?;
                let (_, key, raw) = entries.swap_remove(pos);
                Some((key, raw))
            }
            ParagraphRuns::Large(runs) => runs.remove(header, text),
        }
    }

    fn insert(&mut self, header: RunHeader, text: Arc<str>, raw: SharedRun) {
        match self {
            ParagraphRuns::Small(entries) => {
                if let Some(entry) = entries
                    .iter_mut()
                    .find(|(h, t, _)| *h == header && **t == *text)
                {
                    entry.2 = raw;
                    return;
                }
                if entries.len() < 16 {
                    entries.push((header, text, raw));
                    return;
                }
                let mut map = ShapedRuns::default();
                for (h, t, r) in entries.drain(..) {
                    map.insert(h, t, r);
                }
                map.insert(header, text, raw);
                *self = ParagraphRuns::Large(map);
            }
            ParagraphRuns::Large(runs) => runs.insert(header, text, raw),
        }
    }
}

#[derive(Default)]
pub struct ShapedParagraph {
    pub units: Vec<Unit>,
    pub glyphs: Vec<Glyph>,
    pub parts: Vec<Range<u32>>,
    pub rubies: Vec<ShapedRuby>,
    pub reading_units: Vec<(Range<u32>, u32, f32)>,
    pub reading_atoms: Vec<(u32, u32, u32)>,
    pub(crate) annotations: composition::Annotations,
    pub input: Input,
    shaped_runs: ParagraphRuns,
}

type RawGlyph = (u32, u32, [f32; 4]);
type RunHeader = (
    FaceId,
    RunKind,
    bool,
    u32,
    FontVariantNumeric,
    Option<Arc<str>>,
);
type RunKey = (RunHeader, Arc<str>);
type SharedRun = Arc<[RawGlyph]>;

const CACHED_RUNS_LIMIT: usize = 1 << 14;

#[derive(Default)]
struct ShapedRuns {
    by_header: FxHashMap<RunHeader, FxHashMap<Arc<str>, SharedRun>>,
    len: usize,
}

impl ShapedRuns {
    fn get(&self, header: &RunHeader, text: &str) -> Option<(Arc<str>, SharedRun)> {
        if self.len == 0 {
            return None;
        }
        self.by_header
            .get(header)?
            .get_key_value(text)
            .map(|(key, value)| (key.clone(), value.clone()))
    }

    fn contains(&self, header: &RunHeader, text: &str) -> bool {
        self.len != 0
            && self
                .by_header
                .get(header)
                .is_some_and(|runs| runs.contains_key(text))
    }

    fn remove(&mut self, header: &RunHeader, text: &str) -> Option<(Arc<str>, SharedRun)> {
        if self.len == 0 {
            return None;
        }
        let removed = self.by_header.get_mut(header)?.remove_entry(text)?;
        self.len -= 1;
        Some(removed)
    }

    fn insert(&mut self, header: RunHeader, text: Arc<str>, raw: SharedRun) {
        if self
            .by_header
            .entry(header)
            .or_default()
            .insert(text, raw)
            .is_none()
        {
            self.len += 1;
        }
    }

    fn clear(&mut self) {
        self.by_header.clear();
        self.len = 0;
    }
}

#[derive(Default, PartialEq)]
pub struct Input {
    font_revision: u64,
    text: String,
    readings: String,
    spans: Vec<Span>,
    rubies: Vec<Ruby>,
    boxes: Vec<InlineBox>,
    nowrap: bool,
    atom_sizes: Vec<(f32, f32)>,
    vertical: bool,
    allows_hanging: bool,
    is_jlreq: bool,
    composition: Option<composition::Mode>,
    split_pairs: Option<jlreq::Kinsoku>,
    needs_ink: bool,
}

pub(crate) fn is_western(ch: char) -> bool {
    (ch as u32) < 0x2000
}

fn nowrap(style: &Style) -> bool {
    matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre)
}

fn needs_ink(is_jlreq: bool, source: &Paragraph, block: &Style) -> bool {
    if is_jlreq {
        source.boxes.iter().any(|inline_box| {
            matches!(
                inline_box.style.vertical_align,
                VerticalAlign::Top | VerticalAlign::Bottom
            )
        })
    } else {
        block.contains_glyphs
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum RunKind {
    Upright,
    Sideways,
    Horizontal,
    RightToLeft,
    Combined,
    Punctuation(u8),
    Atom,
    Break,
}

struct Run {
    text: Range<u32>,
    replacement: Option<char>,
    span: u32,
    face: FaceId,
    kind: RunKind,
    level: u8,
}

impl Run {
    fn display_text<'a>(&self, text: &'a str, buffer: &'a mut [u8; 4]) -> &'a str {
        match self.replacement {
            Some(ch) => ch.encode_utf8(buffer),
            None => &text[self.text.start as usize..self.text.end as usize],
        }
    }
}

#[derive(Default)]
struct Levels {
    start: u32,
    levels: Vec<u8>,
}

impl Levels {
    fn of(text: &str, spans: &[Span]) -> Levels {
        let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
            return Levels::default();
        };
        let paragraph = &text[first.text.start as usize..last.text.end as usize];
        let is_right_to_left = |ch: char| {
            if ch < '\u{0590}' || ('\u{2070}'..='\u{FB1C}').contains(&ch) {
                return false;
            }
            matches!(
                bidi_class(ch),
                BidiClass::R
                    | BidiClass::AL
                    | BidiClass::RLE
                    | BidiClass::RLO
                    | BidiClass::RLI
                    | BidiClass::FSI
            )
        };
        if !paragraph.chars().any(is_right_to_left) {
            return Levels::default();
        }

        let info = BidiInfo::new(paragraph, Some(Level::ltr()));
        Levels {
            start: first.text.start,
            levels: info.levels.iter().map(|level| level.number()).collect(),
        }
    }

    fn at(&self, offset: u32) -> u8 {
        self.levels
            .get(offset.wrapping_sub(self.start) as usize)
            .copied()
            .unwrap_or(0)
    }
}

struct Cluster {
    text: Range<u32>,
    glyphs: Range<u32>,
    advance: f32,
    kerning: f32,
    ink: (f32, f32),
}

const UPRIGHT: &[(u32, u32)] = &[
    (0xA7, 0xA7),
    (0xA9, 0xA9),
    (0xAE, 0xAE),
    (0xB6, 0xB6),
    (0xBC, 0xBE),
    (0x2C7, 0x2C7),
    (0x2CA, 0x2CB),
    (0x2D9, 0x2D9),
    (0x2E5, 0x2EB),
    (0x1100, 0x11FF),
    (0x1401, 0x167F),
    (0x18B0, 0x18FF),
    (0x2016, 0x2016),
    (0x2020, 0x2021),
    (0x2030, 0x2031),
    (0x203B, 0x203D),
    (0x2042, 0x2042),
    (0x2044, 0x2044),
    (0x2047, 0x2049),
    (0x2051, 0x2051),
    (0x2065, 0x2069),
    (0x20DD, 0x20E0),
    (0x20E2, 0x20E4),
    (0x2100, 0x2117),
    (0x2119, 0x2131),
    (0x2133, 0x213F),
    (0x2145, 0x214A),
    (0x214C, 0x214D),
    (0x214F, 0x218F),
    (0x2300, 0x2307),
    (0x230C, 0x231F),
    (0x2322, 0x232B),
    (0x237D, 0x239A),
    (0x23B4, 0x23B6),
    (0x23BA, 0x23CF),
    (0x23D1, 0x23DB),
    (0x23E2, 0x24FF),
    (0x25A0, 0x2619),
    (0x2620, 0x2767),
    (0x2776, 0x2793),
    (0x2B12, 0x2B2F),
    (0x2B4D, 0x2BFF),
    (0x2E80, 0x302F),
    (0x3031, 0xA4CF),
    (0xA960, 0xA97F),
    (0xAC00, 0xD7FF),
    (0xE000, 0xFAFF),
    (0xFE10, 0xFE1F),
    (0xFE30, 0xFE4F),
    (0xFE50, 0xFE57),
    (0xFE5F, 0xFE62),
    (0xFE67, 0xFE6F),
    (0xFF00, 0xFF0C),
    (0xFF0E, 0xFF1B),
    (0xFF1D, 0xFF1D),
    (0xFF1F, 0xFFEF),
    (0xFFF0, 0xFFF8),
    (0xFFFD, 0xFFFD),
    (0x13000, 0x1342F),
    (0x1B000, 0x1B0FF),
    (0x1D000, 0x1D1FF),
    (0x1D300, 0x1D37F),
    (0x1F000, 0x1F77F),
    (0x20000, 0x2FFFD),
    (0x30000, 0x3FFFD),
];

const EXPANSION_RANGES: &[(u32, u32)] = &[
    (0x2C7, 0x2C7),
    (0x2CA, 0x2CB),
    (0x2D9, 0x2D9),
    (0x2EA, 0x2EB),
    (0x2020, 0x2021),
    (0x2030, 0x2030),
    (0x203B, 0x203C),
    (0x2042, 0x2042),
    (0x2047, 0x2049),
    (0x2051, 0x2051),
    (0x20DD, 0x20DE),
    (0x2100, 0x2100),
    (0x2103, 0x2103),
    (0x2105, 0x2105),
    (0x2109, 0x210A),
    (0x2113, 0x2113),
    (0x2116, 0x2116),
    (0x2121, 0x2121),
    (0x212B, 0x212B),
    (0x213B, 0x213B),
    (0x2150, 0x2152),
    (0x2156, 0x215A),
    (0x2160, 0x216B),
    (0x2170, 0x217B),
    (0x217F, 0x217F),
    (0x2189, 0x2189),
    (0x2307, 0x2307),
    (0x2312, 0x2312),
    (0x23BE, 0x23CC),
    (0x23CE, 0x23CE),
    (0x2423, 0x2423),
    (0x2460, 0x2492),
    (0x249C, 0x24FF),
    (0x25A0, 0x25A2),
    (0x25AA, 0x25AB),
    (0x25B1, 0x25B3),
    (0x25B6, 0x25B7),
    (0x25BC, 0x25BD),
    (0x25C0, 0x25C1),
    (0x25C6, 0x25C7),
    (0x25C9, 0x25C9),
    (0x25CB, 0x25CC),
    (0x25CE, 0x25D3),
    (0x25E2, 0x25E6),
    (0x25EF, 0x25EF),
    (0x2600, 0x2603),
    (0x2605, 0x2606),
    (0x260E, 0x260E),
    (0x2616, 0x2617),
    (0x2640, 0x2640),
    (0x2642, 0x2642),
    (0x2660, 0x266F),
    (0x2672, 0x267D),
    (0x26A0, 0x26A0),
    (0x26BD, 0x26BE),
    (0x2713, 0x2713),
    (0x271A, 0x271A),
    (0x273F, 0x2740),
    (0x2756, 0x2756),
    (0x2776, 0x277F),
    (0x2B1A, 0x2B1A),
    (0x2E80, 0x2FDF),
    (0x2FF0, 0x302F),
    (0x3031, 0x312F),
    (0x3190, 0x31EF),
    (0x3200, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xF860, 0xF862),
    (0xF900, 0xFAFF),
    (0xFE10, 0xFE12),
    (0xFE19, 0xFE19),
    (0xFE30, 0xFE4F),
    (0xFF00, 0xFF0C),
    (0xFF0E, 0xFF1A),
    (0xFF1D, 0xFF1D),
    (0xFF1F, 0xFFEF),
    (0x1F100, 0x1F100),
    (0x1F110, 0x1F129),
    (0x1F130, 0x1F149),
    (0x1F150, 0x1F169),
    (0x1F170, 0x1F189),
    (0x1F200, 0x1F6C5),
    (0x20000, 0x2A6DF),
    (0x2A700, 0x2EE5F),
    (0x2F800, 0x2FA1F),
    (0x30000, 0x323AF),
];

fn is_upright(ch: char) -> bool {
    let cp = ch as u32;
    if (0x3031..=0xA4CF).contains(&cp) {
        return true;
    }
    if cp < 0xA7 {
        return false;
    }
    is_in_ranges(UPRIGHT, ch)
}

pub(crate) fn is_mark(ch: char) -> bool {
    if ch < '\u{0300}'
        || ('\u{3000}'..='\u{3029}').contains(&ch)
        || ('\u{3041}'..='\u{3096}').contains(&ch)
        || ('\u{30A1}'..='\u{30FA}').contains(&ch)
        || ('\u{3400}'..='\u{9FFF}').contains(&ch)
        || ('\u{FF01}'..='\u{FF5E}').contains(&ch)
    {
        return false;
    }

    matches!(
        ch.general_category(),
        GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark
    )
}

fn starts_with_mark(text: &str) -> bool {
    text.chars().next().is_some_and(is_mark)
}

fn is_in_set(set: &[char], ch: char) -> bool {
    set.contains(&ch)
}

fn is_in_ranges(table: &[(u32, u32)], ch: char) -> bool {
    let code_point = ch as u32;
    let k = table.partition_point(|&(_, high)| high < code_point);
    k < table.len() && table[k].0 <= code_point
}

type KernPair = (FaceId, char, char, bool, Option<Arc<str>>);

pub struct Shaper {
    pub(crate) fonts: Fonts,
    pub vertical: bool,
    pub allows_hanging: bool,
    pub is_jlreq: bool,
    pub(crate) composition: Option<composition::Mode>,
    pub(crate) split_pairs: Option<jlreq::Kinsoku>,
    needs_ink: bool,
    pub atom_sizes: Vec<(f32, f32)>,
    clusters: Vec<Cluster>,
    base_parts: Vec<(Range<u32>, u32)>,
    kern_pairs: FxHashMap<KernPair, f32>,
    vertical_forms: FxHashMap<(FaceId, char), bool>,
    ideographic_advances: FxHashMap<(FaceId, u32), f32>,
    font_shaping: FontShaping,
    previous_runs: ParagraphRuns,
    shaped_runs: ParagraphRuns,
    cached_runs: ShapedRuns,
    tree_splits: FxHashMap<(Role, u32), (bool, Vec<Run>)>,
    tree_runs_cached: bool,
    kerning: Vec<(f32, f32)>,
    cluster_groups: Vec<(usize, u32, u32)>,
    cluster_starts: Vec<Option<u32>>,
    boundaries: Vec<Boundary>,
    wrapping: Vec<bool>,
    pub stats: Stats,
}

impl Shaper {
    pub fn new(fonts: Fonts, vertical: bool, allows_hanging: bool) -> Self {
        Shaper {
            fonts,
            vertical,
            allows_hanging,
            is_jlreq: false,
            composition: None,
            split_pairs: None,
            needs_ink: false,
            atom_sizes: Vec::new(),
            clusters: Vec::new(),
            base_parts: Vec::new(),
            kern_pairs: FxHashMap::default(),
            vertical_forms: FxHashMap::default(),
            ideographic_advances: FxHashMap::default(),
            font_shaping: FontShaping::default(),
            previous_runs: ParagraphRuns::default(),
            shaped_runs: ParagraphRuns::default(),
            cached_runs: ShapedRuns::default(),
            tree_splits: FxHashMap::default(),
            tree_runs_cached: false,
            kerning: Vec::new(),
            cluster_groups: Vec::new(),
            cluster_starts: Vec::new(),
            boundaries: Vec::new(),
            wrapping: Vec::new(),
            stats: Stats::default(),
        }
    }

    pub fn fonts(&self) -> &Fonts {
        &self.fonts
    }

    pub fn fonts_mut(&mut self) -> &mut Fonts {
        &mut self.fonts
    }

    fn matches_input(&self, input: &Input, tree: &Tree, source: &Paragraph, block: &Style) -> bool {
        input.vertical == self.vertical
            && input.allows_hanging == self.allows_hanging
            && input.is_jlreq == self.is_jlreq
            && input.composition == self.composition
            && input.split_pairs == self.split_pairs
            && input.nowrap == nowrap(block)
            && input.needs_ink == needs_ink(self.is_jlreq, source, block)
            && input.atom_sizes == self.atom_sizes
            && input.text == tree.text[source.text.start as usize..source.text.end as usize]
            && input.spans == source.spans
            && input.boxes == source.boxes
            && input.rubies == source.rubies
            && input.readings.bytes().eq(source
                .rubies
                .iter()
                .flat_map(|ruby| &ruby.reading)
                .flat_map(|span| {
                    tree.readings[span.text.start as usize..span.text.end as usize].bytes()
                }))
    }

    pub fn input(&self, tree: &Tree, source: &Paragraph, block: &Style) -> Input {
        let readings = if source.rubies.is_empty() {
            String::new()
        } else {
            let bytes = source
                .rubies
                .iter()
                .flat_map(|ruby| &ruby.reading)
                .map(|span| (span.text.end - span.text.start) as usize)
                .sum();
            let mut readings = String::with_capacity(bytes);
            for span in source.rubies.iter().flat_map(|ruby| &ruby.reading) {
                readings.push_str(&tree.readings[span.text.start as usize..span.text.end as usize]);
            }
            readings
        };

        Input {
            font_revision: self.fonts.revision(),
            text: tree.text[source.text.start as usize..source.text.end as usize].to_string(),
            readings,
            spans: source.spans.clone(),
            rubies: source.rubies.clone(),
            boxes: source.boxes.clone(),
            nowrap: nowrap(block),
            atom_sizes: self.atom_sizes.clone(),
            vertical: self.vertical,
            allows_hanging: self.allows_hanging,
            is_jlreq: self.is_jlreq,
            composition: self.composition,
            split_pairs: self.split_pairs,
            needs_ink: needs_ink(self.is_jlreq, source, block),
        }
    }

    pub fn shape_paragraph(
        &mut self,
        tree: &Tree,
        source: &Paragraph,
        block: &Style,
        previous: Option<ShapedParagraph>,
        stats: &mut Stats,
    ) -> ShapedParagraph {
        let previous = previous.filter(|p| p.input.font_revision == self.fonts.revision());
        self.previous_runs = match previous {
            Some(paragraph) if self.matches_input(&paragraph.input, tree, source, block) => {
                return paragraph;
            }
            Some(paragraph) => paragraph.shaped_runs,
            None => ParagraphRuns::default(),
        };

        let input = self.input(tree, source, block);
        self.needs_ink = input.needs_ink;
        let mut paragraph = ShapedParagraph {
            input,
            ..ShapedParagraph::default()
        };
        self.push_units(&mut paragraph, &tree.text, &source.spans, Role::Base);
        if self.composition.is_none() {
            self.mark_breaks(
                &tree.text[source.text.start as usize..source.text.end as usize],
                source,
                block,
                &mut paragraph,
            );
        }

        let timer = Stats::start();

        if self.is_jlreq {
            trim_punctuation(&tree.text, source, &mut paragraph);
            self.attach_jlreq_rubies(tree, source, &mut paragraph);
        } else {
            if self.composition.is_none() {
                self.kern(&tree.text, &source.spans, &mut paragraph);
            }
            self.attach_rubies(tree, source, &mut paragraph);
        }

        stats.stop(Stage::Ruby, timer);
        paragraph.shaped_runs = std::mem::take(&mut self.shaped_runs);
        paragraph.units.shrink_to_fit();
        paragraph.glyphs.shrink_to_fit();

        paragraph
    }

    pub fn ideographic_advance(&mut self, face: FaceId, size: f32) -> f32 {
        let key = (face, size.to_bits());
        if let Some(&em) = self.ideographic_advances.get(&key) {
            return em;
        }

        let space = self.shape_text(
            face,
            "\u{3000}",
            RunKind::Horizontal,
            false,
            size,
            FontVariantNumeric::NORMAL,
            None,
        );
        let em = space[0].2[0] / self.fonts.faces[face as usize].upem;
        self.ideographic_advances.insert(key, em);

        em
    }

    fn attach_jlreq_rubies(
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
        let mut reading = ShapedParagraph::default();

        while let Some(mut unit) = previous.next() {
            while rubies
                .next_if(|ruby| ruby.base.start < unit.text.start)
                .is_some()
            {}

            if let Some(ruby) =
                rubies.next_if(|ruby| ruby.base.start == unit.text.start && !unit.is_hard_break)
            {
                let first = paragraph.parts.len() as u32;
                join_parts(&mut unit, &mut previous, ruby.base.end, paragraph);

                let bases = first..paragraph.parts.len() as u32;
                reading.units.clear();
                reading.glyphs.clear();
                self.push_units(&mut reading, &tree.readings, &ruby.reading, Role::Ruby);

                let reading_length: f32 = reading.units.iter().map(|part| part.advance).sum();
                let reading_size = reading
                    .units
                    .iter()
                    .map(|part| part.size)
                    .fold(0.0, f32::max);
                let reading_face = &self.fonts.faces
                    [reading.units.first().map_or(unit.face, |part| part.face) as usize];
                let offset = if self.vertical {
                    (unit.size + reading_size) / 2.0
                } else {
                    (1.0 + self.fonts.faces[unit.face as usize].ideographic_bottom) * unit.size
                        - reading_face.ideographic_bottom * reading_size
                };

                let reading_glyphs = paragraph.glyphs.len() as u32;
                push_reading_parts(paragraph, &reading, offset, &unit.text);

                let is_western_text = |text: &str, range: Range<u32>| {
                    text[range.start as usize..range.end as usize]
                        .chars()
                        .all(is_western)
                };
                let has_western_base = is_western_text(&tree.text, unit.text.clone());
                let has_western_reading = ruby
                    .reading
                    .iter()
                    .all(|span| is_western_text(&tree.readings, span.text.clone()));

                paragraph.rubies.push(ShapedRuby {
                    unit: paragraph.units.len() as u32,
                    group: ruby.group,
                    reading_length,
                    bases: bases.clone(),
                    readings: bases.end..paragraph.parts.len() as u32,
                    has_western_base,
                    has_western_reading,
                });
                unit.annotation_glyphs = reading_glyphs..paragraph.glyphs.len() as u32;
                unit.annotation_size = reading_size;
                unit.parent_end = ruby.parent_end;
                unit.stretch = Stretch::Other;
                unit.has_ruby = true;
            }

            paragraph.units.push(unit);
        }
    }

    fn push_units(
        &mut self,
        paragraph: &mut ShapedParagraph,
        text: &str,
        spans: &[Span],
        role: Role,
    ) {
        let kept = split_key(spans, role).and_then(|key| self.tree_splits.remove(&key));
        let (runs, cached) = match kept {
            Some((vertical, runs)) if vertical == self.vertical => (runs, self.tree_runs_cached),
            _ => {
                let levels = match role {
                    Role::Base if !self.vertical => Levels::of(text, spans),
                    _ => Levels::default(),
                };
                let base_rubies = (role == Role::Base).then_some(paragraph.input.rubies.as_slice());
                (
                    self.split_into_runs(text, spans, &levels, base_rubies),
                    false,
                )
            }
        };
        if FontShaping::SHAPES_IN_BATCHES && !cached {
            self.shape_runs(text, &runs, spans);
        }

        for run in runs {
            let span = &spans[run.span as usize];
            let style = &span.style;
            let size = style.font_size;
            let first_glyph = paragraph.glyphs.len() as u32;
            let first_unit = paragraph.units.len();

            if !matches!(run.kind, RunKind::Break | RunKind::Atom) {
                self.shape_run(
                    &mut paragraph.glyphs,
                    run.face,
                    run.display_text(text, &mut [0; 4]),
                    run.text.start,
                    size,
                    run.kind,
                    role,
                    style.color,
                    style.numeric,
                    style.locale.clone(),
                );
                if run.replacement.is_some() {
                    for cluster in &mut self.clusters {
                        cluster.text = run.text.clone();
                    }
                    for glyph in &mut paragraph.glyphs[first_glyph as usize..] {
                        glyph.text = run.text.clone();
                    }
                } else if let Some(punctuation) =
                    self.composition.and_then(composition::Mode::punctuation)
                    && role == Role::Base
                    && matches!(
                        run.kind,
                        RunKind::Horizontal | RunKind::Upright | RunKind::Sideways
                    )
                {
                    for cluster in &mut self.clusters {
                        if cluster.glyphs.len() != 1 {
                            continue;
                        }
                        let glyph = &mut paragraph.glyphs[cluster.glyphs.start as usize];
                        let before = glyph.block_offset;
                        punctuation.position_glyph(
                            &mut self.fonts,
                            glyph,
                            text,
                            cluster.advance,
                            self.vertical,
                            style.locale.as_deref(),
                        );
                        cluster.ink.0 += glyph.block_offset - before;
                        cluster.ink.1 -= glyph.block_offset - before;
                    }
                }
            }

            for glyph in &mut paragraph.glyphs[first_glyph as usize..] {
                glyph.block_offset += span.shift;
            }

            let empty = first_glyph..first_glyph;
            match run.kind {
                RunKind::Break => paragraph.units.push(Unit {
                    is_hard_break: true,
                    ..new_unit(&run, size, run.text.clone(), empty, 0.0, Stretch::Other)
                }),
                RunKind::Atom => {
                    let advance = self.atom_sizes[span.atom as usize - 1].0;
                    let glyphs = match role {
                        Role::Ruby => {
                            paragraph.glyphs.push(stand_in_glyph(&run, size));
                            first_glyph..first_glyph + 1
                        }
                        _ => empty,
                    };
                    paragraph.units.push(Unit {
                        atom: span.atom,
                        ..new_unit(
                            &run,
                            size,
                            run.text.clone(),
                            glyphs,
                            advance,
                            Stretch::Other,
                        )
                    });
                }
                RunKind::Combined | RunKind::Punctuation(_) => {
                    let unit = self.combined_unit(paragraph, &run, span, first_glyph);
                    paragraph.units.push(unit);
                }
                _ => self.push_cluster_units(paragraph, text, &run, style),
            }

            if paragraph.units.len() > first_unit {
                add_span_edges(paragraph, span, &run, first_unit);
            }

            if role == Role::Base
                && style.emphasis != '\0'
                && !matches!(run.kind, RunKind::Break | RunKind::Atom)
            {
                self.add_emphasis_marks(paragraph, text, first_unit, run.face, span);
            }

            for glyph in &mut paragraph.glyphs[first_glyph as usize..] {
                glyph.inline_offset += span.relative_offset.0;
                glyph.block_offset += span.relative_offset.1;
            }
        }
    }

    fn combined_unit(
        &self,
        paragraph: &mut ShapedParagraph,
        run: &Run,
        span: &Span,
        first_glyph: u32,
    ) -> Unit {
        let size = span.style.font_size;
        let advance = match run.kind {
            RunKind::Punctuation(cells) => cells as f32 * size,
            _ => size,
        };
        let metrics = &self.fonts.faces[run.face as usize];
        let width: f32 = self.clusters.iter().map(|cluster| cluster.advance).sum();
        let x_scale = (advance / width).min(1.0);
        let mut pen = 0.0;

        for cluster in &self.clusters {
            for glyph in
                &mut paragraph.glyphs[cluster.glyphs.start as usize..cluster.glyphs.end as usize]
            {
                let (x, y) = (pen + glyph.inline_offset, glyph.block_offset - span.shift);

                if self.vertical {
                    glyph.block_offset = (x - width / 2.0) * x_scale + span.shift;
                    glyph.inline_offset =
                        (0.5 + (metrics.ascent + metrics.descent) / 2.0) * size - y;
                } else {
                    glyph.inline_offset = advance / 2.0 + (x - width / 2.0) * x_scale;
                }

                glyph.x_scale = x_scale;
                if run.kind == RunKind::Combined {
                    glyph.shaped_offset = glyph.inline_offset;
                    glyph.text = run.text.clone();
                } else if self.vertical {
                    glyph.shaped_offset = glyph.inline_offset;
                } else {
                    glyph.shaped_offset *= x_scale;
                }
            }

            pen += cluster.advance;
        }

        let half = width.min(size) / 2.0;
        let widest = |ink: (f32, f32), cluster: &Cluster| {
            (ink.0.max(cluster.ink.0), ink.1.max(cluster.ink.1))
        };
        let ink = if self.vertical {
            (half, half)
        } else {
            self.clusters
                .iter()
                .fold((f32::NEG_INFINITY, f32::NEG_INFINITY), widest)
        };
        let glyphs = first_glyph..paragraph.glyphs.len() as u32;

        Unit {
            ink,
            ..new_unit(
                run,
                size,
                run.text.clone(),
                glyphs,
                advance + span.style.letter_spacing,
                Stretch::Skip,
            )
        }
    }

    fn push_cluster_units(
        &self,
        paragraph: &mut ShapedParagraph,
        text: &str,
        run: &Run,
        style: &Style,
    ) {
        let keeps_spaces = matches!(style.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
        let wraps_spaces = matches!(style.white_space, WhiteSpace::PreWrap);

        if paragraph.units.is_empty() {
            paragraph.units.reserve_exact(self.clusters.len());
        } else {
            paragraph.units.reserve(self.clusters.len());
        }

        for cluster in &self.clusters {
            let ch = text[cluster.text.start as usize..].chars().next().unwrap();
            let single = cluster.text.len() == ch.len_utf8();
            let upright =
                run.kind == RunKind::Upright || (run.kind == RunKind::Horizontal && is_upright(ch));
            let stretch = if upright {
                Stretch::Cjk
            } else {
                Stretch::Other
            };

            let advance = cluster.advance + style.letter_spacing;
            paragraph.units.push(Unit {
                paint_kerning: cluster.kerning,
                is_space: single && ch == ' ' && !keeps_spaces,
                is_soft_hyphen: run.replacement.is_some() && ch == '\u{ad}',
                can_hang: (self.allows_hanging && single && is_in_set(HANGING_PUNCTUATION, ch))
                    || (!self.is_jlreq && single && ch == ' ' && wraps_spaces),
                ink: cluster.ink,
                expands: if self.is_jlreq {
                    upright
                } else {
                    is_in_ranges(EXPANSION_RANGES, ch)
                },
                ..new_unit(
                    run,
                    style.font_size,
                    cluster.text.clone(),
                    cluster.glyphs.clone(),
                    advance,
                    stretch,
                )
            });
        }
    }

    fn kern(&mut self, text: &str, spans: &[Span], paragraph: &mut ShapedParagraph) {
        for k in 1..paragraph.units.len() {
            let (before, after) = (&paragraph.units[k - 1], &paragraph.units[k]);
            let both_cjk = before.stretch == Stretch::Cjk && after.stretch == Stretch::Cjk;

            if after.has_soft_wrap
                || before.bidi_level % 2 == 1
                || after.bidi_level % 2 == 1
                || (self.vertical && !both_cjk)
                || before.atom != 0
                || after.atom != 0
                || before.span != after.span
                || before.face != after.face
            {
                continue;
            }

            let pair = &text[before.text.start as usize..after.text.end as usize];
            let mut chars = pair.chars();
            let (Some(first), Some(second), None) = (chars.next(), chars.next(), chars.next())
            else {
                continue;
            };
            let face = before.face;

            let style = &spans[before.span as usize].style;
            let key = (face, first, second, self.vertical, style.locale.clone());
            let delta = match self.kern_pairs.get(&key) {
                Some(delta) => *delta,
                None => {
                    let glyphs = (before.glyphs.len() == 1
                        && after.glyphs.len() == 1
                        && style.numeric == FontVariantNumeric::NORMAL)
                        .then(|| {
                            [
                                paragraph.glyphs[before.glyphs.start as usize].id,
                                paragraph.glyphs[after.glyphs.start as usize].id,
                            ]
                        });
                    let delta = self.pair_kerning(face, pair, glyphs, style.locale.as_deref());
                    self.kern_pairs.insert(key, delta);
                    delta
                }
            };

            paragraph.units[k - 1].advance += delta * paragraph.units[k - 1].size;
        }
    }

    fn pair_kerning(
        &mut self,
        face: FaceId,
        pair: &str,
        glyphs: Option<[u32; 2]>,
        locale: Option<&str>,
    ) -> f32 {
        let timer = Stats::start();
        let kerning = self.font_shaping.pair_kerning(
            &self.fonts.faces[face as usize],
            face,
            pair,
            self.vertical,
            glyphs,
            locale,
        );
        self.stats.stop(Stage::FontShaping, timer);

        kerning
    }

    fn add_emphasis_marks(
        &mut self,
        paragraph: &mut ShapedParagraph,
        text: &str,
        first_unit: usize,
        face: FaceId,
        span: &Span,
    ) {
        let style = &span.style;
        let stack = self.fonts.stack_for(style);
        let (size, mark, shift) = (style.font_size, style.emphasis, span.shift);
        let color = style.resolve_color(style.emphasis_color);

        let at = paragraph.glyphs.len();
        let mut buffer = [0; 4];

        let kind = if self.vertical {
            RunKind::Upright
        } else {
            RunKind::Horizontal
        };
        let mark_face = if self.fonts.covers(face, mark) {
            face
        } else {
            self.fonts
                .face_for(stack, mark, false, style.locale.as_deref())
        };

        self.shape_run(
            &mut paragraph.glyphs,
            mark_face,
            mark.encode_utf8(&mut buffer),
            0,
            size * MARK_SIZE,
            kind,
            Role::Mark,
            color,
            FontVariantNumeric::NORMAL,
            style.locale.clone(),
        );

        let advance = self.clusters[0].advance;
        let template: Vec<Glyph> = paragraph.glyphs.drain(at..).collect();
        let metrics = &self.fonts.faces[face as usize];

        let after = self.composition.is_some() && style.emphasis_position.after(self.vertical);
        let offset = if after {
            let (edge, ascent) = if self.vertical {
                (size / 2.0, 0.5)
            } else {
                (
                    -metrics.descent * size,
                    self.fonts.faces[mark_face as usize].ascent,
                )
            };
            -span.emphasis_edge(size, self.vertical, edge) - ascent * size * MARK_SIZE
        } else if self.vertical {
            size * (1.0 + MARK_SIZE) / 2.0
        } else if self.is_jlreq {
            (1.0 + metrics.ideographic_bottom) * size
                - metrics.ideographic_bottom * size * MARK_SIZE
        } else {
            metrics.ascent * size - metrics.descent * size * MARK_SIZE
        };

        for unit in &mut paragraph.units[first_unit..] {
            if !text[unit.text.start as usize..]
                .chars()
                .next()
                .unwrap()
                .is_alphanumeric()
            {
                continue;
            }

            let first = paragraph.glyphs.len() as u32;
            for glyph in &template {
                paragraph.glyphs.push(Glyph {
                    inline_offset: glyph.inline_offset + (unit.advance - advance) / 2.0,
                    block_offset: glyph.block_offset + offset + shift,
                    text: unit.text.clone(),
                    ..glyph.clone()
                });
            }
            unit.annotation_glyphs = first..paragraph.glyphs.len() as u32;
            unit.annotation_size = size * MARK_SIZE;
        }
    }

    fn extent(&mut self, style: &Style, shift: f32) -> (f32, f32) {
        let stack = self.fonts.stack_for(style);
        let face = &self.fonts.faces[self.fonts.primary_face(stack) as usize];
        let ascent = face.ascent_px(style.font_size);

        (
            ascent + shift,
            face.height(style.font_size) - ascent - shift,
        )
    }

    fn attach_rubies(&mut self, tree: &Tree, source: &Paragraph, paragraph: &mut ShapedParagraph) {
        if source.rubies.is_empty() {
            return;
        }

        let mut rubies = source.rubies.iter().peekable();
        let mut previous = std::mem::take(&mut paragraph.units).into_iter();
        let mut reading = ShapedParagraph::default();

        while let Some(mut unit) = previous.next() {
            while rubies
                .next_if(|ruby| ruby.base.start < unit.text.start)
                .is_some()
            {}

            if let Some(ruby) =
                rubies.next_if(|ruby| ruby.base.start == unit.text.start && !unit.is_hard_break)
            {
                let (gaps, atom) = self.join_base(
                    &mut unit,
                    &mut previous,
                    ruby.base.end,
                    &mut paragraph.glyphs,
                );

                if ruby.has_box {
                    unit.ink = (f32::NEG_INFINITY, f32::NEG_INFINITY);
                }

                let (lead, trail) = if self.is_jlreq {
                    (0.0, 0.0)
                } else {
                    outer_edges(ruby, source)
                };
                unit.advance -= lead + trail;
                for glyph in
                    &mut paragraph.glyphs[unit.glyphs.start as usize..unit.glyphs.end as usize]
                {
                    glyph.inline_offset -= lead;
                }

                reading.units.clear();
                reading.glyphs.clear();
                self.push_units(&mut reading, &tree.readings, &ruby.reading, Role::Ruby);
                if self.composition.is_none() {
                    mark_reading_breaks(&tree.readings, &ruby.reading, &mut reading);
                    self.kern(&tree.readings, &ruby.reading, &mut reading);
                }

                let zhuyin = self.composition.and_then(|mode| {
                    paragraph.annotations.prepare(
                        mode,
                        tree,
                        ruby,
                        &reading,
                        paragraph.units.len(),
                        self.vertical,
                    )
                });
                let reading_length = if zhuyin.is_some() {
                    unit.advance
                } else {
                    reading.units.iter().map(|part| part.advance).sum()
                };
                let reading_size = reading
                    .units
                    .iter()
                    .map(|part| part.size)
                    .fold(0.0, f32::max);
                let advance = unit.advance.max(reading_length);

                let expansion = (advance - unit.advance) / (gaps + 1) as f32;

                for (glyphs, gaps) in &self.base_parts {
                    for glyph in &mut paragraph.glyphs[glyphs.start as usize..glyphs.end as usize] {
                        glyph.inline_offset += expansion * (*gaps as f32 + 0.5);
                    }
                }

                unit.parent_end = ruby.parent_end;
                unit.atom_offset = atom.0 + expansion * (atom.1 as f32 + 0.5);

                if reading_length > unit.advance {
                    unit.overhang = (reading_size / 2.0).min(expansion / 2.0);
                }

                let (reading_glyphs, reading_extent) = if let Some(zhuyin) = zhuyin {
                    unit.annotation_size = zhuyin.height(unit.size);
                    zhuyin.place(
                        &mut self.fonts,
                        paragraph,
                        &reading,
                        &tree.readings,
                        ruby,
                        &unit,
                    )
                } else {
                    unit.annotation_size = reading_size;
                    self.place_reading(
                        paragraph,
                        &reading,
                        ruby,
                        source,
                        &unit,
                        (advance, reading_length, reading_size),
                    )
                };
                for k in unit.glyphs.clone().chain(reading_glyphs.clone()) {
                    paragraph.glyphs[k as usize].inline_offset += lead;
                }
                unit.atom_offset += lead;

                unit.annotation_glyphs = reading_glyphs;
                unit.reading_extent = reading_extent;
                unit.base_advance = unit.advance;
                unit.advance = lead + advance + trail;
                unit.outer_edges = (lead, trail);
                unit.stretch = Stretch::Other;
                unit.expands = false;
                unit.is_space = false;
                unit.has_ruby = true;
            }

            paragraph.units.push(unit);
        }
    }

    fn join_base(
        &mut self,
        unit: &mut Unit,
        rest: &mut std::vec::IntoIter<Unit>,
        end: u32,
        glyphs: &mut [Glyph],
    ) -> (u32, (f32, u32)) {
        let mut gaps = 0;
        let mut atom = (0.0, 0);

        self.base_parts.clear();
        self.base_parts.push((unit.glyphs.clone(), 0));

        while unit.text.end < end {
            let Some(next) = rest.next() else { break };
            gaps += (unit.stretch == Stretch::Cjk || next.stretch == Stretch::Cjk) as u32;
            unit.stretch = next.stretch;
            self.base_parts.push((next.glyphs.clone(), gaps));

            for glyph in &mut glyphs[next.glyphs.start as usize..next.glyphs.end as usize] {
                glyph.inline_offset += unit.advance;
            }

            if next.atom != 0 {
                atom = (unit.advance, gaps);
            }

            unit.advance += next.advance;
            unit.size = unit.size.max(next.size);
            unit.text.end = next.text.end;
            unit.glyphs.end = next.glyphs.end;
            unit.atom = unit.atom.max(next.atom);
            unit.ink = (unit.ink.0.max(next.ink.0), unit.ink.1.max(next.ink.1));
        }

        (gaps, atom)
    }

    fn place_reading(
        &mut self,
        paragraph: &mut ShapedParagraph,
        reading: &ShapedParagraph,
        ruby: &Ruby,
        source: &Paragraph,
        unit: &Unit,
        (advance, reading_length, reading_size): (f32, f32, f32),
    ) -> (Range<u32>, (f32, f32)) {
        let gaps: u32 = opportunities(&reading.units, 0..reading.units.len()).sum();
        let expansion = (advance - reading_length) / (gaps + 1) as f32;
        let first = paragraph.glyphs.len() as u32;
        let mut pen = expansion / 2.0;
        let text_extent =
            ruby.reading
                .iter()
                .fold(self.extent(&ruby.reading_style, 0.0), |extent, span| {
                    let (ascent, descent) = self.extent(&span.style, span.shift);
                    (extent.0.max(ascent), extent.1.max(descent))
                });
        let reading_extent =
            reading
                .units
                .iter()
                .filter(|part| part.atom != 0)
                .fold(text_extent, |extent, part| {
                    let size = self.atom_sizes[part.atom as usize - 1].1;
                    let rise = self.atom_rise(source, &ruby.reading[part.span as usize], part.atom);
                    (extent.0.max(size + rise), extent.1.max(-rise))
                });

        let under = ruby.position(self.composition.is_some()) == RubyPosition::Under;
        let offset = if self.vertical {
            let distance = (unit.size + reading_size) / 2.0;
            if under && self.composition.is_some() {
                -distance
            } else {
                distance
            }
        } else {
            let base_extent = self.extent(&source.spans[unit.span as usize].style, 0.0);
            match under {
                true => -(base_extent.1 + reading_extent.0),
                false => base_extent.0 + reading_extent.1,
            }
        };

        for (part, gaps) in reading
            .units
            .iter()
            .zip(opportunities(&reading.units, 0..reading.units.len()))
        {
            pen += expansion * gaps as f32;

            let start = paragraph.glyphs.len() as u32;
            let mut rise = 0.0;
            if part.atom != 0 {
                let unit = paragraph.units.len() as u32;
                paragraph.reading_atoms.push((unit, start, part.atom));
                rise = self.atom_rise(source, &ruby.reading[part.span as usize], part.atom);
            }
            for glyph in &reading.glyphs[part.glyphs.start as usize..part.glyphs.end as usize] {
                paragraph.glyphs.push(Glyph {
                    inline_offset: glyph.inline_offset + pen,
                    block_offset: glyph.block_offset + offset + rise,
                    text: unit.text.clone(),
                    ..glyph.clone()
                });
            }

            paragraph.reading_units.push((
                start..paragraph.glyphs.len() as u32,
                part.span,
                part.advance,
            ));
            pen += part.advance;
        }

        (first..paragraph.glyphs.len() as u32, reading_extent)
    }

    fn atom_rise(&mut self, source: &Paragraph, span: &Span, atom: u32) -> f32 {
        let size = self.atom_sizes[atom as usize - 1].1;
        match source.atoms[atom as usize - 1].style.vertical_align {
            VerticalAlign::Middle if !self.vertical && !self.is_jlreq => {
                let stack = self.fonts.stack_for(&span.style);
                let face = &self.fonts.faces[self.fonts.primary_face(stack) as usize];
                span.shift + (face.x_height * span.style.font_size - size) / 2.0
            }
            _ => span.shift,
        }
    }

    fn paints_kerning(&self, kind: RunKind) -> bool {
        FontShaping::PAINTS_KERNING
            && kind == RunKind::Horizontal
            && !self.is_jlreq
            && self.composition.is_none()
    }

    fn run_header(
        &self,
        face: FaceId,
        kind: RunKind,
        text: &str,
        size: f32,
        numeric: FontVariantNumeric,
        locale: Option<Arc<str>>,
    ) -> RunHeader {
        let without_kern = !self.paints_kerning(kind)
            && matches!(kind, RunKind::Horizontal | RunKind::Upright)
            && !(self.is_jlreq && text.chars().next().is_some_and(is_western))
            && !(self.composition.is_some() && kind == RunKind::Horizontal);

        (face, kind, without_kern, size.to_bits(), numeric, locale)
    }

    pub fn shape_tree(&mut self, tree: &Tree, previous: &[Option<ShapedParagraph>]) {
        self.tree_splits.clear();
        self.tree_runs_cached = self.previous_runs.is_empty() && self.shaped_runs.is_empty();
        let mut keys = Vec::new();
        let mut seen = FxHashSet::default();

        for (index, paragraph) in tree.paragraphs.iter().enumerate() {
            if previous.get(index).is_some_and(Option::is_some) {
                continue;
            }

            let levels = match self.vertical {
                false => Levels::of(&tree.text, &paragraph.spans),
                true => Levels::default(),
            };
            let runs = self.split_into_runs(
                &tree.text,
                &paragraph.spans,
                &levels,
                Some(&paragraph.rubies),
            );
            self.collect_keys(&tree.text, &runs, &paragraph.spans, &mut keys, &mut seen);
            if let Some(key) = split_key(&paragraph.spans, Role::Base) {
                self.tree_splits.insert(key, (self.vertical, runs));
            }

            for ruby in &paragraph.rubies {
                let runs =
                    self.split_into_runs(&tree.readings, &ruby.reading, &Levels::default(), None);
                self.collect_keys(&tree.readings, &runs, &ruby.reading, &mut keys, &mut seen);
                if let Some(key) = split_key(&ruby.reading, Role::Ruby) {
                    self.tree_splits.insert(key, (self.vertical, runs));
                }
            }
        }

        if keys.is_empty() {
            return;
        }

        let shaped = self.shape_keys(&keys);
        for ((header, text), raw) in keys.into_iter().zip(shaped) {
            self.cache_run(header, text, Arc::from(raw));
        }
    }

    fn cache_run(&mut self, header: RunHeader, text: Arc<str>, raw: SharedRun) {
        if self.cached_runs.len >= CACHED_RUNS_LIMIT {
            self.cached_runs.clear();
            self.tree_runs_cached = false;
        }
        self.cached_runs.insert(header, text, raw);
    }

    fn shape_runs(&mut self, text: &str, runs: &[Run], spans: &[Span]) {
        let mut keys = Vec::new();
        self.collect_keys(text, runs, spans, &mut keys, &mut Default::default());
        if keys.is_empty() {
            return;
        }

        let shaped = self.shape_keys(&keys);
        for ((header, text), raw) in keys.into_iter().zip(shaped) {
            let raw: SharedRun = Arc::from(raw);
            self.cache_run(header.clone(), text.clone(), raw.clone());
            self.shaped_runs.insert(header, text, raw);
        }
    }

    fn collect_keys(
        &self,
        text: &str,
        runs: &[Run],
        spans: &[Span],
        keys: &mut Vec<RunKey>,
        seen: &mut FxHashSet<RunKey>,
    ) {
        for run in runs {
            let mut buffer = [0; 4];
            let run_text = run.display_text(text, &mut buffer);
            if matches!(run.kind, RunKind::Break | RunKind::Atom) || starts_with_mark(run_text) {
                continue;
            }

            let style = &spans[run.span as usize].style;
            let header = self.run_header(
                run.face,
                run.kind,
                run_text,
                style.font_size,
                style.numeric,
                style.locale.clone(),
            );
            let is_shaped = self.shaped_runs.contains(&header, run_text)
                || self.previous_runs.contains(&header, run_text)
                || self.cached_runs.contains(&header, run_text);

            if !is_shaped {
                let key = (header, Arc::from(run_text));
                if seen.insert(key.clone()) {
                    keys.push(key);
                }
            }
        }
    }

    fn shape_keys(&mut self, keys: &[RunKey]) -> Vec<Vec<RawGlyph>> {
        let timer = Stats::start();
        let batch: Vec<TextRun> = keys
            .iter()
            .map(
                |((face, kind, without_kern, size, numeric, locale), text)| TextRun {
                    locale: locale.as_deref(),
                    face: &self.fonts.faces[*face as usize],
                    face_id: *face,
                    size: f32::from_bits(*size),
                    text,
                    is_vertical: *kind == RunKind::Upright,
                    is_right_to_left: *kind == RunKind::RightToLeft,
                    kerns: !without_kern,
                    numeric: *numeric,
                },
            )
            .collect();

        let shaped = self.font_shaping.shape_batch(&batch);
        self.stats.stop(Stage::FontShaping, timer);

        shaped
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_run(
        &mut self,
        glyphs: &mut Vec<Glyph>,
        face: FaceId,
        text: &str,
        offset: u32,
        size: f32,
        kind: RunKind,
        role: Role,
        color: [u8; 4],
        numeric: FontVariantNumeric,
        locale: Option<Arc<str>>,
    ) {
        self.clusters.clear();

        let header = self.run_header(face, kind, text, size, numeric, locale);
        let (key_text, cached_raw) = match self
            .shaped_runs
            .remove(&header, text)
            .or_else(|| self.previous_runs.remove(&header, text))
            .or_else(|| self.cached_runs.get(&header, text))
        {
            Some(found) => found,
            None => {
                let raw: SharedRun = Arc::from(self.shape_text(
                    face,
                    text,
                    kind,
                    header.2,
                    size,
                    numeric,
                    header.5.as_deref(),
                ));
                let key_text: Arc<str> = Arc::from(text);
                self.cache_run(header.clone(), key_text.clone(), raw.clone());
                (key_text, raw)
            }
        };
        let reordered;
        let raw: &[RawGlyph] = match kind {
            RunKind::RightToLeft => {
                reordered = in_text_order(&cached_raw, text);
                &reordered
            }
            _ => &cached_raw,
        };
        let paints_kerning = self.paints_kerning(kind);
        if paints_kerning {
            self.font_shaping.kerning_into(
                &self.fonts.faces[face as usize],
                face,
                size,
                raw,
                &mut self.kerning,
            );
        }

        let metrics = &self.fonts.faces[face as usize];
        let scale = size / metrics.upem;
        let bold_advance = if metrics.is_emboldened {
            size / 36.0
        } else {
            0.0
        };
        let middle = (metrics.ascent + metrics.descent) / 2.0 * size;
        if glyphs.is_empty() {
            glyphs.reserve_exact(raw.len());
        } else {
            glyphs.reserve(raw.len());
        }

        let monotonic = !paints_kerning && raw.windows(2).all(|pair| pair[0].1 < pair[1].1);
        if monotonic {
            let text_end = offset + text.len() as u32;
            let collect_ink = role == Role::Base && self.needs_ink;
            let is_emboldened = metrics.is_emboldened;
            let sideways = kind == RunKind::Sideways;
            self.clusters.reserve(raw.len());

            for (k, &(id, start, [x_advance, y_advance, x_offset, y_offset])) in
                raw.iter().enumerate()
            {
                let glyph = glyphs.len() as u32;
                let end = raw.get(k + 1).map_or(text_end, |next| offset + next.1);
                let range = (offset + start)..end;
                let (x, y) = (x_offset * scale, y_offset * scale);
                let (inline, block, advance) = match kind {
                    RunKind::Upright => (-y, x, -y_advance * scale + bold_advance),
                    RunKind::Sideways => (x, y - middle, x_advance * scale + bold_advance),
                    _ => (x, y, x_advance * scale + bold_advance),
                };

                glyphs.push(Glyph {
                    face,
                    id,
                    text: range.clone(),
                    inline_offset: inline,
                    block_offset: block,
                    shaped_offset: inline,
                    size,
                    x_scale: 1.0,
                    sideways,
                    role,
                    color,
                    is_emboldened,
                });

                let ink = if collect_ink
                    && let Some([left, top, right, bottom]) = self.fonts.glyph_bounds_em(face, id)
                {
                    let (low, high) = if kind == RunKind::Upright {
                        (left, right)
                    } else {
                        (top, bottom)
                    };
                    (block + high * size, -block - low * size)
                } else {
                    (f32::NEG_INFINITY, f32::NEG_INFINITY)
                };

                self.clusters.push(Cluster {
                    text: range,
                    glyphs: glyph..glyph + 1,
                    advance,
                    kerning: 0.0,
                    ink,
                });
            }

            self.shaped_runs.insert(header, key_text, cached_raw);
            return;
        }

        fill_cluster_starts(raw, &mut self.cluster_groups, &mut self.cluster_starts);
        let mut pen = 0.0;

        for (k, &(id, _, [x_advance, y_advance, x_offset, y_offset])) in raw.iter().enumerate() {
            let glyph = glyphs.len() as u32;

            if let Some(start) = self.cluster_starts[k] {
                let at = offset + start;
                if let Some(last) = self.clusters.last_mut() {
                    last.text.end = at;
                }

                self.clusters.push(Cluster {
                    text: at..offset + text.len() as u32,
                    glyphs: glyph..glyph,
                    advance: 0.0,
                    kerning: 0.0,
                    ink: (f32::NEG_INFINITY, f32::NEG_INFINITY),
                });
                pen = 0.0;
            }

            let cluster = self.clusters.last_mut().unwrap();
            let (x_advance, kerning) = if paints_kerning {
                self.kerning[k]
            } else {
                (x_advance, 0.0)
            };
            let (x, y) = (x_offset * scale, y_offset * scale);

            let (inline, block, advance) = match kind {
                RunKind::Upright => (pen - y, x, -y_advance * scale + bold_advance),
                RunKind::Sideways => (pen + x, y - middle, x_advance * scale + bold_advance),
                _ => (pen + x, y, x_advance * scale + bold_advance),
            };

            glyphs.push(Glyph {
                face,
                id,
                text: cluster.text.clone(),
                inline_offset: inline,
                block_offset: block,
                shaped_offset: inline,
                size,
                x_scale: 1.0,
                sideways: kind == RunKind::Sideways,
                role,
                color,
                is_emboldened: metrics.is_emboldened,
            });
            pen += advance;
            cluster.advance += advance;
            cluster.kerning += kerning * scale;
            cluster.glyphs.end = glyph + 1;
        }

        self.shaped_runs.insert(header, key_text, cached_raw);

        for cluster in &mut self.clusters {
            for glyph in &mut glyphs[cluster.glyphs.start as usize..cluster.glyphs.end as usize] {
                glyph.text = cluster.text.clone();

                if role == Role::Base
                    && self.needs_ink
                    && let Some([left, top, right, bottom]) =
                        self.fonts.glyph_bounds_em(face, glyph.id)
                {
                    let (low, high) = if kind == RunKind::Upright {
                        (left, right)
                    } else {
                        (top, bottom)
                    };

                    cluster.ink = (
                        cluster.ink.0.max(glyph.block_offset + high * size),
                        cluster.ink.1.max(-glyph.block_offset - low * size),
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_text(
        &mut self,
        face: FaceId,
        text: &str,
        kind: RunKind,
        without_kern: bool,
        size: f32,
        numeric: FontVariantNumeric,
        locale: Option<&str>,
    ) -> Vec<(u32, u32, [f32; 4])> {
        let timer = Stats::start();
        let shaped = self.font_shaping.shape(TextRun {
            locale,
            face: &self.fonts.faces[face as usize],
            face_id: face,
            size,
            text,
            is_vertical: kind == RunKind::Upright,
            is_right_to_left: kind == RunKind::RightToLeft,
            kerns: !without_kern,
            numeric,
        });
        self.stats.stop(Stage::FontShaping, timer);

        shaped
    }

    fn has_vertical_form(&mut self, face: FaceId, ch: char) -> bool {
        if let Some(&form) = self.vertical_forms.get(&(face, ch)) {
            return form;
        }

        let text = ch.encode_utf8(&mut [0; 4]).to_string();
        let size = self.fonts.faces[face as usize].upem;
        let [upright, horizontal] = [RunKind::Upright, RunKind::Horizontal].map(|kind| {
            self.shape_text(
                face,
                &text,
                kind,
                false,
                size,
                FontVariantNumeric::NORMAL,
                None,
            )[0]
            .0
        });

        let form = upright != horizontal;
        self.vertical_forms.insert((face, ch), form);

        form
    }

    fn split_into_runs(
        &mut self,
        text: &str,
        spans: &[Span],
        levels: &Levels,
        base_rubies: Option<&[Ruby]>,
    ) -> Vec<Run> {
        let forms = match (self.composition, base_rubies) {
            (Some(mode), Some(rubies)) => {
                mode.substitutions(&mut self.fonts, text, spans, rubies, self.vertical)
            }
            _ => FxHashMap::default(),
        };
        let mut runs: Vec<Run> = Vec::with_capacity(spans.len());
        let mut combined_end = 0;
        let punctuation = self.composition.and_then(composition::Mode::punctuation);
        for (index, span) in spans.iter().enumerate() {
            let stack = self.fonts.stack_for(&span.style);
            let tcy =
                span.tcy != 0 && (self.vertical || !self.is_jlreq && self.composition.is_none());
            let slice = &text[span.text.start as usize..span.text.end as usize];
            let first = slice.chars().next().unwrap();

            for (k, ch) in slice.char_indices() {
                let start = span.text.start + k as u32;
                if start < combined_end {
                    continue;
                }
                let mut end = start + ch.len_utf8() as u32;
                let is_emoji = slice[k + ch.len_utf8()..].starts_with('\u{fe0f}');
                let replacement = forms.get(&start);
                let face = if let Some(&(_, face)) = replacement {
                    face
                } else if span.atom != 0 {
                    self.fonts.primary_face(stack)
                } else if let Some(run) = runs
                    .last()
                    .filter(|run| run.span == index as u32 && run.text.end == start && is_mark(ch))
                {
                    run.face
                } else {
                    let locale = span.style.locale.as_deref();
                    self.fonts
                        .face_for(stack, if tcy { first } else { ch }, is_emoji, locale)
                };

                let level = levels.at(start);
                let replacement = replacement.map(|&(form, _)| form);
                let display = replacement.unwrap_or(ch);
                let kind = if ch == '\n'
                    || self.composition.is_some() && matches!(ch, '\u{2028}' | '\u{2029}')
                {
                    RunKind::Break
                } else if span.atom != 0 {
                    RunKind::Atom
                } else if tcy {
                    RunKind::Combined
                } else if let (Some(punctuation), Some(rubies)) = (punctuation, base_rubies)
                    && let Some((stop, cells)) = punctuation.combined_marks(
                        text,
                        start,
                        &spans[index..],
                        rubies,
                        self.vertical,
                        |c| self.fonts.covers(face, c),
                    )
                {
                    end = stop;
                    combined_end = stop;
                    RunKind::Punctuation(cells)
                } else if level % 2 == 1 {
                    RunKind::RightToLeft
                } else if !self.vertical {
                    RunKind::Horizontal
                } else {
                    match span.style.orientation {
                        Orientation::Upright => RunKind::Upright,
                        Orientation::Sideways => RunKind::Sideways,
                        Orientation::Mixed
                            if is_upright(display)
                                && !self.composition.is_some_and(|mode| mode.rotates(display))
                                || self.has_vertical_form(face, display) =>
                        {
                            RunKind::Upright
                        }
                        Orientation::Mixed => RunKind::Sideways,
                    }
                };

                let touches_space =
                    ch == ' ' || (start > 0 && text.as_bytes()[start as usize - 1] == b' ');
                let separate = touches_space
                    || replacement.is_some()
                    || matches!(kind, RunKind::Break | RunKind::Atom)
                    || matches!(kind, RunKind::Punctuation(_))
                    || self.split_pairs.is_some_and(|level| {
                        !tcy && slice[..k].ends_with(ch) && jlreq::splits_pair(ch, level)
                    });
                let joins = |run: &Run| {
                    run.kind == kind
                        && run.level == level
                        && run.span == index as u32
                        && run.face == face
                        && run.replacement.is_none()
                        && !separate
                        && (!self.is_jlreq
                            || kind != RunKind::Horizontal
                            || text[..run.text.end as usize]
                                .chars()
                                .next_back()
                                .is_some_and(is_western)
                                == is_western(ch))
                };

                match runs.last_mut() {
                    Some(run) if joins(run) => run.text.end = end,
                    _ => runs.push(Run {
                        text: start..end,
                        replacement,
                        span: index as u32,
                        face,
                        kind,
                        level,
                    }),
                }
            }
        }

        runs
    }

    fn mark_breaks(
        &mut self,
        text: &str,
        source: &Paragraph,
        block: &Style,
        paragraph: &mut ShapedParagraph,
    ) {
        if paragraph.units.len() <= 1
            || (self.is_jlreq
                && !paragraph.units.windows(2).any(|pair| {
                    pair[0].stretch == Stretch::Other && pair[1].stretch == Stretch::Other
                }))
        {
            return;
        }

        let offset = source.text.start;
        let joined = if self.is_jlreq {
            FxHashSet::default()
        } else {
            empty_boxes_after_text(text, source)
        };
        let break_text = if self.is_jlreq {
            Cow::Borrowed(text)
        } else {
            icu_break_text(text, source, &joined)
        };
        let mut breaks = linebreaks(&break_text).map(|(at, _)| at as u32).peekable();
        let is_cjk = |ch: char| ch as u32 >= 0x2e80;
        let wraps_alike = source
            .rubies
            .iter()
            .map(|ruby| &*ruby.style)
            .chain(source.boxes.iter().map(|inline_box| &*inline_box.style))
            .all(|style| nowrap(style) == nowrap(block));
        let rubies = if wraps_alike {
            Vec::new()
        } else {
            ruby_groups(source)
        };
        self.boundaries.clear();
        self.wrapping.clear();

        for k in 1..paragraph.units.len() {
            let at = paragraph.units[k].text.start - offset;
            while breaks.next_if(|&position| position < at).is_some() {}

            let mut content_end = at;
            if !joined.is_empty() {
                while joined.contains(&(content_end.wrapping_sub(3))) {
                    content_end -= 3;
                }
            }
            let before = text[..content_end as usize].chars().next_back().unwrap();
            let after = text[at as usize..].chars().next().unwrap();
            let next_to_empty_box =
                !joined.is_empty() && (joined.contains(&at) || content_end < at);
            let style = &source.spans[paragraph.units[k].span as usize].style;
            let mut allowed = breaks.peek() == Some(&at);
            let ascii = !self.is_jlreq
                && style.line_break == LineBreak::Auto
                && (' '..='~').contains(&before)
                && ('!'..='~').contains(&after);

            if ascii {
                allowed = allows_ascii_break(text, at, before, after);
            }

            if ('\u{3041}'..='\u{30FC}').contains(&after)
                && is_in_set(SMALL_KANA_AND_LONG_MARK, after)
            {
                allowed = allows_small_kana_break(style, before);
            }

            if matches!(after, 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' | '々' | '〻') {
                allowed = style.line_break == LineBreak::Loose && is_cjk(before);
            }

            if !self.is_jlreq
                && style.line_break == LineBreak::Loose
                && [before, after]
                    .iter()
                    .all(|&ch| break_property(ch as u32) == BreakClass::Inseparable)
            {
                allowed = true;
            }

            let tailored = !self.is_jlreq
                && match style.line_break {
                    LineBreak::Loose => {
                        is_cjk(before) && (is_in_set(LOOSE_BEFORE, after) || after == '〜')
                            || is_in_set(LOOSE_AFTER, before)
                    }
                    LineBreak::Normal => is_cjk(before) && after == '〜',
                    _ => false,
                };
            allowed |= tailored;

            let in_number = || {
                text[..at as usize - 1]
                    .chars()
                    .rev()
                    .take_while(|ch| ch.is_ascii_digit() || "/.,:;".contains(*ch))
                    .any(|ch| ch.is_ascii_digit())
            };
            if !self.is_jlreq && !ascii && before == '/' && after.is_ascii_digit() && !in_number() {
                allowed = true;
            }

            let opens_after_letter = || {
                is_alphanumeric(before)
                    && is_east_asian(after)
                    && break_property(after as u32) == BreakClass::OpenPunctuation
            };
            let closes_before_letter = || {
                is_east_asian(before)
                    && break_property(before as u32) == BreakClass::CloseParenthesis
                    && is_alphanumeric(after)
            };

            if !self.is_jlreq && !allowed && (opens_after_letter() || closes_before_letter()) {
                allowed = true;
            }

            let quote_between_east_asian = || {
                let is_quotation = |ch: Option<char>| {
                    ch.is_some_and(|ch| break_property(ch as u32) == BreakClass::Quotation)
                };
                let opens = is_quotation(break_text[at as usize..].chars().next())
                    && after.general_category() == GeneralCategory::InitialPunctuation
                    && is_east_asian(before)
                    && text[at as usize..]
                        .chars()
                        .nth(1)
                        .is_some_and(is_east_asian);
                let closes = is_quotation(break_text[..at as usize].chars().next_back())
                    && before.general_category() == GeneralCategory::FinalPunctuation
                    && is_east_asian(after)
                    && text[..at as usize]
                        .chars()
                        .nth_back(1)
                        .is_some_and(is_east_asian);
                opens || closes
            };
            if !self.is_jlreq && !allowed && quote_between_east_asian() {
                allowed = true;
            }

            let previous = &source.spans[paragraph.units[k - 1].span as usize].style;
            let breaks_all = if self.is_jlreq {
                style.word_break == WordBreak::BreakAll
                    && before.is_alphanumeric()
                    && after.is_alphanumeric()
            } else {
                (style.word_break == WordBreak::BreakAll
                    || previous.word_break == WordBreak::BreakAll)
                    && allows_break_all(after, style.line_break)
            };

            if breaks_all {
                allowed = true;
            }

            let keeps_all = style.word_break == WordBreak::KeepAll;
            if keeps_all {
                allowed = matches!(
                    before,
                    ' ' | '\t' | '\n' | '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{3000}'
                );
            }

            let punctuated = keeps_all
                && paragraph.units[k - 1].span == paragraph.units[k].span
                && is_punctuation(before);
            let (first, last) = (
                paragraph.units[k - 1].text.start,
                paragraph.units[k].text.end,
            );
            let elements = rubies.iter().map(|(text, style)| (text, *style)).chain(
                source
                    .boxes
                    .iter()
                    .map(|inline_box| (&inline_box.text, &*inline_box.style)),
            );
            let innermost = (!wraps_alike)
                .then(|| {
                    elements
                        .filter(|(text, _)| text.start <= first && text.end >= last)
                        .min_by_key(|(text, _)| text.len())
                })
                .flatten();
            let wraps = !nowrap(innermost.map_or(block, |(_, style)| style));
            let next_to_atom =
                !self.is_jlreq && (before == OBJECT_REPLACEMENT || after == OBJECT_REPLACEMENT);
            let is_breakable_space =
                |ch: char| matches!(ch, ' ' | '\t' | '\n' | '\u{2028}' | '\u{2029}');
            let follows_space =
                !self.is_jlreq && is_breakable_space(before) && !is_breakable_space(after);

            let icu_allows = punctuated
                || next_to_atom
                || follows_space
                || allowed
                    && (ascii || tailored || !is_no_line_start(after) && !is_no_line_end(before));
            if self.is_jlreq {
                paragraph.units[k].has_soft_wrap = icu_allows;
                paragraph.units[k].can_break_before = icu_allows && wraps;
                continue;
            }
            let is_scanned = style.word_break == WordBreak::Normal
                && !breaks_all
                && !next_to_atom
                && !next_to_empty_box
                && !is_breakable_space(before)
                && !is_breakable_space(after);
            self.boundaries.push(Boundary {
                before,
                after,
                icu_allows,
                is_scanned,
                has_normal_rules: style.line_break == LineBreak::Auto,
            });
            self.wrapping.push(wraps);
        }

        if self.is_jlreq {
            return;
        }

        let breaks = breakable_positions(&self.boundaries);
        for (unit, (has_soft_wrap, &wraps)) in paragraph.units[1..]
            .iter_mut()
            .zip(breaks.into_iter().zip(&self.wrapping))
        {
            unit.has_soft_wrap = has_soft_wrap;
            unit.can_break_before = has_soft_wrap && wraps;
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

fn push_reading_parts(
    paragraph: &mut ShapedParagraph,
    reading: &ShapedParagraph,
    offset: f32,
    text: &Range<u32>,
) {
    let mut pen = 0.0;

    for part in &reading.units {
        let start = paragraph.glyphs.len() as u32;
        for glyph in &reading.glyphs[part.glyphs.start as usize..part.glyphs.end as usize] {
            paragraph.glyphs.push(Glyph {
                inline_offset: glyph.inline_offset + pen,
                block_offset: glyph.block_offset + offset,
                text: text.clone(),
                ..glyph.clone()
            });
        }

        paragraph.parts.push(start..paragraph.glyphs.len() as u32);
        pen += part.advance;
    }
}

fn allows_break_all(ch: char, line_break: LineBreak) -> bool {
    !(line_break != LineBreak::Loose && matches!(ch, '\u{2010}' | '\u{2013}'))
        && ch != '\u{a0}'
        && (ch == '\\' || !is_punctuation(ch))
}

fn is_punctuation(ch: char) -> bool {
    matches!(
        ch.general_category(),
        GeneralCategory::OpenPunctuation
            | GeneralCategory::ClosePunctuation
            | GeneralCategory::InitialPunctuation
            | GeneralCategory::FinalPunctuation
            | GeneralCategory::OtherPunctuation
    )
}

fn is_alphanumeric(ch: char) -> bool {
    match break_property(ch as u32) {
        BreakClass::Alphabetic
        | BreakClass::HebrewLetter
        | BreakClass::Numeric
        | BreakClass::Ambiguous
        | BreakClass::Surrogate
        | BreakClass::Unknown => true,
        BreakClass::ComplexContext => !matches!(
            ch.general_category(),
            GeneralCategory::NonspacingMark | GeneralCategory::SpacingMark
        ),
        _ => false,
    }
}

fn allows_ascii_break(text: &str, at: u32, before: char, after: char) -> bool {
    match before {
        ' ' => true,
        '-' if after.is_ascii_digit() => text[..at as usize - 1]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric()),
        '-' => !matches!(after, ',' | '.'),
        '?' => !"!\"'),./:;?]}".contains(after),
        _ => "(<[{".contains(after) && "!\"#%&)*+,.:;=>\\]|}~".contains(before),
    }
}

fn ruby_groups(source: &Paragraph) -> Vec<(Range<u32>, &Style)> {
    let mut rubies: Vec<(Range<u32>, &Style)> = Vec::new();
    for ruby in &source.rubies {
        match rubies.last_mut() {
            Some(last) if last.0.start == ruby.group => last.0.end = last.0.end.max(ruby.base.end),
            _ => rubies.push((ruby.group..ruby.base.end, &ruby.style)),
        }
    }

    rubies
}

fn stand_in_glyph(run: &Run, size: f32) -> Glyph {
    Glyph {
        face: run.face,
        id: 0,
        text: run.text.clone(),
        inline_offset: 0.0,
        block_offset: 0.0,
        shaped_offset: 0.0,
        size,
        x_scale: 1.0,
        sideways: false,
        role: Role::Ruby,
        color: [0; 4],
        is_emboldened: false,
    }
}

fn new_unit(
    run: &Run,
    size: f32,
    text: Range<u32>,
    glyphs: Range<u32>,
    advance: f32,
    stretch: Stretch,
) -> Unit {
    Unit {
        text,
        glyphs,
        annotation_glyphs: 0..0,
        advance,
        size,
        annotation_size: 0.0,
        reading_extent: (0.0, 0.0),
        face: run.face,
        span: run.span,
        overhang: 0.0,
        parent_end: u32::MAX,
        can_break_before: false,
        has_soft_wrap: false,
        stretch,
        is_hard_break: false,
        is_soft_hyphen: false,
        atom: 0,
        atom_offset: 0.0,
        reach: 0.0,
        is_space: false,
        can_hang: false,
        has_ruby: false,
        expands: stretch == Stretch::Cjk,
        base_advance: advance,
        ink: (f32::NEG_INFINITY, f32::NEG_INFINITY),
        bidi_level: run.level,
        paint_kerning: 0.0,
        outer_edges: (0.0, 0.0),
    }
}

fn outer_edges(ruby: &Ruby, source: &Paragraph) -> (f32, f32) {
    let lead = source
        .spans
        .iter()
        .find(|span| span.text.start == ruby.base.start)
        .map_or(0.0, |span| ruby.outer_lead.min(span.lead));
    let trail = source
        .spans
        .iter()
        .find(|span| span.text.end == ruby.base.end)
        .map_or(0.0, |span| span.trail - ruby.base_trail);
    (lead, trail)
}

fn add_span_edges(paragraph: &mut ShapedParagraph, span: &Span, run: &Run, first_unit: usize) {
    if span.text.start == run.text.start && span.lead != 0.0 {
        let unit = &mut paragraph.units[first_unit];
        unit.advance += span.lead;

        if unit.atom != 0 {
            unit.atom_offset += span.lead;
        }

        for glyph in &mut paragraph.glyphs[unit.glyphs.start as usize..unit.glyphs.end as usize] {
            glyph.inline_offset += span.lead;
        }
    }

    if span.text.end == run.text.end {
        let last = paragraph.units.last_mut().unwrap();
        last.advance += span.trail;
        last.reach -= span.trail.min(0.0);
    }
}

fn icu_break_text<'a>(text: &'a str, source: &Paragraph, joined: &FxHashSet<u32>) -> Cow<'a, str> {
    let has_quotes = text.contains(['\u{201c}', '\u{2018}', '\u{201d}']);
    if joined.is_empty() && !has_quotes {
        return Cow::Borrowed(text);
    }

    let mut break_text: Option<String> = (!joined.is_empty()).then(|| {
        let mut owned = text.to_string();
        for &at in joined {
            owned.replace_range(at as usize..at as usize + 3, "\u{20d0}");
        }
        owned
    });

    if has_quotes {
        for span in &source.spans {
            let start = (span.text.start - source.text.start) as usize;
            let end = (span.text.end - source.text.start) as usize;
            for (at, ch) in text[start..end].char_indices() {
                if let Some(stand_in) = quote_stand_in(ch, &span.style) {
                    break_text
                        .get_or_insert_with(|| text.to_string())
                        .replace_range(start + at..start + at + 3, stand_in);
                }
            }
        }
    }

    match break_text {
        Some(owned) => Cow::Owned(owned),
        None => Cow::Borrowed(text),
    }
}

fn quote_stand_in(ch: char, style: &Style) -> Option<&'static str> {
    if !matches!(ch, '\u{201c}' | '\u{2018}' | '\u{201d}') {
        return None;
    }

    let language = style
        .locale
        .as_deref()
        .map(|locale| locale.split(['-', '_']).next().unwrap());
    let uses_root_quotes = language.is_none_or(|language| {
        language.eq_ignore_ascii_case("en")
            || language.eq_ignore_ascii_case("zh")
            || language.eq_ignore_ascii_case("ko")
    });
    let is_japanese = language.is_some_and(|language| language.eq_ignore_ascii_case("ja"));
    let opens_and_closes = uses_root_quotes || is_japanese && style.line_break != LineBreak::Auto;
    match ch {
        '\u{201c}' if opens_and_closes => Some("\u{201a}"),
        '\u{2018}' if uses_root_quotes => Some("\u{201a}"),
        '\u{201d}' if opens_and_closes => Some("\u{2046}"),
        _ => None,
    }
}

fn empty_boxes_after_text(text: &str, source: &Paragraph) -> FxHashSet<u32> {
    if source.boxes.is_empty() || !text.contains('\u{2060}') {
        return FxHashSet::default();
    }

    let mut empty: Vec<u32> = source
        .boxes
        .iter()
        .map(|inline_box| {
            let start = inline_box.text.start - source.text.start;
            (
                start,
                &text[start as usize..(inline_box.text.end - source.text.start) as usize],
            )
        })
        .filter(|(_, box_text)| *box_text == "\u{2060}")
        .map(|(start, _)| start)
        .collect();
    if empty.is_empty() {
        return FxHashSet::default();
    }
    empty.sort_unstable();
    empty.dedup();

    let mut joined = FxHashSet::default();
    for start in empty {
        let follows_text = start > 0 && !text[..start as usize].ends_with('\u{2060}');
        if follows_text || joined.contains(&start.wrapping_sub(3)) {
            joined.insert(start);
        }
    }
    joined
}

fn is_east_asian(ch: char) -> bool {
    ch.width() == Some(2) || matches!(ch, '\u{FF61}'..='\u{FFDC}' | '\u{FFE8}'..='\u{FFEE}')
}

fn allows_small_kana_break(style: &Style, before: char) -> bool {
    before as u32 >= 0x2e80
        && match style.line_break {
            LineBreak::Auto => style.locale.as_deref().is_some_and(is_japanese),
            LineBreak::Strict => false,
            LineBreak::Normal | LineBreak::Loose | LineBreak::Anywhere => true,
        }
}

fn mark_reading_breaks(text: &str, spans: &[Span], paragraph: &mut ShapedParagraph) {
    let (Some(first), Some(last)) = (paragraph.units.first(), paragraph.units.last()) else {
        return;
    };

    let start = first.text.start;
    let mut breaks = linebreaks(&text[start as usize..last.text.end as usize])
        .map(|(at, _)| at as u32 + start)
        .peekable();

    for k in 1..paragraph.units.len() {
        let at = paragraph.units[k].text.start;
        while breaks.next_if(|&position| position < at).is_some() {}

        let before = text[..at as usize].chars().next_back().unwrap();
        let after = text[at as usize..].chars().next().unwrap();
        let style = &spans[paragraph.units[k].span as usize].style;

        paragraph.units[k].has_soft_wrap = match is_in_set(SMALL_KANA_AND_LONG_MARK, after) {
            true => allows_small_kana_break(style, before),
            false => breaks.peek() == Some(&at),
        };
    }
}

fn trim_punctuation(text: &str, source: &Paragraph, paragraph: &mut ShapedParagraph) {
    for unit in &mut paragraph.units {
        if unit.atom != 0 || unit.is_hard_break || unit.stretch == Stretch::Skip {
            continue;
        }

        let mut chars = text[unit.text.start as usize..unit.text.end as usize].chars();
        let (Some(ch), None) = (chars.next(), chars.next()) else {
            continue;
        };

        let cp = ch as u32;
        if cp < 0x80
            || (0x3400..=0x9FFF).contains(&cp)
            || (0x3040..=0x30FA).contains(&cp)
            || (0x30FC..=0x30FF).contains(&cp)
        {
            continue;
        }

        let natural = unit.advance - source.spans[unit.span as usize].style.letter_spacing;
        if (natural - unit.size).abs() > unit.size * 0.02 {
            continue;
        }

        let (trim_before, trim) = match jlreq::classify(ch, false, true) {
            jlreq::OPENING_BRACKET => (unit.size / 2.0, unit.size / 2.0),
            jlreq::CLOSING_BRACKET | jlreq::FULL_STOP | jlreq::COMMA => (0.0, unit.size / 2.0),
            jlreq::MIDDLE_DOT => (unit.size / 4.0, unit.size / 2.0),
            _ => continue,
        };

        unit.advance -= trim;
        for glyph in &mut paragraph.glyphs[unit.glyphs.start as usize..unit.glyphs.end as usize] {
            glyph.inline_offset -= trim_before;
            glyph.shaped_offset -= trim_before;
        }
    }
}

pub fn opportunities(units: &[Unit], line: Range<usize>) -> impl Iterator<Item = u32> + '_ {
    line.scan((true, 0), |(after, trailing), k| {
        let unit = &units[k];
        let count = *trailing + (unit.expands && !*after) as u32;
        if unit.stretch == Stretch::Skip {
            *trailing = 0;
        } else {
            (*after, *trailing) = if unit.expands || unit.has_ruby {
                (true, 1)
            } else {
                (false, 0)
            };
        }
        Some(count)
    })
}

fn is_japanese(lang: &str) -> bool {
    lang.split(['-', '_'])
        .next()
        .unwrap()
        .eq_ignore_ascii_case("ja")
}

fn split_key(spans: &[Span], role: Role) -> Option<(Role, u32)> {
    spans.first().map(|span| (role, span.text.start))
}

fn in_text_order(raw: &[RawGlyph], text: &str) -> Vec<RawGlyph> {
    let letters: Vec<u32> = text
        .char_indices()
        .filter(|&(index, ch)| index == 0 || !is_mark(ch))
        .map(|(index, _)| index as u32)
        .collect();
    let letter = |index: u32| letters[letters.partition_point(|&start| start <= index) - 1];

    let mut groups: Vec<(u32, Range<usize>)> = Vec::new();
    for (k, &(_, index, _)) in raw.iter().enumerate() {
        match groups.last_mut() {
            Some((last, glyphs)) if *last == letter(index) => glyphs.end = k + 1,
            _ => groups.push((letter(index), k..k + 1)),
        }
    }
    groups.sort_by_key(|(letter, _)| *letter);

    groups
        .into_iter()
        .flat_map(|(_, glyphs)| raw[glyphs].iter().copied())
        .collect()
}

fn fill_cluster_starts(
    raw: &[RawGlyph],
    groups: &mut Vec<(usize, u32, u32)>,
    starts: &mut Vec<Option<u32>>,
) {
    groups.clear();
    for (k, &(_, index, _)) in raw.iter().enumerate() {
        match groups.last_mut() {
            Some((_, first, last)) if index <= *last => *first = (*first).min(index),
            _ => groups.push((k, index, index)),
        }

        while let [.., (_, _, before), (_, first, _)] = groups[..]
            && first < before
        {
            let (_, first, last) = groups.pop().unwrap();
            let merged = groups.last_mut().unwrap();
            merged.1 = merged.1.min(first);
            merged.2 = merged.2.max(last);
        }
    }

    starts.clear();
    starts.resize(raw.len(), None);
    for &(glyph, first, _) in groups.iter() {
        starts[glyph] = Some(first);
    }
}

#[cfg(test)]
fn cluster_starts(raw: &[RawGlyph]) -> Vec<Option<u32>> {
    let mut groups = Vec::new();
    let mut starts = Vec::new();
    fill_cluster_starts(raw, &mut groups, &mut starts);
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starts(indices: &[u32]) -> Vec<Option<u32>> {
        let raw: Vec<(u32, u32, [f32; 4])> =
            indices.iter().map(|&index| (0, index, [0.0; 4])).collect();
        cluster_starts(&raw)
    }

    #[test]
    fn text_in_order_starts_a_cluster_at_each_new_index() {
        assert_eq!(starts(&[0, 0, 3, 6]), [Some(0), None, Some(3), Some(6)]);
    }

    #[test]
    fn right_to_left_glyphs_form_one_cluster() {
        assert_eq!(starts(&[12, 8, 4, 0]), [Some(0), None, None, None]);
    }

    #[test]
    fn a_reordered_vowel_sign_stays_with_its_syllable() {
        assert_eq!(starts(&[3, 0, 6]), [Some(0), None, Some(6)]);
    }

    #[test]
    fn right_to_left_glyphs_come_back_in_text_order_with_their_marks() {
        let glyph = |index: u32| (0, index, [0.0; 4]);
        let visual = vec![glyph(3), glyph(1), glyph(0)];
        let indices: Vec<u32> = in_text_order(&visual, "a\u{301}b")
            .iter()
            .map(|&(_, index, _)| index)
            .collect();
        assert_eq!(indices, [1, 0, 3]);
    }

    #[test]
    fn clusters_that_would_overlap_merge() {
        assert_eq!(
            starts(&[3, 0, 5, 2, 8]),
            [Some(0), None, None, None, Some(8)]
        );
    }
}
