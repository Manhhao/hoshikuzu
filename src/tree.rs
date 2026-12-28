use crate::css::types::{RubyPosition, VerticalAlign};
use std::ops::Range;
use std::sync::Arc;

use rustc_hash::FxHashSet;

use crate::stats::Unsupported;
use crate::style::{
    BoxDisplay, HEIGHT, Length, MAX_HEIGHT, MAX_WIDTH, MIN_HEIGHT, MIN_WIDTH, Marker, Style,
    UNDERLINE, WIDTH, WhiteSpace,
};

pub const OBJECT_REPLACEMENT: char = '\u{fffc}';
const OPENING_BRACKETS: &str = "「『（(【〈《〔｛{［[";
const CLOSING_BRACKETS: &str = "」』）)】〉》〕｝}］]";
const SENTENCE_ENDS: &str = "。！？!?";
const ILLUSTRATION_EMS: f32 = 7.0;

#[derive(Clone, Copy, Default)]
struct Sentences {
    count: usize,
    bracket_depth: usize,
    has_ended: bool,
}

impl Sentences {
    fn scan(
        &mut self,
        text: &str,
        sentences_per_paragraph: usize,
        split_dialogue: bool,
    ) -> Option<usize> {
        for (k, ch) in text.char_indices() {
            if self.has_ended
                && !ch.is_whitespace()
                && ch != '\u{feff}'
                && !SENTENCE_ENDS.contains(ch)
                && !CLOSING_BRACKETS.contains(ch)
            {
                self.has_ended = false;
                self.count += 1;
                if self.count.is_multiple_of(sentences_per_paragraph) {
                    return Some(k);
                }
            }

            if OPENING_BRACKETS.contains(ch) {
                self.bracket_depth += 1;
            } else if self.bracket_depth > 0 && CLOSING_BRACKETS.contains(ch) {
                self.bracket_depth -= 1;
                self.has_ended = false;
            } else if SENTENCE_ENDS.contains(ch) && (split_dialogue || self.bracket_depth == 0) {
                self.has_ended = true;
            }
        }

        None
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: Range<u32>,
    pub style: Arc<Style>,
    pub element: u32,
    pub tcy: u32,
    pub shift: f32,
    pub relative_offset: (f32, f32),
    pub decoration: u8,
    pub decoration_color: [u8; 4],
    pub underline_offset: Option<f32>,
    pub decoration_thickness: Option<f32>,
    pub atom: u32,
    pub lead: f32,
    pub trail: f32,
}

impl Span {
    pub(crate) fn decoration_metrics(&self, size: f32, vertical: bool) -> (f32, f32, f32) {
        let thickness = (size / 16.0).max(1.0);
        let underline = self.decoration_thickness.unwrap_or(thickness);
        let offset = if vertical {
            size / 2.0 + self.underline_offset.unwrap_or(0.0)
        } else {
            self.underline_offset.unwrap_or(size * 0.1)
        };
        (thickness, underline, offset + underline)
    }

