pub mod book_css;
pub mod chapter_text;
pub mod count;
mod embedded;
pub mod epub;
mod fonts;
pub mod image_size;
pub mod reader;
pub mod search;

use std::borrow::Cow;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use roxmltree::{Document, Node, ParsingOptions};
use rustc_hash::FxHashMap;
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::css;
use crate::css::cascade::Rules;
use crate::css::dom::Dom;
use crate::font::Fonts;
use crate::layout;
use crate::settings::{self, Settings};
use crate::stats::{Stage, Stats, Unsupported};
use crate::style::{BoxDisplay, Style, StyleCache};
use crate::tree::{self, Tree};
use count::Counts;
use image_size::read_image_size;

const ENTITIES: &[(&str, char)] = &[
    ("nbsp", '\u{a0}'),
    ("copy", '©'),
    ("reg", '®'),
    ("trade", '™'),
    ("hellip", '…'),
    ("mdash", '—'),
    ("ndash", '–'),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("laquo", '«'),
    ("raquo", '»'),
    ("middot", '·'),
    ("bull", '•'),
    ("times", '×'),
    ("divide", '÷'),
    ("yen", '¥'),
    ("deg", '°'),
    ("plusmn", '±'),
    ("sect", '§'),
    ("para", '¶'),
    ("emsp", '\u{2003}'),
    ("ensp", '\u{2002}'),
    ("thinsp", '\u{2009}'),
    ("zwj", '\u{200d}'),
    ("zwnj", '\u{200c}'),
    ("shy", '\u{ad}'),
    ("hearts", '♥'),
    ("larr", '←'),
    ("rarr", '→'),
    ("uarr", '↑'),
    ("darr", '↓'),
    ("eacute", 'é'),
    ("egrave", 'è'),
    ("aacute", 'á'),
    ("agrave", 'à'),
    ("ouml", 'ö'),
    ("uuml", 'ü'),
    ("auml", 'ä'),
    ("szlig", 'ß'),
    ("ccedil", 'ç'),
    ("ntilde", 'ñ'),
];

pub fn replace_entities(text: &str) -> Cow<'_, str> {
    chapter_text::xml_markup(text)
}

#[derive(Clone, Copy, PartialEq)]
enum Destination {
    Xml,
    Text,
}

fn character_reference(name: &str) -> Option<char> {
    let number = name.strip_prefix('#')?;
    let (digits, radix) = match number.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16),
        None => (number, 10),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let ch = u32::from_str_radix(digits, radix)
        .ok()
        .and_then(char::from_u32);
    Some(match ch {
        Some(c @ ('\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..)) => c,
        _ => char::REPLACEMENT_CHARACTER,
    })
}

fn entities(text: &str, destination: Destination) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let end = rest
            .bytes()
            .position(|byte| !(byte.is_ascii_alphanumeric() || byte == b'#'))
            .unwrap_or(rest.len());
        let name = &rest[..end];
        let value = if rest[end..].starts_with(';') {
            match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if name.starts_with('#') => character_reference(name),
                _ => ENTITIES
                    .iter()
                    .find(|(known, _)| *known == name)
                    .map(|&(_, ch)| ch),
            }
        } else {
            None
        };
        let Some(ch) = value else {
            out.push_str(if destination == Destination::Xml {
                "&amp;"
            } else {
                "&"
            });
            continue;
        };
        if destination == Destination::Xml
            && name.starts_with('#')
            && ch != char::REPLACEMENT_CHARACTER
        {
            out.push_str("&#");
            if let Some(hex) = name.strip_prefix("#X") {
                out.push('x');
                out.push_str(hex);
            } else {
                out.push_str(&name[1..]);
            }
            out.push(';');
        } else if destination == Destination::Xml {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                '\n' => out.push_str("&#10;"),
                '\r' => out.push_str("&#13;"),
                '\t' => out.push_str("&#9;"),
                _ => out.push(ch),
            }
        } else {
            out.push(ch);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

type ResourceLoader = Box<dyn FnMut(&str) -> Option<Vec<u8>> + Send>;

enum Source {
    Documents(ResourceLoader),
    Epub(Box<epub::Epub>),
    Files,
}

pub struct Store {
    source: Source,
    image_sizes: FxHashMap<String, Option<(u32, u32)>>,
    fonts: fonts::FontFiles,
}

impl Store {
    pub fn files() -> Store {
        Store {
            source: Source::Files,
            image_sizes: FxHashMap::default(),
            fonts: Default::default(),
        }
    }

    pub fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        match &mut self.source {
            Source::Epub(book) => book.read(path),
            Source::Files => std::fs::read(path).ok(),
            Source::Documents(read) => read(path),
        }
    }

    pub fn text(&mut self, path: &str) -> Option<String> {
        Some(epub::decode(&self.read(path)?))
    }
}

