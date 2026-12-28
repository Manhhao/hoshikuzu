mod query;
mod runs;
mod scroll;
mod table;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use rustc_hash::{FxHashMap, FxHashSet};
use taffy::{
    AvailableSpace, AxisStaticEdge, AxisStaticPosition, BlockContext, Cache, CacheTree, CoreStyle,
    Layout, LayoutBlockContainer, LayoutContainingBlock, LayoutFlexboxContainer,
    LayoutGridContainer, LayoutInput, LayoutOutput, LayoutPartialTree, Line, NodeId, OofCandidates,
    OofPositioningArea, Point, RequestedAxis, ResolveOrZero, RunMode, Size, SizingMode,
    TraversePartialTree, compute_block_layout, compute_cached_layout, compute_flexbox_layout,
    compute_grid_layout, compute_hidden_layout, compute_leaf_layout, compute_oof_layout,
    compute_oof_layout_for_area, compute_root_layout,
};
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;

use crate::css::dom::Kind;
use crate::css::properties::ComputedStyle;
use crate::css::selectors::PseudoElement;
use crate::css::types::{
    Auto, BorderCollapse, BorderStyle, ClipPath, ContainerType, Content, ContentItem, Display,
    DisplayInside, DisplayOutside, Float, GridTemplate, Image, ListStylePosition, ListStyleType,
    Overflow, Position, Size as CssSize, WhiteSpaceCollapse, WritingMode,
};
use crate::css::values::LengthPercentage;
use crate::font::Fonts;
use crate::geom::Rect;
use crate::layout::query::Index;
use crate::settings::{Composer, Settings};
use crate::shape::{ShapedParagraph, Shaper};
use crate::stats::{Stage, Stats};
use crate::tree::Tree;

use super::taffy_style::{TaffyStyle, resolve_calc_value};
use super::{Popup, PopupDocument};

pub use query::{ElementHit, PopupScan, SelectableText, TextHit};
use runs::{
    ElementOrigin, ListMarker, ParsedRun, RunCache, RunPiece, generic_families, truncate_lengths,
};
pub use scroll::TermScroll;
use table::TableMetrics;

fn union_into(slot: &mut Option<Rect>, rect: Rect) {
    *slot = Some(slot.map_or(rect, |r| r.union(rect)));
}

type RunId = (usize, Option<usize>);

enum ItemContent {
    Element(usize),
    Run(usize, Vec<RunPiece>),
    Anonymous,
}

pub struct LaidRun {
    pub tree: Tree,
    pub layout: crate::layout::Layout,
    origins: Vec<ElementOrigin>,
    font_extents: Box<[(f32, f32)]>,
    index: OnceLock<Index>,
    key: RunId,
}

impl LaidRun {
    pub(super) fn element_node(&self, element: u32) -> Option<usize> {
        match self.origins[element as usize] {
            ElementOrigin::Node(id) | ElementOrigin::Pseudo(id) => Some(id),
            _ => None,
        }
    }

    pub(super) fn index(&self) -> &Index {
        self.index.get_or_init(|| {
            Index::with_extents(&self.tree, &self.layout, false, 1.0e6, &self.font_extents)
        })
    }
}

struct BoxItem {
    content: ItemContent,
    style: Arc<ComputedStyle>,
    children: Vec<usize>,
    hoisted: Vec<usize>,
    cache: Cache,
    unrounded_layout: Layout,
    fragments: Vec<(usize, Rect)>,
    text_lines: Vec<(usize, Rect)>,
    run_layout: Option<crate::layout::Layout>,
    inside_marker: Option<(usize, ListMarker)>,
    outside_marker: Option<(usize, ListMarker, f32)>,
    bullet: Option<(usize, Rect, String)>,
    is_skipped: bool,
    inline_pieces: Vec<(usize, Rect, [bool; 2])>,
    static_position: Option<(usize, Point<f32>)>,
    baseline: Option<f32>,
    parsed_run: Option<ParsedRun>,
    cached_parent_width: Option<f32>,
}

pub enum Paint {
    Box(usize, Rect, [bool; 2], f32),
    GeneratedBox(usize, PseudoElement, Rect),
    Run(usize),
    Bullet(usize),
    PushLayer(usize, Rect),
    PushClip(usize, Rect),
    Pop,
}

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Floats,
    Inline,
    Layers,
}

fn has_effects(style: &ComputedStyle) -> bool {
    style.effects.opacity < 1.0
        || !style.effects.transform.is_empty()
        || !style.effects.filter.is_empty()
        || style.effects.clip_path != ClipPath::None
        || style
            .effects
            .mask_image
            .iter()
            .any(|image| *image != Image::None)
}

fn clips(style: &ComputedStyle) -> bool {
    style.layout.overflow_x != Overflow::Visible || style.layout.overflow_y != Overflow::Visible
}

pub struct PopupLayout {
    pub(crate) height: f32,
    pub(crate) paint: Vec<Paint>,
    pub(crate) node_rects: Vec<Option<Rect>>,
    pub(crate) text_lines: Vec<Vec<Rect>>,
    pub(crate) element_boxes: Vec<(usize, Rect)>,
    pub(crate) runs: Vec<(Rect, LaidRun)>,
    pub(crate) inline_pieces: Vec<(usize, Rect, [bool; 2])>,
    pub(crate) bullets: Vec<(usize, Rect, String)>,
    nested_in: Vec<Option<(usize, usize)>>,
    shaped: FxHashMap<RunId, Vec<Option<ShapedParagraph>>>,
    pub(crate) term_scroll: Option<TermScroll>,
    pub(crate) stats: Stats,
}

struct BoxTree<'a> {
    document: &'a PopupDocument,
    popup: &'a Popup,
    items: Vec<BoxItem>,
    atoms: Vec<Option<usize>>,
    shaper: &'a mut Shaper,
    settings: Settings,
    open_inlines: Vec<usize>,
    generated_atoms: FxHashMap<(usize, bool), usize>,
    first_letters: FxHashMap<usize, (usize, Arc<ComputedStyle>)>,
    generated_boxes: FxHashMap<usize, (usize, PseudoElement)>,
    stats: Stats,
    cache: RunCache,
    anonymous_styles: FxHashMap<*const ComputedStyle, (Arc<ComputedStyle>, Arc<ComputedStyle>)>,
    static_items: FxHashMap<usize, usize>,
    shaped: FxHashMap<RunId, Vec<Option<ShapedParagraph>>>,
    langs: Vec<Option<&'a str>>,
    inline_opacities: Vec<f32>,
    has_z_index: bool,
    tables: FxHashMap<usize, Rc<TableMetrics>>,
}

fn is_list_item(style: &ComputedStyle) -> bool {
    let display = style.layout.display;
    display.is_list_item()
        && display.outside() == DisplayOutside::Block
        && display.inside() == DisplayInside::Flow
}

fn display_outside(style: &ComputedStyle) -> DisplayOutside {
    style.layout.display.outside()
}

fn display_inside(style: &ComputedStyle) -> DisplayInside {
    style.layout.display.inside()
}

fn first_letter_length(text: &str, lang: Option<&str>) -> usize {
    let first_char = |cluster: &str| cluster.chars().next().unwrap();
    let mut clusters = text.grapheme_indices(true).peekable();
    while clusters
        .next_if(|(_, cluster)| skips_before_first_letter(first_char(cluster)))
        .is_some()
    {}

    let Some((start, letter)) = clusters.next() else {
        return text.len();
    };
    let mut length = start + letter.len();

    let (before, after) = text.split_at(length);
    let is_digraph = (before.ends_with('i') && after.starts_with('j'))
        || (before.ends_with('I') && after.starts_with('J'));
    if is_digraph && lang.is_some_and(is_dutch) {
        length += clusters.next().unwrap().1.len();
    }

    for (start, cluster) in clusters {
        let c = first_char(cluster);

        if follows_first_letter(c) {
            length = start + cluster.len();
        } else if !is_typographic_space(c) || is_word_separator(c) {
            break;
        }
    }

    length
}

fn skips_before_first_letter(c: char) -> bool {
    c.is_ascii_whitespace() || is_any_punctuation(c) || is_typographic_space(c)
}

fn follows_first_letter(c: char) -> bool {
    is_any_punctuation(c)
        && !matches!(
            c.general_category(),
            GeneralCategory::OpenPunctuation | GeneralCategory::DashPunctuation
        )
}

fn is_any_punctuation(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Punctuation
}

fn is_typographic_space(c: char) -> bool {
    c != '\u{3000}' && c.general_category() == GeneralCategory::SpaceSeparator
}

fn is_word_separator(c: char) -> bool {
    matches!(
        c,
        ' ' | '\u{a0}' | '\u{1361}' | '\u{10100}' | '\u{10101}' | '\u{1039f}' | '\u{1091f}'
    )
}

