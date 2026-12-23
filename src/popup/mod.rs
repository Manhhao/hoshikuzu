#[cfg(feature = "anki")]
pub mod anki;
mod build;
pub mod commands;
mod content;
mod entry;
#[cfg(feature = "tools")]
pub use entry::PopupDocument;
#[cfg(not(feature = "tools"))]
pub(crate) use entry::PopupDocument;
pub use entry::{MiningButton, PopupAction, PopupEntry};
pub use layout::{ElementHit, PopupScan, TextHit, popup_shaper};
#[cfg(feature = "tools")]
pub mod layout;
#[cfg(not(feature = "tools"))]
pub(crate) mod layout;
pub mod mining;
pub mod record;
pub mod render;
mod taffy_style;
#[cfg(feature = "tools")]
pub mod tools;

pub use crate::svg::render_usvg;
pub use build::{
    CollapseMode, Frequency, FrequencyEntry, GlossaryEntry, KanjiEntry, KanjiResult, LookupResult,
    Pitch, PitchEntry, PitchPosition, PopupSettings, TransformGroup, image_size,
};

use std::cell::Cell;
use std::sync::{Arc, OnceLock};

use rustc_hash::FxHashMap;
use serde::Deserialize;

use crate::css;
use crate::css::dom::{Dom, ElementState};
use css::cascade::{Cascade, Containers, Matching, Rules, Styled};
use css::properties::ComputedStyle;
use css::restyle::Change;
use css::selectors::PseudoElement;
use css::sheet::{Device, Origin, Sheet};
use css::types::Display;

#[cfg(any(test, feature = "tools"))]
pub use css::serialize::computed_value;

pub const E_INK_CSS: &str = include_str!("eink.css");

pub struct PopupDefaults {
    pub family: String,
    pub kanji_family: String,
    pub size: f32,
    pub dark: bool,
    pub compact_glossaries: bool,
}

pub struct Popup {
    pub(crate) rules: Arc<Rules>,
    pub(crate) device: Device,
    pub(crate) height: f32,
    dark: bool,
    dictionaries: Vec<String>,
    icons: FxHashMap<String, Arc<[u8]>>,
    files: Option<Box<dyn commands::Files + Send + Sync>>,
    pub(crate) settings: PopupSettings,
    base_sheets: Vec<(Origin, Arc<Sheet>)>,
    base_needs_full_tree: bool,
    dictionary_sheets: Vec<Arc<Sheet>>,
    settings_sheets: Vec<Arc<Sheet>>,
    pub(crate) lays_out_skipped_content: bool,
}

pub struct ButtonSlot {
    pub id: usize,
    pub kind: String,
    pub entry_index: usize,
    pub slot_index: Option<usize>,
    pub rect: crate::geom::Rect,
    pub mining_state: String,
    pub is_enabled: bool,
}

fn base_sheets(defaults: &PopupDefaults) -> Vec<(Origin, Arc<Sheet>)> {
    static SHEETS: OnceLock<[Arc<Sheet>; 3]> = OnceLock::new();
    let [ua, popup, hiragino] = SHEETS.get_or_init(|| {
        [
            include_str!("ua.css"),
            include_str!("popup.css"),
            include_str!("hiragino.css"),
        ]
        .map(|css| Arc::new(Sheet::parse(css)))
    });

    let mut sheets = vec![
        (Origin::UserAgent, ua.clone()),
        (Origin::Author, popup.clone()),
    ];
    let family_css = family_css(&defaults.family, &defaults.kanji_family);
    if !family_css.is_empty() {
        sheets.push((Origin::Author, Arc::new(Sheet::parse(&family_css))));
    }
    if starts_with_hiragino(&defaults.family) {
        sheets.push((Origin::Author, hiragino.clone()));
    }

    sheets
}

fn family_css(family: &str, kanji_family: &str) -> String {
    let mut css = String::new();
    if !family.is_empty() {
        css += &format!("html, body {{ font-family: {family} !important; }}\n");
    }
    if !kanji_family.is_empty() {
        css += &format!(".kanji {{ font-family: {kanji_family}; }}\n");
    }

    css
}

fn starts_with_hiragino(family: &str) -> bool {
    family.split(',').next().is_some_and(|first| {
        first
            .trim()
            .trim_matches(['"', '\''])
            .to_ascii_lowercase()
            .starts_with("hiragino")
    })
}