impl tree::Resources for Store {
    fn image_size(&mut self, path: &str) -> Option<(u32, u32)> {
        if let Some(size) = self.image_sizes.get(path) {
            return *size;
        }

        let size = match &mut self.source {
            Source::Epub(book) => book.open_file(path).and_then(read_image_size),
            Source::Documents(read) => {
                read(path).and_then(|bytes| read_image_size(bytes.as_slice()))
            }
            Source::Files => File::open(path)
                .ok()
                .map(BufReader::new)
                .and_then(read_image_size),
        };
        self.image_sizes.insert(path.to_string(), size);

        size
    }
}

struct BookSheet {
    path: Option<Box<str>>,
    sheet: Arc<css::sheet::Sheet>,
    has_size_limit: bool,
    #[cfg(feature = "tools")]
    text: String,
}

impl BookSheet {
    fn new(text: &str, limits: Option<&settings::Limits>) -> (BookSheet, Vec<String>) {
        let (sheet, has_size_limit) = match limits {
            Some(limits) => book_css::parse_sheet(text, limits),
            None => (css::sheet::Sheet::parse(text), false),
        };
        let imports = sheet.imports.clone();
        let sheet = BookSheet {
            path: None,
            sheet: Arc::new(sheet),
            has_size_limit,
            #[cfg(feature = "tools")]
            text: text.to_string(),
        };
        (sheet, imports)
    }
}

const KEPT_RULE_SETS: usize = 2;

struct RuleSet {
    key: String,
    rules: Arc<Rules>,
    sheets: Vec<Arc<BookSheet>>,
}

struct Sheets {
    limits: settings::Limits,
    device: css::sheet::Device,
    ua: Arc<css::sheet::Sheet>,
    reader: Arc<css::sheet::Sheet>,
    extra: Vec<Arc<BookSheet>>,
    parsed: FxHashMap<String, Vec<Arc<BookSheet>>>,
    rules: Vec<RuleSet>,
    unread: Unsupported,
}

impl Sheets {
    fn new(settings: &Settings, extra: &[String]) -> Sheets {
        Sheets {
            limits: settings.limits(),
            device: settings.device(),
            ua: Arc::new(css::sheet::Sheet::parse(settings::UA_CSS)),
            reader: Arc::new(settings.reader_sheet()),
            extra: extra
                .iter()
                .map(|text| Arc::new(BookSheet::new(text, None).0))
                .collect(),
            parsed: FxHashMap::default(),
            rules: Vec::new(),
            unread: Unsupported::default(),
        }
    }

    fn load_file(&mut self, store: &mut Store, path: &str, depth: u32) -> Vec<Arc<BookSheet>> {
        if let Some(sheets) = self.parsed.get(path) {
            return sheets.clone();
        }

        let mut sheets = Vec::new();
        if let (Some(text), true) = (store.text(path), depth < 8) {
            let (mut sheet, imports) = BookSheet::new(&text, Some(&self.limits));
            sheet.path = Some(path.into());
            for import in &imports {
                sheets.extend(self.load_file(store, &tree::resolve(path, import), depth + 1));
            }
            sheets.push(Arc::new(sheet));
        } else {
            self.unread
                .add(|| "stylesheet that could not be read".into());
        }

        self.parsed.insert(path.to_string(), sheets.clone());

        sheets
    }

