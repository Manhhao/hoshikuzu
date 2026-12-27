use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use selectors::matching::QuirksMode;
use selectors::matching::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, SelectorCaches,
    matches_selector_list,
};
use selectors::parser::{ParseRelative, SelectorList};
use serde_json::Value;

use super::build::{Builder, GlossaryEntry, is_part_of_speech, parse_tags};
use super::commands::Files;
use crate::css::dom::{Dom, Kind};
use crate::css::properties::parse_declaration;
use crate::css::selectors::{DomElement, Impl, SelectorParser};

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];
const GLOSSARY_OPEN: &str = "<div style=\"text-align: left;\" class=\"yomitan-glossary\"><ol>";
const GLOSSARY_CLOSE: &str = "</ol></div>";

pub(super) fn wrap_glossary(list: &str) -> String {
    format!("{GLOSSARY_OPEN}{list}{GLOSSARY_CLOSE}")
}
const COMPACT_GLOSSARIES: &str = r#"ul[data-sc-content="glossary"] > li:not(:first-child)::before {
  white-space: pre-wrap;
  content: ' | ';
  display: inline;
  color: #777777;
}

ul[data-sc-content="glossary"] > li {
  display: inline;
}

ul[data-sc-content="glossary"] {
  display: inline;
  list-style: none;
  padding-left: 0;
}"#;

type StyleRules = Vec<(SelectorList<Impl>, String)>;

static RULES: LazyLock<StyleRules> = LazyLock::new(|| {
    let json: Vec<Value> =
        serde_json::from_str(include_str!("structured-content-style.json")).unwrap();
    json.iter()
        .map(|rule| {
            let selectors = rule["selectors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|selector| selector.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(",");
            let styles: Vec<(&str, &str)> = rule["styles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
                .collect();
            let has_unprefixed = |name: &str| {
                let unprefixed = name
                    .strip_prefix('-')
                    .filter(|rest| !rest.starts_with('-'))
                    .and_then(|rest| rest.split_once('-'));
                unprefixed.is_some_and(|(_, unprefixed_name)| {
                    styles.iter().any(|style| style.0 == unprefixed_name)
                })
            };
            let css = styles
                .iter()
                .filter(|style| !has_unprefixed(style.0))
                .map(|(name, value)| format!("{name}:{value};"))
                .collect();

            (
                SelectorList::parse(
                    &SelectorParser,
                    &mut cssparser::Parser::new(&selectors),
                    ParseRelative::No,
                )
                .unwrap(),
                css,
            )
        })
        .collect()
});

pub struct DictionaryMedia {
    pub dictionary: String,
    pub path: String,
    pub filename: String,
}

pub struct Mining<'a> {
    styles: &'a FxHashMap<String, String>,
    collects_media: bool,
    compact_glossaries: bool,
    scale: f32,
    files: Option<&'a dyn Files>,
}

fn inline_style(text: &str) -> String {
    text.split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
        .filter(|(name, value)| parse_declaration(name, value).is_some())
        .map(|(name, value)| format!("{name}: {value};"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn in_gaiji_wrapper(dom: &Dom, id: usize) -> bool {
    let mut marked = false;
    for element in std::iter::successors(dom.nodes[id].parent, |&id| dom.nodes[id].parent)
        .filter_map(|id| dom.nodes[id].element())
    {
        // Browsers close an enclosing link at the image's own <a>, which can
        // leave the image outside the wrapper targeted by the dictionary.
        if element.attribute("class") == Some("gloss-link") {
            return false;
        }
        marked |= element.attribute("data-sc-img").is_some()
            && (element.attribute("data-sc-gaiji").is_some()
                || element.attribute("data-sc-class") == Some("gaiji"));
    }
    marked
}

fn glossary_labels(glossaries: &[GlossaryEntry]) -> Vec<String> {
    let mut previous: Option<(&str, Vec<&str>)> = None;

    glossaries
        .iter()
        .map(|glossary| {
            let dictionary = glossary.dictionary.as_str();
            let mut parts_of_speech: Vec<&str> = parse_tags(&glossary.definition_tags)
                .filter(|tag| is_part_of_speech(tag))
                .collect();
            parts_of_speech.sort();
            parts_of_speech.dedup();

            let follows_dictionary = previous
                .as_ref()
                .is_some_and(|(name, _)| *name == dictionary);
            let repeats_parts_of_speech = previous
                .as_ref()
                .is_some_and(|(name, parts)| *name == dictionary && *parts == parts_of_speech);
            let label: Vec<String> = parse_tags(&glossary.definition_tags)
                .filter(|tag| !repeats_parts_of_speech || !is_part_of_speech(tag))
                .chain((!follows_dictionary).then_some(dictionary))
                .map(escape_expression)
                .collect();
            previous = Some((dictionary, parts_of_speech));

            match label.is_empty() {
                true => String::new(),
                false => format!("<i>({})</i> ", label.join(", ")),
            }
        })
        .collect()
}

fn escape_expression(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            '`' => out.push_str("&#x60;"),
            '=' => out.push_str("&#x3D;"),
            _ => out.push(c),
        }
    }

    out
}

fn escape(text: &str, in_attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if in_attribute => out.push_str("&quot;"),
            '<' if !in_attribute => out.push_str("&lt;"),
            '>' if !in_attribute => out.push_str("&gt;"),
            '\n' if !in_attribute => out.push_str("<br>"),
            _ => out.push(c),
        }
    }
}