fn theme(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

impl Popup {
    pub fn new(viewport: (f32, f32), scale: f32, defaults: &PopupDefaults) -> Popup {
        let mut popup = Popup {
            rules: Arc::new(Rules::new(Vec::new())),
            device: Device {
                width: viewport.0,
                height: viewport.1,
                scale,
                dark: defaults.dark,
            },
            height: viewport.1,
            dark: defaults.dark,
            dictionaries: Vec::new(),
            icons: FxHashMap::default(),
            files: None,
            settings: PopupSettings::default(),
            base_sheets: base_sheets(defaults),
            base_needs_full_tree: false,
            dictionary_sheets: Vec::new(),
            settings_sheets: Vec::new(),
            lays_out_skipped_content: false,
        };
        popup.set_settings(PopupSettings {
            compact_glossaries: defaults.compact_glossaries,
            ..PopupSettings::default()
        });
        popup.flush_stylesheets();

        popup
    }

    pub fn set_settings(&mut self, settings: PopupSettings) {
        let mut texts = Vec::new();
        if settings.two_column_layout {
            texts.push(concat!(
                ".glossary-sections { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); grid-template-rows: masonry; gap: 5px; ",
                "align-items: start; margin-top: calc(8px * var(--popup-scale)); }\n",
                ".glossary-sections > .glossary-group { margin-top: 0; }\n",
                ".glossary-sections.single-section { display: block; }",
            ));
        }

        if settings.compact_pitch_accents {
            texts.push(concat!(
                ".pitch-entries, .pitch-entries > li { display: inline; }\n",
                ".pitch-entries > li { white-space: nowrap; }\n",
                ".pitch-entries > li:not(:last-child)::after { content: \" | \"; opacity: 0.6; white-space: normal; }\n",
                ".pitch-dict-label { margin-right: 4px; }",
            ));
        }

        if !settings.custom_css.is_empty() {
            texts.push(&settings.custom_css);
        }

        self.settings_sheets = texts
            .iter()
            .map(|css| Arc::new(Sheet::parse(css)))
            .collect();
        self.settings = settings;
    }

    pub fn add_base_css(&mut self, css: &str) {
        let sheet = Sheet::parse(css);
        self.base_needs_full_tree |= sheet.rules.iter().any(|rule| {
            rule.selectors
                .slice()
                .iter()
                .any(css::cascade::needs_revalidation)
        });
        self.base_sheets.push((Origin::Author, Arc::new(sheet)));
    }

    pub fn add_dictionary_css(&mut self, name: &str, css: &str) {
        if self
            .dictionaries
            .iter()
            .any(|dictionary| dictionary == name)
        {
            return;
        }

        self.dictionaries.push(name.to_string());

        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        let scoped = hide_summary_markers(&format!(
            concat!(
                ":where(div)[data-dictionary=\"{}\"] {{\n",
                "@media (prefers-color-scheme: light) {{ color: #000; }}\n",
                "@media (prefers-color-scheme: dark) {{ color: #fff; }}\n",
                "{}\n}}",
            ),
            escaped, css
        ));
        self.dictionary_sheets.push(Arc::new(Sheet::parse(&scoped)));
    }

    pub fn add_icon(&mut self, name: &str, image: impl Into<Arc<[u8]>>) {
        self.icons.insert(name.into(), image.into());
    }

    pub fn set_files(&mut self, files: Box<dyn commands::Files + Send + Sync>) {
        self.files = Some(files);
    }

    pub fn set_width(&mut self, width: f32) -> bool {
        self.set_viewport((width, self.height))
    }

    pub fn set_viewport(&mut self, viewport: (f32, f32)) -> bool {
        let previous = self.device;
        self.height = viewport.1;
        self.device.width = viewport.0;
        self.device.height = viewport.1;

        self.rules.media_changes(&previous, &self.device)
            || (self.rules.uses_viewport_units() && viewport != (previous.width, previous.height))
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
        self.device.dark = dark;
    }

    pub fn flush_stylesheets(&mut self) {
        let sheets = self
            .base_sheets
            .iter()
            .cloned()
            .chain(
                self.dictionary_sheets
                    .iter()
                    .chain(&self.settings_sheets)
                    .map(|sheet| (Origin::Author, sheet.clone())),
            )
            .collect();
        self.rules = Arc::new(Rules::new(sheets));
    }

    #[cfg(feature = "tools")]
    pub fn glossary_document(
        &self,
        name: &str,
        glossaries: &[&serde_json::Value],
        width: f32,
    ) -> PopupDocument {
        self.styled_glossary(name, glossaries, width)
    }

    fn styled_glossary(
        &self,
        name: &str,
        glossaries: &[&serde_json::Value],
        width: f32,
    ) -> PopupDocument {
        let mut document = self.build_glossary_document(name, glossaries, width);
        document.restyle(self);
        document
    }

    #[cfg(feature = "tools")]
    pub fn entry_document(&self, entry: &LookupResult, index: usize, width: f32) -> PopupDocument {
        self.styled_entry(entry, index, width)
    }

    fn styled_entry(&self, entry: &LookupResult, index: usize, width: f32) -> PopupDocument {
        let mut document = self.build_entry_document(entry, index, width);
        document.restyle(self);
        document
    }

    #[cfg(feature = "tools")]
    pub fn kanji_document(&self, kanji: &KanjiResult, width: f32) -> PopupDocument {
        self.styled_kanji(kanji, width)
    }

    fn styled_kanji(&self, kanji: &KanjiResult, width: f32) -> PopupDocument {
        let mut document = self.build_document(width, |builder, root_attributes| {
            builder.kanji(kanji, root_attributes)
        });
        document.restyle(self);
        document
    }

    pub fn warm_up_caches(&mut self, shaper: &mut crate::shape::Shaper) {
        self.flush_stylesheets();

        let ranges = [
            ('\u{21}', '\u{7E}'),
            ('\u{3001}', '\u{30FF}'),
            ('\u{FF01}', '\u{FF5E}'),
            ('\u{2190}', '\u{21FF}'),
            ('\u{2460}', '\u{24FF}'),
            ('\u{25A0}', '\u{25FF}'),
        ];
        let text: String = ranges
            .into_iter()
            .flat_map(|(first, last)| first..=last)
            .collect();
        let content = serde_json::json!([{
            "type": "structured-content",
            "content": [text, { "tag": "span", "style": { "fontWeight": "bold" }, "content": text }]
        }]);
        let glossary = serde_json::json!({ "content": content.to_string() });

        layout::lay_out(
            &mut self.styled_glossary("", &[&glossary], 360.0),
            self,
            shaper,
        );
    }

    #[cfg(feature = "tools")]
    pub fn snippet_document(&self, content: &serde_json::Value, width: f32) -> PopupDocument {
        self.styled_snippet(content, width)
    }

    fn styled_snippet(&self, content: &serde_json::Value, width: f32) -> PopupDocument {
        let mut document = self.build_document(width, |builder, root_attributes| {
            builder.snippet(content, root_attributes)
        });
        document.restyle(self);
        document
    }

    fn build_glossary_document(
        &self,
        name: &str,
        glossaries: &[&serde_json::Value],
        width: f32,
    ) -> PopupDocument {
        let glossaries: Vec<GlossaryEntry> = glossaries
            .iter()
            .map(|&g| GlossaryEntry::deserialize(g).unwrap_or_default())
            .collect();

        self.build_document(width, |builder, root_attributes| {
            builder.glossary(
                name,
                &glossaries.iter().collect::<Vec<_>>(),
                root_attributes,
            )
        })
    }

    fn build_entry_document(
        &self,
        entry: &LookupResult,
        index: usize,
        width: f32,
    ) -> PopupDocument {
        self.build_document(width, |builder, root_attributes| {
            builder.entry(entry, index, &self.settings, root_attributes)
        })
    }

    fn builder<'a>(&'a self, dom: &'a mut Dom<'static>) -> build::Builder<'a> {
        let scale = self.device.scale;
        let files = self
            .files
            .as_deref()
            .map(|files| files as &dyn commands::Files);
        build::Builder {
            dom,
            dictionary: String::new(),
            scale,
            media: None,
            files,
        }
    }

    fn build_document(
        &self,
        width: f32,
        fill: impl FnOnce(&mut build::Builder, &[(&str, &str)]),
    ) -> PopupDocument {
        let mut dom = Dom::new();
        let root_attributes = [
            ("lang", "en"),
            ("data-page-type", "popup"),
            ("data-browser", "safari"),
            ("data-theme", theme(self.dark)),
            ("data-result-output-mode", "group"),
            (
                "data-glossary-layout-mode",
                if self.settings.compact_glossaries {
                    "compact"
                } else {
                    "default"
                },
            ),
            ("data-compact-tags", "false"),
        ];
        fill(&mut self.builder(&mut dom), &root_attributes);

        PopupDocument {
            dom,
            width,
            toggled: Vec::new(),
            dictionaries: Default::default(),
            styles: Vec::new(),
            container_sizes: FxHashMap::default(),
            asks_containers: false,
        }
    }
}