    fn find(
        &mut self,
        store: &mut Store,
        html: roxmltree::Node,
        document_path: &str,
    ) -> (String, Vec<Arc<BookSheet>>) {
        let mut key = String::new();
        let mut sheets = Vec::new();
        for node in html.descendants().filter(|node| node.is_element()) {
            let rel = node.attribute("rel").unwrap_or("");
            if let (true, true, Some(href)) = (
                node.has_tag_name("link"),
                rel.eq_ignore_ascii_case("stylesheet"),
                node.attribute("href"),
            ) {
                let path = tree::resolve(document_path, href);
                key.push_str(&path);
                key.push('\n');
                sheets.extend(self.load_file(store, &path, 0));
            } else if node.has_tag_name("style") {
                let text: String = node.children().filter_map(|child| child.text()).collect();
                if !self.parsed.contains_key(&text) {
                    let sheet = Arc::new(BookSheet::new(&text, None).0);
                    self.parsed.insert(text.clone(), vec![sheet]);
                }

                sheets.extend(self.parsed[&text].iter().cloned());
                key.push_str(&text);
                key.push('\n');
            }
        }

        (key, sheets)
    }

    fn clear_unused_caches(&self) {
        for set in &self.rules[..self.rules.len() - 1] {
            set.rules.clear_caches();
        }
    }

    fn rules_for(&mut self, key: &str, sheets: &[Arc<BookSheet>]) -> Arc<Rules> {
        if let Some(index) = self.rules.iter().position(|set| set.key == key) {
            let set = self.rules.remove(index);
            let rules = set.rules.clone();
            self.rules.push(set);
            self.clear_unused_caches();
            return rules;
        }

        let author: Vec<&Arc<BookSheet>> = sheets.iter().chain(&self.extra).collect();
        let all = [(css::sheet::Origin::UserAgent, self.ua.clone())]
            .into_iter()
            .chain(
                author
                    .iter()
                    .map(|sheet| (css::sheet::Origin::Author, sheet.sheet.clone())),
            )
            .chain([(css::sheet::Origin::Author, self.reader.clone())])
            .collect();
        let rules = Arc::new(Rules::new(all));
        self.rules.push(RuleSet {
            key: key.to_string(),
            rules: rules.clone(),
            sheets: sheets.to_vec(),
        });

        self.clear_unused_caches();
        if self.rules.len() > KEPT_RULE_SETS {
            self.rules.remove(0);
            let kept = &self.rules;
            self.parsed.retain(|_, sheets| {
                sheets.iter().all(|sheet| {
                    kept.iter()
                        .any(|set| set.sheets.iter().any(|used| Arc::ptr_eq(used, sheet)))
                })
            });
        }

        rules
    }
}

pub struct Book {
    pub store: Store,
    sheets: Sheets,
    split_paragraphs: Option<(usize, bool)>,
    last_text: (usize, String),
    pub spine: Vec<String>,
    pub toc: Vec<(String, usize, Option<String>)>,
    unparsed_documents: Unsupported,
}

#[derive(Default)]
pub struct LoadedSpineItem {
    pub tree: Tree,
    pub counts: Counts,
    pub stats: Stats,
}

impl LoadedSpineItem {
    pub fn fragment_position(&self, fragment: &str) -> Option<usize> {
        self.tree
            .anchors
            .iter()
            .find(|(name, _)| name == fragment)
            .map(|&(_, offset)| self.counts.count_before(offset))
    }

    pub fn image_positions(&self) -> Vec<usize> {
        self.tree
            .images
            .iter()
            .map(|image| {
                if image.is_inline() {
                    usize::MAX
                } else {
                    self.counts.count_before(image.offset)
                }
            })
            .collect()
    }
}

impl Book {
    pub fn open(path: &Path, settings: &Settings, extra: Vec<String>) -> Result<Book, String> {
        if path
            .extension()
            .is_some_and(|extension| extension == "epub")
        {
            return Ok(Book::from_epub(epub::Epub::open(path)?, settings, extra));
        }

        let name = path.to_string_lossy().replace('\\', "/");
        Ok(Book::new(
            Store::files(),
            vec![name.clone()],
            vec![(name, 0, None)],
            settings,
            extra,
        ))
    }

    pub fn from_epub(book: epub::Epub, settings: &Settings, extra: Vec<String>) -> Book {
        let (spine, toc) = (book.spine.clone(), book.toc.clone());
        let store = Store {
            source: Source::Epub(Box::new(book)),
            image_sizes: FxHashMap::default(),
            fonts: Default::default(),
        };

        Book::new(store, spine, toc, settings, extra)
    }

