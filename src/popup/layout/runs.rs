use std::borrow::Cow;
use std::sync::{self, Arc, OnceLock};

use rustc_hash::FxHashMap;
use taffy::{
    AvailableSpace, BlockContext, Clear, CoreStyle, Layout, LayoutInput, LayoutOutput,
    LayoutPartialTree, MaybeMath, MaybeResolve, NodeId, Point, ResolveOrZero, RunMode, Size,
    compute_leaf_layout,
};

use crate::css::dom::{Dom, Kind};
use crate::css::properties::ComputedStyle;
use crate::css::selectors::PseudoElement;
use crate::css::types::{
    Auto, DecorationLength, Display, DisplayInside, Family, FontStyle, GENERIC_FAMILIES, LineBreak,
    LineHeight, ListStylePosition, ListStyleType, Overflow, OverflowWrap, Position, RubyPosition,
    TextAlign, TextCombineUpright, TextOrientation, VerticalAlign, WhiteSpaceCollapse, WordBreak,
    WritingMode,
};
use crate::css::values::{LengthPercentage, Rgba};
use crate::font::{Face, Fonts};
use crate::geom::Rect;
use crate::layout::{
    HostLayout, LineInset, OutsideAtom, bullet_metrics, for_each_pen, metrics, overhang, snap,
};
use crate::platform::{LATIN_FAMILIES, cjk_families};
use crate::popup::PopupDocument;
use crate::popup::commands::{resolved_rgba, rgba};
use crate::popup::taffy_style::{TaffyStyle, resolve_calc_value};
use crate::settings::Settings;
use crate::shape::{Glyph, Role, ShapedParagraph, Unit};
use crate::stats::{Stage, Stats};
use crate::style::{
    Align, BorderColor, BorderKind, BoxDisplay, Length, Orientation, READER_TEXT, Style, WIDTH,
    WhiteSpace, border_style, decoration, emphasis, family_names, white_space,
};
use crate::tree::{BlockBox, Child, DocumentNode, Paragraph, Resources, Tree, TreeBuilder};

use super::{
    BoxTree, ItemContent, LaidRun, RunId, display_inside, is_absolutely_positioned, is_list_item,
    layout_input, union_into,
};

fn find_block(node: &mut BlockBox, id: u32) -> Option<&mut BlockBox> {
    if node.element == id {
        return Some(node);
    }

    node.children.iter_mut().find_map(|child| match child {
        Child::Block(block) => find_block(block, id),
        Child::Paragraph(_) => None,
    })
}

#[derive(Clone, Copy)]
pub(super) enum RunPiece {
    Node(usize),
    Before(usize),
    After(usize),
    PseudoText(usize, bool),
    Open(usize, bool),
    Close(usize, bool),
    Positioned(usize),
}

impl RunPiece {
    pub(super) fn node(&self) -> usize {
        match *self {
            RunPiece::Node(id)
            | RunPiece::Before(id)
            | RunPiece::After(id)
            | RunPiece::PseudoText(id, _)
            | RunPiece::Open(id, _)
            | RunPiece::Close(id, _)
            | RunPiece::Positioned(id) => id,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ElementOrigin {
    None,
    Node(usize),
    Pseudo(usize),
    Atom(usize),
    Static(usize),
}

#[derive(Clone)]
pub(super) enum ListMarker {
    Text(String, f32, bool),
    Bullet(String),
}

pub(super) struct RunInfo {
    origins: Vec<ElementOrigin>,
    wrapper: u32,
    bullet: Option<usize>,
}

type RunMeasurement = ((f32, f32), Option<f32>, Option<f32>);

#[derive(Default)]
struct ProbeCache {
    atoms: Vec<SizedAtom>,
    min: Option<RunMeasurement>,
    max: Option<RunMeasurement>,
    last: Option<(u32, RunMeasurement)>,
    layout: Option<(u32, Align, crate::layout::Layout)>,
    performed_width: Option<u32>,
}

pub(super) struct ParsedRun {
    pub(super) key: RunId,
    atom_shifts: Vec<(usize, Option<f32>)>,
    document: RunInfo,
    tree: Tree,
    align: Align,
    is_width_independent: bool,
    paragraphs: Vec<Option<ShapedParagraph>>,
    probes: ProbeCache,
}

impl ParsedRun {
    fn take_paragraphs(&mut self) -> Vec<Option<ShapedParagraph>> {
        if let Some((_, _, layout)) = self.probes.layout.take() {
            layout.paragraphs
        } else {
            std::mem::take(&mut self.paragraphs)
        }
    }
}

fn tree_has_width_deps(tree: &Tree) -> bool {
    tree.styles.iter().any(|(_, style)| {
        matches!(style.text_indent, Length::Percent(_))
            || style.white_space == WhiteSpace::PreWrap
            || style
                .padding
                .iter()
                .any(|p| matches!(p, Length::Percent(_)))
            || style
                .margin
                .iter()
                .any(|m| matches!(m, Some(Length::Percent(_))))
    })
}

fn extent(face: &Face, size: f32) -> (f32, f32) {
    (
        face.ascent_px(size),
        face.height(size) - face.ascent_px(size),
    )
}

fn add_vertical_piece(pieces: &mut Vec<(usize, Rect)>, node: usize, rect: Rect) {
    match pieces.last_mut() {
        Some((last, piece)) if *last == node && (piece.x - rect.x).abs() < 0.01 => {
            piece.height = rect.y + rect.height - piece.y;
        }
        _ => pieces.push((node, rect)),
    }
}

fn add_vertical_box(boxes: &mut Vec<((usize, usize), Rect)>, key: (usize, usize), rect: Rect) {
    match boxes.iter_mut().find(|(other, _)| *other == key) {
        Some((_, piece)) => {
            let (left, top) = (piece.x.min(rect.x), piece.y.min(rect.y));
            let right = (piece.x + piece.width).max(rect.x + rect.width);
            let bottom = (piece.y + piece.height).max(rect.y + rect.height);
            *piece = Rect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            };
        }
        None => boxes.push((key, rect)),
    }
}

fn vertical_extents(layout: &crate::layout::Layout) -> (f32, f32) {
    let mut opportunities = Vec::new();
    let mut inline_size = 0.0f32;
    for line in &layout.flow.lines {
        let paragraph = layout.paragraphs[line.paragraph as usize].as_ref().unwrap();
        for_each_pen(paragraph, line, &mut opportunities, |_, pen, advance| {
            inline_size = inline_size.max(line.y + pen + advance);
        });
    }

    let right = layout
        .flow
        .lines
        .iter()
        .map(|line| line.x + line.over)
        .fold(f32::MIN, f32::max);
    let left = layout
        .flow
        .lines
        .iter()
        .map(|line| line.x - line.under)
        .fold(f32::MAX, f32::min);
    ((right - left).max(0.0), inline_size)
}

fn is_kept_character(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || !((c as u32) < 0x20 || c == '\u{fffe}' || c == '\u{ffff}')
}

fn family_from_static(name: &'static str) -> Family {
    if GENERIC_FAMILIES.contains(&name) {
        Family::Generic(name)
    } else {
        Family::Named(name.to_owned())
    }
}

pub(super) fn generic_families(families: &[Family], lang: Option<&str>) -> Arc<[Family]> {
    let (serif, sans_serif) = lang.and_then(cjk_families).unwrap_or(LATIN_FAMILIES);
    let is_generic = |family: &Family| match family {
        Family::Generic(name) => matches!(
            *name,
            "serif"
                | "sans-serif"
                | "monospace"
                | "cursive"
                | "fantasy"
                | "system-ui"
                | "-webkit-standard"
        ),
        Family::Named(name) => name == "-apple-system",
    };

    let mut resolved: Vec<Family> = families
        .iter()
        .map(|family| match family {
            Family::Generic("serif") => family_from_static(serif),
            Family::Generic("-webkit-standard") => family_from_static(LATIN_FAMILIES.0),
            Family::Generic("sans-serif") => family_from_static(sans_serif),
            other => other.clone(),
        })
        .collect();

    if !families.iter().any(is_generic) {
        resolved.push(family_from_static(LATIN_FAMILIES.0));
    }

    Arc::from(resolved)
}

type LineExtents = Vec<(usize, (f32, f32))>;

struct RunBoxes<'a> {
    line_extents: FxHashMap<usize, LineExtents>,
    atoms: FxHashMap<usize, (usize, Rect)>,
    readings: FxHashMap<usize, Option<Rect>>,
    styles: Vec<Option<&'a Style>>,
    wrapper: usize,
    shifts: Vec<Option<(f32, (f32, f32))>>,
    elements: FxHashMap<usize, usize>,
    baselines: Vec<f32>,
    overhangs: FxHashMap<(usize, usize), f32>,
    aligned_shifts: FxHashMap<(usize, usize), f32>,
}

impl RunBoxes<'_> {
    fn add_extent(&mut self, node: usize, line: usize, x0: f32, x1: f32) {
        let list = self.line_extents.entry(node).or_default();
        if let Some((last_line, slot)) = list.last_mut()
            && *last_line == line
        {
            *slot = (slot.0.min(x0), slot.1.max(x1));
            return;
        }
        let pos = list.partition_point(|&(l, _)| l < line);
        if let Some((existing_line, slot)) = list.get_mut(pos)
            && *existing_line == line
        {
            *slot = (slot.0.min(x0), slot.1.max(x1));
        } else {
            list.insert(pos, (line, (x0, x1)));
        }
    }
}

struct RunNode<'a> {
    tag: &'static str,
    #[cfg(feature = "tools")]
    parent: Option<usize>,
    first_child: Option<usize>,
    last_child: Option<usize>,
    next_sibling: Option<usize>,
    text: Option<Cow<'a, str>>,
    style: Arc<Style>,
    element: u32,
    outside_atom: Option<u32>,
}

#[derive(Clone, Copy)]
struct RunNodeRef<'a, 'b>(&'a [RunNode<'b>], usize);

impl<'a> DocumentNode<'a> for RunNodeRef<'a, '_> {
    fn tag(self) -> &'a str {
        self.0[self.1].tag
    }

    fn is_element(self) -> bool {
        self.0[self.1].text.is_none()
    }

    fn text(self) -> Option<&'a str> {
        self.0[self.1].text.as_deref()
    }

    fn attribute(self, _: &str) -> Option<&'a str> {
        None
    }

    fn local_attribute(self, _: &str) -> Option<&'a str> {
        None
    }

    #[cfg(feature = "tools")]
    fn lang(self) -> Option<&'a str> {
        None
    }

    #[cfg(feature = "tools")]
    fn parent(self) -> Option<Self> {
        self.0[self.1]
            .parent
            .map(|parent| RunNodeRef(self.0, parent))
    }

    fn children(self) -> impl Iterator<Item = Self> {
        let nodes = self.0;
        std::iter::successors(nodes[self.1].first_child, |&child| {
            nodes[child].next_sibling
        })
        .map(move |child| RunNodeRef(nodes, child))
    }

    fn outside_atom(self) -> Option<u32> {
        self.0[self.1].outside_atom
    }
}

fn truncate_length(value: &LengthPercentage) -> Option<LengthPercentage> {
    if value.percentage.is_some() {
        return None;
    }
    let truncated = snap(value.length);
    (truncated != value.length).then(|| LengthPercentage::px(truncated))
}