fn hides(declarations: &str) -> bool {
    declarations.split(';').any(|declaration| {
        declaration
            .trim()
            .strip_prefix("content")
            .and_then(|value| value.trim_start().strip_prefix(':'))
            .is_some_and(|value| {
                let value = value.trim();
                matches!(
                    value
                        .strip_suffix("!important")
                        .map_or(value, str::trim_end),
                    "\"\"" | "''" | "none"
                )
            })
    })
}

fn hide_summary_markers(css: &str) -> String {
    let mut out = String::new();
    let mut last = 0;

    for (close_brace, _) in css.match_indices('}') {
        let Some(open_brace) = css[..close_brace]
            .rfind(['{', '}'])
            .filter(|&open_brace| css.as_bytes()[open_brace] == b'{')
        else {
            continue;
        };
        let from = css[..open_brace]
            .rfind(['{', '}', ';'])
            .map_or(0, |i| i + 1);
        let is_summary = |selector: &&str| {
            selector.strip_suffix("summary").is_some_and(|prefix| {
                !prefix.ends_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_')
            })
        };
        let summaries: Vec<&str> = css[from..open_brace]
            .split(',')
            .filter_map(|selector| selector.trim().strip_suffix("::marker"))
            .filter(is_summary)
            .collect();

        if from < open_brace && !summaries.is_empty() && hides(&css[open_brace + 1..close_brace]) {
            out.push_str(&css[last..=close_brace]);
            out.push_str(&format!(
                "\n{} {{ list-style: none; }}",
                summaries.join(", ")
            ));
            last = close_brace + 1;
        }
    }

    out.push_str(&css[last..]);

    out
}

pub enum PopupLink {
    Lookup(String),
    Open(String),
}

impl PopupDocument {
    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn set_theme(&mut self, popup: &Popup) {
        let html = self.dom.nodes[0].first_child.unwrap();
        self.dom
            .set_attribute(html, "data-theme", theme(popup.dark));
    }