fn serialize(dom: &Dom, id: usize, out: &mut String) {
    for child in dom.nodes[id].children() {
        match &dom.nodes[child].kind {
            Kind::Text(text) => escape(text, false, out),
            Kind::Element(element) => {
                out.push('<');
                out.push_str(&element.name);
                for (name, value) in &element.attributes {
                    out.push_str(&format!(" {}=\"", &**name));
                    escape(value, true, out);
                    out.push('"');
                }
                out.push('>');

                if !VOID_ELEMENTS.contains(&&*element.name) {
                    serialize(dom, child, out);
                    out.push_str(&format!("</{}>", &*element.name));
                }
            }
            Kind::Document => {}
        }
    }
}

pub(super) struct CardMedia {
    enabled: bool,
    files: Vec<DictionaryMedia>,
}

impl CardMedia {
    pub(super) fn filename(&mut self, dictionary: &str, path: &str) -> Option<String> {
        if !self.enabled {
            return None;
        }
        if let Some(file) = self
            .files
            .iter()
            .find(|file| file.dictionary == dictionary && file.path == path)
        {
            return Some(file.filename.clone());
        }
        let filename = format!(
            "hoshi_dict_{}.{}",
            self.files.len(),
            path.rsplit('.').next().unwrap()
        );
        self.files.push(DictionaryMedia {
            dictionary: dictionary.to_owned(),
            path: path.to_owned(),
            filename: filename.clone(),
        });
        Some(filename)
    }
}

fn unique<'a>(items: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }

    out
}