pub(super) fn truncate_lengths(style: Arc<ComputedStyle>) -> Arc<ComputedStyle> {
    let paddings = [
        &style.padding.padding_top,
        &style.padding.padding_right,
        &style.padding.padding_bottom,
        &style.padding.padding_left,
    ]
    .map(truncate_length);
    let margins = [
        &style.margin.margin_top,
        &style.margin.margin_right,
        &style.margin.margin_bottom,
        &style.margin.margin_left,
    ]
    .map(|side| match side {
        Auto::Length(length) => truncate_length(length),
        Auto::Auto => None,
    });

    if paddings.iter().chain(&margins).all(Option::is_none) {
        return style;
    }

    let mut style = (*style).clone();
    let padding = &mut *style.padding;
    for (side, value) in [
        &mut padding.padding_top,
        &mut padding.padding_right,
        &mut padding.padding_bottom,
        &mut padding.padding_left,
    ]
    .into_iter()
    .zip(paddings)
    {
        if let Some(value) = value {
            *side = value;
        }
    }

    let margin = &mut *style.margin;
    for (side, value) in [
        &mut margin.margin_top,
        &mut margin.margin_right,
        &mut margin.margin_bottom,
        &mut margin.margin_left,
    ]
    .into_iter()
    .zip(margins)
    {
        if let Some(value) = value {
            *side = Auto::Length(value);
        }
    }

    Arc::new(style)
}

type MarkerWidths = FxHashMap<(String, usize, bool, u64), (Arc<Style>, f32)>;
type PinnedStyle = (Arc<ComputedStyle>, Arc<Style>);
type PinnedFamily = (Arc<[Family]>, Arc<[Box<str>]>);
type BoxStyleKey = (usize, Option<usize>, u32, Option<u32>, bool);

struct RunStyleConstants {
    html: Arc<Style>,
    body: Arc<Style>,
    system_ui: Arc<[Box<str>]>,
}

fn run_style_constants() -> &'static RunStyleConstants {
    static CONSTANTS: sync::LazyLock<RunStyleConstants> = sync::LazyLock::new(|| {
        let html = Style {
            display: BoxDisplay::Block,
            contains_glyphs: true,
            color: READER_TEXT,
            size: [
                Some(Length::Px(1.0e6)),
                Some(Length::Px(1.0e6)),
                None,
                None,
                None,
                None,
            ],
            border_width: [0.0; 4],
            ..Style::initial()
        };
        let body = Style {
            is_border_box: true,
            ..html.clone()
        };
        RunStyleConstants {
            html: Arc::new(html),
            body: Arc::new(body),
            system_ui: Arc::from([Box::from("system-ui")]),
        }
    });
    &CONSTANTS
}

fn snap_border(width: f32) -> f32 {
    if width > 0.0 && width < 0.5 {
        0.5
    } else {
        (width * 2.0).floor() / 2.0
    }
}

fn style_length(value: &LengthPercentage) -> Length {
    match value.percentage {
        Some(percent) if value.length == 0.0 => Length::Percent(percent),
        _ => Length::Px(value.length),
    }
}

fn truncated_style_length(value: &LengthPercentage) -> Length {
    match value.percentage {
        Some(percent) if value.length == 0.0 => Length::Percent(percent),
        Some(_) => Length::Px(value.length),
        None => Length::Px(snap(value.length)),
    }
}

fn resolve_vertical_align(
    align: VerticalAlign,
    line_height: LineHeight,
    font_size: f32,
) -> VerticalAlign {
    match align {
        VerticalAlign::Length(length) => {
            let line_height = match line_height {
                LineHeight::Normal => font_size,
                LineHeight::Number(number) => number * font_size,
                LineHeight::Length(px) => px,
            };
            VerticalAlign::Length(LengthPercentage {
                length: length.resolve(line_height),
                percentage: None,
            })
        }
        align => align,
    }
}

fn inherited_from(style: &Style) -> Style {
    Style {
        border_width: [0.0; 4],
        ..style.inherited()
    }
}

fn build_inherited_style(
    computed: &ComputedStyle,
    family: Arc<[Box<str>]>,
    lang: Option<&str>,
    opacity: f32,
) -> Style {
    let current = computed.inherited_text.color.resolve(Rgba::BLACK);
    let vertical = computed.inherited_box.writing_mode != WritingMode::HorizontalTb;
    let line_height = match computed.font.line_height {
        LineHeight::Number(number) => LineHeight::Length(number * snap(computed.font.font_size)),
        line_height => line_height,
    };

    Style {
        vertical,
        font_size: computed.font.font_size,
        family,
        weight: computed.font.font_weight.round() as u16,
        italic: computed.font.font_style != FontStyle::Normal,
        numeric: computed.font.font_variant_numeric,
        line_height,
        letter_spacing: computed.font.letter_spacing,
        color: rgba(current, opacity),
        is_combined: vertical
            && computed.inherited_text.text_combine_upright == TextCombineUpright::All,
        emphasis: emphasis(&computed.inherited_text.text_emphasis_style),
        orientation: match computed.inherited_box.text_orientation {
            TextOrientation::Mixed => Orientation::Mixed,
            TextOrientation::Upright => Orientation::Upright,
            TextOrientation::Sideways => Orientation::Sideways,
        },
        line_break: match computed.inherited_text.line_break {
            LineBreak::Anywhere => LineBreak::Auto,
            line_break => line_break,
        },
        ruby_position: computed.inherited_text.ruby_position,
        word_break: match computed.inherited_text.word_break {
            WordBreak::BreakWord => WordBreak::Normal,
            word_break => word_break,
        },
        break_word: computed.inherited_text.overflow_wrap != OverflowWrap::Normal
            || computed.inherited_text.word_break == WordBreak::BreakWord,
        white_space: white_space(
            computed.inherited_text.white_space_collapse,
            computed.inherited_text.text_wrap_mode,
        ),
        border_width: [0.0; 4],
        text_indent: style_length(&computed.inherited_text.text_indent),
        text_align: match computed.inherited_text.text_align {
            TextAlign::End | TextAlign::Right => Align::End,
            TextAlign::Center | TextAlign::CenterOrInherit => Align::Center,
            TextAlign::Justify => Align::Justify,
            _ => Align::Start,
        },
        locale: lang.map(|lang| Arc::from(lang.replace('"', ""))),
        ..Style::initial()
    }
}

fn build_box_style(
    base: &Style,
    computed: &ComputedStyle,
    background_opacity: Option<f32>,
    parent_vertical: bool,
) -> Style {
    let mut style = base.clone();
    style.display = if matches!(
        computed.geometry.position,
        Position::Absolute | Position::Fixed
    ) {
        BoxDisplay::Block
    } else if style.vertical != parent_vertical {
        BoxDisplay::InlineBlock
    } else {
        BoxDisplay::Inline
    };

    let auto_margin = |side: &Auto| match side {
        Auto::Auto => Some(Length::Px(0.0)),
        Auto::Length(length) => Some(truncated_style_length(length)),
    };
    style.margin = [
        &computed.margin.margin_top,
        &computed.margin.margin_right,
        &computed.margin.margin_bottom,
        &computed.margin.margin_left,
    ]
    .map(auto_margin);
    style.padding = [
        &computed.padding.padding_top,
        &computed.padding.padding_right,
        &computed.padding.padding_bottom,
        &computed.padding.padding_left,
    ]
    .map(truncated_style_length);

    let border_styles = [
        computed.border.border_top_style,
        computed.border.border_right_style,
        computed.border.border_bottom_style,
        computed.border.border_left_style,
    ]
    .map(border_style);
    let raw_widths = [
        computed.border.border_top_width,
        computed.border.border_right_width,
        computed.border.border_bottom_width,
        computed.border.border_left_width,
    ];
    style.border_style = border_styles;
    style.border_width = std::array::from_fn(|side| {
        if border_styles[side] == BorderKind::None {
            0.0
        } else {
            snap_border(raw_widths[side])
        }
    });

    match background_opacity {
        Some(opacity) => {
            style.background =
                resolved_rgba(computed, &computed.background.background_color, opacity);
            let current = computed.inherited_text.color.resolve(Rgba::BLACK);
            style.border_color = [
                &computed.border.border_top_color,
                &computed.border.border_right_color,
                &computed.border.border_bottom_color,
                &computed.border.border_left_color,
            ]
            .map(|color| BorderColor::Rgba(rgba(color.resolve(current), 1.0)));
        }
        None => {
            style.border_color = [BorderColor::Rgba([0, 0, 0, 0]); 4];
        }
    }

    style.decoration = decoration(&computed.text.text_decoration_line);
    style.underline_offset = computed
        .inherited_text
        .text_underline_offset
        .map(|offset| offset.resolve(computed.font.font_size));
    style.decoration_thickness = match computed.text.text_decoration_thickness {
        DecorationLength::Length(length) => Some(length.resolve(computed.font.font_size)),
        _ => None,
    };
    style.vertical_align = resolve_vertical_align(
        computed.layout.vertical_align,
        style.line_height,
        style.font_size,
    );
    style.relative = computed.geometry.position == Position::Relative;
    style.inset = [
        &computed.geometry.top,
        &computed.geometry.right,
        &computed.geometry.bottom,
        &computed.geometry.left,
    ]
    .map(|side| match side {
        Auto::Auto => None,
        Auto::Length(length) => Some(length.length),
    });

    style
}

#[derive(Default)]
pub(super) struct RunCache {
    langs: Vec<String>,
    families: FxHashMap<(usize, Option<usize>), PinnedFamily>,
    inherited: FxHashMap<(usize, Option<usize>, u32), PinnedStyle>,
    boxes: FxHashMap<BoxStyleKey, PinnedStyle>,
    marker_widths: MarkerWidths,
}

impl RunCache {
    pub(super) fn clear_full_maps(&mut self) {
        if self.families.len() >= RUN_CACHE_LIMIT {
            self.families.clear();
        }
        if self.inherited.len() >= RUN_CACHE_LIMIT {
            self.inherited.clear();
        }
        if self.boxes.len() >= RUN_CACHE_LIMIT {
            self.boxes.clear();
        }
        if self.marker_widths.len() >= RUN_CACHE_LIMIT {
            self.marker_widths.clear();
        }
    }

    fn language_id(&mut self, lang: Option<&str>) -> Option<usize> {
        lang.map(|lang| {
            self.langs
                .iter()
                .position(|seen| seen == lang)
                .unwrap_or_else(|| {
                    self.langs.push(lang.to_string());
                    self.langs.len() - 1
                })
        })
    }

    fn family(
        &mut self,
        families: &Arc<[Family]>,
        lang: Option<&str>,
        language: Option<usize>,
    ) -> Arc<[Box<str>]> {
        let is_japanese = lang.is_none_or(|lang| lang == "ja" || lang.starts_with("ja-"));
        let key = (
            Arc::as_ptr(families).cast::<()>() as usize,
            if is_japanese { None } else { language },
        );
        if let Some((_, names)) = self.families.get(&key) {
            return names.clone();
        }

        let names = if is_japanese {
            family_names(families)
        } else {
            family_names(&generic_families(families, lang))
        };
        self.families.insert(key, (families.clone(), names.clone()));
        names
    }

    fn inherited_style(
        &mut self,
        computed: &Arc<ComputedStyle>,
        lang: Option<&str>,
        opacity: f32,
    ) -> Arc<Style> {
        let language = self.language_id(lang);
        let key = (Arc::as_ptr(computed) as usize, language, opacity.to_bits());
        if let Some((_, style)) = self.inherited.get(&key) {
            return style.clone();
        }

        let family = self.family(&computed.font.font_family, lang, language);
        let style = Arc::new(build_inherited_style(computed, family, lang, opacity));
        self.inherited
            .insert(key, (computed.clone(), style.clone()));
        style
    }