    pub fn toggle_frequencies(&mut self, popup: &Popup, row: usize) {
        let rows: Vec<(usize, bool)> = self
            .children(self.parent(row).unwrap())
            .filter(|&id| self.has_class(id, "frequency-toggle"))
            .map(|id| {
                let is_shown = self
                    .attribute(id, "style")
                    .is_none_or(|style| !style.contains("none"));
                (id, is_shown)
            })
            .collect();

        for (id, is_shown) in rows {
            self.set_style(popup, id, if is_shown { "display: none" } else { "" });
        }
        self.toggled.push(row);
    }

    fn collapsed_image(&self, link: usize) -> bool {
        self.attribute(link, "data-collapsed") == Some("true")
            || (self.attribute(link, "data-collapsible") == Some("true")
                && self.dom.nodes[0].first_child.is_some_and(|root| {
                    self.attribute(root, "data-glossary-layout-mode") == Some("compact")
                }))
    }

    pub fn toggle(&mut self, popup: &Popup, element: usize) {
        if element >= self.dom.nodes.len() {
            return;
        }
        if self.tag(element) == "details" {
            self.toggle_details(popup, element);
        } else if self.has_class(element, "frequency-toggle") {
            self.toggle_frequencies(popup, element);
        } else if self.has_class(element, "gloss-image-link") && self.collapsed_image(element) {
            let open = (!self.dom.has_attribute(element, "data-expanded")).then_some("true");
            self.set_attribute(popup, element, "data-expanded", open);
            self.toggled.push(element);
        }
    }

    pub fn toggled(&self) -> &[usize] {
        &self.toggled
    }

    pub fn button_slots(&self, layout: &layout::PopupLayout) -> Vec<ButtonSlot> {
        (0..self.dom.nodes.len())
            .filter_map(|id| {
                let element = self.dom.nodes[id].element()?;
                if !element.classes().any(|class| class == "button-slot")
                    || element.attribute("hidden").is_some()
                {
                    return None;
                }

                Some(ButtonSlot {
                    id,
                    kind: element.attribute("data-kind")?.to_string(),
                    entry_index: element.attribute("data-entry-index")?.parse().ok()?,
                    slot_index: element
                        .attribute("data-slot-index")
                        .and_then(|value| value.parse().ok()),
                    rect: layout.node_rects[id]?,
                    mining_state: element
                        .attribute("data-state")
                        .unwrap_or("default")
                        .to_string(),
                    is_enabled: element.attribute("data-enabled") != Some("false"),
                })
            })
            .collect()
    }

    pub fn set_class(&mut self, popup: &Popup, id: usize, name: &str, on: bool) {
        let class = self.dom.nodes[id]
            .element()
            .unwrap()
            .attribute("class")
            .unwrap_or("");
        let mut classes: Vec<&str> = class
            .split_ascii_whitespace()
            .filter(|class_name| *class_name != name)
            .collect();
        if on {
            classes.push(name);
        }

        let classes = classes.join(" ");
        self.set_attribute(popup, id, "class", Some(&classes));
    }

    pub fn set_style(&mut self, popup: &Popup, id: usize, css: &str) {
        self.set_attribute(popup, id, "style", Some(css));
    }

    pub fn set_attribute(
        &mut self,
        popup: &Popup,
        id: usize,
        name: &str,
        value: Option<&str>,
    ) -> bool {
        let changes: Vec<(usize, Change)> = if name == "class" {
            let old: Vec<String> = self.dom.nodes[id]
                .element()
                .unwrap()
                .classes()
                .map(str::to_string)
                .collect();
            let new: Vec<String> = value
                .unwrap_or("")
                .split_ascii_whitespace()
                .map(str::to_string)
                .collect();
            old.iter()
                .filter(|class| !new.contains(class))
                .chain(new.iter().filter(|class| !old.contains(class)))
                .map(|class| (id, Change::Class(class.clone())))
                .collect()
        } else {
            vec![(id, Change::Attribute(name.to_string()))]
        };

        match value {
            Some(value) => self.dom.set_attribute(id, name, value.to_owned()),
            None => self.dom.remove_attribute(id, name),
        }

        self.update_styles(popup, &changes)
    }

    pub fn set_hover(&mut self, popup: &Popup, id: Option<usize>) -> bool {
        self.set_state(popup, id, ElementState::HOVER, ElementState::HOVER)
    }

    #[cfg(feature = "tools")]
    pub fn set_focus(&mut self, popup: &Popup, id: Option<usize>) -> bool {
        let mut node = id;
        let is_focusable = |n: usize| {
            self.dom.has_attribute(n, "tabindex")
                || (self.dom.tag(n) == "a" && self.dom.has_attribute(n, "href"))
                || self.dom.tag(n) == "summary"
        };

        while let Some(n) = node.filter(|&n| !is_focusable(n)) {
            node = self.dom.nodes[n].parent;
        }

        self.set_state(popup, node, ElementState::FOCUS, ElementState::FOCUS_WITHIN)
    }