fn is_dutch(lang: &str) -> bool {
    let bytes = lang.as_bytes();
    bytes.len() >= 2
        && bytes[..2].eq_ignore_ascii_case(b"nl")
        && bytes.get(2).is_none_or(|&b| b == b'-')
}

fn is_absolutely_positioned(style: &ComputedStyle) -> bool {
    matches!(
        style.geometry.position,
        Position::Absolute | Position::Fixed
    )
}

fn inline_edge(style: &ComputedStyle, is_start: bool) -> f32 {
    let taffy_style = TaffyStyle { style };
    let margin = taffy_style
        .margin()
        .resolve_or_zero(Some(0.0), resolve_calc_value);
    let border = taffy_style
        .border()
        .resolve_or_zero(Some(0.0), resolve_calc_value);
    let padding = taffy_style
        .padding()
        .resolve_or_zero(Some(0.0), resolve_calc_value);

    if is_start {
        margin.left + border.left + padding.left
    } else {
        margin.right + border.right + padding.right
    }
}

fn layout_input(
    run_mode: RunMode,
    known: Size<Option<f32>>,
    available: Size<AvailableSpace>,
    parent: Size<Option<f32>>,
) -> LayoutInput {
    LayoutInput {
        run_mode,
        sizing_mode: SizingMode::InherentSize,
        axis: RequestedAxis::Both,
        known_dimensions: known,
        known_dimensions_are_definite: Size {
            width: known.width.is_some(),
            height: known.height.is_some(),
        },
        parent_size: parent,
        available_space: available,
        vertical_margins_are_collapsible: Line::FALSE,
    }
}

fn content_text(style: &ComputedStyle) -> Option<String> {
    match &style.counters.content {
        Content::Items(items) => match &**items {
            [ContentItem::String(text)] => Some(text.clone()),
            _ => None,
        },
        _ => None,
    }
}

impl<'a> BoxTree<'a> {
    fn style(&self, id: usize) -> Option<Arc<ComputedStyle>> {
        self.document.computed_style(id)
    }

    fn orthogonal_style(&self, id: usize, style: Arc<ComputedStyle>) -> Arc<ComputedStyle> {
        let is_horizontal =
            |style: &ComputedStyle| style.inherited_box.writing_mode == WritingMode::HorizontalTb;
        let starts_vertical_flow = !is_horizontal(&style)
            && style.geometry.width == CssSize::Auto
            && style.layout.display != Display::TableCell
            && self.document.dom.nodes[id]
                .parent
                .and_then(|parent| self.style(parent))
                .is_none_or(|parent| is_horizontal(&parent));
        if !starts_vertical_flow {
            return style;
        }

        let mut style = (*style).clone();
        style.geometry.width = CssSize::MaxContent;
        Arc::new(style)
    }