    fn box_style(
        &mut self,
        computed: &Arc<ComputedStyle>,
        lang: Option<&str>,
        opacity: f32,
        background_opacity: Option<f32>,
        parent_vertical: bool,
    ) -> Arc<Style> {
        let language = self.language_id(lang);
        let key = (
            Arc::as_ptr(computed) as usize,
            language,
            opacity.to_bits(),
            background_opacity.map(f32::to_bits),
            parent_vertical,
        );
        if let Some((_, style)) = self.boxes.get(&key) {
            return style.clone();
        }

        let base = self.inherited_style(computed, lang, opacity);
        let style = Arc::new(build_box_style(
            &base,
            computed,
            background_opacity,
            parent_vertical,
        ));
        self.boxes.insert(key, (computed.clone(), style.clone()));
        style
    }
}

#[derive(Default)]
struct RunDocument<'a> {
    nodes: Vec<RunNode<'a>>,
    open_elements: Vec<usize>,
    element_count: u32,
    origins: Vec<ElementOrigin>,
    wrapper: u32,
    bullet: Option<usize>,
    cache: RunCache,
}

impl<'a> RunDocument<'a> {
    fn new(cache: RunCache) -> RunDocument<'a> {
        let constants = run_style_constants();
        let mut document = RunDocument {
            origins: vec![ElementOrigin::None; 2],
            cache,
            ..RunDocument::default()
        };
        document.open_element("html", constants.html.clone());
        document.open_element("body", constants.body.clone());

        document
    }

    fn current_style(&self) -> &Arc<Style> {
        &self.nodes[*self.open_elements.last().unwrap()].style
    }

    fn add_node(
        &mut self,
        tag: &'static str,
        text: Option<Cow<'a, str>>,
        style: Arc<Style>,
    ) -> usize {
        let parent = self.open_elements.last().copied();
        let id = self.nodes.len();

        self.nodes.push(RunNode {
            tag,
            #[cfg(feature = "tools")]
            parent,
            first_child: None,
            last_child: None,
            next_sibling: None,
            text,
            style,
            element: self.element_count,
            outside_atom: None,
        });

        if let Some(parent) = parent {
            match self.nodes[parent].last_child.replace(id) {
                Some(last) => self.nodes[last].next_sibling = Some(id),
                None => self.nodes[parent].first_child = Some(id),
            }
        }

        id
    }

    fn open_element(&mut self, tag: &'static str, style: Arc<Style>) {
        let id = self.add_node(tag, None, style);
        self.element_count += 1;
        self.open_elements.push(id);
    }

    fn close_element(&mut self) {
        self.open_elements.pop();
    }

    fn open_wrapper(&mut self, style: Arc<Style>) {
        self.wrapper = self.element_count;
        self.open_element("div", style);
        self.origins.push(ElementOrigin::None);
    }

    fn add_text(&mut self, text: impl Into<Cow<'a, str>>) {
        let text = text.into();
        let clean = match text.chars().all(is_kept_character) {
            true => text,
            false => Cow::Owned(text.chars().filter(|&c| is_kept_character(c)).collect()),
        };

        if clean.is_empty() {
            return;
        }

        let parent = *self.open_elements.last().unwrap();
        let last = self.nodes[parent]
            .last_child
            .filter(|&child| self.nodes[child].text.is_some());

        match last {
            Some(child) => self.nodes[child]
                .text
                .as_mut()
                .unwrap()
                .to_mut()
                .push_str(&clean),
            None => {
                let style = self.nodes[parent].style.clone();
                self.add_node("", Some(clean), style);
            }
        }
    }

    fn add_inside_marker(&mut self, marker: &ListMarker, ascent: f32) {
        let mut style = inherited_from(self.current_style());
        style.white_space = WhiteSpace::Pre;

        match marker {
            ListMarker::Text(text, _, is_disclosure) => {
                if *is_disclosure {
                    style.family = run_style_constants().system_ui.clone();
                    style.line_height = LineHeight::Number(0.0);
                }
                self.open_element("span", Arc::new(style));
                self.add_text(text.clone());
            }
            ListMarker::Bullet(_) => {
                style.margin[3] = Some(Length::Px(-1.0));
                style.margin[1] = Some(Length::Px(ascent + 1.0));
                self.open_element("span", Arc::new(style));
                self.add_text("\u{2060}");
                self.bullet = Some(self.origins.len());
            }
        }

        self.close_element();
        self.origins.push(ElementOrigin::None);
    }

    fn normalize_line_breaks(&mut self) {
        for text in self
            .nodes
            .iter_mut()
            .filter_map(|node| node.text.as_mut())
            .filter(|text| text.contains('\r'))
        {
            *text = Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"));
        }
    }
}

#[derive(Clone, PartialEq)]
struct SizedAtom {
    item: usize,
    size: Size<f32>,
    margin: [f32; 4],
    shift: Option<f32>,
}

fn run_boxes<'a>(
    document: &RunInfo,
    tree: &'a Tree,
    layout: &crate::layout::Layout,
) -> RunBoxes<'a> {
    let origin_count = document.origins.len();
    let mut styles = vec![None; origin_count];
    for (element, style) in &tree.styles {
        if let Some(slot) = styles.get_mut(*element as usize) {
            *slot = Some(style.as_ref());
        }
    }
    let mut shifts = vec![None; origin_count];
    for paragraph in &tree.paragraphs {
        for flow_box in &paragraph.boxes {
            if let Some(slot) = shifts.get_mut(flow_box.element as usize) {
                *slot = Some((flow_box.shift, flow_box.relative_offset));
            }
        }
    }
    let mut aligned_shifts = FxHashMap::default();
    for (line_index, line) in layout.flow.lines.iter().enumerate() {
        if line.aligned_shifts.is_empty() {
            continue;
        }
        let boxes = &tree.paragraphs[line.paragraph as usize].boxes;
        for flow_box in boxes {
            let aligned_shift = line.aligned_shift(&flow_box.text);
            if aligned_shift != 0.0 {
                aligned_shifts.insert((flow_box.element as usize, line_index), aligned_shift);
            }
        }
    }
    let mut elements = FxHashMap::default();
    for (k, origin) in document.origins.iter().enumerate() {
        if let ElementOrigin::Node(id) = origin {
            elements.insert(*id, k);
        }
    }
    let baselines = layout.flow.lines.iter().map(|line| line.y).collect();

    RunBoxes {
        wrapper: document.wrapper as usize,
        line_extents: FxHashMap::default(),
        atoms: FxHashMap::default(),
        readings: FxHashMap::default(),
        styles,
        shifts,
        elements,
        baselines,
        overhangs: FxHashMap::default(),
        aligned_shifts,
    }
}

fn bidi_runs_in_visual_order(
    paragraph: &ShapedParagraph,
    pens: &[(usize, f32, f32)],
) -> Option<Vec<usize>> {
    let first_level = pens
        .first()
        .map(|&(k, _, _)| paragraph.units[k].bidi_level)?;
    if pens
        .iter()
        .all(|&(k, _, _)| paragraph.units[k].bidi_level == first_level)
    {
        return None;
    }

    let mut runs = Vec::with_capacity(pens.len());
    let mut starts: Vec<f32> = Vec::new();
    for (n, &(k, pen, _)) in pens.iter().enumerate() {
        let level = paragraph.units[k].bidi_level;
        if n == 0 || paragraph.units[pens[n - 1].0].bidi_level != level {
            starts.push(pen);
        }
        runs.push(starts.len() - 1);
    }

    let mut order: Vec<usize> = (0..starts.len()).collect();
    order.sort_by(|&a, &b| starts[a].total_cmp(&starts[b]));
    let mut ranks = vec![0; starts.len()];
    for (rank, run) in order.into_iter().enumerate() {
        ranks[run] = rank;
    }
    Some(runs.into_iter().map(|run| ranks[run]).collect())
}

fn placed_atoms(
    document: &RunInfo,
    layout: &crate::layout::Layout,
    boxes: &mut RunBoxes,
) -> Vec<(usize, Rect)> {
    let mut placed = Vec::new();
    for flow_box in &layout.flow.boxes {
        if let ElementOrigin::Atom(atom) = document.origins[flow_box.element as usize] {
            let rect = Rect {
                x: flow_box.x,
                y: flow_box.y,
                width: flow_box.width,
                height: flow_box.height,
            };
            boxes.atoms.entry(atom).or_insert((0, rect)).1 = rect;
            placed.push((atom, rect));
        }
    }

    placed
}

fn first_text_child(dom: &Dom, node: usize) -> Option<usize> {
    dom.nodes[node]
        .children()
        .find(|&child| matches!(dom.nodes[child].kind, Kind::Text(_)))
}

struct TextFragments<'a> {
    dom: &'a Dom<'static>,
    popup_document: &'a PopupDocument,
    document: &'a RunInfo,
    block: usize,
    fonts: &'a mut Fonts,
    extents: Vec<(*const Style, (f32, f32))>,
    lines: FxHashMap<(usize, usize, usize, usize), Rect>,
    last_line: Option<((usize, usize, usize, usize), Rect)>,
    reading_counts: FxHashMap<usize, usize>,
    reading_inlines: FxHashMap<usize, Option<Rect>>,
    static_positions: Vec<(usize, Point<f32>)>,
}

impl<'a> TextFragments<'a> {
    fn new(
        popup_document: &'a PopupDocument,
        document: &'a RunInfo,
        block: usize,
        fonts: &'a mut Fonts,
    ) -> Self {
        TextFragments {
            dom: &popup_document.dom,
            popup_document,
            document,
            block,
            fonts,
            extents: Vec::new(),
            lines: FxHashMap::default(),
            last_line: None,
            reading_counts: FxHashMap::default(),
            reading_inlines: FxHashMap::default(),
            static_positions: Vec::new(),
        }
    }

    fn flush_last_line(&mut self) {
        if let Some((key, rect)) = self.last_line.take() {
            self.lines
                .entry(key)
                .and_modify(|slot| *slot = slot.union(rect))
                .or_insert(rect);
        }
    }