    fn set_state(
        &mut self,
        popup: &Popup,
        id: Option<usize>,
        own: ElementState,
        ancestors: ElementState,
    ) -> bool {
        let mut states = FxHashMap::default();
        let mut node = id;
        while let Some(n) = node {
            states.insert(
                n,
                if node == id {
                    own | ancestors
                } else {
                    ancestors
                },
            );
            node = self.dom.nodes[n]
                .parent
                .filter(|&parent| self.dom.nodes[parent].element().is_some());
        }

        let mut changes = Vec::new();
        for n in 0..self.dom.nodes.len() {
            let Some(state) = self.dom.nodes[n].element().map(|element| element.state) else {
                continue;
            };

            let toggled = (state ^ states.get(&n).copied().unwrap_or(ElementState::empty()))
                & (own | ancestors);
            if !toggled.is_empty() {
                self.dom.element_mut(n).state.toggle(toggled);
                changes.push((n, Change::State(toggled)));
            }
        }

        self.update_styles(popup, &changes)
    }

    fn update_styles(&mut self, popup: &Popup, changes: &[(usize, Change)]) -> bool {
        let mut cascade = Cascade::new(&popup.rules, popup.device, &self.container_sizes);
        let has_changed_styles = cascade.restyle(&self.dom, &mut self.styles, changes);
        self.asks_containers |= cascade.asks_containers();
        has_changed_styles
    }

    pub fn link(&self, id: usize) -> Option<PopupLink> {
        let mut node = Some(id);
        while let Some(n) =
            node.filter(|&n| self.dom.tag(n) != "a" || !self.dom.has_attribute(n, "href"))
        {
            node = self.dom.nodes[n].parent;
        }

        let href = self.dom.nodes[node?].element()?.attribute("href")?;

        Some(match href.strip_prefix("search.html") {
            Some(query) => {
                let found = url::form_urlencoded::parse(query.trim_start_matches('?').as_bytes())
                    .find(|(key, _)| key == "query");
                PopupLink::Lookup(
                    found
                        .map(|(_, value)| value.into_owned())
                        .unwrap_or_default(),
                )
            }
            None => PopupLink::Open(href.to_string()),
        })
    }

    pub fn tag(&self, id: usize) -> &str {
        self.dom.tag(id)
    }

    pub fn attribute(&self, id: usize, name: &str) -> Option<&str> {
        self.dom.nodes[id].element()?.attribute(name)
    }

    pub fn has_class(&self, id: usize, class: &str) -> bool {
        self.dom.nodes[id]
            .element()
            .is_some_and(|element| element.classes().any(|class_name| class_name == class))
    }

    pub fn parent(&self, id: usize) -> Option<usize> {
        self.dom.nodes[id].parent
    }

    pub fn children(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        self.dom.nodes[id].children()
    }

    pub fn closest_with_class(&self, id: usize, class: &str) -> Option<usize> {
        let mut node = Some(id);
        while let Some(n) = node.filter(|&n| !self.has_class(n, class)) {
            node = self.parent(n);
        }
        node
    }

    pub fn closest_with_tag(&self, id: usize, tag: &str) -> Option<usize> {
        let mut node = Some(id);
        while let Some(n) = node.filter(|&n| self.tag(n) != tag) {
            node = self.parent(n);
        }
        node
    }

    pub fn elements_with_class<'a>(&'a self, class: &'a str) -> impl Iterator<Item = usize> + 'a {
        (0..self.dom.nodes.len()).filter(move |&id| self.has_class(id, class))
    }

    pub fn restyle(&mut self, popup: &Popup) {
        let mut cascade = Cascade::new(&popup.rules, popup.device, &self.container_sizes);
        self.styles = cascade.style_dom(&self.dom);
        self.asks_containers = cascade.asks_containers();
    }

    pub(crate) fn asks_containers(&self) -> bool {
        self.asks_containers
    }

    pub(crate) fn set_container_sizes(
        &mut self,
        popup: &Popup,
        sizes: FxHashMap<usize, (f32, f32)>,
    ) -> bool {
        let changed = sizes
            .iter()
            .filter(|(id, size)| {
                self.container_sizes
                    .get(id)
                    .is_none_or(|old| old.0 != size.0 || old.1.to_bits() != size.1.to_bits())
            })
            .map(|(&id, _)| id);
        let removed = self
            .container_sizes
            .keys()
            .copied()
            .filter(|id| !sizes.contains_key(id));
        let changes: Vec<(usize, Change)> = changed
            .chain(removed)
            .map(|id| (id, Change::ContainerSize))
            .collect();
        self.container_sizes = sizes;
        self.update_styles(popup, &changes)
    }

    #[cfg(feature = "tools")]
    pub fn has_pointer_cursor(&self, id: usize) -> bool {
        self.computed_style(id)
            .is_some_and(|style| style.inherited_box.cursor == "pointer")
    }

    pub(crate) fn display(&self, id: usize) -> Display {
        self.styles
            .get(id)
            .and_then(Option::as_ref)
            .map_or(Display::None, |styled| styled.style.layout.display)
    }

    pub(crate) fn original_display(&self, id: usize) -> Display {
        self.styles
            .get(id)
            .and_then(Option::as_ref)
            .map_or(Display::None, |styled| styled.original_display)
    }

