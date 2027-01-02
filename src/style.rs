use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::css::cascade::Styled;
use crate::css::properties::ComputedStyle;
use crate::css::types::{
    self as computed, FontVariantNumeric, LineBreak, LineHeight, RubyPosition, VerticalAlign,
    WordBreak,
};
use crate::css::values::{Color as CssColor, LengthPercentage, Rgba};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BoxDisplay {
    Block,
    Inline,
    InlineBlock,
    None,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BorderColor {
    Current,
    Rgba([u8; 4]),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align {
    Start,
    End,
    Center,
    Justify,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum AlignLast {
    Auto,
    Start,
    End,
    Center,
    Justify,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Orientation {
    Mixed,
    Upright,
    Sideways,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum WhiteSpace {
    Normal,
    Nowrap,
    Pre,
    PreWrap,
    PreLine,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BorderKind {
    None,
    Solid,
    Dotted,
    Dashed,
    Double,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Marker {
    None,
    Disc,
    Circle,
    Square,
    Other,
}

pub const UNDERLINE: u8 = 1;
pub const OVERLINE: u8 = 2;
pub const LINE_THROUGH: u8 = 4;

pub const WIDTH: u8 = 0;
pub const HEIGHT: u8 = 1;
pub const MIN_WIDTH: u8 = 2;
pub const MIN_HEIGHT: u8 = 3;
pub const MAX_WIDTH: u8 = 4;
pub const MAX_HEIGHT: u8 = 5;

pub const READER_TEXT: [u8; 4] = [255, 255, 255, 0];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Length {
    Px(f32),
    Percent(f32),
}

impl Length {
    pub fn resolve(self, basis: f32) -> f32 {
        match self {
            Length::Px(px) => px,
            Length::Percent(percent) => basis * percent / 100.0,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Style {
    pub display: BoxDisplay,
    pub vertical: bool,
    pub font_size: f32,
    pub family: Arc<[Box<str>]>,
    pub weight: u16,
    pub italic: bool,
    pub numeric: FontVariantNumeric,
    pub line_height: LineHeight,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub color: [u8; 4],
    pub background: [u8; 4],
    pub decoration: u8,
    pub underline_offset: Option<f32>,
    pub decoration_thickness: Option<f32>,
    pub is_combined: bool,
    pub emphasis: char,
    pub emphasis_color: BorderColor,
    pub emphasis_position: computed::TextEmphasisPosition,
    pub orientation: Orientation,
    pub line_break: LineBreak,
    pub ruby_position: RubyPosition,
    pub word_break: WordBreak,
    pub hyphens: computed::Hyphens,
    pub break_word: bool,
    pub break_anywhere: bool,
    pub white_space: WhiteSpace,
    pub margin: [Option<Length>; 4],
    pub padding: [Length; 4],
    pub border_width: [f32; 4],
    pub border_style: [BorderKind; 4],
    pub border_color: [BorderColor; 4],
    pub size: [Option<Length>; 6],
    pub orphans: usize,
    pub widows: usize,
    pub text_indent: Length,
    pub text_align: Align,
    pub text_align_last: AlignLast,
    pub vertical_align: VerticalAlign,
    pub avoid_break_inside: bool,
    pub avoid_break_before: bool,
    pub avoid_break_after: bool,
    pub break_before: bool,
    pub break_after: bool,
    pub is_border_box: bool,
    pub contains_glyphs: bool,
    pub locale: Option<Arc<str>>,
    pub relative: bool,
    pub inset: [Option<f32>; 4],
    pub is_list_item: bool,
    pub marker: Marker,
}

thread_local! {
    static SERIF: Arc<[Box<str>]> = Arc::from([Box::from("serif")]);
}

impl Style {
    pub fn initial() -> Style {
        Style {
            display: BoxDisplay::Inline,
            vertical: false,
            font_size: 16.0,
            family: SERIF.with(Arc::clone),
            weight: 400,
            italic: false,
            numeric: FontVariantNumeric::NORMAL,
            line_height: LineHeight::Normal,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            color: [0, 0, 0, 255],
            background: [0, 0, 0, 0],
            decoration: 0,
            underline_offset: None,
            decoration_thickness: None,
            is_combined: false,
            emphasis: '\0',
            emphasis_color: BorderColor::Current,
            emphasis_position: computed::TextEmphasisPosition::default(),
            orientation: Orientation::Mixed,
            line_break: LineBreak::Auto,
            ruby_position: RubyPosition::Alternate,
            word_break: WordBreak::Normal,
            hyphens: computed::Hyphens::Manual,
            break_word: false,
            break_anywhere: false,
            white_space: WhiteSpace::Normal,
            margin: [Some(Length::Px(0.0)); 4],
            padding: [Length::Px(0.0); 4],
            border_width: [3.0; 4],
            border_style: [BorderKind::None; 4],
            border_color: [BorderColor::Current; 4],
            size: [None; 6],
            orphans: 2,
            widows: 2,
            text_indent: Length::Px(0.0),
            text_align: Align::Start,
            text_align_last: AlignLast::Auto,
            vertical_align: VerticalAlign::Baseline,
            avoid_break_inside: false,
            avoid_break_before: false,
            avoid_break_after: false,
            break_before: false,
            break_after: false,
            is_border_box: false,
            contains_glyphs: false,
            locale: None,
            relative: false,
            inset: [None; 4],
            is_list_item: false,
            marker: Marker::Disc,
        }
    }

    pub(crate) fn inherited(&self) -> Style {
        Style {
            vertical: self.vertical,
            font_size: self.font_size,
            family: self.family.clone(),
            weight: self.weight,
            italic: self.italic,
            numeric: self.numeric,
            line_height: self.line_height,
            letter_spacing: self.letter_spacing,
            word_spacing: self.word_spacing,
            color: self.color,
            underline_offset: self.underline_offset,
            is_combined: self.is_combined,
            emphasis: self.emphasis,
            emphasis_color: self.emphasis_color,
            emphasis_position: self.emphasis_position,
            orientation: self.orientation,
            line_break: self.line_break,
            ruby_position: self.ruby_position,
            word_break: self.word_break,
            hyphens: self.hyphens,
            break_word: self.break_word,
            break_anywhere: self.break_anywhere,
            white_space: self.white_space,
            orphans: self.orphans,
            widows: self.widows,
            text_indent: self.text_indent,
            text_align: self.text_align,
            text_align_last: self.text_align_last,
            contains_glyphs: self.contains_glyphs,
            locale: self.locale.clone(),
            marker: self.marker,
            ..Style::initial()
        }
    }

    pub fn anonymous_block(&self) -> Style {
        Style {
            display: BoxDisplay::Block,
            ..self.inherited()
        }
    }

    pub fn border(&self, side: usize) -> f32 {
        if self.border_style[side] == BorderKind::None {
            0.0
        } else {
            self.border_width[side]
        }
    }

    pub fn line_height_px(&self, normal: f32) -> f32 {
        match self.line_height {
            LineHeight::Normal => normal,
            LineHeight::Number(number) => number * self.font_size,
            LineHeight::Length(px) => px,
        }
    }

    pub fn resolve_color(&self, color: BorderColor) -> [u8; 4] {
        match color {
            BorderColor::Current => self.color,
            BorderColor::Rgba(rgba) => rgba,
        }
    }
}

impl Style {
    pub fn new(computed: &ComputedStyle, family: Arc<[Box<str>]>) -> Style {
        let current = computed.inherited_text.color.resolve(Rgba::BLACK);
        let length = |value: &LengthPercentage| match value.percentage {
            Some(percent) if value.length == 0.0 => Length::Percent(percent),
            _ => Length::Px(value.length),
        };
        let auto = |value: &computed::Auto| match value {
            computed::Auto::Auto => None,
            computed::Auto::Length(value) => Some(length(value)),
        };
        let size = |value: &computed::Size| match value {
            computed::Size::Length(value) => Some(length(value)),
            _ => None,
        };
        let px = |value: &computed::Auto| match value {
            computed::Auto::Auto => None,
            computed::Auto::Length(value) => Some(value.length),
        };
        let color = |value: &CssColor| match value {
            CssColor::CurrentColor => BorderColor::Current,
            value => BorderColor::Rgba(bytes(value.resolve(current))),
        };
        let (display, is_list_item) = display(computed.layout.display);

        Style {
            display,
            vertical: computed.inherited_box.writing_mode != computed::WritingMode::HorizontalTb,
            font_size: computed.font.font_size,
            family,
            weight: computed.font.font_weight.round() as u16,
            italic: computed.font.font_style != computed::FontStyle::Normal,
            numeric: computed.font.font_variant_numeric,
            line_height: computed.font.line_height,
            letter_spacing: computed.font.letter_spacing,
            word_spacing: computed.font.word_spacing,
            color: bytes(current),
            background: bytes(computed.background.background_color.resolve(current)),
            decoration: decoration(&computed.text.text_decoration_line),
            underline_offset: computed
                .inherited_text
                .text_underline_offset
                .map(|offset| offset.resolve(computed.font.font_size)),
            decoration_thickness: match computed.text.text_decoration_thickness {
                computed::DecorationLength::Length(length) => {
                    Some(length.resolve(computed.font.font_size))
                }
                _ => None,
            },
            is_combined: computed.inherited_text.text_combine_upright
                == computed::TextCombineUpright::All,
            emphasis: emphasis(&computed.inherited_text.text_emphasis_style),
            emphasis_color: color(&computed.inherited_text.text_emphasis_color),
            emphasis_position: computed.inherited_text.text_emphasis_position,
            orientation: match computed.inherited_box.text_orientation {
                computed::TextOrientation::Mixed => Orientation::Mixed,
                computed::TextOrientation::Upright => Orientation::Upright,
                computed::TextOrientation::Sideways => Orientation::Sideways,
            },
            line_break: match computed.inherited_text.line_break {
                LineBreak::Anywhere => LineBreak::Auto,
                line_break => line_break,
            },
            break_anywhere: computed.inherited_text.line_break == LineBreak::Anywhere,
            orphans: computed.inherited_text.orphans as usize,
            widows: computed.inherited_text.widows as usize,
            hyphens: computed.inherited_text.hyphens,
            ruby_position: computed.inherited_text.ruby_position,
            word_break: match computed.inherited_text.word_break {
                WordBreak::BreakWord => WordBreak::Normal,
                word_break => word_break,
            },
            break_word: computed.inherited_text.overflow_wrap != computed::OverflowWrap::Normal
                || computed.inherited_text.word_break == computed::WordBreak::BreakWord,
            white_space: white_space(
                computed.inherited_text.white_space_collapse,
                computed.inherited_text.text_wrap_mode,
            ),
            margin: [
                &computed.margin.margin_top,
                &computed.margin.margin_right,
                &computed.margin.margin_bottom,
                &computed.margin.margin_left,
            ]
            .map(auto),
            padding: [
                &computed.padding.padding_top,
                &computed.padding.padding_right,
                &computed.padding.padding_bottom,
                &computed.padding.padding_left,
            ]
            .map(length),
            border_width: [
                computed.border.border_top_width,
                computed.border.border_right_width,
                computed.border.border_bottom_width,
                computed.border.border_left_width,
            ],
            border_style: [
                computed.border.border_top_style,
                computed.border.border_right_style,
                computed.border.border_bottom_style,
                computed.border.border_left_style,
            ]
            .map(border_style),
            border_color: [
                &computed.border.border_top_color,
                &computed.border.border_right_color,
                &computed.border.border_bottom_color,
                &computed.border.border_left_color,
            ]
            .map(color),
            size: [
                &computed.geometry.width,
                &computed.geometry.height,
                &computed.geometry.min_width,
                &computed.geometry.min_height,
                &computed.geometry.max_width,
                &computed.geometry.max_height,
            ]
            .map(size),
            text_indent: length(&computed.inherited_text.text_indent),
            text_align: match computed.inherited_text.text_align {
                computed::TextAlign::End | computed::TextAlign::Right => Align::End,
                computed::TextAlign::Center | computed::TextAlign::CenterOrInherit => Align::Center,
                computed::TextAlign::Justify => Align::Justify,
                _ => Align::Start,
            },
            text_align_last: match computed.inherited_text.text_align_last {
                computed::TextAlignLast::Auto => AlignLast::Auto,
                computed::TextAlignLast::End | computed::TextAlignLast::Right => AlignLast::End,
                computed::TextAlignLast::Center => AlignLast::Center,
                computed::TextAlignLast::Justify => AlignLast::Justify,
                _ => AlignLast::Start,
            },
            vertical_align: match computed.layout.vertical_align {
                VerticalAlign::Length(length) => {
                    let line_height = match computed.font.line_height {
                        LineHeight::Normal => computed.font.font_size,
                        LineHeight::Number(number) => number * computed.font.font_size,
                        LineHeight::Length(px) => px,
                    };
                    VerticalAlign::Length(LengthPercentage {
                        length: length.resolve(line_height),
                        percentage: None,
                    })
                }
                vertical_align => vertical_align,
            },
            avoid_break_inside: computed.layout.break_inside != computed::BreakInside::Auto,
            avoid_break_before: computed.layout.break_before.avoids(),
            avoid_break_after: computed.layout.break_after.avoids(),
            break_before: computed.layout.break_before.forces(),
            break_after: computed.layout.break_after.forces(),
            is_border_box: computed.geometry.box_sizing == computed::BoxSizing::BorderBox,
            contains_glyphs: computed.font.line_box_contain_glyphs,
            locale: computed.font.locale.clone(),
            relative: computed.geometry.position == computed::Position::Relative,
            inset: [
                &computed.geometry.top,
                &computed.geometry.right,
                &computed.geometry.bottom,
                &computed.geometry.left,
            ]
            .map(px),
            is_list_item,
            marker: match &computed.inherited_box.list_style_type {
                computed::ListStyleType::None => Marker::None,
                computed::ListStyleType::Name(name) => match name.as_str() {
                    "disc" => Marker::Disc,
                    "circle" => Marker::Circle,
                    "square" => Marker::Square,
                    _ => Marker::Other,
                },
                computed::ListStyleType::String(_) => Marker::Other,
            },
        }
    }
}

fn bytes(rgba: Rgba) -> [u8; 4] {
    [rgba.red, rgba.green, rgba.blue, rgba.alpha].map(|channel| (channel * 255.0).round() as u8)
}

fn display(display: computed::Display) -> (BoxDisplay, bool) {
    use computed::Display as Computed;
    match display {
        Computed::None => (BoxDisplay::None, false),
        Computed::Contents | Computed::Inline | Computed::Ruby | Computed::RubyText => {
            (BoxDisplay::Inline, false)
        }
        Computed::InlineBlock
        | Computed::InlineFlowRoot
        | Computed::InlineListItem
        | Computed::InlineFlex
        | Computed::InlineGrid
        | Computed::InlineTable => (BoxDisplay::InlineBlock, false),
        Computed::ListItem => (BoxDisplay::Block, true),
        _ => (BoxDisplay::Block, false),
    }
}

const CACHE_LIMIT: usize = 16384;

#[derive(Default)]
pub struct StyleCache {
    styles: FxHashMap<usize, (Arc<ComputedStyle>, Arc<Style>)>,
    families: FxHashMap<usize, Arc<[Box<str>]>>,
}

impl StyleCache {
    pub fn convert(
        &mut self,
        styled: Option<&Styled>,
        adjust: impl FnOnce(&mut Style),
    ) -> Option<Arc<Style>> {
        let computed = &styled?.style;
        let key = Arc::as_ptr(computed) as usize;
        if let Some((_, style)) = self.styles.get(&key) {
            return Some(style.clone());
        }

        if self.styles.len() >= CACHE_LIMIT {
            *self = StyleCache::default();
        }
        let families = &computed.font.font_family;
        let family = self
            .families
            .entry(Arc::as_ptr(families).cast::<()>() as usize)
            .or_insert_with(|| family_names(families));
        let mut style = Style::new(computed, family.clone());
        adjust(&mut style);
        let style = Arc::new(style);
        self.styles.insert(key, (computed.clone(), style.clone()));
        Some(style)
    }
}

pub fn family_names(families: &[computed::Family]) -> Arc<[Box<str>]> {
    families.iter().map(family_name).collect()
}

fn family_name(family: &computed::Family) -> Box<str> {
    match family {
        computed::Family::Named(name) => computed::named_family(name),
        computed::Family::Generic(name) => (*name).into(),
    }
}

pub(crate) fn decoration(line: &computed::TextDecorationLine) -> u8 {
    [
        (line.underline, UNDERLINE),
        (line.overline, OVERLINE),
        (line.line_through, LINE_THROUGH),
    ]
    .iter()
    .filter(|(is_set, _)| *is_set)
    .fold(0, |bits, (_, bit)| bits | bit)
}

pub(crate) fn emphasis(style: &computed::TextEmphasisStyle) -> char {
    use computed::EmphasisShape as Shape;
    match style {
        computed::TextEmphasisStyle::None => '\0',
        computed::TextEmphasisStyle::Text(text) => text.chars().next().unwrap_or('\0'),
        computed::TextEmphasisStyle::Shape { is_open, shape } => {
            match (shape.unwrap_or(Shape::Sesame), is_open) {
                (Shape::Dot, false) => '\u{2022}',
                (Shape::Dot, true) => '\u{25e6}',
                (Shape::Circle, false) => '\u{25cf}',
                (Shape::Circle, true) => '\u{25cb}',
                (Shape::DoubleCircle, false) => '\u{25c9}',
                (Shape::DoubleCircle, true) => '\u{25ce}',
                (Shape::Triangle, false) => '\u{25b2}',
                (Shape::Triangle, true) => '\u{25b3}',
                (Shape::Sesame, false) => '\u{fe45}',
                (Shape::Sesame, true) => '\u{fe46}',
            }
        }
    }
}

pub(crate) fn border_style(style: computed::BorderStyle) -> BorderKind {
    match style {
        computed::BorderStyle::None | computed::BorderStyle::Hidden => BorderKind::None,
        computed::BorderStyle::Dotted => BorderKind::Dotted,
        computed::BorderStyle::Dashed => BorderKind::Dashed,
        computed::BorderStyle::Double => BorderKind::Double,
        _ => BorderKind::Solid,
    }
}

pub(crate) fn white_space(
    collapse: computed::WhiteSpaceCollapse,
    wrap: computed::TextWrapMode,
) -> WhiteSpace {
    use computed::{TextWrapMode, WhiteSpaceCollapse};
    match (collapse, wrap) {
        (WhiteSpaceCollapse::Collapse, TextWrapMode::NoWrap) => WhiteSpace::Nowrap,
        (WhiteSpaceCollapse::Collapse, _) => WhiteSpace::Normal,
        (WhiteSpaceCollapse::PreserveBreaks, _) => WhiteSpace::PreLine,
        (_, TextWrapMode::NoWrap) => WhiteSpace::Pre,
        _ => WhiteSpace::PreWrap,
    }
}