impl<'a> Mining<'a> {
    pub fn new(
        styles: &'a FxHashMap<String, String>,
        collects_media: bool,
        compact_glossaries: bool,
        scale: f32,
        files: Option<&'a dyn Files>,
    ) -> Mining<'a> {
        Mining {
            styles,
            collects_media,
            compact_glossaries,
            scale,
            files,
        }
    }

    fn glossary_items<'b>(
        &self,
        glossaries: &'b [GlossaryEntry],
    ) -> (Vec<&'b str>, Vec<(&'b str, String)>, Vec<DictionaryMedia>) {
        let mut media = CardMedia {
            enabled: self.collects_media,
            files: Vec::new(),
        };
        let definitions: Vec<(&str, String)> = glossaries
            .iter()
            .map(|glossary| {
                let dictionary = glossary.dictionary.as_str();
                let content = serde_json::from_str(&glossary.content).unwrap();
                (dictionary, self.glossary(dictionary, &content, &mut media))
            })
            .collect();
        let names = unique(definitions.iter().map(|definition| definition.0));
        let styles: Vec<String> = names.iter().map(|name| self.scoped_css(name)).collect();
        let items: Vec<(&str, String)> = definitions
            .iter()
            .zip(glossary_labels(glossaries))
            .map(|((dictionary, content), label)| {
                let mut html = format!(
                    "<li data-dictionary=\"{}\">{label}{content}</li>",
                    escape_expression(dictionary)
                );
                let style = &styles[names.iter().position(|name| name == dictionary).unwrap()];
                if !style.is_empty() {
                    html += &format!("<style>{style}</style>");
                }
                (*dictionary, html)
            })
            .collect();

        (names, items, media.files)
    }

    #[cfg(feature = "anki")]
    pub(super) fn glossary_groups(
        &self,
        glossaries: &[GlossaryEntry],
    ) -> (Vec<(String, String)>, Vec<DictionaryMedia>) {
        let (names, items, media) = self.glossary_items(glossaries);
        let groups = names
            .iter()
            .map(|name| {
                let list: String = items
                    .iter()
                    .filter(|(dictionary, _)| dictionary == name)
                    .map(|(_, html)| html.as_str())
                    .collect();
                (name.to_string(), list)
            })
            .collect();

        (groups, media)
    }

    pub fn glossary_fields(
        &self,
        glossaries: &[GlossaryEntry],
    ) -> (String, Vec<(String, String)>, Vec<DictionaryMedia>) {
        let (names, items, media) = self.glossary_items(glossaries);
        let all: String = items.iter().map(|(_, html)| html.as_str()).collect();
        let single = names
            .iter()
            .map(|name| {
                let list: String = items
                    .iter()
                    .filter(|(dictionary, _)| dictionary == name)
                    .map(|(_, html)| html.as_str())
                    .collect();
                (name.to_string(), wrap_glossary(&list))
            })
            .collect();

        (wrap_glossary(&all), single, media)
    }

    fn glossary(&self, dictionary: &str, content: &Value, media: &mut CardMedia) -> String {
        let items: Vec<String> = content
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| self.format_glossary(dictionary, entry, media))
            .filter(|item| !item.is_empty())
            .collect();

        if items.len() <= 1 {
            items.concat()
        } else if self.compact_glossaries {
            items.join(" | ")
        } else {
            format!(
                "<ul>{}</ul>",
                items
                    .iter()
                    .map(|item| format!("<li>{item}</li>"))
                    .collect::<String>()
            )
        }
    }

    fn format_glossary(&self, dictionary: &str, entry: &Value, media: &mut CardMedia) -> String {
        let escape_text = |text: &str| {
            text.replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('\n', "<br>")
        };
        let Value::Object(object) = entry else {
            return entry.as_str().map(escape_text).unwrap_or_default();
        };

        let kind = object.get("type").and_then(Value::as_str);

        if kind == Some("text") {
            return escape_text(object.get("text").and_then(Value::as_str).unwrap_or(""));
        }

        if !matches!(kind, Some("image" | "structured-content")) {
            return String::new();
        }

        let mut dom = Dom::new();
        let container = dom.add_element(0, "div");
        let root = (kind == Some("structured-content")).then(|| dom.add_element(container, "span"));

        if let Some(root) = root {
            dom.set_attribute(root, "class", "structured-content");
        }

        let mut builder = Builder {
            dom: &mut dom,
            dictionary: dictionary.into(),
            scale: self.scale,
            media: Some(media),
            files: self.files,
        };

        match root {
            Some(root) => {
                builder.content(root, object.get("content").unwrap_or(&Value::Null), None)
            }
            None => builder.image(container, entry),
        }

        self.normalize_html(dom, container)
    }

    fn normalize_html(&self, mut dom: Dom, container: usize) -> String {
        let mut elements = Vec::new();
        let mut stack = vec![container];
        while let Some(id) = stack.pop() {
            if id != container && dom.nodes[id].is_element() {
                elements.push(id);
            }

            stack.extend(std::iter::successors(dom.nodes[id].last_child, |&child| {
                dom.nodes[child].previous_sibling
            }));
        }

        let mut caches = SelectorCaches::default();
        let mut context = MatchingContext::new(
            MatchingMode::Normal,
            None,
            &mut caches,
            QuirksMode::NoQuirks,
            NeedsSelectorFlags::No,
            MatchingForInvalidation::No,
        );
        let mut has_gaiji = false;
        let styles: Vec<_> = elements
            .iter()
            .map(|&id| {
                let node = &dom.nodes[id];
                let element = node.element().unwrap();
                let class = element
                    .attribute("class")
                    .filter(|class| !class.is_empty())?;
                let gaiji = matches!(
                    class,
                    "gloss-image-link" | "gloss-image-container" | "gloss-image"
                ) && in_gaiji_wrapper(&dom, id);

                let target = DomElement::new(node);
                let mut css: String = RULES
                    .iter()
                    .filter(|(list, _)| matches_selector_list(list, target, &mut context))
                    .map(|(_, css)| css.as_str())
                    .collect();
                // An inline limit would override the dictionary's own gaiji sizing.
                if gaiji && class == "gloss-image-link" {
                    has_gaiji = true;
                    css = css.replace("max-width:100%;", "");
                }
                css.push_str(&inline_style(element.attribute("style").unwrap_or("")));
                Some((css, gaiji))
            })
            .collect();

        for (&id, css) in elements.iter().zip(styles) {
            if let Some((css, gaiji)) = css {
                if !gaiji {
                    dom.remove_attribute(id, "class");
                }
                dom.remove_attribute(id, "style");

                if !css.is_empty() {
                    dom.set_attribute(id, "style", css);
                }
            }

            let is_structured = |key: &str| {
                key.strip_prefix("sc")
                    .is_some_and(|rest| !rest.starts_with(|ch: char| ch.is_ascii_lowercase()))
            };
            dom.element_mut(id)
                .attributes
                .retain(|(name, _)| name.strip_prefix("data-").is_none_or(is_structured));
        }

        let mut out = String::new();
        serialize(&dom, container, &mut out);
        if has_gaiji {
            out.push_str(
                "<style>:where(.yomitan-glossary .gloss-image-link){max-width:100%;}</style>",
            );
        }
        out
    }

    fn scoped_css(&self, dictionary: &str) -> String {
        let mut css = match self.styles.get(dictionary).filter(|css| !css.is_empty()) {
            Some(css) => format!(
                ".yomitan-glossary {{[data-dictionary=\"{}\"] {{{css}\n}}\n}}",
                dictionary.replace('\\', "\\\\").replace('"', "\\\"")
            ),
            None => String::new(),
        };
        if self.compact_glossaries {
            css += &format!(".yomitan-glossary {{{COMPACT_GLOSSARIES}\n}}");
        }

        css
    }
}