    fn new(
        store: Store,
        spine: Vec<String>,
        toc: Vec<(String, usize, Option<String>)>,
        settings: &Settings,
        extra: Vec<String>,
    ) -> Book {
        let sheets = Sheets::new(settings, &extra);
        let split_paragraphs = settings
            .is_paragraph_mode()
            .then_some((settings.sentences_per_paragraph, settings.split_dialogue));

        Book {
            store,
            sheets,
            split_paragraphs,
            last_text: (usize::MAX, String::new()),
            spine,
            toc,
            unparsed_documents: Unsupported::default(),
        }
    }

    #[cfg(feature = "tools")]
    pub fn unsupported(&self) -> impl Iterator<Item = &str> {
        self.sheets
            .unread
            .iter()
            .chain(self.unparsed_documents.iter())
    }

    #[cfg(feature = "tools")]
    pub fn sheet_texts(&self) -> Vec<&str> {
        let mut seen = rustc_hash::FxHashSet::default();
        self.sheets
            .extra
            .iter()
            .chain(self.sheets.parsed.values().flatten())
            .filter(|sheet| seen.insert(Arc::as_ptr(sheet)))
            .map(|sheet| sheet.text.as_str())
            .collect()
    }

    pub fn epub(&self) -> Option<&epub::Epub> {
        match &self.store.source {
            Source::Epub(book) => Some(book),
            Source::Files | Source::Documents(_) => None,
        }
    }

    pub fn epub_mut(&mut self) -> Option<&mut epub::Epub> {
        match &mut self.store.source {
            Source::Epub(book) => Some(book),
            Source::Files | Source::Documents(_) => None,
        }
    }

    pub fn restyle(&mut self, settings: &Settings) {
        let sheets = &mut self.sheets;
        sheets.limits = settings.limits();
        sheets.reader = Arc::new(settings.reader_sheet());
        sheets
            .parsed
            .retain(|_, sheets| sheets.iter().all(|sheet| !sheet.has_size_limit));
        sheets.rules.clear();
        sheets.device = settings.device();
        self.split_paragraphs = settings
            .is_paragraph_mode()
            .then_some((settings.sentences_per_paragraph, settings.split_dialogue));
    }

    pub fn image_bytes(&mut self, tree: &Tree, image: u32) -> Option<Vec<u8>> {
        self.image_data(tree, image).map(|(bytes, _)| bytes)
    }

    fn image_data(&mut self, tree: &Tree, image: u32) -> Option<(Vec<u8>, bool)> {
        let image = tree.image(image)?;
        let mut bytes = match &image.embedded {
            Some(data) => data.to_vec(),
            None => self.store.read(&image.path)?,
        };
        let is_svg = crate::svg::svg_prefix(&bytes);
        if is_svg {
            bytes = embedded::with_resources(bytes, &image.path, &mut self.store);
        }
        Some((bytes, is_svg))
    }

    pub fn decoded_image(
        &mut self,
        tree: &Tree,
        image: u32,
        grey: bool,
    ) -> Option<image::DynamicImage> {
        let (bytes, is_svg) = self.image_data(tree, image)?;
        if grey && let Some(pixels) = decode_grey_jpeg(&bytes) {
            return Some(image::DynamicImage::ImageLuma8(pixels));
        }

        let pixels = if is_svg {
            crate::svg::decode(&bytes)?
        } else if bytes.get(4..8) == Some(b"ftyp") {
            crate::platform::decode_image(&bytes)?
        } else {
            image::load_from_memory(&bytes).ok()?.to_rgba8()
        };
        Some(image::DynamicImage::ImageRgba8(pixels))
    }

    pub fn load_spine_item(
        &mut self,
        spine_index: usize,
        fonts: &mut Fonts,
    ) -> Option<LoadedSpineItem> {
        let path = self.spine.get(spine_index)?.clone();
        let timer = Stats::start();

        if self.last_text.0 != spine_index {
            self.last_text = (spine_index, self.store.text(&path).unwrap_or_default());
        }

        let mut read_timing = Stats::default();
        read_timing.stop(Stage::Parse, timer);

        let text = std::mem::take(&mut self.last_text.1);
        let loaded = self.load_document(&path, &text, fonts);

        self.last_text.1 = text;

        loaded.map(|mut loaded| {
            loaded.stats.add(&read_timing);
            loaded
        })
    }