    fn add_lines(&mut self, boxes: &mut RunBoxes, tree: &Tree, layout: &crate::layout::Layout) {
        let (dom, document) = (self.dom, self.document);
        let mut breaks = document.origins.iter().filter_map(|origin| match origin {
            ElementOrigin::Node(id) if dom.tag(*id) == "br" => Some(*id),
            _ => None,
        });
        let mut opportunities = Vec::new();
        let mut pens = Vec::new();
        for (line_index, line) in layout.flow.lines.iter().enumerate() {
            let source = &tree.paragraphs[line.paragraph as usize];
            let paragraph = layout.paragraphs[line.paragraph as usize].as_ref().unwrap();

            pens.clear();
            for_each_pen(paragraph, line, &mut opportunities, |k, pen, advance| {
                pens.push((k, pen, advance))
            });

            let end = pens
                .iter()
                .rposition(|&(k, _, _)| !paragraph.units[k].is_space)
                .map_or(0, |p| p + 1);
            pens.truncate(end);

            let after = line.units.end as usize;
            if paragraph.units.get(after).is_some_and(|u| u.is_hard_break) {
                let pen = pens.last().map_or(0.0, |&(_, pen, advance)| pen + advance);
                pens.push((after, pen, 0.0));
            }

            let bidi_runs = bidi_runs_in_visual_order(paragraph, &pens);
            for (index, &(k, pen, advance)) in pens.iter().enumerate() {
                let bidi_run = bidi_runs.as_ref().map_or(0, |runs| runs[index]);
                let unit = &paragraph.units[k];
                let span = &source.spans[unit.span as usize];
                let element = span.element as usize;

                if unit.atom != 0 {
                    if let ElementOrigin::Atom(atom) =
                        document.origins[source.atoms[unit.atom as usize - 1].element as usize]
                    {
                        boxes.atoms.insert(atom, (line_index, Rect::default()));
                    }

                    if unit.annotation_glyphs.is_empty() {
                        continue;
                    }
                }

                if let ElementOrigin::Static(item) = document.origins[element] {
                    let position = Point {
                        x: line.x + pen,
                        y: line.top,
                    };
                    self.static_positions.push((item, position));
                    continue;
                }

                let Some(target) = self.unit_target(unit, element, &mut breaks) else {
                    continue;
                };

                let x = line.x + pen;
                let x0 = x + if unit.text.start == span.text.start {
                    span.lead
                } else {
                    0.0
                };
                let x1 = x + advance
                    - if unit.text.end == span.text.end {
                        span.trail
                    } else {
                        0.0
                    };
                let has_ruby_annotation = !unit.annotation_glyphs.is_empty()
                    && paragraph.glyphs[unit.annotation_glyphs.start as usize].role == Role::Ruby;
                let ruby = if (unit.has_ruby && unit.base_advance > 0.0) || has_ruby_annotation {
                    self.enclosing_ruby(target)
                } else {
                    self.block
                };
                let is_ruby_base = unit.has_ruby && unit.base_advance > 0.0 && ruby != self.block;
                let (column_x, column) = (
                    x + unit.outer_edges.0,
                    advance - unit.outer_edges.0 - unit.outer_edges.1,
                );
                let whole = if is_ruby_base {
                    let (before, after) = overhang(&paragraph.units, line, k);
                    self.add_ruby_overhang(
                        boxes,
                        ruby,
                        line_index,
                        column_x + before,
                        after,
                        column,
                    );

                    let lead = paragraph.glyphs[unit.glyphs.start as usize].inline_offset
                        - unit.outer_edges.0;
                    [(
                        target,
                        unit.span as usize,
                        column_x + lead,
                        column_x + column - lead,
                    )]
                } else {
                    [(target, unit.span as usize, x0, x1)]
                };

                let parts = if is_ruby_base {
                    self.ruby_parts(source, paragraph, unit, x, advance)
                } else {
                    None
                };
                let rect = self.add_span_rects(
                    boxes,
                    parts.as_deref().unwrap_or(&whole),
                    (line_index, bidi_run),
                    line,
                    source,
                    unit,
                );

                if has_ruby_annotation && ruby != self.block {
                    let height = snap(unit.reading_extent.0 + unit.reading_extent.1);
                    let is_under = self
                        .popup_document
                        .computed_style(ruby)
                        .is_some_and(|style| {
                            style.inherited_text.ruby_position == RubyPosition::Under
                        });
                    let reading = Rect {
                        x: x0 + span.relative_offset.0,
                        y: if is_under {
                            rect.y + rect.height
                        } else {
                            rect.y - height
                        },
                        width: x1 - x0,
                        height,
                    };

                    self.add_reading_rects(
                        boxes, ruby, reading, line_index, x, source, paragraph, unit,
                    );
                }
            }
        }
        self.flush_last_line();
    }

    fn unit_target(
        &self,
        unit: &Unit,
        element: usize,
        breaks: &mut impl Iterator<Item = usize>,
    ) -> Option<usize> {
        match self.document.origins[element] {
            ElementOrigin::Node(id)
                if unit.is_hard_break && matches!(self.dom.nodes[id].kind, Kind::Text(_)) =>
            {
                Some(id)
            }
            _ if unit.is_hard_break => breaks.next(),
            ElementOrigin::Node(id) | ElementOrigin::Pseudo(id) => Some(id),
            _ => None,
        }
    }

    fn enclosing_ruby(&self, node: usize) -> usize {
        let mut ruby = node;
        while ruby != self.block && self.popup_document.display(ruby) != Display::Ruby {
            ruby = self.dom.nodes[ruby].parent.unwrap();
        }
        ruby
    }

    fn add_ruby_overhang(
        &self,
        boxes: &mut RunBoxes,
        ruby: usize,
        line: usize,
        natural: f32,
        after: f32,
        advance: f32,
    ) {
        let mut node = self.dom.nodes[ruby].parent.unwrap();
        while after > 0.0 && node != self.block {
            *boxes.overhangs.entry((node, line)).or_default() += after;
            node = self.dom.nodes[node].parent.unwrap();
        }

        boxes.add_extent(ruby, line, natural, natural + advance);
    }

    fn ruby_parts(
        &self,
        source: &Paragraph,
        paragraph: &ShapedParagraph,
        unit: &Unit,
        x: f32,
        advance: f32,
    ) -> Option<Vec<(usize, usize, f32, f32)>> {
        let first = source
            .spans
            .partition_point(|span| span.text.end <= unit.text.start);
        let parts: Vec<usize> = (first..source.spans.len())
            .take_while(|&span| source.spans[span].text.start < unit.text.end)
            .collect();

        (parts.len() > 1).then(|| {
            let glyphs = &paragraph.glyphs[unit.glyphs.start as usize..unit.glyphs.end as usize];
            let start = |span: usize| {
                glyphs
                    .iter()
                    .filter(|glyph| source.spans[span].text.contains(&glyph.text.start))
                    .map(|glyph| glyph.inline_offset - glyph.shaped_offset)
                    .fold(f32::INFINITY, f32::min)
            };
            let starts: Vec<f32> = parts.iter().map(|&span| start(span)).collect();
            let (lead, trail) = unit.outer_edges;
            let end = advance - trail - starts[0] + lead;

            parts
                .iter()
                .enumerate()
                .filter_map(|(i, &span)| {
                    match self.document.origins[source.spans[span].element as usize] {
                        ElementOrigin::Node(id) => Some((
                            id,
                            span,
                            x + starts[i],
                            x + starts.get(i + 1).copied().unwrap_or(end),
                        )),
                        _ => None,
                    }
                })
                .collect()
        })
    }

    fn add_span_rects(
        &mut self,
        boxes: &mut RunBoxes,
        pieces: &[(usize, usize, f32, f32)],
        (line_index, bidi_run): (usize, usize),
        line: &crate::layout::Line,
        source: &Paragraph,
        unit: &Unit,
    ) -> Rect {
        let mut rect = Rect::default();
        for &(target, span_index, x0, x1) in pieces {
            boxes.add_extent(target, line_index, x0, x1);

            let span = &source.spans[span_index];
            let (ascent, descent) = self.style_extent(&span.style);

            rect = Rect {
                x: x0 + span.relative_offset.0,
                y: line.y
                    - span.shift
                    - span.relative_offset.1
                    - line.aligned_shift(&unit.text)
                    - ascent,
                width: x1 - x0,
                height: ascent + descent,
            };

            let element = span.element as usize;
            if let Some(text) = self.text_node(target, element) {
                let key = (text, line_index, element, bidi_run);
                if let Some((last_key, last_rect)) = &mut self.last_line
                    && *last_key == key
                {
                    *last_rect = last_rect.union(rect);
                } else {
                    self.flush_last_line();
                    self.last_line = Some((key, rect));
                }
            }
        }

        rect
    }

    fn style_extent(&mut self, style: &sync::Arc<Style>) -> (f32, f32) {
        let ptr = sync::Arc::as_ptr(style);
        if let Some(&(_, value)) = self.extents.iter().find(|&&(k, _)| k == ptr) {
            return value;
        }
        let stack = self.fonts.stack_id_arc(&style.family, style.weight);
        let value = extent(
            &self.fonts.faces[self.fonts.primary_face(stack) as usize],
            style.font_size,
        );
        self.extents.push((ptr, value));
        value
    }

