use serde::Deserialize;
use serde_json::Value;
use std::borrow::Borrow;

use super::FxHashMap;
use super::content::{ContentElement, ContentNode, GlossItem, ImageData, STYLE_PROPERTIES};
use super::mining::DictionaryMedia;
use crate::css::dom::Dom;

const KANJI_RANGES: &[(u32, u32)] = &[(0x4e00, 0x9fff), (0x3400, 0x4dbf), (0xf900, 0xfaff)];
const JAPANESE_RANGES: &[(u32, u32)] = &[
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

fn is_in_ranges(ranges: &[(u32, u32)], ch: char) -> bool {
    ranges
        .iter()
        .any(|&(min, max)| (min..=max).contains(&(ch as u32)))
}

fn is_japanese_char(ch: char) -> bool {
    let cp = ch as u32;
    if cp < 0x3000 {
        return false;
    }
    if (0x3040..=0x30ff).contains(&cp) || (0x4e00..=0x9fff).contains(&cp) {
        return true;
    }
    is_in_ranges(JAPANESE_RANGES, ch)
}

fn language_from_text(text: &str) -> Option<&'static str> {
    if text.is_ascii() {
        return None;
    }
    if text.chars().any(is_japanese_char) {
        Some("ja")
    } else if text.chars().any(|ch| {
        let cp = ch as u32;
        cp >= 0x3005
            && (is_in_ranges(KANJI_RANGES, ch)
                || cp == 0x3005
                || (0x3100..=0x312f).contains(&cp)
                || (0x31a0..=0x31bf).contains(&cp))
    }) {
        Some("zh")
    } else {
        None
    }
}

fn data_attribute_name(key: &str) -> Option<String> {
    let mut chars = key.chars();
    let mut name = String::with_capacity(key.len() + 2);
    name.push_str("sc");
    if let Some(first) = chars.next() {
        for upper in first.to_uppercase() {
            name.push(upper);
        }
        name.push_str(chars.as_str());
    }

    if name
        .as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'-' && pair[1].is_ascii_lowercase())
    {
        return None;
    }

    let mut out = String::with_capacity(name.len() + 8);
    out.push_str("data-");
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }

    Some(out)
}