    pub fn load_document(
        &mut self,
        name: &str,
        text: &str,
        fonts: &mut Fonts,
    ) -> Option<LoadedSpineItem> {
        let mut stats = Stats::default();
        let timer = Stats::start();
        let text = replace_entities(text);
        let document = match Document::parse_with_options(
            &text,
            ParsingOptions {
                allow_dtd: true,
                ..ParsingOptions::default()
            },
        ) {
            Ok(document) => document,
            Err(error) => {
                self.unparsed_documents
                    .add(|| format!("document that could not be parsed: {error}"));
                return None;
            }
        };
        let html = document.root_element();
        let mut element_indices = vec![0; document.descendants().len() + 1];
        let mut count = 0;
        for node in document.descendants() {
            element_indices[node.id().get_usize()] = count;
            count += node.is_element() as u32;
        }

        let part = Stats::start();
        let (key, sheets) = self.sheets.find(&mut self.store, html, name);
        stats.stop(Stage::Sheets, part);
        let part = Stats::start();
        let rules = self.sheets.rules_for(&key, &sheets);
        let extra = self.sheets.extra.clone();
        let families = fonts::DocumentFonts::new(name, sheets.iter().chain(&extra));
        stats.stop(Stage::Rules, part);
        stats.stop(Stage::Parse, timer);

        let timer = Stats::start();
        let element_index = |node: roxmltree::Node| element_indices[node.id().get_usize()];
        let part = Stats::start();
        let (dom, ids) = chapter_dom(html);
        stats.stop(Stage::Dom, part);
        let tree = self.build_engine_tree(
            name,
            html,
            dom,
            &|node: roxmltree::Node| ids[node.id().get_usize()],
            &rules,
            &families,
            fonts,
            &element_index,
            &mut stats,
        );
        let counts = Counts::new(&tree.text, &tree.hidden_text);
        stats.stop(Stage::Cascade, timer);

        Some(LoadedSpineItem {
            tree,
            counts,
            stats,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn build_engine_tree<'s, N: tree::DocumentNode<'s>>(
        &mut self,
        name: &str,
        html: N,
        mut dom: Dom,
        dom_id: &dyn Fn(N) -> Option<usize>,
        rules: &Rules,
        families: &fonts::DocumentFonts,
        fonts: &mut Fonts,
        element_index: &dyn Fn(N) -> u32,
        stats: &mut Stats,
    ) -> Tree {
        let part = Stats::start();
        let widths = FxHashMap::default();
        let mut cascade = css::cascade::Cascade::new(rules, self.sheets.device, &widths);
        cascade.computes_pseudos = false;
        let mut styles = cascade.style_dom(&dom);
        let mut converted = StyleCache::default();
        let mut resolve = |style: &mut Style| families.resolve(style, &mut self.store, fonts);
        let book_styles: Vec<Option<Arc<Style>>> = styles
            .iter()
            .map(|styled| converted.convert(styled.as_ref(), &mut resolve))
            .collect();
        let images: Vec<usize> = (0..dom.nodes.len())
            .filter(|&id| dom.tag(id) == "img")
            .collect();
        let mut changes = Vec::with_capacity(images.len());
        for &id in &images {
            let with_class = match dom.nodes[id]
                .element()
                .and_then(|element| element.attribute("class"))
            {
                Some(class) => format!("{class} {}", tree::BLOCK_IMAGE),
                None => tree::BLOCK_IMAGE.to_string(),
            };
            dom.set_attribute(id, "class", with_class);
            changes.push((id, css::restyle::Change::Class(tree::BLOCK_IMAGE.into())));
        }
        cascade.restyle(&dom, &mut styles, &changes);
        let illustration_styles: FxHashMap<usize, Option<Arc<Style>>> = images
            .into_iter()
            .map(|id| (id, converted.convert(styles[id].as_ref(), &mut resolve)))
            .collect();
        drop((cascade, styles, dom, converted));
        stats.stop(Stage::Styling, part);

        self.build_tree(
            name,
            html,
            &book_styles,
            &illustration_styles,
            dom_id,
            fonts,
            element_index,
            stats,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_tree<'s, N: tree::DocumentNode<'s>>(
        &mut self,
        name: &str,
        html: N,
        book_styles: &[Option<Arc<Style>>],
        illustration_styles: &FxHashMap<usize, Option<Arc<Style>>>,
        dom_id: &dyn Fn(N) -> Option<usize>,
        fonts: &mut Fonts,
        element_index: &dyn Fn(N) -> u32,
        stats: &mut Stats,
    ) -> Tree {
        let hidden = Arc::new(Style {
            display: crate::style::BoxDisplay::None,
            ..Style::initial()
        });
        let mut compute_style = |node: N, is_illustration: bool| {
            let id = dom_id(node);
            let style = match is_illustration {
                false => id.and_then(|id| book_styles[id].clone()),
                true => id.and_then(|id| illustration_styles.get(&id).cloned().flatten()),
            };
            style.unwrap_or_else(|| hidden.clone())
        };
        let mut metrics = |style: &Style| {
            let stack = fonts.stack_id_arc(&style.family, style.weight);
            layout::metrics(&fonts.faces[fonts.primary_face(stack) as usize], style)
        };
        let mut builder = tree::TreeBuilder::new(
            &mut compute_style,
            &mut self.store,
            name,
            element_index,
            &mut metrics,
        );
        builder.split_paragraphs = self.split_paragraphs;

        let part = Stats::start();
        let tree = builder.build(html);
        stats.stop(Stage::Tree, part);

        tree
    }
}

fn decode_grey_jpeg(bytes: &[u8]) -> Option<image::GrayImage> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let pixels = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    image::GrayImage::from_raw(width as u32, height as u32, pixels)
}

const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

impl<'a> tree::DocumentNode<'a> for Node<'a, '_> {
    fn tag(self) -> &'a str {
        self.tag_name().name()
    }

    fn is_element(self) -> bool {
        Node::is_element(&self)
    }

    fn text(self) -> Option<&'a str> {
        Node::text(&self).filter(|_| self.is_text())
    }

    fn attribute(self, name: &str) -> Option<&'a str> {
        Node::attribute(&self, name)
    }

    fn in_text(self, mut display: impl FnMut(Self) -> BoxDisplay) -> bool {
        [true, false].into_iter().any(|forward| {
            let mut node = self;
            loop {
                let sibling = if forward {
                    node.next_sibling()
                } else {
                    node.prev_sibling()
                };
                let Some(next) = sibling else {
                    let Some(parent) = node.parent_element() else {
                        return false;
                    };
                    if display(parent) != BoxDisplay::Inline {
                        return false;
                    }
                    node = parent;
                    continue;
                };
                node = next;
                while node.is_element() {
                    match display(node) {
                        BoxDisplay::None => break,
                        BoxDisplay::Block => return false,
                        _ if node.has_tag_name("br") => return false,
                        _ => {}
                    }
                    let child = if forward {
                        node.first_child()
                    } else {
                        node.last_child()
                    };
                    let Some(child) = child else { break };
                    node = child;
                }
                if node.is_text() && node.text().is_some_and(|text| !text.trim().is_empty()) {
                    return true;
                }
            }
        })
    }

    fn wrapped_image(self) -> Option<&'a str> {
        embedded::wrapped_image(self)
    }