    fn text_node(&self, target: usize, element: usize) -> Option<usize> {
        let is_node_style = || matches!(self.document.origins[element], ElementOrigin::Node(_));

        match &self.dom.nodes[target].kind {
            Kind::Text(_) => Some(target),
            _ if self.popup_document.display(target) == Display::Ruby && is_node_style() => {
                first_text_child(self.dom, target)
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_reading_rects(
        &mut self,
        boxes: &mut RunBoxes,
        ruby: usize,
        reading: Rect,
        line: usize,
        x: f32,
        source: &Paragraph,
        paragraph: &ShapedParagraph,
        unit: &Unit,
    ) {
        let (dom, popup_document) = (self.dom, self.popup_document);
        let count = self.reading_counts.entry(ruby).or_insert(0);
        let rt = dom.nodes[ruby]
            .children()
            .filter(|&child| popup_document.display(child) == Display::RubyText)
            .nth(*count);
        *count += 1;

        let Some(rt) = rt else { return };
        let fonts = &mut *self.fonts;
        let mut text_rect = |style: &Style, shift: f32, x: f32, width: f32| {
            let stack = fonts.stack_id_arc(&style.family, style.weight);
            let (ascent, descent) = extent(
                &fonts.faces[fonts.primary_face(stack) as usize],
                style.font_size,
            );
            Rect {
                x,
                y: reading.y + unit.reading_extent.0 - shift - ascent,
                width,
                height: ascent + descent,
            }
        };
        let source_ruby = source
            .rubies
            .iter()
            .find(|r| r.base.start == unit.text.start);

        union_into(boxes.readings.entry(rt).or_insert(None), reading);

        if let (Some(text), Some(source_ruby)) = (first_text_child(dom, rt), source_ruby) {
            self.lines.insert(
                (text, line, 0, 0),
                text_rect(&source_ruby.reading_style, 0.0, reading.x, reading.width),
            );
        }

        let spans = source_ruby.map_or(&[][..], |r| &r.reading[..]);

        let first = paragraph
            .reading_units
            .partition_point(|(g, _, _)| g.start < unit.annotation_glyphs.start);
        for (glyphs, span_index, advance) in paragraph.reading_units[first..]
            .iter()
            .take_while(|(g, _, _)| g.start < unit.annotation_glyphs.end)
        {
            let Some(span) = spans.get(*span_index as usize) else {
                continue;
            };

            let element = span.element as usize;
            let ElementOrigin::Node(mut node) = self.document.origins[element] else {
                continue;
            };

            let part = text_rect(
                &span.style,
                span.shift,
                x + paragraph.glyphs[glyphs.start as usize].inline_offset,
                *advance,
            );

            if matches!(dom.nodes[node].kind, Kind::Text(_)) {
                let parent = dom.nodes[node].parent.unwrap();

                if parent == rt {
                    continue;
                }

                let slot = self.lines.entry((node, line, element, 0)).or_insert(part);
                *slot = slot.union(part);
                node = parent;
            }

            while node != rt {
                union_into(self.reading_inlines.entry(node).or_insert(None), part);
                node = dom.nodes[node].parent.unwrap();
            }
        }
    }
}

impl<'a> BoxTree<'a> {
    pub(super) fn outside_marker(&mut self, id: usize) -> Option<ListMarker> {
        let style = self.style(id)?;

        if !is_list_item(&style)
            || style.inherited_box.list_style_position != ListStylePosition::Outside
        {
            return None;
        }

        let (text, is_disclosure) = match &style.inherited_box.list_style_type {
            ListStyleType::Name(name) => match name.as_str() {
                "disc" | "circle" | "square" => return Some(ListMarker::Bullet(name.clone())),
                "disclosure-open" => ("\u{25bc} ".into(), true),
                "disclosure-closed" => ("\u{25b6} ".into(), true),
                "decimal" => (format!("{}. ", self.ordinal(id)?), false),
                _ => return None,
            },
            ListStyleType::String(text) => (text.clone(), false),
            ListStyleType::None => return None,
        };

        let text = text.replace(' ', "\u{a0}") + "\u{2060}";
        let marker_style = self.document.marker_style(id).unwrap_or(style);
        let inherited = self
            .cache
            .inherited_style(&marker_style, self.lang(id), 1.0);
        let key = (
            text,
            Arc::as_ptr(&inherited) as usize,
            is_disclosure,
            self.shaper.fonts.revision(),
        );

        if let Some(&(_, width)) = self.cache.marker_widths.get(&key) {
            return Some(ListMarker::Text(key.0, width, is_disclosure));
        }

        let (_, tree) = self.styled_document(|_, document| {
            let mut wrapper = (*inherited).clone();
            wrapper.display = BoxDisplay::Block;
            wrapper.white_space = WhiteSpace::Pre;
            wrapper.size[WIDTH as usize] = Some(Length::Px(1_000_000.0));
            if is_disclosure {
                wrapper.family = run_style_constants().system_ui.clone();
            }
            let span = Arc::new(inherited_from(&wrapper));
            document.open_wrapper(Arc::new(wrapper));
            document.open_element("span", span);
            document.add_text(key.0.clone());
        });
        let layout = crate::layout::lay_out(&tree, self.shaper, &self.settings);
        let mut width = 0.0f32;
        let mut opportunities = Vec::new();
        for line in &layout.flow.lines {
            for_each_pen(
                layout.paragraphs[line.paragraph as usize].as_ref().unwrap(),
                line,
                &mut opportunities,
                |_, pen, advance| width = width.max(pen + advance),
            );
        }

        let text = key.0.clone();
        self.cache.marker_widths.insert(key, (inherited, width));

        Some(ListMarker::Text(text, width, is_disclosure))
    }

    fn styled_document(
        &mut self,
        build: impl FnOnce(&Self, &mut RunDocument<'a>),
    ) -> (RunInfo, Tree) {
        let part = Stats::start();
        let mut document = RunDocument::new(std::mem::take(&mut self.cache));
        build(self, &mut document);
        document.normalize_line_breaks();
        self.cache = std::mem::take(&mut document.cache);
        self.stats.stop(Stage::RunDocument, part);

        let part = Stats::start();
        let tree = self.tree(&document);
        self.stats.stop(Stage::RunStyle, part);
        (
            RunInfo {
                origins: document.origins,
                wrapper: document.wrapper,
                bullet: document.bullet,
            },
            tree,
        )
    }

    fn tree(&mut self, document: &RunDocument) -> Tree {
        let nodes = &document.nodes[..];
        let mut styler = |node: RunNodeRef, _| nodes[node.1].style.clone();
        let fonts = &mut self.shaper.fonts;
        let mut style_metrics = |style: &Style| {
            let stack = fonts.stack_id_arc(&style.family, style.weight);
            metrics(&fonts.faces[fonts.primary_face(stack) as usize], style)
        };
        let element_index = |node: RunNodeRef| nodes[node.1].element;
        let mut files = NoFiles;
        let builder = TreeBuilder::new(
            &mut styler,
            &mut files,
            "popup.xhtml",
            &element_index,
            &mut style_metrics,
        );

        builder.build(RunNodeRef(nodes, 0))
    }

    #[allow(clippy::too_many_arguments)]
    fn build_run_document(
        &self,
        document: &mut RunDocument<'a>,
        block: usize,
        pieces: &[RunPiece],
        inside_marker: Option<(&ListMarker, f32)>,
        outside_marker: Option<&(usize, ListMarker, f32)>,
        width: f32,
        atoms: &[SizedAtom],
    ) {
        let inherited = document.cache.inherited_style(
            &self.style(block).unwrap(),
            self.lang(block),
            self.inline_opacity(block),
        );
        let mut wrapper = (*inherited).clone();
        wrapper.display = BoxDisplay::Block;
        wrapper.size[WIDTH as usize] = Some(Length::Px(width));
        document.open_wrapper(Arc::new(wrapper));

        if let Some((marker, ascent)) = inside_marker {
            document.add_inside_marker(marker, ascent);
        }

        if let Some((list_item, marker, indent)) = outside_marker {
            self.add_outside_marker(document, *list_item, marker, *indent);
        }

        for (k, piece) in pieces.iter().enumerate() {
            match *piece {
                RunPiece::Node(id) => self.add_node(id, false, atoms, document),
                RunPiece::Before(id) => {
                    self.add_generated(id, PseudoElement::Before, atoms, document)
                }
                RunPiece::After(id) => {
                    self.add_generated(id, PseudoElement::After, atoms, document)
                }
                RunPiece::PseudoText(id, is_before) => self.add_generated_text(
                    id,
                    if is_before {
                        PseudoElement::Before
                    } else {
                        PseudoElement::After
                    },
                    false,
                    document,
                ),
                RunPiece::Open(id, first) => self.open_inline(document, pieces, k, id, first),
                RunPiece::Close(..) => document.close_element(),
                RunPiece::Positioned(id) => self.add_static_marker(id, document),
            }
        }
    }

    fn add_outside_marker(
        &self,
        document: &mut RunDocument<'a>,
        list_item: usize,
        marker: &ListMarker,
        indent: f32,
    ) {
        let base = document.cache.inherited_style(
            &self
                .document
                .marker_style(list_item)
                .or_else(|| self.style(list_item))
                .unwrap(),
            self.lang(list_item),
            self.inline_opacity(list_item),
        );

        match marker {
            ListMarker::Text(text, width, is_disclosure) => {
                let mut style = (*base).clone();
                if *is_disclosure {
                    style.family = run_style_constants().system_ui.clone();
                    style.line_height = LineHeight::Number(0.0);
                }
                style.white_space = WhiteSpace::Pre;
                style.margin[3] = Some(Length::Px(-(width + indent)));
                style.margin[1] = Some(Length::Px(indent));
                document.open_element("span", Arc::new(style));
                document.add_text(text.clone());
            }
            ListMarker::Bullet(_) => {
                document.open_element("span", base);
                document.add_text("\u{2060}");
                document.bullet = Some(document.origins.len());
            }
        }

        document.close_element();
        document.origins.push(ElementOrigin::None);
    }

    fn open_inline(
        &self,
        document: &mut RunDocument<'a>,
        pieces: &[RunPiece],
        k: usize,
        node: usize,
        first: bool,
    ) {
        let computed = self.style(node).unwrap();
        let last = pieces
            .iter()
            .any(|p| matches!(*p, RunPiece::Close(id, true) if id == node));
        let parent_vertical = document.current_style().vertical;
        let mut style = document.cache.box_style(
            &computed,
            self.lang(node),
            self.inline_opacity(node),
            None,
            parent_vertical,
        );

        if !first || !last {
            let mut owned = (*style).clone();
            if !first {
                owned.margin[3] = Some(Length::Px(0.0));
                owned.padding[3] = Length::Px(0.0);
                owned.border_width[3] = 0.0;
            }
            if !last {
                owned.margin[1] = Some(Length::Px(0.0));
                owned.padding[1] = Length::Px(0.0);
                owned.border_width[1] = 0.0;
            }
            style = Arc::new(owned);
        }

        document.open_element("span", style);
        document.origins.push(ElementOrigin::Node(node));

        if matches!(pieces.get(k + 1), Some(RunPiece::Close(..))) {
            document.add_text("\u{2060}");
        }
    }

    fn add_node(
        &self,
        id: usize,
        in_element: bool,
        atoms: &[SizedAtom],
        document: &mut RunDocument<'a>,
    ) {
        let node = &self.document.dom.nodes[id];

        if let Kind::Text(text) = &node.kind {
            let parent = node.parent.unwrap();
            let parent_style = self.style(parent).unwrap();
            let ruby_ws = (parent_style.layout.display == Display::Ruby).then(|| {
                if parent_style.inherited_text.white_space_collapse == WhiteSpaceCollapse::Collapse
                {
                    WhiteSpace::Nowrap
                } else {
                    WhiteSpace::Pre
                }
            });

            let mut text = &**text;
            if let Some((length, first_letter)) = self.first_letters.get(&id) {
                let opacity = self.inline_opacity(parent) * first_letter.effects.opacity;
                let parent_vertical = document.current_style().vertical;
                let mut letter_style = document.cache.box_style(
                    first_letter,
                    self.lang(parent),
                    opacity,
                    Some(opacity),
                    parent_vertical,
                );
                if let Some(ws) = ruby_ws {
                    let mut owned = (*letter_style).clone();
                    owned.white_space = ws;
                    letter_style = Arc::new(owned);
                }

                document.open_element("span", letter_style);
                document.origins.push(ElementOrigin::Node(id));
                document.add_text(&text[..*length]);
                document.close_element();
                text = &text[*length..];
            }

            let mut style = if in_element {
                Arc::new(inherited_from(document.current_style()))
            } else {
                let inherited = document.cache.inherited_style(
                    &parent_style,
                    self.lang(parent),
                    self.inline_opacity(parent),
                );
                match document.current_style().underline_offset {
                    Some(offset) => {
                        let mut owned = (*inherited).clone();
                        owned.underline_offset = Some(offset);
                        Arc::new(owned)
                    }
                    None => inherited,
                }
            };
            if let Some(ws) = ruby_ws {
                let mut owned = (*style).clone();
                owned.white_space = ws;
                style = Arc::new(owned);
            }

            document.open_element("span", style);
            document.origins.push(ElementOrigin::Node(id));
            document.add_text(text);
            document.close_element();

            return;
        }

        let Some(computed) = self.style(id) else {
            return;
        };

        if self.static_items.contains_key(&id) {
            return self.add_static_marker(id, document);
        }

        if computed.layout.display.is_none() || is_absolutely_positioned(&computed) {
            return;
        }

        if let Some(item) = self.atoms[id] {
            return self.add_atom(item, &computed, atoms, document);
        }

        if self.document.dom.tag(id) == "br" {
            let style = Arc::new(inherited_from(document.current_style()));
            document.open_element("br", style);
            document.close_element();
            document.origins.push(ElementOrigin::Node(id));
            return;
        }

        let tag = match computed.layout.display {
            Display::Ruby => "ruby",
            Display::RubyText => "rt",
            _ => "span",
        };

        let parent_vertical = document.current_style().vertical;
        let style = document.cache.box_style(
            &computed,
            self.lang(id),
            self.inline_opacity(id),
            None,
            parent_vertical,
        );
        document.open_element(tag, style);
        document.origins.push(ElementOrigin::Node(id));

        let start = document.nodes.len();
        self.add_generated(id, PseudoElement::Before, atoms, document);

        for child in node.children() {
            self.add_node(child, true, atoms, document);
        }

        self.add_generated(id, PseudoElement::After, atoms, document);

        if tag == "span" && document.nodes.len() == start {
            document.add_text("\u{2060}");
        }

        document.close_element();
    }

    fn add_static_marker(&self, id: usize, document: &mut RunDocument<'a>) {
        let style = Arc::new(inherited_from(document.current_style()));
        document.open_element("span", style);
        document
            .origins
            .push(ElementOrigin::Static(self.static_items[&id]));
        document.add_text("\u{2060}");
        document.close_element();
    }

    fn add_atom(
        &self,
        item: usize,
        style: &ComputedStyle,
        atoms: &[SizedAtom],
        document: &mut RunDocument<'a>,
    ) {
        let index = atoms.iter().position(|atom| atom.item == item).unwrap();
        let vertical_align = match atoms[index].shift {
            Some(shift) => VerticalAlign::Length(LengthPercentage::px(shift)),
            None => style.layout.vertical_align,
        };
        let mut atom_style = inherited_from(document.current_style());
        atom_style.display = BoxDisplay::InlineBlock;
        atom_style.vertical_align =
            resolve_vertical_align(vertical_align, atom_style.line_height, atom_style.font_size);

        document.open_element("span", Arc::new(atom_style));
        document.nodes.last_mut().unwrap().outside_atom = Some(index as u32);
        document.close_element();
        document.origins.push(ElementOrigin::Atom(item));
    }

    fn add_generated(
        &self,
        id: usize,
        pseudo: PseudoElement,
        atoms: &[SizedAtom],
        document: &mut RunDocument<'a>,
    ) {
        match self
            .generated_atoms
            .get(&(id, pseudo == PseudoElement::Before))
        {
            Some(&item) => self.add_atom(item, &self.items[item].style, atoms, document),
            None => self.add_generated_text(id, pseudo, true, document),
        }
    }

    fn add_generated_text(
        &self,
        id: usize,
        pseudo: PseudoElement,
        with_box: bool,
        document: &mut RunDocument<'a>,
    ) {
        let Some((computed, text)) = self.generated_content(id, pseudo) else {
            return;
        };

        let opacity = self.inline_opacity(id) * computed.effects.opacity;
        let style = if with_box {
            let parent_vertical = document.current_style().vertical;
            document.cache.box_style(
                &computed,
                self.lang(id),
                opacity,
                Some(opacity),
                parent_vertical,
            )
        } else {
            let inherited = document
                .cache
                .inherited_style(&computed, self.lang(id), opacity);
            match document.current_style().underline_offset {
                Some(offset) => {
                    let mut owned = (*inherited).clone();
                    owned.underline_offset = Some(offset);
                    Arc::new(owned)
                }
                None => inherited,
            }
        };

        document.open_element("span", style);
        document.origins.push(ElementOrigin::Pseudo(id));
        document.add_text(text);
        document.close_element();
    }

    pub(super) fn compute_run_layout(
        &mut self,
        item: usize,
        inputs: LayoutInput,
        block_context: Option<&BlockContext<'_>>,
    ) -> LayoutOutput {
        let block_context = block_context.filter(|context| context.has_floats());
        let style = self.items[item].style.clone();
        let taffy_style = TaffyStyle { style: &style };
        let performs_layout = inputs.run_mode == RunMode::PerformLayout;
        let mut baselines = (None, None);
        let mut output = compute_leaf_layout(
            inputs,
            &taffy_style,
            resolve_calc_value,
            |known, available| {
                let (width, space) = match (known.width, available.width) {
                    (Some(width), _) | (None, AvailableSpace::Definite(width)) => {
                        (width, AvailableSpace::Definite(width))
                    }
                    (None, AvailableSpace::MinContent) => (0.0, AvailableSpace::MinContent),
                    (None, AvailableSpace::MaxContent) => (1.0e6, AvailableSpace::MaxContent),
                };

                let child_count = self.items[item].children.len();
                let mut atoms = Vec::with_capacity(child_count);
                let parent_width = space.into_option();
                for index in 0..child_count {
                    let atom = self.items[item].children[index];
                    let margin = self.margins(atom, parent_width.unwrap_or(0.0));
                    let room = space.maybe_sub(margin[1] + margin[3]);
                    let parent = Size {
                        width: parent_width,
                        height: None,
                    };
                    let measure_input = layout_input(
                        RunMode::ComputeSize,
                        Size::NONE,
                        Size {
                            width: room,
                            height: AvailableSpace::MaxContent,
                        },
                        parent,
                    );
                    let size = self.compute_atom_layout(atom, measure_input).size;
                    let definite = Size {
                        width: AvailableSpace::Definite(size.width),
                        height: AvailableSpace::Definite(size.height),
                    };
                    let output = self.compute_atom_layout(
                        atom,
                        layout_input(RunMode::PerformLayout, size.map(Some), definite, parent),
                    );
                    let baseline = match display_inside(&self.items[atom].style) {
                        DisplayInside::Flow | DisplayInside::FlowRoot
                            if self.items[atom].style.layout.overflow_y != Overflow::Visible =>
                        {
                            None
                        }
                        DisplayInside::Flow | DisplayInside::FlowRoot => self.last_baseline(atom),
                        _ => output.baselines.first,
                    };
                    let shift = match (&self.items[atom].style.layout.vertical_align, baseline) {
                        (VerticalAlign::Baseline, Some(baseline)) => {
                            Some(-(output.size.height + margin[2] - snap(baseline)))
                        }
                        (VerticalAlign::Baseline, None) => Some(0.0),
                        _ => None,
                    };

                    atoms.push(SizedAtom {
                        item: atom,
                        size: output.size,
                        margin,
                        shift,
                    });
                }

                let (width, is_exact) = match (known.width, available.width) {
                    (None, AvailableSpace::Definite(available_width)) if !performs_layout => {
                        let max = self.lay_out_run(item, 1.0e6, &atoms, None, false, true);
                        if max.0.0 <= available_width
                            && block_context.is_none()
                            && self.items[item]
                                .parsed_run
                                .as_ref()
                                .is_some_and(|parsed| parsed.is_width_independent)
                        {
                            baselines = (max.1, max.2);
                            return Size {
                                width: max.0.0,
                                height: max.0.1,
                            };
                        }
                        (
                            if max.0.0 <= available_width {
                                max.0.0
                            } else {
                                available_width
                                    .max(self.lay_out_run(item, 0.0, &atoms, None, false, true).0.0)
                            },
                            true,
                        )
                    }
                    (None, AvailableSpace::MinContent | AvailableSpace::MaxContent) => {
                        (width, false)
                    }
                    _ => (width, true),
                };

                let (size, first, last) = self.lay_out_run(
                    item,
                    width,
                    &atoms,
                    block_context,
                    performs_layout,
                    !is_exact,
                );
                baselines = (first, last);
                Size {
                    width: if is_exact { width } else { size.0 },
                    height: size.1,
                }
            },
        );

        output.baselines = taffy::Baselines {
            first: baselines.0,
            last: baselines.1,
        };

        output
    }

    fn lay_out_run(
        &mut self,
        item: usize,
        width: f32,
        atoms: &[SizedAtom],
        block_context: Option<&BlockContext<'_>>,
        performs_layout: bool,
        needs_content_width: bool,
    ) -> RunMeasurement {
        let timer = Stats::start();
        let ItemContent::Run(block, _) = &self.items[item].content else {
            unreachable!()
        };
        let block = *block;

        if let Some(layout) = self.items[item].run_layout.take() {
            let parsed = self.items[item].parsed_run.as_mut().unwrap();
            if let Some(performed_width) = parsed.probes.performed_width.take() {
                parsed.probes.layout = Some((performed_width, parsed.align, layout));
            } else {
                parsed.paragraphs = layout.paragraphs;
            }
        }

        let mut parsed = match self.items[item].parsed_run.take() {
            Some(parsed)
                if parsed
                    .atom_shifts
                    .iter()
                    .copied()
                    .eq(atoms.iter().map(|atom| (atom.item, atom.shift))) =>
            {
                parsed
            }
            previous => {
                let ItemContent::Run(_, pieces) = &self.items[item].content else {
                    unreachable!()
                };
                let pieces = pieces.clone();
                let key = (block, pieces.first().map(RunPiece::node));
                let ascent = match self.items[item].inside_marker {
                    Some((_, ListMarker::Bullet(_))) => self.ascent(block),
                    _ => 0.0,
                };
                let marker = self.items[item].inside_marker.clone();
                let inside_marker = marker.as_ref().map(|(_, marker)| (marker, ascent));
                let outside_marker = self.items[item].outside_marker.clone();
                let (document, mut tree) = self.styled_document(|tree, document| {
                    tree.build_run_document(
                        document,
                        block,
                        &pieces,
                        inside_marker,
                        outside_marker.as_ref(),
                        width,
                        atoms,
                    )
                });
                let wrapper_style = &tree
                    .root
                    .as_mut()
                    .and_then(|root| find_block(root, document.wrapper))
                    .unwrap()
                    .style;
                let align = wrapper_style.text_align;
                let is_width_independent = !wrapper_style.vertical && !tree_has_width_deps(&tree);

                ParsedRun {
                    key,
                    atom_shifts: atoms.iter().map(|atom| (atom.item, atom.shift)).collect(),
                    document,
                    tree,
                    align,
                    is_width_independent,
                    paragraphs: previous.map_or_else(
                        || self.shaped.remove(&key).unwrap_or_default(),
                        |mut previous| previous.take_paragraphs(),
                    ),
                    probes: ProbeCache::default(),
                }
            }
        };

        if parsed.probes.atoms != atoms {
            if let Some((_, _, layout)) = parsed.probes.layout.take() {
                parsed.paragraphs = layout.paragraphs;
            }
            parsed.probes.atoms = atoms.to_vec();
            parsed.probes.min = None;
            parsed.probes.max = None;
            parsed.probes.last = None;
            parsed.probes.performed_width = None;
        }

        let cacheable_probe = !performs_layout && block_context.is_none();
        if cacheable_probe {
            let cached = if width == 0.0 {
                parsed.probes.min
            } else if width == 1.0e6 {
                parsed.probes.max
            } else if !needs_content_width {
                parsed
                    .probes
                    .last
                    .filter(|&(cached_width, _)| cached_width == width.to_bits())
                    .map(|(_, result)| result)
            } else {
                None
            };
            if let Some(result) = cached {
                self.items[item].parsed_run = Some(parsed);
                self.stats.stop(Stage::Run, timer);
                return result;
            }
        }

        let effective_align = if needs_content_width {
            Align::Start
        } else {
            parsed.align
        };
        let vertical_settings =
            find_block(parsed.tree.root.as_mut().unwrap(), parsed.document.wrapper)
                .unwrap()
                .style
                .vertical
                .then(|| Settings {
                    vertical_writing: true,
                    page_width: width,
                    ..self.settings.clone()
                });

        let reusable = block_context.is_none()
            && vertical_settings.is_none()
            && parsed
                .probes
                .layout
                .as_ref()
                .is_some_and(|&(cached_width, cached_align, _)| {
                    cached_align == effective_align
                        && (cached_width == width.to_bits()
                            || (cached_width == 1.0e6f32.to_bits()
                                && parsed.is_width_independent
                                && parsed.probes.max.is_some_and(|max| max.0.0 <= width)))
                });

        let (layout, reused) = if reusable {
            (parsed.probes.layout.take().unwrap().2, true)
        } else {
            let wrapper = sync::Arc::make_mut(
                &mut find_block(parsed.tree.root.as_mut().unwrap(), parsed.document.wrapper)
                    .unwrap()
                    .style,
            );
            wrapper.size[WIDTH as usize] = Some(crate::style::Length::Px(width));
            wrapper.text_align = effective_align;

            let outside_atoms: Vec<OutsideAtom> = atoms
                .iter()
                .map(|atom| OutsideAtom {
                    width: atom.size.width,
                    height: atom.size.height,
                    margin: atom.margin,
                })
                .collect();
            let mut line_insets = Vec::new();
            let mut paragraphs = parsed.take_paragraphs();
            let layout = loop {
                let host = HostLayout {
                    line_insets: &line_insets,
                    atoms: &outside_atoms,
                };
                let layout = crate::layout::relayout(
                    &parsed.tree,
                    self.shaper,
                    vertical_settings.as_ref().unwrap_or(&self.settings),
                    paragraphs,
                    host,
                );
                self.stats.add(&layout.stats);

                let Some(block_context) = block_context.filter(|_| vertical_settings.is_none())
                else {
                    break layout;
                };
                let inset_at = |top: f32, bottom: f32, clear: Clear| {
                    let slot = block_context.find_content_slot(top, clear, None);

                    if slot.y < bottom {
                        LineInset {
                            start: slot.x.max(0.0),
                            end: (width - slot.x - slot.width).max(0.0),
                            before: slot.y - top,
                        }
                    } else {
                        LineInset::default()
                    }
                };
                let first_word_width = |line: &crate::layout::Line| {
                    let units = &layout.paragraphs[line.paragraph as usize]
                        .as_ref()
                        .unwrap()
                        .units[line.units.start as usize..line.units.end as usize];
                    let end = (1..units.len())
                        .find(|&k| units[k].can_break_before)
                        .unwrap_or(units.len());

                    units[..end].iter().map(|unit| unit.advance).sum::<f32>()
                };

                if let Some((n, inset)) = line_insets.iter_mut().enumerate().last()
                    && inset.before == 0.0
                    && inset.start + inset.end > 0.0
                    && first_word_width(&layout.flow.lines[n])
                        > width - inset.start - inset.end + 1.0 / 64.0
                {
                    let line = &layout.flow.lines[n];
                    let word = first_word_width(line);
                    let mut slot = block_context.find_content_slot(line.top, Clear::None, None);
                    while slot.width < word - 1.0 / 64.0
                        && let Some(segment) = slot.segment_id
                    {
                        slot = match block_context.find_content_slot(
                            line.top,
                            Clear::None,
                            Some(segment),
                        ) {
                            next if next.segment_id.is_some() => next,
                            _ => block_context.find_content_slot(line.top, Clear::Both, None),
                        };
                    }

                    if slot.y > line.top {
                        *inset = LineInset {
                            start: slot.x.max(0.0),
                            end: (width - slot.x - slot.width).max(0.0),
                            before: slot.y - line.top,
                        };
                        paragraphs = layout.paragraphs;
                        continue;
                    }
                }

                let is_narrowed = layout.flow.lines[line_insets.len()..].iter().any(|line| {
                    let inset = inset_at(line.top, line.y + line.under, Clear::None);

                    line_insets.push(LineInset {
                        before: 0.0,
                        ..inset
                    });
                    inset.start + inset.end > 0.0
                });

                if !is_narrowed {
                    break layout;
                }
                paragraphs = layout.paragraphs;
            };
            (layout, false)
        };

        if vertical_settings.is_some() {
            let size = vertical_extents(&layout);
            let result = (size, None, None);
            if performs_layout {
                self.add_vertical_fragments(item, block, &parsed, &layout);
                self.items[item].run_layout = Some(layout);
            } else {
                parsed.paragraphs = layout.paragraphs;
                if cacheable_probe {
                    if width == 0.0 {
                        parsed.probes.min = Some(result);
                    } else if width == 1.0e6 {
                        parsed.probes.max = Some(result);
                    } else {
                        parsed.probes.last = Some((width.to_bits(), result));
                    }
                }
            }
            self.items[item].parsed_run = Some(parsed);
            self.stats.count_run_layout();
            self.stats.stop(Stage::Run, timer);
            return result;
        }

        let height = layout
            .flow
            .boxes
            .iter()
            .find(|flow_box| flow_box.element == parsed.document.wrapper)
            .map_or(0.0, |flow_box| flow_box.height);
        let mut content_width = 0.0f32;
        if needs_content_width {
            let mut opportunities = Vec::new();
            for line in &layout.flow.lines {
                let paragraph = layout.paragraphs[line.paragraph as usize].as_ref().unwrap();
                let mut total_overhang = 0.0;

                for_each_pen(paragraph, line, &mut opportunities, |k, pen, advance| {
                    let unit = &paragraph.units[k];
                    let (before, after) = overhang(&paragraph.units, line, k);
                    total_overhang += before;
                    if !unit.is_space && !unit.is_hard_break {
                        content_width =
                            content_width.max(line.x + pen + advance + unit.reach + total_overhang);
                    }
                    total_overhang += after;
                });
            }
        }

        let first = layout.flow.lines.first().map(|line| line.y);
        let last = layout.flow.lines.last().map(|line| line.y);
        let result = (((content_width * 64.0).ceil() / 64.0, height), first, last);

        if performs_layout {
            self.add_fragments(item, block, &parsed, atoms, &layout, width);
            self.items[item].run_layout = Some(layout);
            parsed.probes.performed_width = block_context.is_none().then_some(width.to_bits());
        } else {
            if cacheable_probe {
                if width == 0.0 && needs_content_width {
                    parsed.probes.min = Some(result);
                } else if width == 1.0e6 && needs_content_width {
                    parsed.probes.max = Some(result);
                } else if !needs_content_width {
                    parsed.probes.last = Some((width.to_bits(), result));
                }
            }
            if cacheable_probe && width != 0.0 {
                parsed.probes.layout = Some((width.to_bits(), effective_align, layout));
            } else {
                parsed.paragraphs = layout.paragraphs;
            }
        }
        self.items[item].parsed_run = Some(parsed);

        if !reused {
            self.stats.count_run_layout();
        }
        self.stats.stop(Stage::Run, timer);

        result
    }

    pub(super) fn take_laid_run(&mut self, item: usize) -> Option<LaidRun> {
        let layout = self.items[item].run_layout.take()?;
        let ParsedRun {
            key,
            document,
            tree,
            ..
        } = self.items[item].parsed_run.take().unwrap();
        let fonts = &mut self.shaper.fonts;
        let font_extents: Box<[(f32, f32)]> = tree
            .paragraphs
            .iter()
            .flat_map(|paragraph| &paragraph.spans)
            .map(|span| {
                let stack = fonts.stack_id_arc(&span.style.family, span.style.weight);
                let face = &fonts.faces[fonts.primary_face(stack) as usize];
                let (ascent, descent, _, _) = metrics(face, &span.style);
                (ascent, descent)
            })
            .collect();

        Some(LaidRun {
            tree,
            layout,
            origins: document.origins,
            font_extents,
            index: OnceLock::new(),
            key,
        })
    }

    fn add_vertical_fragments(
        &mut self,
        item: usize,
        block: usize,
        ParsedRun { document, tree, .. }: &ParsedRun,
        layout: &crate::layout::Layout,
    ) {
        let mut text_lines: Vec<(usize, Rect)> = Vec::new();
        let mut boxes: Vec<((usize, usize), Rect)> = Vec::new();
        let mut readings: FxHashMap<usize, usize> = FxHashMap::default();
        let mut opportunities = Vec::new();
        let mut pens = Vec::new();

        for (line_index, line) in layout.flow.lines.iter().enumerate() {
            let source = &tree.paragraphs[line.paragraph as usize];
            let paragraph = layout.paragraphs[line.paragraph as usize].as_ref().unwrap();
            pens.clear();
            for_each_pen(paragraph, line, &mut opportunities, |k, pen, advance| {
                pens.push((k, pen, advance));
            });

            let end = pens
                .iter()
                .rposition(|&(k, _, _)| !paragraph.units[k].is_space)
                .map_or(0, |p| p + 1);
            pens.truncate(end);

            for &(k, pen, advance) in &pens {
                let unit = &paragraph.units[k];
                let span = &source.spans[unit.span as usize];
                let ElementOrigin::Node(node) = document.origins[span.element as usize] else {
                    continue;
                };
                if unit.is_hard_break {
                    continue;
                }

                let column = self.font_height(&span.style);
                let lead = if unit.text.start == span.text.start {
                    span.lead
                } else {
                    0.0
                };
                let trail = if unit.text.end == span.text.end {
                    span.trail
                } else {
                    0.0
                };
                let rect = Rect {
                    x: line.x - column / 2.0,
                    y: line.y + pen + lead,
                    width: column,
                    height: advance - lead - trail,
                };
                add_vertical_piece(&mut text_lines, node, rect);

                let mut element = Some(node);
                while let Some(id) = element.filter(|&id| id != block) {
                    add_vertical_box(&mut boxes, (id, line_index), rect);
                    element = self.document.dom.nodes[id].parent;
                }

                if unit.annotation_glyphs.is_empty() {
                    continue;
                }
                let Some(ruby) = self.enclosing_ruby_node(node, block) else {
                    continue;
                };
                let count = readings.entry(ruby).or_insert(0);
                let rt = self.document.dom.nodes[ruby]
                    .children()
                    .filter(|&child| self.document.display(child) == Display::RubyText)
                    .nth(*count);
                *count += 1;
                let Some(rt) = rt else { continue };

                let glyphs = &paragraph.glyphs
                    [unit.annotation_glyphs.start as usize..unit.annotation_glyphs.end as usize];
                let offset = |glyph: &Glyph| glyph.inline_offset - glyph.shaped_offset;
                let start = glyphs.iter().map(offset).fold(f32::MAX, f32::min);
                let end = glyphs
                    .iter()
                    .map(|glyph| offset(glyph) + glyph.size)
                    .fold(f32::MIN, f32::max);
                let reading_width = unit.reading_extent.0 + unit.reading_extent.1;
                let x = line.x + column / 2.0;
                boxes.push((
                    (rt, line_index),
                    Rect {
                        x,
                        y: line.y + pen,
                        width: reading_width,
                        height: advance,
                    },
                ));

                let text = Rect {
                    x,
                    y: line.y + pen + start,
                    width: reading_width,
                    height: end - start,
                };
                let mut child = self.document.dom.nodes[rt]
                    .children()
                    .find(|&child| self.document.dom.nodes[child].children().next().is_some());
                if child.is_none() {
                    let texts = self.document.dom.nodes[rt].children();
                    text_lines.extend(texts.map(|text_node| (text_node, text)));
                }
                while let Some(id) = child {
                    add_vertical_box(&mut boxes, (id, line_index), text);
                    let next = self.document.dom.nodes[id].children().find(|&grandchild| {
                        self.document.dom.nodes[grandchild]
                            .children()
                            .next()
                            .is_some()
                    });
                    if next.is_none() {
                        let texts = self.document.dom.nodes[id].children();
                        text_lines.extend(texts.map(|text_node| (text_node, text)));
                    }
                    child = next;
                }
            }
        }

        self.items[item].fragments = self.add_vertical_edges(boxes, block);
        self.items[item].text_lines = text_lines;
    }

    fn add_vertical_edges(
        &self,
        mut boxes: Vec<((usize, usize), Rect)>,
        block: usize,
    ) -> Vec<(usize, Rect)> {
        let depth = |mut id: usize| {
            let mut depth = 0;
            while let Some(parent) = self.document.dom.nodes[id].parent {
                depth += 1;
                id = parent;
            }
            depth
        };
        let mut order: Vec<usize> = (0..boxes.len()).collect();
        order.sort_by_key(|&k| std::cmp::Reverse(depth(boxes[k].0.0)));

        for k in order {
            let ((id, line), rect) = boxes[k];
            let rect = match self.document.computed_style(id) {
                Some(style) => {
                    let taffy_style = TaffyStyle { style: &style };
                    let edges = taffy_style
                        .padding()
                        .resolve_or_zero(Some(0.0), resolve_calc_value)
                        + taffy_style
                            .border()
                            .resolve_or_zero(Some(0.0), resolve_calc_value);
                    Rect {
                        x: rect.x - edges.left,
                        y: rect.y - edges.top,
                        width: rect.width + edges.left + edges.right,
                        height: rect.height + edges.top + edges.bottom,
                    }
                }
                None => rect,
            };
            boxes[k].1 = rect;

            let is_reading = self.document.display(id) == Display::RubyText;
            if let Some(parent) = self.document.dom.nodes[id]
                .parent
                .filter(|&parent| parent != block && !is_reading)
            {
                add_vertical_box(&mut boxes, (parent, line), rect);
            }
        }

        boxes
            .into_iter()
            .map(|((node, _), rect)| (node, rect))
            .collect()
    }

    fn enclosing_ruby_node(&self, mut node: usize, block: usize) -> Option<usize> {
        while node != block {
            if self.document.display(node) == Display::Ruby {
                return Some(node);
            }
            node = self.document.dom.nodes[node].parent?;
        }
        None
    }

    fn font_height(&mut self, style: &Style) -> f32 {
        let stack = self.shaper.fonts.stack_id_arc(&style.family, style.weight);
        let face = &self.shaper.fonts.faces[self.shaper.fonts.primary_face(stack) as usize];
        face.height(style.font_size)
    }

    fn add_fragments(
        &mut self,
        item: usize,
        block: usize,
        ParsedRun { document, tree, .. }: &ParsedRun,
        atoms: &[SizedAtom],
        layout: &crate::layout::Layout,
        width: f32,
    ) {
        let mut boxes = run_boxes(document, tree, layout);
        let mut text_fragments =
            TextFragments::new(self.document, document, block, &mut self.shaper.fonts);
        text_fragments.add_lines(&mut boxes, tree, layout);

        let TextFragments {
            lines,
            reading_inlines,
            static_positions,
            ..
        } = text_fragments;
        for (positioned, position) in static_positions {
            self.items[positioned].static_position = Some((item, position));
        }
        self.place_bullet(item, document, layout, &boxes);

        let placed = placed_atoms(document, layout, &mut boxes);
        self.add_generated_extents(&mut boxes, atoms);

        let mut out = self.inline_fragments(item, block, &boxes);
        out.extend(
            boxes
                .readings
                .iter()
                .chain(&reading_inlines)
                .filter_map(|(&rt, rect)| rect.map(|rect| (rt, rect))),
        );

        let mut lines: Vec<((usize, usize, usize, usize), Rect)> = lines.into_iter().collect();
        lines.sort_unstable_by_key(|&(key, _)| key);
        self.items[item].fragments = out;
        self.items[item].text_lines = lines
            .into_iter()
            .map(|((node, ..), rect)| (node, rect))
            .collect();

        for (atom, rect) in placed {
            self.place_atom(atom, rect, atoms, width);
        }
    }

    fn place_bullet(
        &mut self,
        item: usize,
        document: &RunInfo,
        layout: &crate::layout::Layout,
        boxes: &RunBoxes,
    ) {
        if let (Some(k), Some(line)) = (document.bullet, layout.flow.lines.first()) {
            let style = boxes.styles[k].unwrap();
            let stack = self.shaper.fonts.stack_id_arc(&style.family, style.weight);
            let ascent = self.shaper.fonts.faces[self.shaper.fonts.primary_face(stack) as usize]
                .ascent_px(style.font_size);
            let (size, offset) = bullet_metrics(ascent);
            let bullet = match (
                self.items[item].outside_marker.as_ref(),
                self.items[item].inside_marker.as_ref(),
            ) {
                (Some((list_item, ListMarker::Bullet(list_style_type), indent)), _) => Some((
                    *list_item,
                    line.x - indent - offset - 7.0,
                    list_style_type.clone(),
                )),
                (_, Some((list_item, ListMarker::Bullet(list_style_type)))) => {
                    Some((*list_item, line.x, list_style_type.clone()))
                }
                _ => None,
            };

            if let Some((list_item, x, list_style_type)) = bullet {
                self.items[item].bullet = Some((
                    list_item,
                    Rect {
                        x,
                        y: line.y - ascent / 2.0,
                        width: size,
                        height: size,
                    },
                    list_style_type,
                ));
            }
        }
    }

    fn add_generated_extents(&self, boxes: &mut RunBoxes, atoms: &[SizedAtom]) {
        if boxes.atoms.is_empty() || self.generated_atoms.is_empty() {
            return;
        }
        for (&(node, _), &atom) in &self.generated_atoms {
            if let (Some(&(line, rect)), Some(sized_atom)) = (
                boxes.atoms.get(&atom),
                atoms.iter().find(|a| a.item == atom),
            ) {
                let (x0, x1) = (
                    rect.x - sized_atom.margin[3],
                    rect.x + rect.width + sized_atom.margin[1],
                );
                boxes.add_extent(node, line, x0, x1);
            }
        }
    }

    fn inline_fragments(
        &mut self,
        item: usize,
        block: usize,
        boxes: &RunBoxes,
    ) -> Vec<(usize, Rect)> {
        let len = match &self.items[item].content {
            ItemContent::Run(_, pieces) => pieces.len(),
            _ => unreachable!(),
        };

        let mut out = Vec::new();
        let mut pieces_out = Vec::new();
        let mut depth = 0;

        for index in 0..len {
            let piece = match &self.items[item].content {
                ItemContent::Run(_, pieces) => pieces[index],
                _ => unreachable!(),
            };
            match piece {
                RunPiece::Node(id) | RunPiece::Open(id, _) if depth == 0 => {
                    self.add_inline_boxes(id, block, boxes, &mut out, &mut pieces_out);
                }
                _ => {}
            }

            match piece {
                RunPiece::Open(..) => depth += 1,
                RunPiece::Close(..) => depth -= 1,
                _ => {}
            }
        }

        self.items[item].inline_pieces = pieces_out;

        out
    }

    fn place_atom(&mut self, atom: usize, rect: Rect, atoms: &[SizedAtom], width: f32) {
        let size = atoms.iter().find(|a| a.item == atom).unwrap().size;
        let known = Size {
            width: Some(size.width),
            height: Some(size.height),
        };
        let available = Size {
            width: AvailableSpace::Definite(size.width),
            height: AvailableSpace::Definite(size.height),
        };

        self.compute_child_layout(
            NodeId::from(atom),
            layout_input(RunMode::PerformLayout, known, available, Size::NONE),
        );

        let mut layout = Layout::with_order(0);
        let offset = self.relative_offset(atom, width);
        layout.location = Point {
            x: rect.x + offset.x,
            y: rect.y + offset.y,
        };
        layout.size = size;
        self.items[atom].unrounded_layout = layout;
    }

    fn relative_offset(&self, item: usize, width: f32) -> Point<f32> {
        if self.items[item].style.geometry.position != Position::Relative {
            return Point::ZERO;
        }

        let inset = TaffyStyle {
            style: &self.items[item].style,
        }
        .inset();
        let resolve = |value, basis| {
            MaybeResolve::<Option<f32>, Option<f32>>::maybe_resolve(
                value,
                basis,
                resolve_calc_value,
            )
        };

        Point {
            x: resolve(inset.left, Some(width))
                .or(resolve(inset.right, Some(width)).map(|x| -x))
                .unwrap_or(0.0),
            y: resolve(inset.top, None)
                .or(resolve(inset.bottom, None).map(|x| -x))
                .unwrap_or(0.0),
        }
    }

    fn baseline_shift(&self, id: usize, block: usize, boxes: &RunBoxes) -> f32 {
        let run_style = |id: usize| {
            boxes
                .elements
                .get(&id)
                .and_then(|&k| boxes.styles.get(k).copied().flatten())
        };
        let wrapper_style = boxes.styles.get(boxes.wrapper).copied().flatten();
        let mut shift = 0.0;
        let mut node = id;
        while node != block {
            let parent = self.document.dom.nodes[node].parent.unwrap();

            if let (Some(style), Some(parent_style)) =
                (run_style(node), run_style(parent).or(wrapper_style))
            {
                shift += match style.vertical_align {
                    VerticalAlign::Sub => -(parent_style.font_size / 5.0 + 1.0),
                    VerticalAlign::Super => parent_style.font_size / 3.0 + 1.0,
                    VerticalAlign::Length(length) => length.length,
                    _ => 0.0,
                };
            }

            node = parent;
        }

        shift
    }

    fn add_inline_boxes(
        &mut self,
        id: usize,
        block: usize,
        boxes: &RunBoxes,
        out: &mut Vec<(usize, Rect)>,
        pieces: &mut Vec<(usize, Rect, [bool; 2])>,
    ) -> LineExtents {
        let mut extents = boxes.line_extents.get(&id).cloned().unwrap_or_default();

        if matches!(self.document.dom.nodes[id].kind, Kind::Text(_)) {
            return extents;
        }

        let Some(style) = self.style(id) else {
            return extents;
        };

        if style.layout.display.is_none() || is_absolutely_positioned(&style) {
            return Vec::new();
        }

        let taffy_style = TaffyStyle { style: &style };
        let margin = taffy_style
            .margin()
            .resolve_or_zero(Some(0.0), resolve_calc_value);

        if let Some(atom) = self.atoms[id] {
            return boxes
                .atoms
                .get(&atom)
                .map(|&(line, rect)| {
                    vec![(
                        line,
                        (rect.x - margin.left, rect.x + rect.width + margin.right),
                    )]
                })
                .unwrap_or_default();
        }

        let start_index = pieces.len();

        let mut child = self.document.dom.nodes[id].first_child;
        while let Some(c) = child {
            child = self.document.dom.nodes[c].next_sibling;
            if self.document.display(c) == Display::RubyText {
                continue;
            }

            let child_extents = self.add_inline_boxes(c, block, boxes, out, pieces);

            if extents.is_empty() {
                extents = child_extents;
            } else {
                for (line, (x0, x1)) in child_extents {
                    let pos = extents.partition_point(|&(l, _)| l < line);
                    if let Some((existing_line, slot)) = extents.get_mut(pos)
                        && *existing_line == line
                    {
                        *slot = (slot.0.min(x0), slot.1.max(x1));
                    } else {
                        extents.insert(pos, (line, (x0, x1)));
                    }
                }
            }
        }

        if !boxes.overhangs.is_empty() {
            for (line, (_, x1)) in &mut extents {
                *x1 += boxes.overhangs.get(&(id, *line)).copied().unwrap_or(0.0);
            }
        }

        let (Some(&(first, _)), Some(&(last, _))) = (extents.first(), extents.last()) else {
            return extents;
        };

        let padding_border = taffy_style
            .padding()
            .resolve_or_zero(Some(0.0), resolve_calc_value)
            + taffy_style
                .border()
                .resolve_or_zero(Some(0.0), resolve_calc_value);
        let element = boxes.elements.get(&id).copied();
        let (ascent, descent) = match element.and_then(|k| boxes.styles.get(k).copied().flatten()) {
            Some(run_style) => {
                let stack = self
                    .shaper
                    .fonts
                    .stack_id_arc(&run_style.family, run_style.weight);
                let face = &self.shaper.fonts.faces[self.shaper.fonts.primary_face(stack) as usize];
                extent(face, run_style.font_size)
            }
            None => (0.0, 0.0),
        };

        let (shift, offset) = element
            .and_then(|k| boxes.shifts.get(k).copied().flatten())
            .unwrap_or_else(|| (self.baseline_shift(id, block, boxes), (0.0, 0.0)));
        let mut rect: Option<Rect> = None;
        let mut own_pieces = Vec::with_capacity(extents.len());
        let has_aligned_shifts = !boxes.aligned_shifts.is_empty();
        for &(line, (x0, x1)) in &extents {
            let x0 = x0 + offset.0
                - if line == first {
                    padding_border.left
                } else {
                    0.0
                };
            let x1 = x1
                + offset.0
                + if line == last {
                    padding_border.right
                } else {
                    0.0
                };
            let aligned_shift = if has_aligned_shifts {
                element
                    .and_then(|k| boxes.aligned_shifts.get(&(k, line)))
                    .copied()
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            let top = boxes.baselines[line]
                - shift
                - offset.1
                - aligned_shift
                - ascent
                - padding_border.top;
            let piece = Rect {
                x: x0,
                y: top,
                width: x1 - x0,
                height: ascent + descent + padding_border.top + padding_border.bottom,
            };

            own_pieces.push((id, piece, [line == first, line == last]));
            union_into(&mut rect, piece);
        }

        pieces.splice(start_index..start_index, own_pieces);
        out.push((id, rect.unwrap()));

        for (line, (x0, x1)) in &mut extents {
            let start = if *line == first {
                padding_border.left + margin.left
            } else {
                0.0
            };
            let end = if *line == last {
                padding_border.right + margin.right
            } else {
                0.0
            };
            *x0 -= start;
            *x1 += end;
        }
        extents
    }
}

const RUN_CACHE_LIMIT: usize = 16384;

struct NoFiles;

impl Resources for NoFiles {
    fn image_size(&mut self, _: &str) -> Option<(u32, u32)> {
        None
    }
}