    pub fn computed_style(&self, id: usize) -> Option<Arc<ComputedStyle>> {
        self.styles
            .get(id)?
            .as_ref()
            .map(|styled| styled.style.clone())
    }

    pub fn pseudo_style(&self, id: usize, pseudo: PseudoElement) -> Option<Arc<ComputedStyle>> {
        self.styles.get(id)?.as_ref()?.pseudo(pseudo).cloned()
    }

    pub(crate) fn custom_color(
        &self,
        popup: &Popup,
        id: usize,
        name: &str,
    ) -> Option<css::values::Rgba> {
        let styled = self.styles.get(id)?.as_ref()?;
        let text = styled.customs.get(name)?;
        let context = css::values::Context::new(
            styled.style.font.font_size,
            16.0,
            (popup.device.width, popup.device.height),
            popup.device.dark,
        );
        let color = cssparser::Parser::new(text)
            .parse_entirely(|input| css::types::parse_color(input, &context))
            .ok()?;
        Some(
            color.resolve(
                styled
                    .style
                    .inherited_text
                    .color
                    .resolve(css::values::Rgba::BLACK),
            ),
        )
    }

    pub fn marker_style(&self, id: usize) -> Option<Arc<ComputedStyle>> {
        self.pseudo_style(id, PseudoElement::Marker)
    }