    fn embedded_image(self, href: Option<&str>) -> Option<tree::EmbeddedImage> {
        match href {
            Some(url) => embedded::data_image(url),
            None => embedded::svg(self),
        }
    }

    #[cfg(feature = "tools")]
    fn lang(self) -> Option<&'a str> {
        Node::attribute(&self, ("http://www.w3.org/XML/1998/namespace", "lang"))
            .or(Node::attribute(&self, "lang"))
    }

    #[cfg(feature = "tools")]
    fn parent(self) -> Option<Self> {
        self.parent_element()
    }

    fn children(self) -> impl Iterator<Item = Self> {
        Node::children(&self)
    }
}

pub fn chapter_dom<'a>(html: roxmltree::Node<'a, '_>) -> (Dom<'a>, Vec<Option<usize>>) {
    let count = html.document().descendants().len();
    let mut dom = Dom::with_capacity(count);
    let mut ids = vec![None; count];
    add_node(&mut dom, &mut ids, html, 0);
    (dom, ids)
}

fn add_node<'a>(
    dom: &mut Dom<'a>,
    ids: &mut [Option<usize>],
    node: roxmltree::Node<'a, '_>,
    parent: usize,
) {
    let id = if let Some(text) = node.text().filter(|_| node.is_text()) {
        dom.add_text(parent, text)
    } else if node.is_element() {
        let id = dom.add_element(parent, node.tag_name().name());
        add_attributes(dom, id, node);
        for child in node.children() {
            add_node(dom, ids, child, id);
        }
        id
    } else {
        return;
    };
    ids[node.id().get() as usize] = Some(id);
}