    pub(crate) fn emphasis_edge(&self, size: f32, vertical: bool, edge: f32) -> f32 {
        if self.decoration & UNDERLINE != 0 {
            edge.max(self.decoration_metrics(size, vertical).2)
        } else {
            edge
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ruby {
    pub base: Range<u32>,
    pub reading: Vec<Span>,
    pub parent_end: u32,
    pub group: u32,
    pub has_box: bool,
    pub style: Arc<Style>,
    pub reading_style: Arc<Style>,
    pub outer_lead: f32,
    pub base_trail: f32,
}

impl Ruby {
    pub(crate) fn position(&self, use_reading_style: bool) -> RubyPosition {
        if use_reading_style {
            self.reading_style.ruby_position
        } else {
            self.style.ruby_position
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct InlineBox {
    pub text: Range<u32>,
    pub style: Arc<Style>,
    pub element: u32,
    pub shift: f32,
    pub relative_offset: (f32, f32),
}

#[derive(Debug)]
pub enum AtomKind {
    Image(u32),
    Block(BlockBox),
    Outside(u32),
}

#[derive(Debug)]
pub struct Atom {
    pub style: Arc<Style>,
    pub element: u32,
    pub kind: AtomKind,
}

#[derive(Debug, Default)]
pub struct Paragraph {
    pub text: Range<u32>,
    pub spans: Vec<Span>,
    pub rubies: Vec<Ruby>,
    pub boxes: Vec<InlineBox>,
    pub atoms: Vec<Atom>,
}

impl Paragraph {
    fn image_at(&self, offset: u32) -> Option<u32> {
        let index = self
            .spans
            .binary_search_by_key(&offset, |span| span.text.start)
            .ok()?;
        let atom = self.spans[index].atom.checked_sub(1)?;
        match self.atoms[atom as usize].kind {
            AtomKind::Image(image) => Some(image),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum Child {
    Block(BlockBox),
    Paragraph(u32),
}

#[derive(Debug, PartialEq)]
pub enum BoxKind {
    Flow,
    Image(u32),
}

#[derive(Debug)]
pub struct BlockBox {
    pub style: Arc<Style>,
    pub element: u32,
    pub kind: BoxKind,
    pub children: Vec<Child>,
}

#[derive(Debug)]
pub struct TreeImage {
    pub path: String,
    pub alt: Option<Box<str>>,
    pub embedded: Option<Box<[u8]>>,
    pub offset: u32,
    pub width: f32,
    pub height: f32,
    pub is_svg: bool,
    pub is_illustration: bool,
    pub is_gaiji: bool,
}

impl TreeImage {
    pub fn is_inline(&self) -> bool {
        !self.is_illustration && !self.is_svg
    }
}

#[derive(Default)]
pub struct Tree {
    pub text: String,
    pub(crate) readings: String,
    pub paragraphs: Vec<Paragraph>,
    pub images: Vec<TreeImage>,
    pub root: Option<BlockBox>,
    pub is_image_page: bool,
    pub styles: Vec<(u32, Arc<Style>)>,
    pub anchors: Vec<(String, u32)>,
    pub links: Vec<(Range<u32>, String)>,
    pub page_elements: Vec<u32>,
    pub(crate) hidden_text: Vec<(u32, String)>,
    pub unsupported: Unsupported,
}

impl Tree {
    #[cfg(feature = "tools")]
    pub fn inline_block_text(&self, offset: u32) -> Option<Range<u32>> {
        let paragraph = self.paragraph_at(offset)?;
        let span = paragraph
            .spans
            .iter()
            .find(|span| span.atom > 0 && span.text.contains(&offset))?;
        let AtomKind::Block(block) = &paragraph.atoms[span.atom as usize - 1].kind else {
            return None;
        };

        self.block_text(block)
    }

    #[cfg(feature = "tools")]
    fn block_text(&self, block: &BlockBox) -> Option<Range<u32>> {
        block
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Paragraph(index) => Some(self.paragraphs[*index as usize].text.clone()),
                Child::Block(block) => self.block_text(block),
            })
            .reduce(|low, high| low.start.min(high.start)..low.end.max(high.end))
    }

    pub fn paragraph_at(&self, offset: u32) -> Option<&Paragraph> {
        self.paragraphs
            .iter()
            .find(|paragraph| paragraph.text.start <= offset && offset < paragraph.text.end)
    }

    pub fn is_image_at(&self, offset: u32) -> bool {
        self.paragraph_at(offset)
            .and_then(|p| p.image_at(offset))
            .is_some()
    }

    pub fn image(&self, image: u32) -> Option<&TreeImage> {
        self.images.get(image as usize)
    }

    pub fn illustrations(&self) -> impl Iterator<Item = u32> + '_ {
        self.images
            .iter()
            .enumerate()
            .filter(|(_, image)| !image.is_inline())
            .map(|(k, _)| k as u32)
    }

    pub fn furigana(&self, range: Range<u32>) -> String {
        self.selection_text(range, true)
    }

    pub(crate) fn selection_text(&self, range: Range<u32>, shows_furigana: bool) -> String {
        let rubies = if shows_furigana {
            self.rubies_in(&range)
        } else {
            Vec::new()
        };
        let mut rubies = rubies.into_iter().peekable();
        let mut out = String::new();

        for (at, ch) in self.text[range.start as usize..range.end as usize].char_indices() {
            let start = range.start + at as u32;
            let end = start + ch.len_utf8() as u32;

            if !out.is_empty() && self.is_paragraph_break(start) {
                out.push('\n');
            }

            if ch == OBJECT_REPLACEMENT {
                out.push_str(self.gaiji_text(start));
            } else {
                out.push(ch);
            }

            while let Some(ruby) = rubies.next_if(|ruby| ruby.base.end.min(range.end) <= end) {
                self.push_reading(&mut out, ruby);
            }
        }

        out
    }

    fn rubies_in(&self, range: &Range<u32>) -> Vec<&Ruby> {
        let mut rubies: Vec<&Ruby> = self
            .paragraphs
            .iter()
            .flat_map(|paragraph| &paragraph.rubies)
            .filter(|ruby| ruby.base.start < range.end && ruby.base.end > range.start)
            .collect();
        rubies.sort_by_key(|ruby| ruby.base.end);

        rubies
    }

    fn is_paragraph_break(&self, offset: u32) -> bool {
        let next = self
            .paragraphs
            .partition_point(|paragraph| paragraph.text.end <= offset);

        next > 0
            && self.paragraphs[next - 1].text.end == offset
            && self
                .paragraphs
                .get(next)
                .is_some_and(|paragraph| paragraph.text.start == offset)
    }

    fn gaiji_text(&self, offset: u32) -> &str {
        self.paragraph_at(offset)
            .and_then(|paragraph| paragraph.image_at(offset))
            .and_then(|image| self.image(image))
            .filter(|image| image.is_gaiji && image.is_inline())
            .and_then(|image| image.alt.as_deref())
            .unwrap_or_default()
            .trim()
    }

    fn push_reading(&self, out: &mut String, ruby: &Ruby) {
        let reading: String = ruby
            .reading
            .iter()
            .map(|span| &self.readings[span.text.start as usize..span.text.end as usize])
            .collect();
        let reading = reading.replace(OBJECT_REPLACEMENT, "");

        if !reading.is_empty() {
            out.push_str(&format!("({reading})"));
        }
    }

    pub fn hidden_text(&self) -> &[(u32, String)] {
        &self.hidden_text
    }

    pub fn outer_paragraphs(&self) -> Vec<&Paragraph> {
        let mut outer_start = u32::MAX;
        let mut paragraphs: Vec<&Paragraph> = self
            .paragraphs
            .iter()
            .rev()
            .filter(|paragraph| {
                let is_outer = paragraph.text.start < outer_start;
                if is_outer {
                    outer_start = paragraph.text.start;
                }
                is_outer
            })
            .collect();
        paragraphs.reverse();

        paragraphs
    }

    pub fn readable_lines(&self, block_break: char) -> String {
        let ends: FxHashSet<u32> = self
            .paragraphs
            .iter()
            .map(|paragraph| paragraph.text.end)
            .collect();
        let inline_images: FxHashSet<u32> = self
            .images
            .iter()
            .filter(|image| image.is_inline())
            .map(|image| image.offset)
            .collect();
        let line_char = |ch| match ch {
            '\n' | OBJECT_REPLACEMENT => block_break,
            _ => ch,
        };
        let mut hidden = self.hidden_text.iter().peekable();
        let mut lines = String::with_capacity(self.text.len());

        for (at, ch) in self.text.char_indices() {
            let offset = at as u32;
            while let Some((_, text)) = hidden.next_if(|(hidden, _)| *hidden <= offset) {
                lines.extend(text.chars().map(line_char));
            }
            if ch != OBJECT_REPLACEMENT || !inline_images.contains(&offset) {
                lines.push(line_char(ch));
            }
            if ends.contains(&(offset + ch.len_utf8() as u32)) {
                lines.push(block_break);
            }
        }
        for (_, text) in hidden {
            lines.extend(text.chars().map(line_char));
        }

        lines
    }
}

pub trait Resources {
    fn image_size(&mut self, path: &str) -> Option<(u32, u32)>;
}

pub struct EmbeddedImage {
    pub extension: &'static str,
    pub bytes: Box<[u8]>,
    pub size: (f32, f32),
}

pub trait DocumentNode<'a>: Copy {
    fn tag(self) -> &'a str;
    fn is_element(self) -> bool;
    fn text(self) -> Option<&'a str>;
    fn attribute(self, name: &str) -> Option<&'a str>;
    #[cfg(feature = "tools")]
    fn lang(self) -> Option<&'a str>;
    #[cfg(feature = "tools")]
    fn parent(self) -> Option<Self>;
    fn children(self) -> impl Iterator<Item = Self>;

    fn wrapped_image(self) -> Option<&'a str> {
        None
    }

    fn embedded_image(self, _href: Option<&str>) -> Option<EmbeddedImage> {
        None
    }

    fn outside_atom(self) -> Option<u32> {
        None
    }
}

pub(crate) fn svg_size<'a>(node: impl DocumentNode<'a>) -> Option<(f32, f32)> {
    let length = |name| {
        let s = node.attribute(name)?.trim();
        s.strip_suffix("px")
            .unwrap_or(s)
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite() && *n > 0.0)
    };
    if let (Some(w), Some(h)) = (length("width"), length("height")) {
        return Some((w, h));
    }
    let mut values = node
        .attribute("viewBox")?
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|part| !part.is_empty())
        .skip(2);
    let w = values.next()?.parse::<f32>().ok()?;
    let h = values.next()?.parse::<f32>().ok()?;
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

fn push_base<'a, N: DocumentNode<'a>>(node: N, out: &mut String) {
    for child in node.children() {
        match child.text() {
            Some(text) => out.push_str(text),
            None if !matches!(child.tag(), "rt" | "rp") => push_base(child, out),
            None => {}
        }
    }
}

pub const BLOCK_IMAGE: &str = "block-img";

pub type Styler<'a, N> = dyn FnMut(N, bool) -> Arc<Style> + 'a;

#[derive(Clone, Copy)]
struct Inherited {
    element: u32,
    decoration: u8,
    decoration_color: [u8; 4],
    underline_offset: Option<f32>,
    decoration_thickness: Option<f32>,
    shift: f32,
    relative_offset: (f32, f32),
}

pub struct TreeBuilder<'a, N> {
    pub styler: &'a mut Styler<'a, N>,
    pub resources: &'a mut dyn Resources,
    pub path: &'a str,
    pub element_index: &'a dyn Fn(N) -> u32,
    pub metrics: &'a mut dyn FnMut(&Style) -> (f32, f32, f32, f32),
    tree: Tree,
    paragraph: Paragraph,
    in_reading: bool,
    tcy: u32,
    pending_lead: f32,
    block_image_count: u32,
    has_text: bool,
    pub split_paragraphs: Option<(usize, bool)>,
    sentences: Option<Sentences>,
    splits: Vec<u32>,
}

impl<'a, 's, N: DocumentNode<'s>> TreeBuilder<'a, N> {
    pub fn new(
        styler: &'a mut Styler<'a, N>,
        resources: &'a mut dyn Resources,
        path: &'a str,
        element_index: &'a dyn Fn(N) -> u32,
        metrics: &'a mut dyn FnMut(&Style) -> (f32, f32, f32, f32),
    ) -> Self {
        TreeBuilder {
            styler,
            resources,
            path,
            element_index,
            metrics,
            tree: Tree::default(),
            paragraph: Paragraph::default(),
            in_reading: false,
            tcy: 0,
            pending_lead: 0.0,
            block_image_count: 0,
            has_text: false,
            split_paragraphs: None,
            sentences: None,
            splits: Vec::new(),
        }
    }