    pub(crate) fn first_letter_style(
        &self,
        popup: &Popup,
        container: usize,
        parent: usize,
    ) -> Option<Arc<ComputedStyle>> {
        let parent = self.styles.get(parent)?.as_ref()?;
        let root = self.dom.nodes[0].first_child.unwrap();
        let root_font_size = self
            .computed_style(root)
            .map_or(16.0, |style| style.font.font_size);
        let node = &self.dom.nodes[container];
        let containers = Containers {
            dom: &self.dom,
            styles: &self.styles,
            sizes: &self.container_sizes,
            dark: popup.device.dark,
            is_asked: Cell::new(false),
        };
        let matched = popup.rules.matched(
            node,
            Some(PseudoElement::FirstLetter),
            &popup.device,
            None,
            &mut Matching::default(),
            &|query| containers.matches(Some(container), query),
            None,
        );

        let styled = Cascade::new(&popup.rules, popup.device, &self.container_sizes).style_element(
            node,
            &matched,
            Some(PseudoElement::FirstLetter),
            Some(parent),
            root_font_size,
            false,
        );
        Some(styled.style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use css::properties::Property;

    fn defaults() -> PopupDefaults {
        PopupDefaults {
            family: "\"Hiragino Sans\", \"Hiragino Kaku Gothic ProN\", Arial, \"Noto Sans JP\", \"Noto Sans CJK JP\", \"Meiryo\", sans-serif".into(),
            kanji_family: String::new(),
            size: 14.0,
            dark: false,
            compact_glossaries: true,
        }
    }

    #[test]
    fn natural_sizes_as_the_browser() {
        let svg = |tag: &str| {
            image_size(format!("<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" {tag}><rect/></svg>").as_bytes())
        };
        assert_eq!(svg(r#"width="24" height="12px""#), Some((24.0, 12.0)));
        assert_eq!(svg(r#"width="40" viewBox="0 0 20 10""#), Some((40.0, 20.0)));
        assert_eq!(
            svg(r#"height='30' viewBox="0,0,20,10""#),
            Some((60.0, 30.0))
        );
        assert_eq!(svg(r#"viewBox="0 0 30 10""#), Some((300.0, 100.0)));
        assert_eq!(svg(r#"width="1em" stroke-width="2""#), Some((300.0, 150.0)));
        assert_eq!(svg(r#"width="100%" height="10""#), Some((300.0, 10.0)));

        for format in [
            image::ImageFormat::Png,
            image::ImageFormat::Gif,
            image::ImageFormat::Bmp,
        ] {
            let mut bytes = Vec::new();
            image::RgbaImage::new(7, 3)
                .write_to(&mut std::io::Cursor::new(&mut bytes), format)
                .unwrap();
            assert_eq!(image_size(&bytes), Some((7.0, 3.0)));
        }
    }

    #[test]
    fn a_kanji_entry_separates_readings_from_meanings_only_where_both_are() {
        let mut popup = Popup::new((400.0, 300.0), 1.0, &defaults());
        popup.flush_stylesheets();

        let kanji = KanjiResult {
            character: "日".into(),
            entries: vec![
                KanjiEntry {
                    dict_name: "A".into(),
                    onyomi: "ニチ".into(),
                    kunyomi: "ひ".into(),
                    meanings: vec!["sun".into(), "day".into()],
                },
                KanjiEntry {
                    dict_name: "B".into(),
                    meanings: vec!["sun".into()],
                    ..Default::default()
                },
            ],
        };
        let document = popup.styled_kanji(&kanji, 366.0);
        let with_class = |name: &str| {
            (0..document.dom.nodes.len())
                .filter(|&id| {
                    document.dom.nodes[id]
                        .element()
                        .and_then(|element| element.attribute("class"))
                        == Some(name)
                })
                .collect::<Vec<_>>()
        };

        assert_eq!(with_class("kanji-separator").len(), 1);
        assert_eq!(with_class("kanji-reading-label").len(), 2);
        let dictionaries: Vec<_> = with_class("glossary-group")
            .into_iter()
            .map(|id| document.attribute(id, "data-dictionary"))
            .collect();
        assert_eq!(dictionaries, [Some("A"), Some("B")]);
        assert_eq!(
            document
                .computed_style(with_class("kanji")[0])
                .unwrap()
                .font
                .font_size,
            120.0
        );
    }

    #[test]
    fn a_restyle_after_set_dark_keeps_the_document_and_takes_the_dark_styles() {
        let mut popup = Popup::new((400.0, 300.0), 1.0, &defaults());
        popup.flush_stylesheets();

        let kanji = KanjiResult {
            character: "日".into(),
            entries: vec![KanjiEntry {
                dict_name: "A".into(),
                meanings: vec!["sun".into()],
                ..Default::default()
            }],
        };
        let mut document = popup.styled_kanji(&kanji, 366.0);
        let html = document.dom.nodes[0].first_child.unwrap();
        let color = |document: &PopupDocument| {
            document
                .computed_style(html)
                .unwrap()
                .inherited_text
                .color
                .clone()
        };
        let light = color(&document);
        let nodes = document.dom.nodes.len();

        popup.set_dark(true);
        popup.flush_stylesheets();
        document.set_theme(&popup);
        document.restyle(&popup);

        assert_eq!(
            document.dom.nodes[html]
                .element()
                .unwrap()
                .attribute("data-theme"),
            Some("dark")
        );
        assert_eq!(document.dom.nodes.len(), nodes);
        assert_ne!(color(&document), light);
    }

    #[test]
    fn an_image_takes_its_size_from_the_host_and_keeps_the_dictionarys_as_preferred() {
        struct FixedSize;
        impl commands::Files for FixedSize {
            fn read(&self, _: &str, _: &str) -> Option<Vec<u8>> {
                None
            }
            fn image_size(&self, _: &str, _: &str) -> Option<(f64, f64)> {
                Some((200.0, 100.0))
            }
        }

        let styles = |popup: &Popup, content: &str| {
            let glossary = serde_json::json!({ "dictionary": "D", "content": content });
            let document = popup.styled_glossary("D", &[&glossary], 366.0);
            (0..document.dom.nodes.len())
                .filter_map(|id| {
                    document.dom.nodes[id]
                        .element()
                        .and_then(|element| element.attribute("style"))
                        .map(str::to_string)
                })
                .collect::<Vec<_>>()
        };
        let mut popup = Popup::new((400.0, 300.0), 1.0, &defaults());
        popup.flush_stylesheets();

        let from_content = styles(
            &popup,
            r#"[{"type":"structured-content","content":{"tag":"img","path":"a.png","width":200,"height":100,"preferredWidth":50,"preferredHeight":40}}]"#,
        );
        popup.files = Some(Box::new(FixedSize));

        let from_host = styles(
            &popup,
            r#"[{"type":"structured-content","content":{"tag":"img","path":"a.png","width":50,"height":40}}]"#,
        );
        assert!(!from_host.is_empty());
        assert_eq!(from_host, from_content);
    }

    #[test]
    fn e_ink_defaults_preserve_incremental_layout_and_precede_custom_styles() {
        let mut popup = Popup::new((400.0, 300.0), 1.0, &defaults());
        let entry = LookupResult {
            glossaries: vec![GlossaryEntry {
                dictionary: "D".into(),
                content: r#"["x"]"#.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let shadows = |popup: &Popup| {
            let document = popup.styled_entry(&entry, 0, 366.0);
            let group = (0..document.dom.nodes.len())
                .find(|&id| document.tag(id) == "details")
                .unwrap();
            document
                .computed_style(group)
                .unwrap()
                .effects
                .box_shadow
                .len()
        };

        assert!(shadows(&popup) > 0);
        popup.add_base_css(E_INK_CSS);
        assert!(!popup.base_needs_full_tree);
        popup.flush_stylesheets();
        assert_eq!(shadows(&popup), 0);
        popup.set_settings(PopupSettings {
            custom_css: ".glossary-group { box-shadow: 0 2px 4px black; }".into(),
            ..PopupSettings::default()
        });
        popup.flush_stylesheets();
        assert_eq!(shadows(&popup), 1);
    }

    #[test]
    fn e_ink_labels_and_borders_follow_the_theme() {
        use css::values::Rgba;

        let mut popup = Popup::new((400.0, 300.0), 1.0, &defaults());
        popup.add_base_css(E_INK_CSS);
        popup.flush_stylesheets();
        let entry = LookupResult {
            frequencies: vec![FrequencyEntry {
                dictionary: "D".into(),
                frequencies: vec![Frequency::default()],
            }],
            ..Default::default()
        };
        let mut document = popup.styled_entry(&entry, 0, 366.0);
        let label = (0..document.dom.nodes.len())
            .find(|&id| document.has_class(id, "frequency-dict-label"))
            .unwrap();

        for (dark, ink) in [(false, Rgba::BLACK), (true, Rgba::new(1.0, 1.0, 1.0, 1.0))] {
            popup.set_dark(dark);
            popup.flush_stylesheets();
            document.set_theme(&popup);
            document.restyle(&popup);
            let style = document.computed_style(label).unwrap();
            assert_eq!(style.inherited_text.color.resolve(Rgba::TRANSPARENT), ink);
            assert_eq!(
                style.border.border_right_color.resolve(Rgba::TRANSPARENT),
                ink
            );
        }
    }

    #[test]
    fn the_custom_sheet_comes_after_the_dictionary_sheets() {
        let mut popup = Popup::new((400.0, 300.0), 1.0, &defaults());
        popup.set_settings(PopupSettings {
            custom_css: ".dict-name { color: rgb(1, 2, 3); }".into(),
            ..PopupSettings::default()
        });
        popup.add_dictionary_css("D", ".dict-name { color: rgb(4, 5, 6); }");
        popup.flush_stylesheets();

        let entry = LookupResult {
            glossaries: vec![GlossaryEntry {
                dictionary: "D".into(),
                content: r#"["x"]"#.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let document = popup.styled_entry(&entry, 0, 366.0);
        let name = (0..document.dom.nodes.len())
            .find(|&id| {
                document.dom.nodes[id]
                    .element()
                    .and_then(|element| element.attribute("class"))
                    == Some("dict-name")
            })
            .unwrap();

        assert_eq!(
            commands::rgba(
                document
                    .computed_style(name)
                    .unwrap()
                    .inherited_text
                    .color
                    .resolve(css::values::Rgba::BLACK),
                1.0
            ),
            [1, 2, 3, 255]
        );
    }

    #[test]
    fn word_break_break_word_is_a_word_break_of_its_own() {
        let mut popup = Popup::new((400.0, 300.0), 1.0, &defaults());
        popup.add_dictionary_css(
            "D",
            "td { word-break: keep-all; } td:last-child { word-break: break-word !important; }",
        );
        popup.flush_stylesheets();

        let entry = LookupResult {
            glossaries: vec![GlossaryEntry {
                dictionary: "D".into(),
                content: r#"[{"type": "structured-content", "content": {"tag": "table", "content": {"tag": "tr", "content": [{"tag": "td", "content": "a"}, {"tag": "td", "content": "b"}]}}}]"#.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let document = popup.styled_entry(&entry, 0, 366.0);
        let cells: Vec<usize> = (0..document.dom.nodes.len())
            .filter(|&id| document.tag(id) == "td")
            .collect();
        let breaks = |id: usize| {
            let style = document.computed_style(id).unwrap();
            (
                computed_value(&style, Property::WordBreak),
                computed_value(&style, Property::OverflowWrap),
            )
        };

        assert_eq!(breaks(cells[0]), ("keep-all".into(), "normal".into()));
        assert_eq!(breaks(cells[1]), ("break-word".into(), "normal".into()));
    }

    #[test]
    fn hover_says_whether_any_style_changed() {
        let mut popup = Popup::new((400.0, 300.0), 1.0, &defaults());
        popup.set_settings(PopupSettings {
            custom_css: ".dict-name:hover { color: rgb(1, 2, 3); }".into(),
            ..PopupSettings::default()
        });
        popup.flush_stylesheets();

        let entry = LookupResult {
            glossaries: vec![GlossaryEntry {
                dictionary: "D".into(),
                content: r#"["x"]"#.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut entry_document = popup.styled_entry(&entry, 0, 366.0);
        let with_class = |document: &PopupDocument, name: &str| {
            (0..document.dom.nodes.len())
                .find(|&id| {
                    document.dom.nodes[id]
                        .element()
                        .and_then(|element| element.attribute("class"))
                        == Some(name)
                })
                .unwrap()
        };
        let (name, glossary) = (
            with_class(&entry_document, "dict-name"),
            with_class(&entry_document, "glossary-group"),
        );

        assert!(!entry_document.set_hover(&popup, Some(glossary)));
        assert!(entry_document.set_hover(&popup, Some(name)));
        assert!(!entry_document.set_hover(&popup, Some(name)));
        assert_eq!(
            commands::rgba(
                entry_document
                    .computed_style(name)
                    .unwrap()
                    .inherited_text
                    .color
                    .resolve(css::values::Rgba::BLACK),
                1.0
            ),
            [1, 2, 3, 255]
        );
        assert!(entry_document.set_hover(&popup, None));
    }

    #[test]
    fn alternate_deinflections_have_separate_tag_rows() {
        let popup = Popup::new((360.0, 500.0), 2.0, &defaults());
        let entry = serde_json::from_str(
            r#"{"deinflectionTraceRows":[[{"name":"A"},{"name":"B"}],[{"name":"C"}]]}"#,
        )
        .unwrap();
        let document = popup.styled_entry(&entry, 0, 360.0);
        let tags: Vec<_> = document.elements_with_class("deinflection-tag").collect();
        assert_eq!(tags.len(), 3);
        assert_eq!(document.parent(tags[0]), document.parent(tags[1]));
        assert_ne!(document.parent(tags[0]), document.parent(tags[2]));
    }
}