fn add_attributes<'a>(dom: &mut Dom<'a>, id: usize, node: roxmltree::Node<'a, '_>) {
    for attribute in node
        .attributes()
        .filter(|attribute| attribute.namespace().is_none())
    {
        dom.set_attribute(id, attribute.name(), attribute.value());
    }
    for attribute in node
        .attributes()
        .filter(|attribute| attribute.namespace().is_some())
    {
        let is_xml_lang =
            attribute.namespace() == Some(XML_NAMESPACE) && attribute.name() == "lang";
        let is_taken = dom.nodes[id]
            .element()
            .is_some_and(|element| element.attribute(attribute.name()).is_some());
        if is_xml_lang || !is_taken {
            dom.set_attribute(id, attribute.name(), attribute.value());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_wrappers_prefer_unqualified_href_to_xlink() {
        for (attributes, expected) in [
            (r#"l:href="old" href="new""#, "new"),
            (r#"href="new" l:href="old""#, "new"),
            (r#"l:href="old""#, "old"),
        ] {
            let source = format!(
                r#"<svg xmlns:l="http://www.w3.org/1999/xlink"><image {attributes}/></svg>"#
            );
            let doc = Document::parse(&source).unwrap();
            assert_eq!(embedded::wrapped_image(doc.root_element()), Some(expected));
        }
    }

    #[test]
    fn extracted_svg_keeps_inherited_element_and_attribute_namespaces() {
        let html = r#"<body xmlns:s="http://www.w3.org/2000/svg" xmlns:l="http://www.w3.org/1999/xlink">
            <s:svg viewBox="0 0 40 20" data-title="a > b"><s:image l:href="a.png"/><s:path d="M1 1L2 2"/></s:svg>
        </body>"#;
        let doc = Document::parse(html).unwrap();
        let svg = embedded::svg(doc.root_element().first_element_child().unwrap()).unwrap();
        let xml = Document::parse(std::str::from_utf8(&svg.bytes).unwrap()).unwrap();
        let root = xml.root_element();
        assert!(root.has_tag_name(("http://www.w3.org/2000/svg", "svg")));
        assert_eq!(root.attribute("data-title"), Some("a > b"));
        let image = root.first_element_child().unwrap();
        assert_eq!(
            image.attribute(("http://www.w3.org/1999/xlink", "href")),
            Some("a.png")
        );
        assert!(
            image
                .next_sibling_element()
                .unwrap()
                .has_tag_name(("http://www.w3.org/2000/svg", "path"))
        );
    }

    #[test]
    fn a_chapter_becomes_a_dom_with_every_element_attribute_and_text() {
        let xml = concat!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" lang="en" xml:lang="ja">"#,
            r#"<body class="a b"><p id="x" epub:type="chapter">本<ruby>文<rt>ぶん</rt></ruby></p><!-- note --></body></html>"#,
        );
        let document = Document::parse(xml).unwrap();
        let (dom, ids) = chapter_dom(document.root_element());

        let dom_node = |node: roxmltree::Node| &dom.nodes[ids[node.id().get() as usize].unwrap()];
        let element = |tag: &str| {
            let node = document
                .descendants()
                .find(|node| node.has_tag_name(tag))
                .unwrap();
            dom_node(node).element().unwrap()
        };

        assert_eq!(element("html").attribute("lang"), Some("ja"));
        assert_eq!(element("body").classes().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(element("p").attribute("id"), Some("x"));
        assert_eq!(element("p").attribute("type"), Some("chapter"));
        assert_eq!(&*element("rt").name, "rt");

        let texts: Vec<&str> = dom
            .nodes
            .iter()
            .filter_map(|node| match &node.kind {
                crate::css::dom::Kind::Text(text) => Some(&**text),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["本", "文", "ぶん"]);
        assert_eq!(
            dom.nodes[0].children().collect::<Vec<_>>(),
            [ids[document.root_element().id().get() as usize].unwrap()]
        );
    }
}