    pub fn build(mut self, html: N) -> Tree {
        let style = (self.styler)(html, false);

        let state = Inherited {
            element: (self.element_index)(html),
            decoration: 0,
            decoration_color: style.color,
            underline_offset: None,
            decoration_thickness: None,
            shift: 0.0,
            relative_offset: (0.0, 0.0),
        };
        let mut root = BlockBox {
            style: style.clone(),
            element: (self.element_index)(html),
            kind: BoxKind::Flow,
            children: Vec::new(),
        };

        self.paragraph.text = 0..0;
        if html.tag() == "svg" {
            self.element(html, &style, state, &mut root.children);
        } else {
            self.tree
                .styles
                .push(((self.element_index)(html), style.clone()));
            self.children(html, &style, state, &mut root.children);
        }

        self.flush(&mut root.children);
        self.tree.is_image_page =
            self.block_image_count == 1 && !self.has_text && html.tag() != "svg";
        self.tree.root = Some(root);

        self.tree
    }

    fn flush(&mut self, out: &mut Vec<Child>) {
        let start = self.paragraph.text.start;
        let end = self.tree.text.len() as u32;
        let keeps_spaces = self.paragraph.spans.iter().any(|span| {
            matches!(
                span.style.white_space,
                WhiteSpace::Pre | WhiteSpace::PreWrap
            )
        });
        let blank = self.tree.text[start as usize..].chars().all(|ch| ch == ' ')
            && self.paragraph.atoms.is_empty()
            && !keeps_spaces;

        if blank {
            self.tree.text.truncate(start as usize);
            for anchor in self
                .tree
                .anchors
                .iter_mut()
                .rev()
                .take_while(|anchor| anchor.1 > start)
            {
                anchor.1 = start;
            }

            for hidden in self
                .tree
                .hidden_text
                .iter_mut()
                .rev()
                .take_while(|hidden| hidden.0 > start)
            {
                hidden.0 = start;
            }

            let links = &mut self.tree.links;
            while links.last().is_some_and(|link| link.0.end > start) {
                links.pop();
            }
            self.paragraph = Paragraph {
                text: start..start,
                ..Paragraph::default()
            };
            return;
        }

        let mut paragraph = std::mem::take(&mut self.paragraph);
        paragraph.text = start..end;
        self.paragraph.text = end..end;
        out.push(Child::Paragraph(self.tree.paragraphs.len() as u32));
        self.tree.paragraphs.push(paragraph);
    }