    fn lang(&self, id: usize) -> Option<&'a str> {
        self.langs[id]
    }

    fn pseudo_style(&self, id: usize, pseudo: PseudoElement) -> Option<Arc<ComputedStyle>> {
        self.document.pseudo_style(id, pseudo)
    }

    fn add_first_letter(&mut self, block: usize) {
        if !self.has_first_letter(block, &self.style(block).unwrap()) {
            return;
        }

        let Some((container, text)) = self.first_letter_text(block) else {
            return;
        };
        let Some(style) = self.first_letter_style(container, text) else {
            return;
        };
        let node = &self.document.dom.nodes[text];
        let Kind::Text(content) = &node.kind else {
            return;
        };

        let length = first_letter_length(content, self.lang(node.parent.unwrap()));
        self.first_letters.insert(text, (length, style));
    }

    fn has_first_letter(&self, id: usize, style: &ComputedStyle) -> bool {
        let is_block_flow = match display_inside(style) {
            DisplayInside::Flow => display_outside(style) != DisplayOutside::Inline,
            DisplayInside::FlowRoot | DisplayInside::TableCell => true,
            _ => false,
        };

        is_block_flow
            && !matches!(self.document.dom.tag(id), "img" | "canvas")
            && self.pseudo_style(id, PseudoElement::FirstLetter).is_some()
    }

    fn first_letter_text(&self, block: usize) -> Option<(usize, usize)> {
        let mut container = block;
        let mut children = self.first_letter_children(block)?;

        while let Some(child) = children.next() {
            let Some(style) = self.style(child) else {
                if matches!(self.document.dom.nodes[child].kind, Kind::Text(_))
                    && !self.is_blank(child)
                {
                    return Some((container, child));
                }

                continue;
            };

            if style.layout.display.is_none()
                || style.layout.float != Float::None
                || is_absolutely_positioned(&style)
            {
                continue;
            }

            if self.is_atomic(child, &style)
                || matches!(self.document.dom.tag(child), "img" | "canvas")
                || matches!(
                    display_inside(&style),
                    DisplayInside::Flex | DisplayInside::Grid
                )
            {
                return None;
            }

            if self.has_first_letter(child, &style) {
                container = child;
            }

            children = self.first_letter_children(child)?;
        }

        None
    }

    fn first_letter_children(&self, id: usize) -> Option<impl Iterator<Item = usize> + '_> {
        self.generated_content(id, PseudoElement::Before)
            .is_none()
            .then(|| self.document.dom.nodes[id].children())
    }

    fn first_letter_style(&self, container: usize, text: usize) -> Option<Arc<ComputedStyle>> {
        let pseudo = self.pseudo_style(container, PseudoElement::FirstLetter)?;

        if pseudo.layout.float != Float::None {
            return None;
        }

        let parent = self.document.dom.nodes[text].parent.unwrap();
        let mut style = (*self
            .document
            .first_letter_style(self.popup, container, parent)?)
        .clone();

        style.geometry.position = Position::Static;
        Some(Arc::new(style))
    }

    fn is_atomic(&self, id: usize, style: &ComputedStyle) -> bool {
        display_outside(style) == DisplayOutside::Inline
            && (display_inside(style) != DisplayInside::Flow
                || matches!(self.document.dom.tag(id), "img" | "canvas"))
    }

    fn has_block(&self, id: usize) -> bool {
        self.document.dom.nodes[id]
            .children()
            .any(|child| match self.style(child) {
                Some(style)
                    if !style.layout.display.is_none() && !is_absolutely_positioned(&style) =>
                {
                    display_outside(&style) != DisplayOutside::Inline
                        || (!self.is_atomic(child, &style) && self.has_block(child))
                }
                _ => false,
            })
    }

    fn push(&mut self, content: ItemContent, style: Arc<ComputedStyle>) -> usize {
        let style = truncate_lengths(style);
        let position = style.geometry.position;
        self.has_z_index |= style.geometry.z_index.is_some() && position != Position::Static;
        self.items.push(BoxItem {
            content,
            style,
            children: Vec::new(),
            hoisted: Vec::new(),
            cache: Cache::new(),
            unrounded_layout: Layout::with_order(0),
            fragments: Vec::new(),
            text_lines: Vec::new(),
            run_layout: None,
            inside_marker: None,
            outside_marker: None,
            bullet: None,
            is_skipped: false,
            inline_pieces: Vec::new(),
            static_position: None,
            baseline: None,
            parsed_run: None,
            cached_parent_width: None,
        });

        self.items.len() - 1
    }

    fn add_element(&mut self, id: usize) -> usize {
        let style = self.orthogonal_style(id, self.style(id).unwrap());
        let item = self.push(ItemContent::Element(id), style);
        self.add_first_letter(id);

        if !matches!(self.document.dom.tag(id), "img" | "canvas") {
            let children = self.children(id);

            if let (Some(&first), Some(marker)) = (children.first(), self.inside_marker(id))
                && matches!(self.items[first].content, ItemContent::Run(..))
            {
                self.items[first].inside_marker = Some((id, marker));
            }

            self.items[item].children = children;
        }

        if let (Some(marker), Some((run, indent))) = (self.outside_marker(id), self.first_run(item))
        {
            self.items[run]
                .outside_marker
                .get_or_insert((id, marker, indent));
        }

        if self.document.dom.tag(id) == "details" && !self.document.dom.has_attribute(id, "open") {
            let children = std::mem::take(&mut self.items[item].children);
            let summary = children.iter().position(|&child| matches!(self.items[child].content, ItemContent::Element(e) if self.document.dom.tag(e) == "summary"));
            let mut style = (*self.anonymous_style(id)).clone();
            style.geometry.height = CssSize::Length(LengthPercentage::ZERO);
            (style.layout.overflow_x, style.layout.overflow_y) =
                (Overflow::Hidden, Overflow::Hidden);

            let hidden = self.push(ItemContent::Anonymous, Arc::new(style));
            self.items[hidden].is_skipped = true;
            self.items[hidden].children = children
                .iter()
                .enumerate()
                .filter(|&(k, _)| Some(k) != summary)
                .map(|(_, &child)| child)
                .collect();
            self.items[item].children = summary
                .map(|k| children[k])
                .into_iter()
                .chain([hidden])
                .collect();
        }

        self.wrap_table_children(item);

        let style = &self.items[item].style;
        if display_inside(style) == DisplayInside::Table
            && style.inherited_box.border_collapse == BorderCollapse::Collapse
        {
            self.collapse_borders(item);
        }

        item
    }

    fn anonymous_style(&mut self, parent: usize) -> Arc<ComputedStyle> {
        let parent = self.style(parent).unwrap();

        if let Some((_, style)) = self
            .anonymous_styles
            .get(&(&*parent as *const ComputedStyle))
        {
            return style.clone();
        }

        let style = Arc::new(ComputedStyle::anonymous(&parent));

        self.anonymous_styles
            .insert(&*parent, (parent.clone(), style.clone()));

        style
    }

    fn inside_marker(&self, id: usize) -> Option<ListMarker> {
        let style = self.style(id)?;

        if !is_list_item(&style)
            || style.inherited_box.list_style_position != ListStylePosition::Inside
        {
            return None;
        }

        Some(match &style.inherited_box.list_style_type {
            ListStyleType::Name(name) => match name.as_str() {
                "disclosure-open" => ListMarker::Text("\u{25bc} ".into(), 0.0, true),
                "disclosure-closed" => ListMarker::Text("\u{25b6} ".into(), 0.0, true),
                "disc" | "circle" | "square" => ListMarker::Bullet(name.clone()),
                "decimal" => ListMarker::Text(format!("{}. ", self.ordinal(id)?), 0.0, false),
                _ => return None,
            },
            _ => return None,
        })
    }

    fn ordinal(&self, id: usize) -> Option<usize> {
        let dom = &self.document.dom;
        let parent = dom.nodes[id].parent?;

        Some(
            dom.nodes[parent]
                .children()
                .take_while(|&child| child != id)
                .filter(|&child| self.style(child).is_some_and(|s| is_list_item(&s)))
                .count()
                + 1,
        )
    }

    fn ascent(&mut self, block: usize) -> f32 {
        let computed = self.style(block).unwrap();
        let lang = self.lang(block);
        let is_japanese = lang.is_none_or(|lang| lang == "ja" || lang.starts_with("ja-"));
        let families = if is_japanese {
            computed.font.font_family.clone()
        } else {
            generic_families(&computed.font.font_family, lang)
        };
        let family = crate::style::family_names(&families);
        let weight = computed.font.font_weight.round() as u16;
        let italic = computed.font.font_style != crate::css::types::FontStyle::Normal;
        let stack = self.shaper.fonts.stack_id_arc(&family, weight, italic);

        self.shaper.fonts.faces[self.shaper.fonts.primary_face(stack) as usize]
            .ascent_px(computed.font.font_size)
            .round()
    }

    fn first_run(&self, item: usize) -> Option<(usize, f32)> {
        let style = &self.items[item].style;
        let left_border = if matches!(
            style.border.border_left_style,
            BorderStyle::None | BorderStyle::Hidden
        ) {
            0.0
        } else {
            style.border.border_left_width
        };

        let start = left_border + style.padding.padding_left.resolve(0.0);
        let in_flow = self.items[item].children.iter().copied().filter(|&child| {
            let child_style = &self.items[child].style;
            !is_absolutely_positioned(child_style) && child_style.layout.float == Float::None
        });

        for child in in_flow {
            let child_style = &self.items[child].style;
            match self.items[child].content {
                ItemContent::Run(..) => return Some((child, start)),
                ItemContent::Element(_)
                    if display_outside(child_style) == DisplayOutside::Block
                        && matches!(
                            display_inside(child_style),
                            DisplayInside::Flow | DisplayInside::Flex
                        ) =>
                {
                    let margin = match &child_style.margin.margin_left {
                        Auto::Length(length) => length.resolve(0.0),
                        Auto::Auto => 0.0,
                    };
                    if let Some((run, indent)) = self.first_run(child) {
                        return Some((run, indent + start + margin));
                    }
                }
                _ => return None,
            }
        }
        None
    }

    fn children(&mut self, parent: usize) -> Vec<usize> {
        let (mut out, mut run, mut positioned) = (Vec::new(), Vec::new(), Vec::new());
        let outer_inlines = std::mem::take(&mut self.open_inlines);

        self.collect_children(parent, parent, &mut out, &mut run, &mut positioned);
        self.end_run(parent, &mut out, &mut run, &mut positioned);
        self.open_inlines = outer_inlines;

        out
    }

    fn generated_content(
        &self,
        id: usize,
        pseudo: PseudoElement,
    ) -> Option<(Arc<ComputedStyle>, String)> {
        self.pseudo_content(id, pseudo)
            .filter(|(style, _)| !is_absolutely_positioned(style))
    }

    fn pseudo_content(
        &self,
        id: usize,
        pseudo: PseudoElement,
    ) -> Option<(Arc<ComputedStyle>, String)> {
        let style = self.pseudo_style(id, pseudo)?;

        if style.layout.display.is_none() {
            return None;
        }

        let text = content_text(&style)?;
        Some((style, text))
    }

    fn add_pseudo_box(
        &mut self,
        block: usize,
        node: usize,
        pseudo: PseudoElement,
        out: &mut Vec<usize>,
        run: &mut Vec<RunPiece>,
        positioned: &mut Vec<usize>,
    ) {
        let Some((style, text)) = self.pseudo_content(node, pseudo) else {
            return;
        };

        if is_absolutely_positioned(&style) {
            let item = self.add_anonymous_box(node, pseudo == PseudoElement::Before, style, &text);
            positioned.push(item);
            return;
        }

        let piece = if pseudo == PseudoElement::Before {
            RunPiece::Before(node)
        } else {
            RunPiece::After(node)
        };

        if display_outside(&style) == DisplayOutside::Inline {
            run.push(piece);
            return;
        }

        self.end_run(block, out, run, positioned);

        let item = self.add_anonymous_box(node, pseudo == PseudoElement::Before, style, &text);
        out.push(item);
    }

    fn add_anonymous_box(
        &mut self,
        node: usize,
        is_before: bool,
        style: Arc<ComputedStyle>,
        text: &str,
    ) -> usize {
        let item = self.push(ItemContent::Anonymous, style.clone());
        let pseudo = match is_before {
            true => PseudoElement::Before,
            false => PseudoElement::After,
        };
        self.generated_boxes.insert(item, (node, pseudo));

        if !text.is_empty() {
            let inner = Arc::new(ComputedStyle::anonymous(&style));

            let text = self.push(
                ItemContent::Run(node, vec![RunPiece::PseudoText(node, is_before)]),
                inner,
            );
            self.items[item].children = vec![text];
        }

        item
    }

    fn add_generated_atom(&mut self, node: usize, pseudo: PseudoElement, atoms: &mut Vec<usize>) {
        let is_before = pseudo == PseudoElement::Before;
        let Some((style, text)) = self.generated_content(node, pseudo) else {
            return;
        };

        if display_outside(&style) != DisplayOutside::Inline
            || display_inside(&style) == DisplayInside::Flow
        {
            return;
        }

        let item = self.add_anonymous_box(node, is_before, style, &text);
        self.generated_atoms.insert((node, is_before), item);
        atoms.push(item);
    }

    fn collect_children(
        &mut self,
        block: usize,
        node: usize,
        out: &mut Vec<usize>,
        run: &mut Vec<RunPiece>,
        positioned: &mut Vec<usize>,
    ) {
        self.add_pseudo_box(block, node, PseudoElement::Before, out, run, positioned);

        let mut next = self.document.dom.nodes[node].first_child;
        while let Some(child) = next.filter(|&child| Some(child) != self.document.layout_end) {
            next = self.document.dom.nodes[child].next_sibling;
            let Some(style) = self.style(child) else {
                if matches!(self.document.dom.nodes[child].kind, Kind::Text(_)) {
                    run.push(RunPiece::Node(child));
                }

                continue;
            };

            if style.layout.display.is_none() {
                continue;
            }

            if style.layout.display == Display::Contents {
                self.collect_children(block, child, out, run, positioned);
            } else if is_absolutely_positioned(&style) {
                let item = self.add_element(child);
                positioned.push(item);
                if self.has_inline_static_position(child) {
                    self.static_items.insert(child, item);
                    run.push(RunPiece::Positioned(child));
                }
            } else if display_outside(&style) != DisplayOutside::Inline {
                self.end_run(block, out, run, positioned);
                let item = self.add_element(child);
                out.push(item);
            } else if !self.is_atomic(child, &style) && self.has_block(child) {
                run.push(RunPiece::Open(child, true));
                self.open_inlines.push(child);
                self.collect_children(block, child, out, run, positioned);
                self.open_inlines.pop();
                run.push(RunPiece::Close(child, true));
            } else {
                run.push(RunPiece::Node(child));
            }
        }

        self.add_pseudo_box(block, node, PseudoElement::After, out, run, positioned);
    }

    fn end_run(
        &mut self,
        block: usize,
        out: &mut Vec<usize>,
        run: &mut Vec<RunPiece>,
        positioned: &mut Vec<usize>,
    ) {
        let keeps_elements = matches!(
            display_inside(&self.style(block).unwrap()),
            DisplayInside::Table
                | DisplayInside::TableRowGroup
                | DisplayInside::TableHeaderGroup
                | DisplayInside::TableFooterGroup
                | DisplayInside::TableRow
                | DisplayInside::TableColumn
                | DisplayInside::TableColumnGroup
                | DisplayInside::Flex
                | DisplayInside::Grid
        );
        let blank = run.iter().all(|piece| match *piece {
            RunPiece::Open(id, first) => {
                !keeps_elements && (!first || inline_edge(&self.style(id).unwrap(), true) == 0.0)
            }
            RunPiece::Close(id, last) => {
                !keeps_elements && (!last || inline_edge(&self.style(id).unwrap(), false) == 0.0)
            }
            RunPiece::Node(id) => {
                self.is_blank(id) && !(keeps_elements && self.style(id).is_some())
            }
            RunPiece::Positioned(_) => true,
            _ => false,
        });

        if !blank {
            let style = self.anonymous_style(block);
            let mut pieces = std::mem::take(run);
            pieces.extend(
                self.open_inlines
                    .iter()
                    .rev()
                    .map(|&id| RunPiece::Close(id, false)),
            );

            let mut atoms = Vec::new();
            for piece in &pieces {
                match *piece {
                    RunPiece::Node(id) => self.collect_atoms(id, true, &mut atoms, positioned),
                    RunPiece::Before(id) => {
                        self.add_generated_atom(id, PseudoElement::Before, &mut atoms)
                    }
                    RunPiece::After(id) => {
                        self.add_generated_atom(id, PseudoElement::After, &mut atoms)
                    }
                    _ => {}
                }
            }

            let item = self.push(ItemContent::Run(block, pieces), style);
            self.items[item].children = atoms;
            out.push(item);
        }

        run.clear();
        run.extend(
            self.open_inlines
                .iter()
                .map(|&id| RunPiece::Open(id, false)),
        );
        out.append(positioned);
    }

    fn has_inline_static_position(&self, id: usize) -> bool {
        self.document.original_display(id).is_inline_level()
    }

    fn is_blank(&self, id: usize) -> bool {
        let node = &self.document.dom.nodes[id];

        if let Kind::Text(text) = &node.kind {
            return match self
                .style(node.parent.unwrap())
                .map(|s| s.inherited_text.white_space_collapse)
            {
                Some(WhiteSpaceCollapse::Collapse) | None => {
                    text.bytes().all(|b| b.is_ascii_whitespace())
                }
                Some(WhiteSpaceCollapse::PreserveBreaks) => {
                    text.bytes().all(|b| b.is_ascii_whitespace() && b != b'\n')
                }
                _ => text.is_empty(),
            };
        }

        let Some(style) = self.style(id) else {
            return true;
        };

        if style.layout.display.is_none() || is_absolutely_positioned(&style) {
            return true;
        }

        !self.is_atomic(id, &style)
            && self.document.dom.tag(id) != "br"
            && inline_edge(&style, true) == 0.0
            && inline_edge(&style, false) == 0.0
            && self
                .generated_content(id, PseudoElement::Before)
                .is_none_or(|(_, text)| text.is_empty())
            && self
                .generated_content(id, PseudoElement::After)
                .is_none_or(|(_, text)| text.is_empty())
            && node.children().all(|child| self.is_blank(child))
    }

    fn collect_atoms(
        &mut self,
        node: usize,
        includes_self: bool,
        atoms: &mut Vec<usize>,
        positioned: &mut Vec<usize>,
    ) {
        let nodes = if includes_self {
            vec![node]
        } else {
            self.document.dom.nodes[node].children().collect()
        };

        for child in nodes {
            let Some(style) = self.style(child) else {
                continue;
            };

            if style.layout.display.is_none() {
                continue;
            }

            if is_absolutely_positioned(&style) {
                let item = self.add_element(child);
                positioned.push(item);
                if self.has_inline_static_position(child) {
                    self.static_items.insert(child, item);
                }
            } else if self.is_atomic(child, &style) {
                let item = self.add_element(child);
                self.atoms[child] = Some(item);
                atoms.push(item);
            } else {
                self.add_positioned_pseudo(child, PseudoElement::Before, positioned);
                self.add_generated_atom(child, PseudoElement::Before, atoms);
                self.collect_atoms(child, false, atoms, positioned);
                self.add_generated_atom(child, PseudoElement::After, atoms);
                self.add_positioned_pseudo(child, PseudoElement::After, positioned);
            }
        }
    }

    fn lay_out_in_inline_containing_blocks(
        &mut self,
        item: usize,
        output: &mut LayoutOutput,
    ) -> Vec<NodeId> {
        let mut hoisted = Vec::new();
        if output.oof_candidates.is_empty() {
            return hoisted;
        }

        let mut rest = OofCandidates::new();
        let mut groups: Vec<(usize, Vec<taffy::OofCandidate>)> = Vec::new();
        for &candidate in output.oof_candidates.iter() {
            match self.inline_containing_block(item, usize::from(candidate.node)) {
                Some(inline) => match groups.iter_mut().find(|(other, _)| *other == inline) {
                    Some((_, group)) => group.push(candidate),
                    None => groups.push((inline, vec![candidate])),
                },
                None => rest.push(candidate),
            }
        }

        for (inline, group) in groups {
            let style = self.style(inline).unwrap();
            let Some(area) = self.inline_padding_box(item, inline, &style) else {
                group.into_iter().for_each(|candidate| rest.push(candidate));
                continue;
            };

            let claims = TaffyStyle { style: &style }.is_containing_block();
            let mut result = compute_oof_layout_for_area(
                self,
                NodeId::from(item),
                &group,
                area,
                TaffyStyle { style: &style }.direction(),
                claims,
            );
            hoisted.extend(result.hoisted);
            rest.append(&mut result.unclaimed);
        }

        output.oof_candidates = rest;
        hoisted
    }

    fn inline_containing_block(&self, item: usize, candidate: usize) -> Option<usize> {
        let block = match self.items[item].content {
            ItemContent::Element(id) => Some(id),
            _ => None,
        };
        let mut node = match self.items[candidate].content {
            ItemContent::Element(id) => self.document.dom.nodes[id].parent,
            ItemContent::Anonymous => self
                .generated_boxes
                .get(&candidate)
                .map(|&(owner, _)| owner),
            ItemContent::Run(..) => None,
        };

        while let Some(id) = node.filter(|&id| Some(id) != block) {
            let style = self.style(id)?;
            let claims = TaffyStyle { style: &style }.is_containing_block();
            if claims.absolute {
                return (display_outside(&style) == DisplayOutside::Inline
                    && display_inside(&style) == DisplayInside::Flow)
                    .then_some(id);
            }
            node = self.document.dom.nodes[id].parent;
        }
        None
    }

    fn inline_padding_box(
        &self,
        item: usize,
        inline: usize,
        style: &ComputedStyle,
    ) -> Option<OofPositioningArea> {
        let bounds = self.items[item]
            .children
            .iter()
            .filter(|&&child| matches!(self.items[child].content, ItemContent::Run(..)))
            .flat_map(|&run| {
                let location = self.items[run].unrounded_layout.location;
                self.items[run]
                    .fragments
                    .iter()
                    .filter(|(node, _)| *node == inline)
                    .map(move |(_, rect)| rect.moved_by(location.x, location.y))
            })
            .reduce(Rect::union)?;
        let border = TaffyStyle { style }
            .border()
            .resolve_or_zero(Some(0.0), resolve_calc_value);

        let height = (bounds.y + bounds.height).ceil() - bounds.y.floor();
        let top = (bounds.y * 64.0).floor() / 64.0;

        Some(OofPositioningArea {
            size: Size {
                width: bounds.width - border.left - border.right,
                height: height - border.top - border.bottom,
            },
            offset: Point {
                x: bounds.x + border.left,
                y: top + border.top,
            },
        })
    }

    fn add_positioned_pseudo(
        &mut self,
        node: usize,
        pseudo: PseudoElement,
        positioned: &mut Vec<usize>,
    ) {
        if let Some((style, text)) = self
            .pseudo_content(node, pseudo)
            .filter(|(style, _)| is_absolutely_positioned(style))
        {
            let item = self.add_anonymous_box(node, pseudo == PseudoElement::Before, style, &text);
            positioned.push(item);
        }
    }

    fn first_baseline(&self, item: usize) -> Option<f32> {
        if let Some(layout) = &self.items[item].run_layout {
            return layout.flow.lines.first().map(|line| line.y);
        }

        let in_flow = |child: usize| {
            !is_absolutely_positioned(&self.items[child].style)
                && self.items[child].style.layout.float == Float::None
        };

        self.items[item]
            .children
            .iter()
            .filter(|&&child| in_flow(child))
            .find_map(|&child| {
                self.first_baseline(child)
                    .map(|baseline| self.items[child].unrounded_layout.location.y + baseline)
            })
    }

    fn last_baseline(&self, item: usize) -> Option<f32> {
        if let Some(layout) = &self.items[item].run_layout {
            return layout
                .flow
                .lines
                .last()
                .filter(|_| self.items[item].unrounded_layout.size.height > 0.0)
                .map(|line| line.y);
        }

        if !matches!(
            display_inside(&self.items[item].style),
            DisplayInside::Flow | DisplayInside::FlowRoot
        ) {
            return self.items[item].baseline;
        }

        let in_flow = |child: usize| {
            !is_absolutely_positioned(&self.items[child].style)
                && self.items[child].style.layout.float == Float::None
        };

        self.items[item]
            .children
            .iter()
            .rev()
            .filter(|&&child| in_flow(child))
            .find_map(|&child| {
                self.last_baseline(child)
                    .map(|baseline| self.items[child].unrounded_layout.location.y + baseline)
            })
    }

    fn compute_atom_layout(&mut self, atom: usize, inputs: LayoutInput) -> LayoutOutput {
        if self.items[atom].cached_parent_width != inputs.parent_size.width {
            self.clear_caches(atom);
            self.items[atom].cached_parent_width = inputs.parent_size.width;
        }

        self.compute_child_layout(NodeId::from(atom), inputs)
    }

    fn clear_caches(&mut self, item: usize) {
        self.items[item].cache.clear();

        for index in 0..self.items[item].children.len() {
            self.clear_caches(self.items[item].children[index]);
        }
        for index in 0..self.items[item].hoisted.len() {
            self.clear_caches(self.items[item].hoisted[index]);
        }
    }

    fn margins(&self, item: usize, basis: f32) -> [f32; 4] {
        let style = TaffyStyle {
            style: &self.items[item].style,
        };
        let m = style
            .margin()
            .resolve_or_zero(Some(basis), resolve_calc_value);
        [m.top, m.right, m.bottom, m.left]
    }

    fn compute_masonry_layout(&mut self, item: usize, inputs: LayoutInput) -> LayoutOutput {
        let style = self.items[item].style.clone();
        let taffy_style = TaffyStyle { style: &style };
        let parent = inputs.parent_size.width;
        let padding_border = taffy_style
            .padding()
            .resolve_or_zero(parent, resolve_calc_value)
            + taffy_style
                .border()
                .resolve_or_zero(parent, resolve_calc_value);
        let width = inputs
            .known_dimensions
            .width
            .or(inputs.available_space.width.into_option())
            .unwrap_or(0.0);
        let content_width = width - padding_border.left - padding_border.right;
        let gap = taffy::GridContainerStyle::gap(&taffy_style).resolve_or_zero(
            Size {
                width: Some(content_width),
                height: None,
            },
            resolve_calc_value,
        );
        let lane_count = match &style.geometry.grid_template_columns {
            GridTemplate::Tracks(list) => list.tracks.len(),
            _ => 0,
        }
        .max(1);
        let lane_width = (content_width - gap.width * (lane_count - 1) as f32) / lane_count as f32;
        let tolerance = style.font.font_size;
        let mut running = vec![0.0f32; lane_count];
        let (mut cursor, mut bottom) = (0, 0.0f32);

        for order in 0..self.items[item].children.len() {
            let child = self.items[item].children[order];
            if is_absolutely_positioned(&self.items[child].style) {
                continue;
            }

            let shortest = running.iter().copied().fold(f32::INFINITY, f32::min);
            let k = (0..lane_count)
                .map(|i| (cursor + i) % lane_count)
                .find(|&k| running[k] <= shortest + tolerance)
                .unwrap();

            cursor = (k + 1) % lane_count;

            let margin = TaffyStyle {
                style: &self.items[child].style,
            }
            .margin()
            .resolve_or_zero(Some(lane_width), resolve_calc_value);
            let child_width = lane_width - margin.left - margin.right;
            let available = Size {
                width: AvailableSpace::Definite(child_width),
                height: AvailableSpace::MaxContent,
            };
            let child_inputs = layout_input(
                inputs.run_mode,
                Size {
                    width: Some(child_width),
                    height: None,
                },
                available,
                Size {
                    width: Some(lane_width),
                    height: None,
                },
            );
            let output = self.compute_child_layout(NodeId::from(child), child_inputs);

            if inputs.run_mode == RunMode::PerformLayout {
                let mut layout = Layout::with_order(order as u32);
                layout.location = Point {
                    x: padding_border.left + k as f32 * (lane_width + gap.width) + margin.left,
                    y: padding_border.top + running[k] + margin.top,
                };
                layout.size = output.size;
                self.items[child].unrounded_layout = layout;
            }

            let outer_height = margin.top + output.size.height + margin.bottom;
            bottom = bottom.max(running[k] + outer_height);
            running[k] += outer_height.max(0.0) + gap.height;
        }

        let height = inputs
            .known_dimensions
            .height
            .unwrap_or(bottom + padding_border.top + padding_border.bottom);

        LayoutOutput::from_outer_size(Size { width, height })
    }

    fn compute_item_layout(
        &mut self,
        node: NodeId,
        inputs: LayoutInput,
        block_context: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            return compute_hidden_layout(self, node);
        }

        compute_cached_layout(self, node, inputs, |box_tree, node, inputs| {
            let item = usize::from(node);
            let style = box_tree.items[item].style.clone();
            let mut output = match (&box_tree.items[item].content, display_inside(&style)) {
                _ if box_tree.items[item].is_skipped
                    && inputs.run_mode == RunMode::ComputeSize
                    && inputs.known_dimensions.width.is_none() =>
                {
                    LayoutOutput::from_outer_size(Size::ZERO)
                }
                (ItemContent::Run(..), _) => {
                    box_tree.compute_run_layout(item, inputs, block_context.as_deref())
                }
                (_, DisplayInside::Table) => box_tree.compute_table_layout(item, inputs),
                _ if box_tree.items[item].children.is_empty()
                    || (box_tree.items[item].is_skipped
                        && !box_tree.popup.lays_out_skipped_content) =>
                {
                    let taffy_style = TaffyStyle { style: &style };
                    compute_leaf_layout(inputs, &taffy_style, resolve_calc_value, |_, _| Size::ZERO)
                }
                (_, DisplayInside::Flex) => compute_flexbox_layout(box_tree, node, inputs),
                (_, DisplayInside::Grid)
                    if style.geometry.grid_template_rows == GridTemplate::Masonry =>
                {
                    box_tree.compute_masonry_layout(item, inputs)
                }
                (_, DisplayInside::Grid) => compute_grid_layout(box_tree, node, inputs),
                (_, DisplayInside::Flow) => {
                    compute_block_layout(box_tree, node, inputs, block_context)
                }
                _ => compute_block_layout(box_tree, node, inputs, None),
            };

            if inputs.run_mode == RunMode::PerformLayout {
                box_tree.place_inline_static_positions(&mut output);
                let hoisted = box_tree.lay_out_in_inline_containing_blocks(item, &mut output);
                compute_oof_layout(box_tree, node, &mut output);
                box_tree.add_hoisted_children(node, &hoisted);
                box_tree.items[item].baseline = output.baselines.first;
            }

            output
        })
    }

    fn place_inline_static_positions(&self, output: &mut LayoutOutput) {
        for candidate in output.oof_candidates.as_mut_slice() {
            let Some((run, position)) = self.items[usize::from(candidate.node)].static_position
            else {
                continue;
            };

            let run = self.items[run].unrounded_layout.location;
            candidate.static_position = Point {
                x: AxisStaticPosition::from_edge(run.x + position.x, AxisStaticEdge::Start),
                y: AxisStaticPosition::from_edge(run.y + position.y, AxisStaticEdge::Start),
            };
        }
    }

    fn is_clipped(&self, item: usize) -> bool {
        let ItemContent::Element(id) = self.items[item].content else {
            return false;
        };

        let dom = &self.document.dom;
        let is_viewport = match dom.tag(id) {
            "html" => true,
            "body" => dom.nodes[id].parent.is_some_and(|p| {
                dom.tag(p) == "html" && self.document.computed_style(p).is_some_and(|s| !clips(&s))
            }),
            _ => false,
        };

        clips(&self.items[item].style) && !is_viewport
    }

    fn all_children(&self, item: usize) -> Vec<usize> {
        self.items[item]
            .children
            .iter()
            .filter(|&&child| !is_absolutely_positioned(&self.items[child].style))
            .chain(&self.items[item].hoisted)
            .copied()
            .collect()
    }

    fn is_painted_apart(&self, item: usize) -> bool {
        let style = &self.items[item].style;
        let is_element = matches!(self.items[item].content, ItemContent::Element(_));
        style.layout.float != Float::None
            || is_absolutely_positioned(style)
            || (is_element && style.geometry.position != Position::Static)
            || (is_element && has_effects(style))
            || self.is_clipped(item)
    }

    fn paint(
        &self,
        item: usize,
        placements: &[Option<(Rect, bool)>],
        runs: &mut Vec<usize>,
        out: &mut Vec<Paint>,
    ) {
        let Some((rect, true)) = placements[item] else {
            return;
        };

        let style = &self.items[item].style;
        let element = match self.items[item].content {
            ItemContent::Element(id) => Some(id),
            _ => None,
        };
        let (has_layer, has_clip) = (
            element.is_some() && has_effects(style),
            self.is_clipped(item),
        );

        if let Some(&(node, pseudo)) = self.generated_boxes.get(&item) {
            out.push(Paint::GeneratedBox(node, pseudo, rect));
        }

        if let Some(id) = element {
            if has_layer {
                out.push(Paint::PushLayer(id, rect));
            }

            out.push(Paint::Box(id, rect, [true; 2], 1.0));

            if has_clip {
                out.push(Paint::PushClip(id, rect));
            }
        }

        let stacked = self.stacked(item, placements);
        let below = stacked.partition_point(|&child| self.z_index(child) < Some(0));
        for &child in &stacked[..below] {
            self.paint(child, placements, runs, out);
        }
        self.paint_blocks(item, placements, out);

        for pass in [Pass::Floats, Pass::Inline, Pass::Layers] {
            self.paint_pass(item, pass, placements, runs, out);
        }

        for &child in &stacked[below..] {
            self.paint(child, placements, runs, out);
        }

        out.extend((0..has_layer as usize + has_clip as usize).map(|_| Paint::Pop));
    }

    fn paint_blocks(&self, item: usize, placements: &[Option<(Rect, bool)>], out: &mut Vec<Paint>) {
        for child in self.all_children(item) {
            let Some((rect, true)) = placements[child] else {
                continue;
            };

            if self.is_painted_apart(child) {
                continue;
            }

            match self.items[child].content {
                ItemContent::Element(id) => out.push(Paint::Box(id, rect, [true; 2], 1.0)),
                ItemContent::Run(..) => continue,
                ItemContent::Anonymous => {
                    if let Some(&(node, pseudo)) = self.generated_boxes.get(&child) {
                        out.push(Paint::GeneratedBox(node, pseudo, rect));
                    }
                }
            }

            self.paint_blocks(child, placements, out);
        }
    }

    fn paint_pass(
        &self,
        item: usize,
        pass: Pass,
        placements: &[Option<(Rect, bool)>],
        runs: &mut Vec<usize>,
        out: &mut Vec<Paint>,
    ) {
        for child in self.all_children(item) {
            let Some((rect, true)) = placements[child] else {
                continue;
            };

            if let ItemContent::Run(..) = self.items[child].content {
                if pass == Pass::Inline {
                    for &(id, piece, ends) in &self.items[child].inline_pieces {
                        out.push(Paint::Box(
                            id,
                            piece.moved_by(rect.x, rect.y),
                            ends,
                            self.inline_opacity(id),
                        ));
                    }

                    if self.items[child].run_layout.is_some() {
                        out.push(Paint::Run(runs.len()));
                        runs.push(child);
                    }

                    if self.items[child].bullet.is_some() {
                        out.push(Paint::Bullet(child));
                    }

                    for atom in self.all_children(child) {
                        let filtered = self.filtered_ancestors(atom);

                        for &id in &filtered {
                            out.push(Paint::PushLayer(id, rect));
                        }

                        self.paint(atom, placements, runs, out);
                        out.extend(filtered.iter().map(|_| Paint::Pop));
                    }
                }

                continue;
            }

            let is_float = self.items[child].style.layout.float != Float::None;

            match (self.is_painted_apart(child), pass) {
                (true, Pass::Floats) if is_float && !self.is_stacked(child) => {
                    self.paint(child, placements, runs, out)
                }
                (true, Pass::Layers) if !is_float && !self.is_stacked(child) => {
                    self.paint(child, placements, runs, out)
                }
                (true, _) => {}
                (false, _) => self.paint_pass(child, pass, placements, runs, out),
            }
        }
    }

    fn z_index(&self, item: usize) -> Option<i32> {
        let geometry = &self.items[item].style.geometry;
        geometry
            .z_index
            .filter(|_| geometry.position != Position::Static)
    }

    fn is_stacked(&self, item: usize) -> bool {
        self.z_index(item).is_some_and(|z| z != 0)
    }

    fn stacked(&self, item: usize, placements: &[Option<(Rect, bool)>]) -> Vec<usize> {
        let mut found = Vec::new();
        if self.has_z_index {
            self.collect_stacked(item, placements, &mut found);
            found.sort_by_key(|&child| self.z_index(child));
        }
        found
    }

    fn collect_stacked(
        &self,
        item: usize,
        placements: &[Option<(Rect, bool)>],
        found: &mut Vec<usize>,
    ) {
        for child in self.all_children(item) {
            if !matches!(placements[child], Some((_, true)))
                || matches!(self.items[child].content, ItemContent::Run(..))
            {
                continue;
            }

            if !self.is_painted_apart(child) {
                self.collect_stacked(child, placements, found);
            } else if self.is_stacked(child) {
                found.push(child);
            }
        }
    }

    fn filtered_ancestors(&self, item: usize) -> Vec<usize> {
        let ItemContent::Element(id) = self.items[item].content else {
            return Vec::new();
        };

        let mut out = Vec::new();
        let mut node = self.document.dom.nodes[id].parent;
        while let Some(parent) = node {
            match self.document.computed_style(parent) {
                Some(style)
                    if display_outside(&style) == DisplayOutside::Inline
                        && display_inside(&style) == DisplayInside::Flow =>
                {
                    if !style.effects.filter.is_empty() {
                        out.insert(0, parent);
                    }
                }
                _ => break,
            }

            node = self.document.dom.nodes[parent].parent;
        }

        out
    }

    fn inline_opacity(&self, id: usize) -> f32 {
        self.inline_opacities[id]
    }

    fn place(&self, item: usize, x: f32, y: f32, shown: bool, out: &mut Vec<(usize, Rect, bool)>) {
        let layout = &self.items[item].unrounded_layout;
        let (x, y) = (x + layout.location.x, y + layout.location.y);
        let shown = shown && !self.items[item].is_skipped;

        out.push((
            item,
            Rect {
                x,
                y,
                width: layout.size.width,
                height: layout.size.height,
            },
            shown,
        ));

        for &child in &self.items[item].children {
            if !is_absolutely_positioned(&self.items[child].style) {
                self.place(child, x, y, shown, out);
            }
        }

        for &child in &self.items[item].hoisted {
            self.place(child, x, y, shown, out);
        }
    }
}