fn sc_class(tag: &str) -> &'static str {
    match tag {
        "br" => "gloss-sc-br",
        "ruby" => "gloss-sc-ruby",
        "rt" => "gloss-sc-rt",
        "rp" => "gloss-sc-rp",
        "table" => "gloss-sc-table",
        "thead" => "gloss-sc-thead",
        "tbody" => "gloss-sc-tbody",
        "tfoot" => "gloss-sc-tfoot",
        "tr" => "gloss-sc-tr",
        "th" => "gloss-sc-th",
        "td" => "gloss-sc-td",
        "div" => "gloss-sc-div",
        "span" => "gloss-sc-span",
        "ol" => "gloss-sc-ol",
        "ul" => "gloss-sc-ul",
        "li" => "gloss-sc-li",
        "details" => "gloss-sc-details",
        "summary" => "gloss-sc-summary",
        _ => "",
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct GlossaryEntry {
    pub dictionary: String,
    pub content: String,
    pub definition_tags: String,
    pub term_tags: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TransformGroup {
    pub name: String,
    pub description: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Frequency {
    pub value: i64,
    pub display_value: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FrequencyEntry {
    pub dictionary: String,
    pub frequencies: Vec<Frequency>,
}

#[derive(Deserialize, Clone, PartialEq)]
#[serde(untagged)]
pub enum PitchPosition {
    Pattern(String),
    Downstep(i64),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pitch {
    pub position: PitchPosition,
    #[serde(default)]
    pub nasal: Vec<i64>,
    #[serde(default)]
    pub devoice: Vec<i64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PitchEntry {
    pub dictionary: String,
    pub pitches: Vec<Pitch>,
    pub transcriptions: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LookupResult {
    pub expression: String,
    pub reading: String,
    pub matched: String,
    pub deinflection_trace: Vec<TransformGroup>,
    pub deinflection_trace_rows: Vec<Vec<TransformGroup>>,
    pub glossaries: Vec<GlossaryEntry>,
    pub frequencies: Vec<FrequencyEntry>,
    pub pitches: Vec<PitchEntry>,
    pub rules: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct KanjiEntry {
    pub dict_name: String,
    pub onyomi: String,
    pub kunyomi: String,
    pub meanings: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct KanjiResult {
    pub character: String,
    pub entries: Vec<KanjiEntry>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Default)]
pub enum CollapseMode {
    #[default]
    #[serde(rename = "Expand All")]
    ExpandAll,
    #[serde(rename = "Collapse All")]
    CollapseAll,
    Custom,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PopupSettings {
    pub collapse_mode: CollapseMode,
    pub collapsed_dictionaries: Vec<String>,
    pub expand_first_dictionary: bool,
    pub compact_glossaries: bool,
    pub show_expression_tags: bool,
    pub harmonic_frequency: bool,
    pub deduplicate_pitch_accents: bool,
    pub compact_pitch_accents: bool,
    #[serde(rename = "customCSS")]
    pub custom_css: String,
    pub card_format_count: usize,
    pub has_audio_sources: bool,
    pub two_column_layout: bool,
}

impl Default for PopupSettings {
    fn default() -> PopupSettings {
        PopupSettings {
            collapse_mode: CollapseMode::ExpandAll,
            collapsed_dictionaries: Vec::new(),
            expand_first_dictionary: false,
            compact_glossaries: true,
            show_expression_tags: false,
            harmonic_frequency: false,
            deduplicate_pitch_accents: false,
            compact_pitch_accents: true,
            custom_css: String::new(),
            card_format_count: 0,
            has_audio_sources: false,
            two_column_layout: false,
        }
    }
}

impl PopupSettings {
    pub(super) fn expanded(&self, name: &str, first: bool) -> bool {
        first && self.expand_first_dictionary
            || match self.collapse_mode {
                CollapseMode::CollapseAll => false,
                CollapseMode::ExpandAll => true,
                CollapseMode::Custom => !self.collapsed_dictionaries.iter().any(|d| d == name),
            }
    }
}

pub(super) fn by_dictionary<T: Borrow<GlossaryEntry>>(
    glossaries: impl IntoIterator<Item = T>,
) -> Vec<Vec<T>> {
    let mut groups: Vec<Vec<T>> = Vec::new();
    let mut indexes = FxHashMap::default();
    for glossary in glossaries {
        let name = &glossary.borrow().dictionary;
        let index = if let Some(&index) = indexes.get(name) {
            index
        } else {
            let index = groups.len();
            indexes.insert(name.clone(), index);
            groups.push(Vec::new());
            index
        };
        groups[index].push(glossary);
    }
    groups
}

pub struct Builder<'a> {
    pub dom: &'a mut Dom<'static>,
    pub dictionary: String,
    pub scale: f32,
    pub media: Option<&'a [DictionaryMedia]>,
    pub files: Option<&'a dyn super::commands::Files>,
}

impl Builder<'_> {
    fn element(&mut self, parent: usize, tag: &str, class: Option<&str>) -> usize {
        let id = self.dom.add_element(parent, tag);
        if let Some(class) = class {
            self.dom.set_attribute(id, "class", class.to_owned());
        }
        id
    }

    fn set_style(&mut self, id: usize, declarations: &[(&str, String)]) {
        self.write_style(
            id,
            declarations
                .iter()
                .map(|(property, value)| (*property, value.as_str())),
        );
    }

    fn write_style<'a>(
        &mut self,
        id: usize,
        declarations: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) {
        let mut css = String::new();
        for (property, value) in declarations {
            css.push_str(property);
            css.push_str(": ");
            css.push_str(value);
            css.push_str("; ");
        }
        self.dom.set_attribute(id, "style", css);
    }

    fn lines(&mut self, parent: usize, text: &str) {
        self.dom
            .set_attribute(parent, "lang", language_from_text(text).unwrap_or("ja"));

        let mut lines = text.split('\n').peekable();
        while let Some(line) = lines.next() {
            if !line.is_empty() {
                self.dom.add_text(parent, line.to_owned());
            }

            if lines.peek().is_some() {
                self.element(parent, "br", None);
            }
        }
    }

    pub fn content(&mut self, parent: usize, node: &Value, language: Option<&str>) {
        if let Ok(node) = ContentNode::deserialize(node) {
            self.content_node(parent, node, language);
        }
    }

    pub fn image(&mut self, parent: usize, data: &Value) {
        if let Ok(image) = ImageData::deserialize(data) {
            self.image_from_data(parent, &image);
        }
    }

    fn image_from_data(&mut self, parent: usize, data: &ImageData<'_>) {
        let media_file = self.media_file(data.path.as_deref());
        if media_file == Some(None) {
            self.dom.add_text(
                parent,
                data.alt
                    .as_deref()
                    .or(data.title.as_deref())
                    .unwrap_or("")
                    .to_owned(),
            );
            return;
        }

        let (inverse_aspect_ratio, used_width, has_preferred_size) = self.image_proportions(data);
        let link = self.element(parent, "a", Some("gloss-image-link"));
        self.dom.set_attribute(link, "target", "_blank");
        self.dom.set_attribute(link, "rel", "noreferrer noopener");

        let container = self.element(link, "span", Some("gloss-image-container"));
        let sizer = self.element(container, "span", Some("gloss-image-sizer"));
        let background = self.element(container, "span", Some("gloss-image-background"));
        self.element(container, "span", Some("gloss-image-container-overlay"));

        let label = self.element(link, "span", Some("gloss-image-link-text"));
        self.dom.add_text(label, "Image");
        self.set_image_attributes(link, data);

        let uses_em = data.size_units.as_deref() == Some("em") && has_preferred_size;

        if let Some(units) = data.size_units.as_deref().filter(|_| has_preferred_size) {
            self.dom
                .set_attribute(link, "data-size-units", units.to_owned());
        }

        self.set_style(
            sizer,
            &[(
                "padding-top",
                format!("{}%", js_number(inverse_aspect_ratio * 100.0)),
            )],
        );
        self.style_image_container(container, data, used_width);

        let width = if uses_em {
            used_width * 14.0 * 2.0 * self.scale as f64
        } else {
            used_width
        };
        self.add_image_element(
            link,
            container,
            background,
            media_file.flatten(),
            width,
            inverse_aspect_ratio,
        );
    }

    fn media_file(&self, path: Option<&str>) -> Option<Option<String>> {
        self.media.map(|media| {
            media
                .iter()
                .rfind(|item| {
                    item.dictionary == self.dictionary && Some(item.path.as_str()) == path
                })
                .map(|item| item.filename.clone())
        })
    }

    fn image_proportions(&self, data: &ImageData<'_>) -> (f64, f64, bool) {
        let natural_size = self
            .files
            .zip(data.path.as_deref())
            .and_then(|(files, path)| files.image_size(&self.dictionary, path));
        let (width, height) =
            natural_size.unwrap_or((data.width.unwrap_or(100.0), data.height.unwrap_or(100.0)));
        let (preferred_width, preferred_height) = match self.files {
            Some(_) => (
                data.preferred_width.or(data.width),
                data.preferred_height.or(data.height),
            ),
            None => (data.preferred_width, data.preferred_height),
        };
        let inverse_aspect_ratio = match (preferred_width, preferred_height) {
            (Some(preferred_width), Some(preferred_height)) => preferred_height / preferred_width,
            _ => height / width,
        };
        let used_width = preferred_width.unwrap_or_else(|| {
            preferred_height.map_or(width, |preferred_height| {
                preferred_height / inverse_aspect_ratio
            })
        });
        let has_preferred_size = preferred_width.is_some() || preferred_height.is_some();

        (inverse_aspect_ratio, used_width, has_preferred_size)
    }

    fn set_image_attributes(&mut self, link: usize, data: &ImageData<'_>) {
        let rendering =
            data.image_rendering
                .as_deref()
                .unwrap_or(if data.pixelated == Some(true) {
                    "pixelated"
                } else {
                    "auto"
                });
        let attributes = [
            ("data-path", data.path.as_deref().unwrap_or("").to_string()),
            ("data-dictionary", self.dictionary.clone()),
            ("data-image-load-state", "not-loaded".into()),
            ("data-has-aspect-ratio", "true".into()),
            ("data-image-rendering", rendering.to_string()),
            (
                "data-appearance",
                data.appearance.as_deref().unwrap_or("auto").to_string(),
            ),
            (
                "data-background",
                data.background.unwrap_or(true).to_string(),
            ),
            (
                "data-collapsed",
                data.collapsed.unwrap_or(false).to_string(),
            ),
            (
                "data-collapsible",
                data.collapsible.unwrap_or(true).to_string(),
            ),
        ];

        for (name, value) in attributes {
            self.dom.set_attribute(link, name, value);
        }

        if let Some(align) = data.vertical_align.as_deref() {
            self.dom
                .set_attribute(link, "data-vertical-align", align.to_owned());
        }
    }

    fn style_image_container(&mut self, container: usize, data: &ImageData<'_>, used_width: f64) {
        let mut declarations = Vec::new();
        if let Some(border) = data.border.as_deref() {
            declarations.push(("border", border.to_string()));
        }
        if let Some(radius) = data.border_radius.as_deref() {
            declarations.push(("border-radius", radius.to_string()));
        }
        declarations.push(("width", format!("{}em", js_number(used_width))));
        self.set_style(container, &declarations);

        if let Some(title) = data.title.as_deref() {
            self.dom.set_attribute(container, "title", title.to_owned());
        }
    }

    fn add_image_element(
        &mut self,
        link: usize,
        container: usize,
        background: usize,
        media_file: Option<String>,
        width: f64,
        inverse_aspect_ratio: f64,
    ) {
        let image = self.element(
            container,
            if self.media.is_some() {
                "img"
            } else {
                "canvas"
            },
            Some("gloss-image"),
        );
        self.dom
            .set_attribute(image, "width", (width as u32).to_string());
        self.dom.set_attribute(
            image,
            "height",
            (((width as u32) as f64 * inverse_aspect_ratio) as u32).to_string(),
        );
        self.set_style(
            image,
            &[("width", "100%".into()), ("height", "100%".into())],
        );

        if let Some(filename) = media_file {
            self.dom.set_attribute(image, "src", filename.clone());
            self.dom.set_attribute(link, "href", filename.clone());
            self.dom
                .set_attribute(link, "data-image-load-state", "loaded");
            self.set_style(background, &[("--image", format!("url(\"{filename}\")"))]);
        }
    }

    fn content_node(&mut self, parent: usize, node: ContentNode<'_>, language: Option<&str>) {
        match node {
            ContentNode::Text(text) if !text.is_empty() => {
                let detected = if language.is_none() {
                    language_from_text(&text)
                } else {
                    None
                };
                self.dom.add_text(parent, text.into_owned());
                if let Some(detected) = detected {
                    self.dom.set_attribute(parent, "lang", detected);
                }
            }
            ContentNode::Array(items) => {
                for item in items {
                    self.content_node(parent, item, language);
                }
            }
            ContentNode::Element(element) => self.content_node_element(parent, *element, language),
            _ => {}
        }
    }

    fn content_node_element(
        &mut self,
        parent: usize,
        object: ContentElement<'_>,
        language: Option<&str>,
    ) {
        let tag = object.tag.as_ref();
        let (has_children, has_style) = match tag {
            "br" => (false, false),
            "ruby" | "rt" | "rp" | "table" | "thead" | "tbody" | "tfoot" | "tr" => (true, false),
            "th" | "td" | "div" | "span" | "ol" | "ul" | "li" | "details" | "summary" => {
                (true, true)
            }
            "img" => {
                if let Some(extras) = object.extras {
                    self.image_from_data(parent, &extras.image);
                } else {
                    self.image_from_data(parent, &ImageData::default());
                }
                return;
            }
            "a" => return self.link_node(parent, object, language),
            _ => return,
        };
        let parent = if tag == "table" {
            self.element(parent, "div", Some("gloss-sc-table-container"))
        } else {
            parent
        };
        let element = self.element(parent, tag, Some(sc_class(tag)));

        for (key, value) in object.data {
            if let Some(attribute) = data_attribute_name(&key) {
                self.dom.set_attribute(element, &attribute, value);
            }
        }

        let lang_ref = object.lang.as_deref();
        if let Some(lang) = lang_ref {
            self.dom.set_attribute(element, "lang", lang.to_owned());
        }
        let child_language = lang_ref.or(language);

        if matches!(tag, "th" | "td")
            && let Some(extras) = object.extras.as_deref()
        {
            if let Some(span) = extras.col_span {
                self.dom
                    .set_attribute(element, "colspan", (span as i64).to_string());
            }
            if let Some(span) = extras.row_span {
                self.dom
                    .set_attribute(element, "rowspan", (span as i64).to_string());
            }
        }

        if has_style {
            if let Some(style) = object.style.as_deref() {
                self.write_style(
                    element,
                    style.iter().map(|(index, value)| {
                        (STYLE_PROPERTIES[*index as usize].1, value.as_str())
                    }),
                );
            }

            if let Some(extras) = object.extras.as_deref() {
                if let Some(title) = extras.image.title.as_deref() {
                    self.dom.set_attribute(element, "title", title.to_owned());
                }

                if extras.open {
                    self.dom.set_attribute(element, "open", "");
                }
            }
        }

        if has_children {
            self.content_node(element, object.content, child_language);
        }
    }

    fn link_node(&mut self, parent: usize, object: ContentElement<'_>, language: Option<&str>) {
        let href = object
            .extras
            .as_deref()
            .and_then(|e| e.href.as_deref())
            .unwrap_or("");
        let internal = href.starts_with('?');
        let link = self.element(parent, "a", Some("gloss-link"));
        self.dom.set_attribute(
            link,
            "data-external",
            if internal { "false" } else { "true" },
        );

        let text = self.element(link, "span", Some("gloss-link-text"));
        let lang_ref = object.lang.as_deref();
        if let Some(lang) = lang_ref {
            self.dom.set_attribute(link, "lang", lang.to_owned());
        }

        self.content_node(text, object.content, lang_ref.or(language));

        if !internal {
            let icon = self.element(link, "span", Some("gloss-link-external-icon icon"));
            self.dom.set_attribute(icon, "data-icon", "external-link");
        }

        let href = match self.media {
            Some(_) if internal => "#".into(),
            None if internal => format!("search.html{}", if href.len() > 1 { href } else { "" }),
            _ => href.to_string(),
        };
        self.dom.set_attribute(link, "href", href);

        if !internal && self.media.is_none() {
            self.dom.set_attribute(link, "target", "_blank");
            self.dom.set_attribute(link, "rel", "noreferrer noopener");
        }
    }

    fn gloss_item(&mut self, parent: usize, entry: GlossItem<'_>) -> bool {
        if matches!(entry, GlossItem::Other) {
            return false;
        }

        let is_first = self.dom.nodes[parent].first_child.is_none();
        let item = self.element(parent, "li", Some("gloss-item click-scannable"));

        if !is_first {
            let separator = self.element(item, "span", Some("gloss-separator"));
            self.dom.add_text(separator, " ");
        }

        let content = self.element(item, "span", Some("gloss-content"));
        match entry {
            GlossItem::Text(text) => self.lines(content, &text),
            GlossItem::Image(image) => {
                self.image_from_data(content, &image.image);
                if let Some(description) = image.description {
                    self.dom.add_text(content, " ");
                    let span = self.element(content, "span", Some("gloss-image-description"));
                    self.lines(span, &description);
                }
            }
            GlossItem::Structured(node) => {
                self.dom
                    .set_attribute(content, "class", "gloss-content structured-content");
                self.content_node(content, *node, None);
            }
            GlossItem::Other => unreachable!(),
        }

        true
    }

    fn body(&mut self, root_attributes: &[(&str, &str)]) -> usize {
        let html = self.element(0, "html", None);
        for (name, value) in root_attributes {
            self.dom.set_attribute(html, name, value.to_string());
        }
        self.element(html, "body", None)
    }

    pub fn snippet(&mut self, content: &Value, root_attributes: &[(&str, &str)]) {
        let body = self.body(root_attributes);
        self.content(body, content, None);
    }

    pub fn glossary(
        &mut self,
        dictionary: &str,
        glossaries: &[&GlossaryEntry],
        root_attributes: &[(&str, &str)],
    ) {
        let body = self.body(root_attributes);
        self.section(body, dictionary, glossaries);
    }

    pub fn entry(
        &mut self,
        entry: &LookupResult,
        index: usize,
        settings: &PopupSettings,
        root_attributes: &[(&str, &str)],
    ) {
        let groups = by_dictionary(&entry.glossaries);
        let sections = self.entry_header(entry, index, settings, root_attributes, groups.len());
        for (k, group) in groups.into_iter().enumerate() {
            let name = &group[0].dictionary;
            let details = self.summary(sections, name, settings.expanded(name, k == 0));
            self.section(details, name, &group);
        }
    }

    pub(super) fn entry_header(
        &mut self,
        entry: &LookupResult,
        index: usize,
        settings: &PopupSettings,
        root_attributes: &[(&str, &str)],
        dictionaries: usize,
    ) -> usize {
        let body = self.body(root_attributes);
        let container = self.element(body, "div", None);
        self.dom.set_attribute(container, "id", "entries-container");

        if index > 0 {
            self.element(container, "hr", None);
        }

        let item = self.element(container, "div", Some("entry"));
        self.dom
            .set_attribute(item, "data-entry-index", index.to_string());

        self.header(item, entry, index, settings);
        self.tag_rows(item, entry, settings);

        self.element(
            item,
            "div",
            Some(if dictionaries == 1 {
                "glossary-sections single-section"
            } else {
                "glossary-sections"
            }),
        )
    }

    pub(super) fn summary(&mut self, sections: usize, dictionary: &str, expanded: bool) -> usize {
        let details = self.element(sections, "details", Some("glossary-group"));
        self.dom
            .set_attribute(details, "data-dictionary", dictionary.to_owned());
        if expanded {
            self.dom.set_attribute(details, "open", "");
        }
        let summary = self.element(details, "summary", Some("dict-label"));
        let label = self.element(summary, "span", Some("dict-name"));
        self.dom.add_text(label, dictionary.to_owned());
        details
    }

    pub(super) fn section<T: Borrow<GlossaryEntry>>(
        &mut self,
        parent: usize,
        dictionary: &str,
        glossaries: &[T],
    ) {
        self.dictionary = dictionary.to_string();

        let wrapper = self.element(parent, "div", None);
        self.dom
            .set_attribute(wrapper, "data-dictionary", dictionary.to_owned());

        let mut term_tags: Vec<&str> = Vec::new();
        for tag in parse_tags(
            glossaries
                .first()
                .map_or("", |glossary| glossary.borrow().term_tags.as_str()),
        ) {
            if !term_tags.contains(&tag) {
                term_tags.push(tag);
            }
        }

        self.tags(wrapper, &term_tags);

        if glossaries.len() > 1 {
            let list = self.element(wrapper, "ol", None);
            let mut previous: Option<Vec<&str>> = None;

            for glossary in glossaries.iter().map(Borrow::borrow) {
                let item = self.element(list, "li", None);
                let parsed: Vec<&str> = parse_tags(&glossary.definition_tags)
                    .filter(|tag| !tag.bytes().all(|byte| byte.is_ascii_digit()))
                    .collect();
                let mut parts_of_speech: Vec<&str> = parsed
                    .iter()
                    .copied()
                    .filter(|tag| is_part_of_speech(tag))
                    .collect();
                parts_of_speech.sort();
                parts_of_speech.dedup();

                let tags: Vec<&str> = parsed
                    .iter()
                    .copied()
                    .filter(|tag| {
                        !is_part_of_speech(tag) || previous.as_ref() != Some(&parts_of_speech)
                    })
                    .collect();
                self.tags(item, &tags);

                let content = self.element(item, "div", Some("glossary-content"));
                self.glosses(content, &glossary.content);
                previous = Some(parts_of_speech);
            }
        } else {
            for glossary in glossaries.iter().map(Borrow::borrow) {
                let item = self.element(wrapper, "div", None);
                let tags: Vec<&str> = parse_tags(&glossary.definition_tags)
                    .filter(|tag| !tag.bytes().all(|byte| byte.is_ascii_digit()))
                    .collect();

                self.tags(item, &tags);

                let content = self.element(item, "div", Some("glossary-content"));
                self.glosses(content, &glossary.content);
            }
        }
    }

    pub fn kanji(&mut self, kanji: &KanjiResult, root_attributes: &[(&str, &str)]) {
        let body = self.body(root_attributes);
        let container = self.element(body, "div", None);
        self.dom.set_attribute(container, "id", "entries-container");

        let item = self.element(container, "div", Some("entry kanji-entry"));
        let header = self.element(item, "div", Some("entry-header"));
        let character = self.element(header, "span", Some("kanji"));
        self.dom.add_text(character, kanji.character.clone());

        let sections = self.element(
            item,
            "div",
            Some(if kanji.entries.len() == 1 {
                "glossary-sections single-section"
            } else {
                "glossary-sections"
            }),
        );

        for entry in &kanji.entries {
            let details = self.element(sections, "details", Some("glossary-group"));
            self.dom.set_attribute(details, "open", "");

            let summary = self.element(details, "summary", Some("dict-label"));
            let label = self.element(summary, "span", Some("dict-name"));
            self.dom.add_text(label, entry.dict_name.clone());

            let wrapper = self.element(details, "div", None);
            self.dom
                .set_attribute(wrapper, "data-dictionary", entry.dict_name.clone());

            let content = self.element(wrapper, "div", Some("glossary-content"));
            for (label_text, reading) in [("音", &entry.onyomi), ("訓", &entry.kunyomi)] {
                if !reading.is_empty() {
                    let line = self.element(content, "div", None);
                    let label = self.element(line, "span", Some("kanji-reading-label"));
                    self.dom.add_text(label, label_text);
                    self.dom.add_text(line, reading.clone());
                }
            }

            if !entry.meanings.is_empty() {
                if !entry.onyomi.is_empty() || !entry.kunyomi.is_empty() {
                    self.element(content, "hr", Some("kanji-separator"));
                }

                let list = self.element(content, "ul", None);
                for meaning in &entry.meanings {
                    let item = self.element(list, "li", None);
                    self.dom.add_text(item, meaning.clone());
                }
            }
        }
    }

    fn header(
        &mut self,
        parent: usize,
        entry: &LookupResult,
        index: usize,
        settings: &PopupSettings,
    ) {
        let header = self.element(parent, "div", Some("entry-header"));
        let buttons = self.element(header, "div", Some("header-buttons"));
        let index = index.to_string();

        for slot_index in 0..settings.card_format_count {
            let pair = if slot_index == 0 {
                buttons
            } else {
                self.element(buttons, "span", Some("button-pair"))
            };
            let note = self.button_slot(pair, "note", &index, &slot_index.to_string(), true, true);
            if slot_index > 0 {
                self.dom.set_attribute(note, "data-placement", "above");
            }

            self.button_slot(pair, "mine", &index, &slot_index.to_string(), false, false);
        }

        if settings.has_audio_sources {
            self.button_slot(buttons, "audio", &index, "null", true, false);
        }

        let segments = segment_furigana(&entry.expression, &entry.reading);
        let needs_scroll = segments.len() == 1 && !segments[0].1.is_empty();
        let holder = if needs_scroll {
            self.element(header, "div", Some("expression-scroll"))
        } else {
            header
        };
        let expression = self.element(holder, "span", Some("expression"));

        for (text, reading) in &segments {
            let target = if reading.is_empty() {
                expression
            } else {
                self.element(expression, "ruby", None)
            };

            for ch in text.chars() {
                if is_kanji(ch) {
                    let span = self.element(target, "span", Some("kanji-char"));
                    self.dom.add_text(span, ch.to_string());
                } else {
                    self.dom.add_text(target, ch.to_string());
                }
            }

            if !reading.is_empty() {
                let rt = self.element(target, "rt", None);
                self.dom.add_text(rt, reading.clone());
            }
        }

        if segments.iter().all(|(_, reading)| reading.is_empty()) {
            let ruby = self.element(expression, "ruby", None);
            self.dom.add_text(ruby, "\u{200b}");

            let rt = self.element(ruby, "rt", Some("hidden"));
            self.dom.add_text(rt, "\u{200b}");
        }
    }

    fn button_slot(
        &mut self,
        parent: usize,
        kind: &str,
        entry_index: &str,
        slot_index: &str,
        enabled: bool,
        hidden: bool,
    ) -> usize {
        let slot = self.element(parent, "span", Some("button-slot"));
        if hidden {
            self.dom.set_attribute(slot, "hidden", "");
        }

        let enabled = if enabled { "true" } else { "false" };
        for (name, value) in [
            ("data-kind", kind),
            ("data-entry-index", entry_index),
            ("data-slot-index", slot_index),
            ("data-enabled", enabled),
        ] {
            self.dom.set_attribute(slot, name, value.to_owned());
        }

        slot
    }

    fn tag_rows(&mut self, parent: usize, entry: &LookupResult, settings: &PopupSettings) {
        if entry.deinflection_trace.is_empty()
            && entry.deinflection_trace_rows.is_empty()
            && entry.frequencies.is_empty()
            && entry.pitches.is_empty()
            && !settings.show_expression_tags
        {
            return;
        }

        let container = self.element(parent, "div", Some("entry-tags"));

        if settings.show_expression_tags {
            let row = self.element(container, "div", Some("tag-row expr-tag-row"));
            let count = if !entry.reading.is_empty() && entry.reading != entry.expression {
                2
            } else {
                1
            };

            for text in [&entry.expression, &entry.reading].into_iter().take(count) {
                let tag = self.element(row, "span", Some("expr-tag"));
                self.dom.add_text(tag, text.clone());
            }
        }

        let traces = std::iter::once(&entry.deinflection_trace)
            .chain(&entry.deinflection_trace_rows)
            .filter(|trace| !trace.is_empty());
        for trace in traces {
            let row = self.element(container, "div", Some("tag-row"));
            for transform_group in trace {
                let tag = self.element(row, "span", Some("deinflection-tag"));
                self.dom.set_attribute(
                    tag,
                    "data-description",
                    transform_group.description.clone(),
                );
                self.dom.add_text(tag, transform_group.name.clone());
            }
        }

        if !entry.frequencies.is_empty() {
            if settings.harmonic_frequency {
                let row = self.element(container, "div", Some("tag-row frequency-toggle"));
                self.frequency(
                    row,
                    "frequency-group harmonic-frequency",
                    None,
                    "Average",
                    &frequency_harmonic_rank(&entry.frequencies),
                );

                let row = self.element(container, "div", Some("tag-row frequency-toggle"));
                self.set_style(row, &[("display", "none".into())]);
                for group in &entry.frequencies {
                    self.frequency(
                        row,
                        "frequency-group",
                        Some(&group.dictionary),
                        &group.dictionary,
                        &frequency_values(group),
                    );
                }
            } else {
                let row = self.element(container, "div", Some("tag-row"));
                for group in &entry.frequencies {
                    self.frequency(
                        row,
                        "frequency-group",
                        Some(&group.dictionary),
                        &group.dictionary,
                        &frequency_values(group),
                    );
                }
            }
        }

        if !entry.pitches.is_empty() {
            let list = self.element(container, "div", Some("pitch-list"));
            let mora_count = kana_morae(&entry.reading).len();
            let mut seen: Vec<String> = Vec::new();

            for group in &entry.pitches {
                let is_unique = |pitch: &&Pitch| {
                    !settings.deduplicate_pitch_accents
                        || !seen.contains(&pitch_pattern(&pitch.position, mora_count))
                };
                let pitches: Vec<&Pitch> = group.pitches.iter().filter(is_unique).collect();

                if settings.deduplicate_pitch_accents {
                    if pitches.is_empty() && group.transcriptions.is_empty() {
                        continue;
                    }

                    seen.extend(
                        pitches
                            .iter()
                            .map(|pitch| pitch_pattern(&pitch.position, mora_count)),
                    );
                }

                self.pitch_group(
                    list,
                    &group.dictionary,
                    &pitches,
                    &group.transcriptions,
                    &entry.reading,
                );
            }
        }
    }

    fn frequency(
        &mut self,
        parent: usize,
        class: &str,
        details: Option<&str>,
        label: &str,
        values: &str,
    ) {
        let group = self.element(parent, "span", Some(class));
        if let Some(details) = details {
            self.dom
                .set_attribute(group, "data-details", details.to_owned());
        }

        let outer = self.element(group, "span", Some("frequency-dict-label"));
        let inner = self.element(outer, "span", Some("frequency-dict-label-text"));
        self.dom.add_text(inner, label.to_owned());

        let numbers = self.element(group, "span", Some("frequency-values"));
        self.dom.add_text(numbers, values.to_owned());
    }

    fn pitch_group(
        &mut self,
        parent: usize,
        dictionary: &str,
        pitches: &[&Pitch],
        transcriptions: &[String],
        reading: &str,
    ) {
        let group = self.element(parent, "div", Some("pitch-group"));
        self.dom
            .set_attribute(group, "data-details", dictionary.to_owned());

        let outer = self.element(group, "span", Some("pitch-dict-label"));
        let inner = self.element(outer, "span", Some("pitch-dict-label-text"));
        self.dom.add_text(inner, dictionary.to_owned());

        let list = self.element(group, "ul", Some("pitch-entries"));
        for pitch in pitches {
            let item = self.element(list, "li", None);
            self.pronunciation(item, reading, pitch);

            let downsteps = match &pitch.position {
                PitchPosition::Pattern(pattern) => downstep_positions(pattern)
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
                PitchPosition::Downstep(downstep) => downstep.to_string(),
            };
            self.dom.add_text(item, format!(" [{downsteps}]"));
        }

        for transcription in transcriptions {
            let item = self.element(list, "li", None);
            self.dom.add_text(item, transcription.clone());
        }
    }

    fn pronunciation(&mut self, parent: usize, reading: &str, pitch: &Pitch) {
        let text = self.element(parent, "span", Some("pronunciation-text"));
        for (i, mora) in kana_morae(reading).into_iter().enumerate() {
            let span = self.element(text, "span", Some("pronunciation-mora"));
            self.dom.set_attribute(
                span,
                "data-pitch",
                if is_mora_pitch_high(i, &pitch.position) {
                    "high"
                } else {
                    "low"
                },
            );
            self.dom.set_attribute(
                span,
                "data-pitch-next",
                if is_mora_pitch_high(i + 1, &pitch.position) {
                    "high"
                } else {
                    "low"
                },
            );

            if pitch.nasal.contains(&(i as i64 + 1)) {
                self.dom.set_attribute(span, "data-nasal", "true");

                let first = mora.chars().next().unwrap();
                let plain = plain_kana(first);

                if plain.is_some() {
                    self.dom
                        .set_attribute(span, "data-original-text", mora.clone());
                }

                let group = self.element(span, "span", Some("pronunciation-character-group"));
                let character = self.element(group, "span", None);
                self.dom
                    .add_text(character, plain.unwrap_or(first).to_string());

                let diacritic = self.element(group, "span", Some("pronunciation-nasal-diacritic"));
                self.dom.add_text(diacritic, "\u{309a}");
                self.element(group, "span", Some("pronunciation-nasal-indicator"));

                if mora.chars().count() > 1 {
                    self.dom.add_text(span, mora[first.len_utf8()..].to_owned());
                }
            } else {
                self.dom.add_text(span, mora);
            }

            if pitch.devoice.contains(&(i as i64 + 1)) {
                self.dom.set_attribute(span, "data-devoice", "true");
                self.element(span, "span", Some("pronunciation-devoice-indicator"));
            }

            self.element(span, "span", Some("pronunciation-mora-line"));
        }
    }

    fn tags(&mut self, parent: usize, tags: &[&str]) {
        if tags.is_empty() {
            return;
        }

        let row = self.element(parent, "div", Some("glossary-tags"));
        for tag in tags {
            let span = self.element(row, "span", Some("glossary-tag"));
            self.dom.add_text(span, tag.to_string());
        }
    }

    fn glosses(&mut self, parent: usize, content: &str) {
        let glosses = self.element(parent, "ul", Some("gloss-list"));
        let items: Vec<GlossItem<'_>> = serde_json::from_str(content).unwrap_or_default();
        let mut count = 0;

        for entry in items {
            if self.gloss_item(glosses, entry) {
                self.dom.set_attribute(
                    self.dom.nodes[glosses].last_child.unwrap(),
                    "data-index",
                    count.to_string(),
                );
                count += 1;
            }
        }

        self.dom
            .set_attribute(glosses, "data-count", count.to_string());
    }
}

fn frequency_values(group: &FrequencyEntry) -> String {
    group
        .frequencies
        .iter()
        .map(|frequency| {
            if frequency.display_value.is_empty() {
                frequency.value.to_string()
            } else {
                frequency.display_value.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn frequency_harmonic_rank(frequencies: &[FrequencyEntry]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    let mut values = Vec::new();
    for group in frequencies {
        if !group.dictionary.is_empty() {
            if seen.contains(&group.dictionary.as_str()) {
                continue;
            }

            seen.push(&group.dictionary);
        }

        let Some(first) = group.frequencies.first() else {
            continue;
        };
        let digits: String = first
            .display_value
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();

        match digits.parse::<f64>() {
            Ok(parsed) if parsed > 0.0 => values.push(parsed),
            _ if first.value > 0 => values.push(first.value as f64),
            _ => {}
        }
    }

    if values.is_empty() {
        return "9999999".into();
    }

    ((values.len() as f64 / values.iter().map(|value| 1.0 / value).sum::<f64>()).floor() as i64)
        .to_string()
}

fn is_kanji(ch: char) -> bool {
    matches!(ch, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' | '\u{3005}')
}

fn to_hiragana(ch: &char) -> char {
    match ch {
        '\u{30A1}'..='\u{30F6}' => char::from_u32(*ch as u32 - 0x60).unwrap(),
        _ => *ch,
    }
}

pub(super) fn segment_furigana(expression: &str, reading: &str) -> Vec<(String, String)> {
    if reading.is_empty() || reading == expression {
        return vec![(expression.to_string(), String::new())];
    }

    let mut groups: Vec<(bool, Vec<char>)> = Vec::new();
    for ch in expression.chars() {
        match groups.last_mut() {
            Some((is_kana, text)) if *is_kana != is_kanji(ch) => text.push(ch),
            _ => groups.push((!is_kanji(ch), vec![ch])),
        }
    }

    let reading: Vec<char> = reading.chars().collect();

    segmentize_furigana(&reading, &groups)
        .unwrap_or_else(|| vec![(expression.to_string(), reading.iter().collect())])
}

fn segmentize_furigana(
    reading: &[char],
    groups: &[(bool, Vec<char>)],
) -> Option<Vec<(String, String)>> {
    let Some(((is_kana, text), rest)) = groups.split_first() else {
        return reading.is_empty().then(Vec::new);
    };

    if *is_kana {
        if reading.len() < text.len()
            || !reading[..text.len()]
                .iter()
                .map(to_hiragana)
                .eq(text.iter().map(to_hiragana))
        {
            return None;
        }

        let mut segments = segmentize_furigana(&reading[text.len()..], rest)?;
        let mut kana_segments = Vec::new();
        let mut start = 0;

        for i in 1..=text.len() {
            if i == text.len() || (reading[i] == text[i]) != (reading[start] == text[start]) {
                kana_segments.push((
                    text[start..i].iter().collect(),
                    if reading[start] == text[start] {
                        String::new()
                    } else {
                        reading[start..i].iter().collect()
                    },
                ));
                start = i;
            }
        }

        segments.splice(0..0, kana_segments);

        return Some(segments);
    }

    let mut result = None;
    for i in (text.len()..=reading.len()).rev() {
        if let Some(mut segments) = segmentize_furigana(&reading[i..], rest) {
            if result.is_some() {
                return None;
            }

            segments.insert(0, (text.iter().collect(), reading[..i].iter().collect()));
            result = Some(segments);
        }

        if rest.is_empty() {
            break;
        }
    }

    result
}

pub(super) fn kana_morae(text: &str) -> Vec<String> {
    let mut morae: Vec<String> = Vec::new();
    for ch in text.chars() {
        match morae.last_mut() {
            Some(last) if "ぁぃぅぇぉゃゅょゎァィゥェォャュョヮ".contains(ch) => {
                last.push(ch)
            }
            _ => morae.push(ch.to_string()),
        }
    }

    morae
}

pub(super) fn is_mora_pitch_high(mora_index: usize, position: &PitchPosition) -> bool {
    match position {
        PitchPosition::Pattern(pattern) => pattern.as_bytes().get(mora_index) == Some(&b'H'),
        PitchPosition::Downstep(0) => mora_index > 0,
        PitchPosition::Downstep(1) => mora_index < 1,
        PitchPosition::Downstep(downstep) => mora_index > 0 && (mora_index as i64) < *downstep,
    }
}

pub(super) fn pitch_pattern(position: &PitchPosition, mora_count: usize) -> String {
    match position {
        PitchPosition::Pattern(pattern) => pattern.clone(),
        _ => (0..=mora_count)
            .map(|i| {
                if is_mora_pitch_high(i, position) {
                    'H'
                } else {
                    'L'
                }
            })
            .collect(),
    }
}

pub(super) fn downstep_positions(pattern: &str) -> Vec<i64> {
    let pattern: Vec<char> = pattern.chars().collect();
    let downsteps: Vec<i64> = (1..pattern.len())
        .filter(|&k| pattern[k - 1] == 'H' && pattern[k] == 'L')
        .map(|k| k as i64)
        .collect();

    if downsteps.is_empty() {
        vec![if pattern.first() == Some(&'L') { 0 } else { -1 }]
    } else {
        downsteps
    }
}

fn plain_kana(ch: char) -> Option<char> {
    const KANA: &str = concat!(
        "うゔ-かが-きぎ-くぐ-けげ-こご-さざ-しじ-すず-せぜ-そぞ-ただ-ちぢ-つづ-てで-とど-はばぱひびぴふぶぷへべぺほぼぽ",
        "ワヷ-ヰヸ-ウヴ-ヱヹ-ヲヺ-カガ-キギ-クグ-ケゲ-コゴ-サザ-シジ-スズ-セゼ-ソゾ-タダ-チヂ-ツヅ-テデ-トド-ハバパヒビピフブプヘベペホボポ"
    );

    let mut chars = KANA.chars();
    while let (Some(base), Some(voiced), Some(semi)) = (chars.next(), chars.next(), chars.next()) {
        if voiced == ch || (semi == ch && ch != '-') {
            return Some(base);
        }
    }

    None
}

pub(super) fn parse_tags(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(' ').filter(|tag| !tag.is_empty())
}

pub(super) fn is_part_of_speech(tag: &str) -> bool {
    matches!(
        tag,
        "n" | "adj-i"
            | "adj-na"
            | "adj-no"
            | "v1"
            | "vk"
            | "vs"
            | "vs-i"
            | "vs-s"
            | "vz"
            | "vi"
            | "vt"
    ) || tag.starts_with("v5")
}

fn js_number(value: f64) -> String {
    let text = format!("{value}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_string)
}

pub fn image_size(bytes: &[u8]) -> Option<(f64, f64)> {
    if let Ok((width, height)) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
    {
        return Some((width as f64, height as f64));
    }

    if bytes.get(4..8) == Some(b"ftyp") {
        return crate::platform::pixel_size(bytes)
            .map(|(width, height)| (width as f64, height as f64));
    }

    let text = String::from_utf8_lossy(bytes);
    let start = text.find("<svg")? + 4;
    let tag = &text[start..start + text[start..].find('>')?];
    let attribute = |name: &str| {
        let mut rest = tag;
        while let Some(index) = rest.find(name) {
            let (before, after) = (&rest[..index], rest[index + name.len()..].trim_start());
            rest = &rest[index + name.len()..];

            if !before.ends_with(char::is_whitespace) {
                continue;
            }

            let Some(after) = after.strip_prefix('=').map(str::trim_start) else {
                continue;
            };
            let Some(quote) = after.chars().next().filter(|ch| *ch == '"' || *ch == '\'') else {
                continue;
            };

            return after[1..].find(quote).map(|end| &after[1..1 + end]);
        }

        None
    };
    let length = |name: &str| {
        let value = attribute(name)?.trim();
        let number = value.strip_suffix("px").unwrap_or(value);
        (!number.is_empty() && number.chars().all(|ch| ch.is_ascii_digit() || ch == '.'))
            .then(|| number.parse::<f64>().ok())
            .flatten()
    };
    let parse_numbers = |view_box: &str| {
        let parts = view_box
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .filter(|part| !part.is_empty());
        parts.map(|part| part.parse().unwrap_or(f64::NAN)).collect()
    };
    let view_box: Vec<f64> = attribute("viewBox").map(parse_numbers).unwrap_or_default();
    let ratio = (view_box.len() > 3 && view_box[2] > 0.0 && view_box[3] > 0.0)
        .then(|| view_box[2] / view_box[3]);

    Some(match (length("width"), length("height")) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => (width, ratio.map_or(150.0, |ratio| width / ratio)),
        (None, Some(height)) => (ratio.map_or(300.0, |ratio| height * ratio), height),
        (None, None) => (300.0, ratio.map_or(150.0, |ratio| 300.0 / ratio)),
    })
}