    fn children(&mut self, node: N, style: &Arc<Style>, state: Inherited, out: &mut Vec<Child>) {
        for child in node.children() {
            if let Some(mut rest) = child.text() {
                while let Some(at) = self.find_split(rest) {
                    self.text(&rest[..at], style, state);
                    self.split_paragraph(out);
                    rest = &rest[at..];
                }

                self.text(rest, style, state);
            } else if child.is_element() {
                self.element(child, style, state, out);
            }
        }
    }

    fn find_split(&mut self, text: &str) -> Option<usize> {
        let (sentences_per_paragraph, split_dialogue) = self.split_paragraphs?;
        self.sentences.as_mut().filter(|_| !self.in_reading)?.scan(
            text,
            sentences_per_paragraph,
            split_dialogue,
        )
    }

    fn split_paragraph(&mut self, out: &mut Vec<Child>) {
        self.flush(out);
        self.splits.push(self.tree.paragraphs.len() as u32);
    }

    fn element(&mut self, node: N, parent: &Arc<Style>, state: Inherited, out: &mut Vec<Child>) {
        let start = self.tree.text.len() as u32;
        let is_link = node.tag() == "a";

        if let Some(id) = node
            .attribute("id")
            .or(node.attribute("name").filter(|_| is_link))
        {
            self.tree.anchors.push((id.to_string(), start));
        }

        self.content(node, parent, state, out);

        let end = self.tree.text.len() as u32;
        if let (true, Some(href)) = (is_link && end > start, node.attribute("href")) {
            self.tree.links.push((start..end, href.to_string()));
        }
    }

    fn content(&mut self, node: N, parent: &Arc<Style>, state: Inherited, out: &mut Vec<Child>) {
        let tag = node.tag();
        let image = self.replaced_image(node, tag);
        let is_illustration =
            image.is_some_and(|index| self.tree.images[index as usize].is_illustration);

        let style = (self.styler)(node, tag == "img" && is_illustration);
        let element = (self.element_index)(node);
        self.tree.styles.push((element, style.clone()));

        if style.display == BoxDisplay::None {
            self.record_hidden(node, tag);
            return;
        }

        if tag == "img" || tag == "svg" {
            let Some(index) = image else { return };

            if is_illustration || tag == "svg" {
                self.block_image_count += 1;
            }

            if style.display == BoxDisplay::Block {
                self.flush(out);
                out.push(Child::Block(BlockBox {
                    style,
                    element,
                    kind: BoxKind::Image(index),
                    children: Vec::new(),
                }));
            } else {
                self.atom(
                    Atom {
                        style: style.clone(),
                        element,
                        kind: AtomKind::Image(index),
                    },
                    parent,
                    state,
                );
            }

            return;
        }

        if tag == "br" {
            self.push_text("\n", parent, state, 0);
            return;
        }

        match style.display {
            BoxDisplay::Block if self.in_reading => {
                self.children(node, &style, Inherited { element, ..state }, out)
            }
            BoxDisplay::Block => self.block(node, tag, style, element, state, out),
            BoxDisplay::InlineBlock => match node.outside_atom() {
                Some(index) => self.atom(
                    Atom {
                        style,
                        element,
                        kind: AtomKind::Outside(index),
                    },
                    parent,
                    state,
                ),
                None if !self.in_reading => self.inline_block(node, style, element, parent, state),
                None => self.inline(node, tag, style, element, parent, state, out),
            },
            _ => self.inline(node, tag, style, element, parent, state, out),
        }
    }