pub struct ChildIds<'a>(std::slice::Iter<'a, usize>);

impl Iterator for ChildIds<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        self.0.next().map(|&id| NodeId::from(id))
    }
}

impl TraversePartialTree for BoxTree<'_> {
    type ChildIter<'b>
        = ChildIds<'b>
    where
        Self: 'b;

    fn child_ids(&self, parent: NodeId) -> ChildIds<'_> {
        ChildIds(self.items[usize::from(parent)].children.iter())
    }

    fn child_count(&self, parent: NodeId) -> usize {
        self.items[usize::from(parent)].children.len()
    }

    fn get_child_id(&self, parent: NodeId, index: usize) -> NodeId {
        NodeId::from(self.items[usize::from(parent)].children[index])
    }
}

impl LayoutPartialTree for BoxTree<'_> {
    type CoreContainerStyle<'b>
        = TaffyStyle<'b>
    where
        Self: 'b;
    type CustomIdent = String;

    fn get_core_container_style(&self, node: NodeId) -> Self::CoreContainerStyle<'_> {
        TaffyStyle {
            style: &self.items[usize::from(node)].style,
        }
    }

    fn resolve_calc_value(&self, val: taffy::CalcHandle, basis: f32) -> f32 {
        resolve_calc_value(val, basis)
    }

    fn set_unrounded_layout(&mut self, node: NodeId, layout: &Layout) {
        self.items[usize::from(node)].unrounded_layout = *layout;
    }

    fn compute_child_layout(&mut self, node: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.compute_item_layout(node, inputs, None)
    }
}