    fn replaced_image(&mut self, node: N, tag: &str) -> Option<u32> {
        match tag {
            "img" => {
                let source = node
                    .attribute("src")
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| node.attribute("srcset")?.split_ascii_whitespace().next())?;
                self.image(node, Some(source.trim_end_matches(',')))
            }
            "svg" => self.image(node, node.wrapped_image()),
            _ => None,
        }
    }

    fn record_hidden(&mut self, node: N, tag: &str) {
        if !self.in_reading && !matches!(tag, "head" | "rt" | "rp" | "script" | "style") {
            let mut text = String::new();
            push_base(node, &mut text);
            self.tree
                .hidden_text
                .push((self.tree.text.len() as u32, text));
        }
    }

    fn block(
        &mut self,
        node: N,
        tag: &str,
        style: Arc<Style>,
        element: u32,
        state: Inherited,
        out: &mut Vec<Child>,
    ) {
        if relative_offset(&style) != (0.0, 0.0) {
            self.tree
                .unsupported
                .add(|| "position: relative on a block (ignored)".into());
        }

        if style.is_list_item && style.marker == Marker::Other {
            self.tree
                .unsupported
                .add(|| "list-style-type other than disc, circle or square (no marker)".into());
        }

        self.flush(out);

        let is_paragraph = tag == "p" && self.split_paragraphs.is_some();
        let splits_sentences = is_paragraph
            && self
                .split_paragraphs
                .is_some_and(|(sentences_per_paragraph, _)| sentences_per_paragraph > 0);
        let outer_sentences = std::mem::replace(
            &mut self.sentences,
            splits_sentences.then(Sentences::default),
        );
        let outer_splits = std::mem::take(&mut self.splits);
        let (text_length, image_count) = (self.tree.text.len(), self.tree.images.len());
        let mut block = BlockBox {
            style: style.clone(),
            element,
            kind: BoxKind::Flow,
            children: Vec::new(),
        };
        let decorates = style.decoration != 0;
        let inner = Inherited {
            element,
            decoration: state.decoration | style.decoration,
            decoration_color: if decorates {
                style.color
            } else {
                state.decoration_color
            },
            underline_offset: if decorates {
                style.underline_offset
            } else {
                state.underline_offset
            },
            decoration_thickness: if decorates {
                style.decoration_thickness
            } else {
                state.decoration_thickness
            },
            shift: 0.0,
            relative_offset: (0.0, 0.0),
        };

        self.children(node, &style, inner, &mut block.children);
        self.flush(&mut block.children);
        self.sentences = outer_sentences;

        let splits = std::mem::replace(&mut self.splits, outer_splits);

        if is_paragraph
            && (self.tree.text[text_length..]
                .chars()
                .any(|ch| !ch.is_whitespace() && ch != OBJECT_REPLACEMENT)
                || self.tree.images.len() > image_count)
        {
            self.tree.page_elements.push(element);
        }

        out.extend(split_block(block, &splits).into_iter().map(Child::Block));
    }