impl LayoutContainingBlock for BoxTree<'_> {
    type OofItemStyle<'b>
        = TaffyStyle<'b>
    where
        Self: 'b;

    fn get_oof_item_style(&self, node: NodeId) -> Self::OofItemStyle<'_> {
        self.get_core_container_style(node)
    }

    fn clear_hoisted_children(&mut self, node: NodeId) {
        self.items[usize::from(node)].hoisted.clear();
    }

    fn add_hoisted_children(&mut self, node: NodeId, hoisted: &[NodeId]) {
        self.items[usize::from(node)]
            .hoisted
            .extend(hoisted.iter().map(|&h| usize::from(h)));
    }
}

impl CacheTree for BoxTree<'_> {
    fn cache_get(&self, node: NodeId, input: &LayoutInput) -> Option<LayoutOutput> {
        self.items[usize::from(node)].cache.get(input)
    }

    fn cache_store(&mut self, node: NodeId, input: &LayoutInput, output: LayoutOutput) {
        self.items[usize::from(node)].cache.store(input, output);
    }

    fn cache_clear(&mut self, node: NodeId) {
        self.items[usize::from(node)].cache.clear();
    }
}

impl LayoutBlockContainer for BoxTree<'_> {
    type BlockContainerStyle<'b>
        = TaffyStyle<'b>
    where
        Self: 'b;
    type BlockItemStyle<'b>
        = TaffyStyle<'b>
    where
        Self: 'b;

    fn get_block_container_style(&self, node: NodeId) -> Self::BlockContainerStyle<'_> {
        self.get_core_container_style(node)
    }

    fn get_block_child_style(&self, node: NodeId) -> Self::BlockItemStyle<'_> {
        self.get_core_container_style(node)
    }

    fn compute_block_child_layout(
        &mut self,
        node: NodeId,
        inputs: LayoutInput,
        block_context: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        self.compute_item_layout(node, inputs, block_context)
    }
}