    fn inline_block(
        &mut self,
        node: N,
        style: Arc<Style>,
        element: u32,
        parent: &Arc<Style>,
        state: Inherited,
    ) {
        let saved = std::mem::take(&mut self.paragraph);
        let start = self.tree.text.len() as u32;
        self.paragraph.text = start..start;

        let mut block = BlockBox {
            style: style.clone(),
            element,
            kind: BoxKind::Flow,
            children: Vec::new(),
        };
        let inner = Inherited {
            element,
            decoration: style.decoration,
            decoration_color: style.color,
            underline_offset: style.underline_offset,
            decoration_thickness: style.decoration_thickness,
            shift: 0.0,
            relative_offset: (0.0, 0.0),
        };

        self.children(node, &style, inner, &mut block.children);
        self.flush(&mut block.children);

        let end = self.tree.text.len() as u32;
        self.paragraph = saved;

        if self.paragraph.text.start == start
            && self.paragraph.spans.is_empty()
            && self.paragraph.atoms.is_empty()
        {
            self.paragraph.text = end..end;
        }

        self.atom(
            Atom {
                style,
                element,
                kind: AtomKind::Block(block),
            },
            parent,
            state,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn inline(
        &mut self,
        node: N,
        tag: &str,
        style: Arc<Style>,
        element: u32,
        parent: &Arc<Style>,
        mut state: Inherited,
        out: &mut Vec<Child>,
    ) {
        if style.decoration != 0 {
            state.decoration |= style.decoration;
            state.decoration_color = style.color;
            state.underline_offset = style.underline_offset;
            state.decoration_thickness = style.decoration_thickness;
        }

        state.element = element;
        state.shift += self.shift(&style, parent, false);
        state.relative_offset = add(state.relative_offset, relative_offset(&style));

        if tag == "ruby" {
            self.ruby(node, &style, state, out);
            return;
        }

        let (start_side, end_side) = if style.vertical { (0, 2) } else { (3, 1) };
        let edge = |side: usize| {
            style.padding[side].resolve(0.0)
                + style.border(side)
                + style.margin[side].map_or(0.0, |margin| margin.resolve(0.0))
        };
        let start = self.tree.text.len() as u32;
        let first_span = self.paragraph.spans.len();

        self.pending_lead += edge(start_side);
        self.children(node, &style, state, out);

        let end = self.tree.text.len() as u32;

        if !self.in_reading {
            for ruby in self
                .paragraph
                .rubies
                .iter_mut()
                .rev()
                .take_while(|ruby| ruby.base.start >= start)
            {
                ruby.parent_end = ruby.parent_end.min(end);
            }
        }

        if self.paragraph.spans.len() > first_span && end > start.max(self.paragraph.text.start) {
            self.paragraph.spans.last_mut().unwrap().trail += edge(end_side);
        } else {
            self.pending_lead -= edge(start_side);
        }

        if end > start && start >= self.paragraph.text.start && !self.in_reading {
            self.paragraph.boxes.push(InlineBox {
                text: start..end,
                style,
                element,
                shift: state.shift,
                relative_offset: state.relative_offset,
            });
        }
    }

    fn image(&mut self, node: N, href: Option<&str>) -> Option<u32> {
        let style = (self.styler)(node, false);
        let (path, embedded, intrinsic) = match href {
            Some(href)
                if !href
                    .get(..5)
                    .is_some_and(|s| s.eq_ignore_ascii_case("data:")) =>
            {
                let path = resolve(self.path, href);
                let size = self
                    .resources
                    .image_size(&path)
                    .map(|(w, h)| (w as f32, h as f32));
                (path, None, size)
            }
            _ => {
                let data = node.embedded_image(href)?;
                let path = format!(
                    "{}#{}.{}",
                    self.path,
                    (self.element_index)(node),
                    data.extension
                );
                (path, Some(data.bytes), Some(data.size))
            }
        };

        let alt = node.attribute("alt");
        let (width, height) = intrinsic.unwrap_or_else(|| {
            self.tree
                .unsupported
                .add(|| "image that could not be read".into());
            match (style.size[WIDTH as usize], style.size[HEIGHT as usize]) {
                _ if alt == Some("") && style.display != BoxDisplay::Block => (0.0, 0.0),
                (Some(Length::Px(width)), Some(Length::Px(height))) => (width, height),
                _ => (style.font_size, style.font_size),
            }
        });
        let (width, height) = if node.tag() == "svg" {
            svg_size(node).unwrap_or((width, height))
        } else {
            (width, height)
        };

        let mut image = TreeImage {
            path,
            alt: alt.map(Box::from),
            embedded,
            offset: self.tree.text.len() as u32,
            width,
            height,
            is_svg: node.tag() == "svg",
            is_illustration: false,
            is_gaiji: node.attribute("class").is_some_and(|class| {
                class
                    .as_bytes()
                    .windows(5)
                    .any(|s| s.eq_ignore_ascii_case(b"gaiji"))
            }),
        };
        let (used_width, used_height) = fit_image(&style, &image, None, None);
        image.is_illustration = used_width.max(used_height) > ILLUSTRATION_EMS * style.font_size
            && used_width.min(used_height) > style.font_size;
        self.tree.images.push(image);

        Some(self.tree.images.len() as u32 - 1)
    }

    fn atom(&mut self, atom: Atom, parent: &Arc<Style>, mut state: Inherited) {
        if self.in_reading && !matches!(atom.kind, AtomKind::Outside(_)) {
            return;
        }

        state.shift += self.shift(&atom.style, parent, true);
        state.relative_offset = add(state.relative_offset, relative_offset(&atom.style));
        self.paragraph.atoms.push(atom);

        let index = self.paragraph.atoms.len() as u32;
        let mut buffer = [0; 4];
        self.push_text(
            OBJECT_REPLACEMENT.encode_utf8(&mut buffer),
            parent,
            state,
            index,
        );
    }

    fn ruby(&mut self, node: N, style: &Arc<Style>, state: Inherited, out: &mut Vec<Child>) {
        if self.in_reading {
            self.children(node, style, state, out);
            return;
        }

        if let (Some(sentences), Some(split_paragraphs)) =
            (self.sentences.take(), self.split_paragraphs)
        {
            self.split_before_ruby(node, style, state, out, sentences, split_paragraphs);
            return;
        }

        let mut base = self.tree.text.len() as u32;
        let group = base;
        let outer_lead = self.pending_lead;
        let mut has_box = false;
        let mut base_ends = Vec::new();
        let children: Vec<N> = node.children().collect();

        for (i, &child) in children.iter().enumerate() {
            if child.tag() == "rt" {
                let has_next_reading = children[i + 1..]
                    .iter()
                    .find(|sibling| sibling.is_element() && sibling.tag() != "rp")
                    .is_some_and(|sibling| sibling.tag() == "rt");
                let end = base_ends
                    .iter()
                    .copied()
                    .find(|&end| has_next_reading && end > base)
                    .unwrap_or(self.tree.text.len() as u32);
                let Some((reading_style, reading)) =
                    self.reading(child, state.relative_offset, out)
                else {
                    continue;
                };

                if end > base && !reading.is_empty() {
                    let base_trail = self.paragraph.spans.last().map_or(0.0, |span| span.trail);
                    self.paragraph.rubies.push(Ruby {
                        base: base..end,
                        reading,
                        parent_end: u32::MAX,
                        group,
                        has_box,
                        style: style.clone(),
                        reading_style,
                        outer_lead,
                        base_trail,
                    });
                }

                base = end;
                has_box = false;
            } else if let Some(text) = child.text() {
                self.text(text, style, state);
            } else if child.is_element() {
                let boxes = self.paragraph.boxes.len();
                self.element(child, style, state, out);
                has_box |= self.paragraph.boxes.len() > boxes;

                if child.tag() == "rb" {
                    base_ends.push(self.tree.text.len() as u32);
                }
            }
        }
    }

    fn split_before_ruby(
        &mut self,
        node: N,
        style: &Arc<Style>,
        state: Inherited,
        out: &mut Vec<Child>,
        mut sentences: Sentences,
        (sentences_per_paragraph, split_dialogue): (usize, bool),
    ) {
        let mut text = String::new();
        push_base(node, &mut text);

        let mut rest = text.as_str();
        let mut has_split = false;

        while let Some(at) = sentences.scan(rest, sentences_per_paragraph, split_dialogue) {
            (has_split, rest) = (true, &rest[at..]);
        }

        if has_split {
            let collapses = !matches!(style.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
            let leading_spaces = text.len()
                - text
                    .trim_start_matches(|ch: char| ch.is_ascii_whitespace())
                    .len();

            if collapses && leading_spaces > 0 {
                self.text(&text[..leading_spaces], style, state);
            }

            self.split_paragraph(out);
        }

        self.ruby(node, style, state, out);
        self.sentences = Some(sentences);
    }

    fn reading(
        &mut self,
        rt: N,
        relative_offset: (f32, f32),
        out: &mut Vec<Child>,
    ) -> Option<(Arc<Style>, Vec<Span>)> {
        let reading_style = (self.styler)(rt, false);
        let element = (self.element_index)(rt);
        self.tree.styles.push((element, reading_style.clone()));

        if reading_style.display == BoxDisplay::None {
            return None;
        }

        std::mem::swap(&mut self.tree.text, &mut self.tree.readings);

        let spans = std::mem::take(&mut self.paragraph.spans);
        let start = std::mem::replace(&mut self.paragraph.text.start, self.tree.text.len() as u32);

        self.in_reading = true;

        let lead = std::mem::take(&mut self.pending_lead);
        let undecorated = Inherited {
            element,
            decoration: 0,
            decoration_color: reading_style.color,
            underline_offset: None,
            decoration_thickness: None,
            shift: 0.0,
            relative_offset,
        };

        self.children(rt, &reading_style, undecorated, out);
        self.pending_lead = lead;
        self.in_reading = false;
        std::mem::swap(&mut self.tree.text, &mut self.tree.readings);
        self.paragraph.text.start = start;

        Some((
            reading_style,
            std::mem::replace(&mut self.paragraph.spans, spans),
        ))
    }

    fn text(&mut self, text: &str, style: &Arc<Style>, state: Inherited) {
        let start = self.tree.text.len();
        let at_start = start as u32 == self.paragraph.text.start;
        let out = &mut self.tree.text;

        match style.white_space {
            WhiteSpace::Normal | WhiteSpace::Nowrap => {
                let mut skips_space = at_start || out.ends_with('\n');
                for ch in text.chars() {
                    if ch.is_ascii_whitespace() {
                        if !skips_space && !out.ends_with(' ') {
                            out.push(' ');
                        }
                    } else {
                        out.push(ch);
                        skips_space = false;
                    }
                }
            }
            WhiteSpace::PreLine => {
                let mut skips_space = at_start || out.ends_with('\n');
                for ch in text.chars() {
                    match ch {
                        '\r' => {}
                        '\n' => {
                            if out.len() > start && out.ends_with(' ') {
                                out.pop();
                            }
                            out.push('\n');
                            skips_space = true;
                        }
                        ' ' | '\t' => {
                            if !skips_space && !out.ends_with(' ') {
                                out.push(' ');
                            }
                        }
                        _ => {
                            out.push(ch);
                            skips_space = false;
                        }
                    }
                }
            }
            WhiteSpace::Pre | WhiteSpace::PreWrap => {
                out.extend(text.chars().filter(|ch| *ch != '\r'))
            }
        }

        if self.tree.text[start..]
            .chars()
            .any(|ch| ch != ' ' && ch != '\n')
            && !self.in_reading
        {
            self.has_text = true;
        }

        if style.is_combined {
            self.tcy += 1;
        }

        let tcy = if style.is_combined { self.tcy } else { 0 };
        self.span(start as u32, style, state, 0, tcy);
    }

    fn push_text(&mut self, text: &str, style: &Arc<Style>, state: Inherited, atom: u32) {
        let start = self.tree.text.len() as u32;
        self.tree.text.push_str(text);
        self.span(start, style, state, atom, 0);
    }

    fn span(&mut self, start: u32, style: &Arc<Style>, state: Inherited, atom: u32, tcy: u32) {
        let end = self.tree.text.len() as u32;
        if end == start {
            return;
        }

        let lead = std::mem::take(&mut self.pending_lead);

        match self.paragraph.spans.last_mut() {
            Some(last)
                if lead == 0.0
                    && last.trail == 0.0
                    && atom == 0
                    && last.atom == 0
                    && last.tcy == tcy
                    && last.text.end == start
                    && last.element == state.element
                    && last.shift == state.shift
                    && last.relative_offset == state.relative_offset
                    && last.decoration == state.decoration
                    && last.decoration_color == state.decoration_color
                    && last.underline_offset == state.underline_offset
                    && last.decoration_thickness == state.decoration_thickness =>
            {
                last.text.end = end
            }
            _ => self.paragraph.spans.push(Span {
                text: start..end,
                style: style.clone(),
                element: state.element,
                tcy,
                shift: state.shift,
                relative_offset: state.relative_offset,
                decoration: state.decoration,
                decoration_color: state.decoration_color,
                underline_offset: state.underline_offset,
                decoration_thickness: state.decoration_thickness,
                atom,
                lead,
                trail: 0.0,
            }),
        }
    }

    fn shift(&mut self, style: &Style, parent: &Style, is_atom: bool) -> f32 {
        match style.vertical_align {
            VerticalAlign::Sub => -(parent.font_size / 5.0 + 1.0),
            VerticalAlign::Super => parent.font_size / 3.0 + 1.0,
            VerticalAlign::Length(length) => length.length,
            VerticalAlign::TextBottom if !style.contains_glyphs => {
                let (_, descent, half_leading, _) = (self.metrics)(style);
                (if is_atom { 0.0 } else { descent + half_leading }) - (self.metrics)(parent).1
            }
            VerticalAlign::TextTop if !style.contains_glyphs && !is_atom => {
                let (ascent, _, half_leading, _) = (self.metrics)(style);
                (self.metrics)(parent).0 - ascent - half_leading
            }
            VerticalAlign::Middle if !style.contains_glyphs && !is_atom => {
                let (ascent, descent, _, _) = (self.metrics)(style);
                (descent - ascent + (self.metrics)(parent).3) / 2.0
            }
            _ => 0.0,
        }
    }
}

fn split_block(block: BlockBox, splits: &[u32]) -> Vec<BlockBox> {
    let (style, element) = (block.style.clone(), block.element);
    let mut parts = vec![block];
    for child in std::mem::take(&mut parts[0].children) {
        if matches!(child, Child::Paragraph(k) if splits.contains(&k))
            && !parts.last().unwrap().children.is_empty()
        {
            let style = Arc::new(Style {
                text_indent: Length::Px(0.0),
                ..(*style).clone()
            });
            parts.push(BlockBox {
                style,
                element,
                kind: BoxKind::Flow,
                children: Vec::new(),
            });
        }

        parts.last_mut().unwrap().children.push(child);
    }

    parts
}

fn relative_offset(style: &Style) -> (f32, f32) {
    if !style.relative {
        return (0.0, 0.0);
    }

    let [top, right, bottom, left] = style.inset;
    let (x, y) = (
        left.or(right.map(|right| -right)).unwrap_or(0.0),
        top.or(bottom.map(|bottom| -bottom)).unwrap_or(0.0),
    );

    if style.vertical { (y, x) } else { (x, -y) }
}

fn add(offset: (f32, f32), other: (f32, f32)) -> (f32, f32) {
    (offset.0 + other.0, offset.1 + other.1)
}

pub fn resolve(base: &str, href: &str) -> String {
    let href = href.split(['#', '?']).next().unwrap();
    let mut segments: Vec<String> = if href.starts_with('/') {
        Vec::new()
    } else {
        base.split('/').map(str::to_string).collect()
    };
    segments.pop();

    for segment in href.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            _ => segments.push(percent_decode(segment)),
        }
    }

    segments.join("/")
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut k = 0;
    while k < bytes.len() {
        let decoded = (bytes[k] == b'%')
            .then(|| {
                text.get(k + 1..k + 3)
                    .and_then(|digits| u8::from_str_radix(digits, 16).ok())
            })
            .flatten();

        match decoded {
            Some(byte) => {
                out.push(byte);
                k += 3;
            }
            None => {
                out.push(bytes[k]);
                k += 1;
            }
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}

pub fn fit_image(
    style: &Style,
    image: &TreeImage,
    containing_width: Option<f32>,
    containing_height: Option<f32>,
) -> (f32, f32) {
    if image.width == 0.0 && image.height == 0.0 {
        return (0.0, 0.0);
    }

    let size = |which: u8, containing: Option<f32>| match style.size[which as usize]? {
        Length::Px(px) => Some(px),
        Length::Percent(percent) => containing.map(|containing| containing * percent / 100.0),
    };
    let (max_width, max_height) = (
        size(MAX_WIDTH, containing_width).unwrap_or(f32::INFINITY),
        size(MAX_HEIGHT, containing_height).unwrap_or(f32::INFINITY),
    );
    let (min_width, min_height) = (
        size(MIN_WIDTH, containing_width).unwrap_or(0.0),
        size(MIN_HEIGHT, containing_height).unwrap_or(0.0),
    );
    let ratio = image.width / image.height;

    match (
        size(WIDTH, containing_width),
        size(HEIGHT, containing_height),
    ) {
        (Some(width), Some(height)) => (
            width.min(max_width).max(min_width),
            height.min(max_height).max(min_height),
        ),
        (Some(width), None) => {
            let width = width.min(max_width).max(min_width);
            (width, (width / ratio).min(max_height).max(min_height))
        }
        (None, Some(height)) => {
            let height = height.min(max_height).max(min_height);
            ((height * ratio).min(max_width).max(min_width), height)
        }
        (None, None) => {
            let scale = (max_width / image.width)
                .min(max_height / image.height)
                .min(1.0)
                .max(min_width / image.width)
                .max(min_height / image.height);
            (image.width * scale, image.height * scale)
        }
    }
}