impl LayoutFlexboxContainer for BoxTree<'_> {
    type FlexboxContainerStyle<'b>
        = TaffyStyle<'b>
    where
        Self: 'b;
    type FlexboxItemStyle<'b>
        = TaffyStyle<'b>
    where
        Self: 'b;

    fn get_flexbox_container_style(&self, node: NodeId) -> Self::FlexboxContainerStyle<'_> {
        self.get_core_container_style(node)
    }

    fn get_flexbox_child_style(&self, node: NodeId) -> Self::FlexboxItemStyle<'_> {
        self.get_core_container_style(node)
    }
}

impl LayoutGridContainer for BoxTree<'_> {
    type GridContainerStyle<'b>
        = TaffyStyle<'b>
    where
        Self: 'b;
    type GridItemStyle<'b>
        = TaffyStyle<'b>
    where
        Self: 'b;

    fn get_grid_container_style(&self, node: NodeId) -> Self::GridContainerStyle<'_> {
        self.get_core_container_style(node)
    }

    fn get_grid_child_style(&self, node: NodeId) -> Self::GridItemStyle<'_> {
        self.get_core_container_style(node)
    }
}

pub fn popup_shaper() -> Shaper {
    Shaper::new(Fonts::system(), false, false)
}

thread_local! {
    static RUN_CACHE: RefCell<Option<RunCache>> = const { RefCell::new(None) };
}

fn open_tree<'a>(
    document: &'a PopupDocument,
    popup: &'a Popup,
    shaper: &'a mut Shaper,
    shaped: FxHashMap<RunId, Vec<Option<ShapedParagraph>>>,
) -> BoxTree<'a> {
    let settings = Settings {
        page_width: 1.0e6,
        page_height: 1.0e6,
        vertical_writing: false,
        font_size: 16.0,
        justify_text: true,
        hanging: false,
        composer: Composer::WebKit,
        ..Settings::default()
    };
    let mut cache = RUN_CACHE.take().unwrap_or_default();
    cache.clear_full_maps();
    BoxTree {
        document,
        popup,
        items: Vec::with_capacity(document.dom.nodes.len()),
        atoms: vec![None; document.dom.nodes.len()],
        shaper,
        settings,
        open_inlines: Vec::new(),
        generated_atoms: FxHashMap::default(),
        first_letters: FxHashMap::default(),
        generated_boxes: FxHashMap::default(),
        stats: Stats::default(),
        cache,
        anonymous_styles: FxHashMap::default(),
        static_items: FxHashMap::default(),
        shaped,
        langs: node_langs(document),
        inline_opacities: inline_opacities(document),
        has_z_index: false,
        tables: FxHashMap::default(),
    }
}

fn node_langs(document: &PopupDocument) -> Vec<Option<&str>> {
    let mut langs: Vec<Option<&str>> = Vec::with_capacity(document.dom.nodes.len());
    for node in document.dom.nodes.iter() {
        let own = node.element().and_then(|element| element.attribute("lang"));
        langs.push(own.or_else(|| node.parent.and_then(|parent| langs[parent])));
    }
    langs
}

fn inline_opacities(document: &PopupDocument) -> Vec<f32> {
    let mut opacities: Vec<f32> = Vec::with_capacity(document.dom.nodes.len());
    for node in document.dom.nodes.iter() {
        let opacity = match document.computed_style(node.id) {
            Some(style)
                if display_outside(&style) == DisplayOutside::Inline
                    && display_inside(&style) == DisplayInside::Flow =>
            {
                style.effects.opacity * node.parent.map_or(1.0, |parent| opacities[parent])
            }
            _ => 1.0,
        };
        opacities.push(opacity);
    }
    opacities
}

fn add_placed_rects(layout: &mut PopupLayout, box_tree: &BoxTree, placed: &[(usize, Rect, bool)]) {
    for &(item, rect, _) in placed {
        match &box_tree.items[item].content {
            ItemContent::Element(id) => layout.node_rects[*id] = Some(rect),
            ItemContent::Run(..) => {
                for &(node, fragment) in &box_tree.items[item].fragments {
                    union_into(
                        &mut layout.node_rects[node],
                        fragment.moved_by(rect.x, rect.y),
                    );
                }
                for &(node, line) in &box_tree.items[item].text_lines {
                    layout.text_lines[node].push(line.moved_by(rect.x, rect.y));
                }
            }
            ItemContent::Anonymous => {}
        }
    }
}

fn open_inline_ids(box_tree: &BoxTree) -> FxHashSet<usize> {
    box_tree
        .items
        .iter()
        .filter_map(|item| match &item.content {
            ItemContent::Run(_, pieces) => Some(pieces.iter().filter_map(|p| match *p {
                RunPiece::Open(id, _) => Some(id),
                _ => None,
            })),
            _ => None,
        })
        .flatten()
        .collect()
}

fn fill_rects(
    document: &PopupDocument,
    id: usize,
    open_inlines: &FxHashSet<usize>,
    rects: &mut Vec<Option<Rect>>,
) -> Option<Rect> {
    let mut union = None;
    for child in document.dom.nodes[id].children() {
        if let Some(rect) = fill_rects(document, child, open_inlines, rects) {
            union_into(&mut union, rect);
        }
    }

    if document
        .computed_style(id)
        .is_some_and(|style| style.layout.display == Display::Contents)
    {
        return union;
    }

    if open_inlines.contains(&id) {
        if let Some(blocks) = anonymous_blocks_rect(document, id, rects) {
            union_into(&mut rects[id], blocks);
        }
    } else if rects[id].is_none()
        && let Some(style) = document
            .computed_style(id)
            .filter(|s| !s.layout.display.is_none())
        && let Some(union) = union
    {
        union_into(&mut rects[id], union);
        if display_outside(&style) == DisplayOutside::Inline
            && let Some(blocks) = anonymous_blocks_rect(document, id, rects)
        {
            union_into(&mut rects[id], blocks);
        }
    }

    rects[id]
}

fn anonymous_blocks_rect(
    document: &PopupDocument,
    id: usize,
    rects: &[Option<Rect>],
) -> Option<Rect> {
    let blocks = block_descendants_rect(document, id, rects)?;

    Some(
        containing_content_box(document, id, rects).map_or(blocks, |content_box| Rect {
            x: content_box.x,
            width: content_box.width,
            ..blocks
        }),
    )
}

fn containing_content_box(
    document: &PopupDocument,
    id: usize,
    rects: &[Option<Rect>],
) -> Option<Rect> {
    let mut node = document.parent(id);
    while let Some(ancestor) = node {
        let style = document.computed_style(ancestor)?;
        if display_outside(&style) != DisplayOutside::Inline {
            let rect = rects[ancestor]?;
            let side = |width: f32, kind: BorderStyle, padding: &LengthPercentage| {
                let border = if matches!(kind, BorderStyle::None | BorderStyle::Hidden) {
                    0.0
                } else {
                    width
                };
                border + padding.resolve(rect.width)
            };
            let left = side(
                style.border.border_left_width,
                style.border.border_left_style,
                &style.padding.padding_left,
            );
            let right = side(
                style.border.border_right_width,
                style.border.border_right_style,
                &style.padding.padding_right,
            );

            return Some(Rect {
                x: rect.x + left,
                width: rect.width - left - right,
                ..rect
            });
        }

        node = document.parent(ancestor);
    }

    None
}

fn block_descendants_rect(
    document: &PopupDocument,
    id: usize,
    rects: &[Option<Rect>],
) -> Option<Rect> {
    let mut union = None;
    for child in document.dom.nodes[id].children() {
        let Some(style) = document
            .computed_style(child)
            .filter(|s| !s.layout.display.is_none())
        else {
            continue;
        };

        let rect = if display_outside(&style) == DisplayOutside::Inline {
            block_descendants_rect(document, child, rects)
        } else {
            rects[child]
        };

        if let Some(rect) = rect {
            union_into(&mut union, rect);
        }
    }

    union
}

fn add_shown_items(
    layout: &mut PopupLayout,
    box_tree: &mut BoxTree,
    placed: Vec<(usize, Rect, bool)>,
) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
    let mut run_indices = vec![None; box_tree.items.len()];
    let mut bullet_indices = vec![None; box_tree.items.len()];
    for (item, rect, _) in placed.into_iter().filter(|p| p.2) {
        layout.inline_pieces.extend(
            box_tree.items[item]
                .inline_pieces
                .iter()
                .map(|&(id, piece, ends)| (id, piece.moved_by(rect.x, rect.y), ends)),
        );

        if let Some((id, bullet, list_style_type)) = box_tree.items[item].bullet.take() {
            bullet_indices[item] = Some(layout.bullets.len());
            layout
                .bullets
                .push((id, bullet.moved_by(rect.x, rect.y), list_style_type));
        }

        if let Some(laid_run) = box_tree.take_laid_run(item) {
            run_indices[item] = Some(layout.runs.len());
            layout.runs.push((rect, laid_run));
        } else if let ItemContent::Element(id) = box_tree.items[item].content {
            layout.element_boxes.push((id, rect));
        }
    }

    (run_indices, bullet_indices)
}

fn nested_runs(
    layout: &PopupLayout,
    box_tree: &BoxTree,
    run_indices: &[Option<usize>],
) -> Vec<Option<(usize, usize)>> {
    let mut nested = vec![None; layout.runs.len()];
    for (run, (_, laid_run)) in layout.runs.iter().enumerate() {
        let atoms = laid_run.origins.iter().filter_map(|origin| match *origin {
            ElementOrigin::Atom(item) => Some(item),
            _ => None,
        });

        for (n, atom) in atoms.enumerate() {
            let mut inside = vec![atom];
            while let Some(item) = inside.pop() {
                if let Some(k) = run_indices[item] {
                    nested[k] = Some((run, n));
                }

                inside.extend(
                    box_tree.items[item]
                        .children
                        .iter()
                        .chain(&box_tree.items[item].hoisted),
                );
            }
        }
    }

    nested
}

pub fn lay_out(document: &mut PopupDocument, popup: &Popup, shaper: &mut Shaper) -> PopupLayout {
    lay_out_shaped(document, popup, shaper, FxHashMap::default(), true)
}

pub fn lay_out_again(
    document: &mut PopupDocument,
    popup: &Popup,
    shaper: &mut Shaper,
    previous: &mut PopupLayout,
) -> PopupLayout {
    let mut layout = lay_out_shaped(document, popup, shaper, take_shaped(previous), true);
    if let Some(scroll) = previous.term_scroll {
        layout.scroll_term(scroll.offset);
    }
    layout
}

fn take_shaped(layout: &mut PopupLayout) -> FxHashMap<RunId, Vec<Option<ShapedParagraph>>> {
    let mut shaped = std::mem::take(&mut layout.shaped);
    shaped.extend(
        layout
            .runs
            .iter_mut()
            .map(|(_, run)| (run.key, std::mem::take(&mut run.layout.paragraphs))),
    );
    shaped
}

fn container_sizes(
    document: &PopupDocument,
    rects: &[Option<Rect>],
) -> FxHashMap<usize, (f32, f32)> {
    (0..document.dom.nodes.len())
        .filter_map(|id| {
            let style = document.computed_style(id)?;
            let is_inline = matches!(
                style.layout.display,
                Display::Inline | Display::Ruby | Display::RubyText
            );
            if style.layout.container_type == ContainerType::Normal || is_inline {
                return None;
            }

            let rect = rects[id]?;
            let containing_width = containing_content_box(document, id, rects)
                .map_or(rect.width, |containing| containing.width);
            let left = style.border.border_left_width
                + style.padding.padding_left.resolve(containing_width);
            let right = style.border.border_right_width
                + style.padding.padding_right.resolve(containing_width);
            let top =
                style.border.border_top_width + style.padding.padding_top.resolve(containing_width);
            let bottom = style.border.border_bottom_width
                + style.padding.padding_bottom.resolve(containing_width);
            let height = match style.layout.container_type {
                ContainerType::Size => rect.height - top - bottom,
                _ => f32::NAN,
            };

            Some((id, (rect.width - left - right, height)))
        })
        .collect()
}

fn lay_out_shaped(
    document: &mut PopupDocument,
    popup: &Popup,
    shaper: &mut Shaper,
    shaped: FxHashMap<RunId, Vec<Option<ShapedParagraph>>>,
    checks_containers: bool,
) -> PopupLayout {
    let mut box_tree = open_tree(document, popup, shaper, shaped);
    let html = document.dom.nodes[0].first_child.unwrap();
    let wrapper = document.dom.nodes[html].first_child.unwrap();
    let root = box_tree.add_element(wrapper);
    let style = box_tree.anonymous_style(html);
    let outer = box_tree.push(ItemContent::Anonymous, style);
    box_tree.items[outer].children = vec![root];

    let viewport = Size {
        width: AvailableSpace::Definite(document.width),
        height: AvailableSpace::Definite(popup.height),
    };
    compute_root_layout(&mut box_tree, NodeId::from(outer), viewport);

    let mut placed = Vec::new();
    box_tree.place(outer, 0.0, 0.0, true, &mut placed);

    let count = document.dom.nodes.len();
    let mut layout = PopupLayout {
        height: box_tree.items[outer].unrounded_layout.size.height,
        paint: Vec::new(),
        node_rects: vec![None; count],
        text_lines: vec![Vec::new(); count],
        element_boxes: Vec::new(),
        runs: Vec::new(),
        inline_pieces: Vec::new(),
        bullets: Vec::new(),
        nested_in: Vec::new(),
        term_scroll: None,
        shaped: FxHashMap::default(),
        stats: std::mem::take(&mut box_tree.stats),
    };

    add_placed_rects(&mut layout, &box_tree, &placed);
    fill_rects(
        document,
        wrapper,
        &open_inline_ids(&box_tree),
        &mut layout.node_rects,
    );

    if checks_containers && document.asks_containers() {
        let timer = Stats::start();
        let sizes = container_sizes(document, &layout.node_rects);
        let BoxTree {
            mut items,
            generated_boxes,
            cache,
            shaped: mut saved_shaped,
            settings,
            inline_opacities,
            has_z_index,
            ..
        } = box_tree;
        let has_changed = document.set_container_sizes(popup, sizes);
        layout.stats.stop(Stage::Containers, timer);
        if has_changed {
            for (item, _, shown) in placed {
                if shown
                    && let (Some(mut run_layout), Some(parsed)) = (
                        items[item].run_layout.take(),
                        items[item].parsed_run.as_ref(),
                    )
                {
                    saved_shaped.insert(parsed.key, std::mem::take(&mut run_layout.paragraphs));
                }
            }
            RUN_CACHE.set(Some(cache));
            let stats = std::mem::take(&mut layout.stats);
            let mut next = lay_out_shaped(document, popup, shaper, saved_shaped, false);
            next.stats.add(&stats);
            return next;
        }
        box_tree = BoxTree {
            document,
            popup,
            items,
            atoms: Vec::new(),
            shaper,
            settings,
            open_inlines: Vec::new(),
            generated_atoms: FxHashMap::default(),
            first_letters: FxHashMap::default(),
            generated_boxes,
            stats: Stats::default(),
            cache,
            anonymous_styles: FxHashMap::default(),
            static_items: FxHashMap::default(),
            shaped: saved_shaped,
            langs: Vec::new(),
            inline_opacities,
            has_z_index,
            tables: FxHashMap::default(),
        };
    }

    let mut placements = vec![None; box_tree.items.len()];
    for &(item, rect, shown) in &placed {
        placements[item] = Some((rect, shown));
    }

    let timer = Stats::start();
    let mut paint = Vec::new();
    let mut runs = Vec::new();
    box_tree.paint(outer, &placements, &mut runs, &mut paint);

    let (run_indices, bullet_indices) = add_shown_items(&mut layout, &mut box_tree, placed);
    layout.nested_in = nested_runs(&layout, &box_tree, &run_indices);
    layout.paint = paint
        .into_iter()
        .map(|p| match p {
            Paint::Run(k) => Paint::Run(run_indices[runs[k]].unwrap()),
            Paint::Bullet(item) => Paint::Bullet(bullet_indices[item].unwrap()),
            p => p,
        })
        .collect();
    layout.term_scroll = layout.find_term_scroll(document);
    layout.stats.stop(Stage::Paint, timer);
    layout.shaped = box_tree.shaped;
    RUN_CACHE.set(Some(box_tree.cache));

    layout
}
