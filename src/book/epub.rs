use std::fs::File;
use std::io::Read;
use std::path::Path;

use encoding_rs::{Encoding, UTF_8};
use rbook::ebook::element::Href;
use rbook::ebook::toc::TocEntryKind;
use rbook::epub::metadata::EpubVersion;
use roxmltree::{Document, Node, ParsingOptions};
use zip::ZipArchive;

use crate::book::{LoadedSpineItem, replace_entities};
use crate::tree::{percent_decode, resolve};

pub struct Epub {
    zip: ZipArchive<File>,
    pub spine: Vec<String>,
    pub toc: Vec<(String, usize, Option<String>)>,
    pub is_rtl: bool,
    pub package: Package,
}

pub struct Package {
    pub directory: String,
    pub title: Option<String>,
    pub author: Option<String>,
    pub language: Option<String>,
    pub cover_id: Option<String>,
    pub resources: Vec<Resource>,
    pub spine_items: Vec<SpineItem>,
    pub contents: Vec<ContentsEntry>,
    pub guide: Vec<GuideEntry>,
}

pub struct Resource {
    pub id: String,
    pub href: String,
    pub path: String,
    pub media_type: String,
    pub properties: String,
}

pub struct SpineItem {
    pub resource: usize,
    pub is_linear: bool,
}

pub struct ContentsEntry {
    pub label: String,
    pub depth: usize,
    pub spine: Option<usize>,
    pub fragment: Option<String>,
}

pub struct GuideEntry {
    pub kind: String,
    pub spine: Option<usize>,
}

pub struct SpineItemInfo {
    pub characters: usize,
    pub fragments: Option<Vec<(String, usize)>>,
    pub images: Vec<String>,
}

const XHTML: &str = "application/xhtml+xml";
const IMAGE_EXTENSIONS: [&str; 3] = ["jpg", "jpeg", "png"];

impl Epub {
    pub fn open(path: &Path) -> Result<Epub, String> {
        let book = rbook::Epub::options()
            .retain_variants(true)
            .open(path)
            .map_err(|error| error.to_string())?;
        let resources: Vec<Resource> = book
            .manifest()
            .iter()
            .map(|item| Resource {
                id: item.id().to_string(),
                href: item.href_raw().as_str().to_string(),
                path: local_path(item.href()),
                media_type: item.media_type().to_string(),
                properties: item.properties().as_str().to_string(),
            })
            .collect();
        let spine_items: Vec<SpineItem> = book
            .spine()
            .iter()
            .filter_map(|entry| {
                let item = entry.manifest_entry()?;
                let item = match item.fallback() {
                    Some(fallback)
                        if item.media_type() != XHTML && fallback.media_type() == XHTML =>
                    {
                        fallback
                    }
                    _ => item,
                };
                Some(SpineItem {
                    resource: item.index(),
                    is_linear: entry.is_linear(),
                })
            })
            .collect();
        let spine: Vec<String> = spine_items
            .iter()
            .map(|item| resources[item.resource].path.clone())
            .collect();

        if spine.is_empty() {
            return Err("the spine names no document".to_string());
        }

        let mut zip = ZipArchive::new(File::open(path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
        let anchors = resources
            .iter()
            .find(|resource| {
                resource
                    .properties
                    .split_whitespace()
                    .any(|property| property == "nav")
            })
            .and_then(|nav| read(&mut zip, &nav.path))
            .map(|bytes| anchor_labels(&decode(&bytes)))
            .unwrap_or_default();
        let mut anchors = anchors.into_iter();

        let contents: Vec<ContentsEntry> = book
            .toc()
            .contents()
            .iter()
            .flat_map(|root| root.flatten())
            .map(|entry| {
                let href = entry.href();
                let nav_label = entry
                    .href_raw()
                    .filter(|_| entry.version() == EpubVersion::EPUB3)
                    .and_then(|href| anchors.find(|(anchor, _)| anchor == href.as_str()))
                    .map(|(_, label)| label);
                ContentsEntry {
                    label: nav_label.unwrap_or_else(|| entry.label().to_string()),
                    depth: entry.depth() - 1,
                    spine: href.and_then(|href| spine_index(&spine, href)),
                    fragment: href.and_then(|href| fragment(href.as_str())),
                }
            })
            .collect();
        let toc = contents
            .iter()
            .filter_map(|entry| {
                Some((
                    entry.label.split_whitespace().collect::<Vec<_>>().join(" "),
                    entry.spine?,
                    entry.fragment.clone(),
                ))
            })
            .collect();
        let guide = book
            .toc()
            .by_kind_version(TocEntryKind::Landmarks, EpubVersion::EPUB2)
            .iter()
            .flat_map(|root| root.flatten())
            .map(|entry| GuideEntry {
                kind: entry.kind_raw().unwrap_or_default().to_string(),
                spine: entry.href().and_then(|href| spine_index(&spine, href)),
            })
            .collect();
        let metadata = book.metadata();
        let creators: Vec<_> = metadata.creators().collect();
        let author = creators
            .iter()
            .find(|creator| creator.roles().any(|role| role.code() == "aut"))
            .or(creators.first())
            .map(|creator| creator.value().to_string());
        let package = Package {
            directory: local_path(book.package().directory()),
            title: metadata
                .by_property("dc:title")
                .next()
                .map(|title| title.value().to_string()),
            author,
            language: metadata
                .language()
                .map(|language| language.value().to_string()),
            cover_id: metadata
                .by_property("cover")
                .last()
                .map(|cover| cover.value().to_string()),
            resources,
            spine_items,
            contents,
            guide,
        };

        Ok(Epub {
            zip,
            spine,
            toc,
            is_rtl: !book.spine().page_direction().is_ltr(),
            package,
        })
    }

    pub fn contains(&self, path: &str) -> bool {
        self.zip.index_for_name(path).is_some()
    }

    pub fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        read(&mut self.zip, path)
    }

    pub fn open_file(&mut self, path: &str) -> Option<impl Read + '_> {
        self.zip.by_name(path).ok()
    }

    pub fn text(&mut self, path: &str) -> Option<String> {
        Some(decode(&self.read(path)?))
    }

    pub fn spine_item_info(&self, spine: usize, spine_item: &LoadedSpineItem) -> SpineItemInfo {
        let tree = &spine_item.tree;
        let mut names: Vec<&str> = self
            .package
            .contents
            .iter()
            .filter(|entry| entry.spine == Some(spine))
            .filter_map(|entry| entry.fragment.as_deref())
            .collect();
        names.sort_unstable();
        names.dedup();

        let fragments = (!names.is_empty()).then(|| {
            names
                .iter()
                .filter_map(|name| Some((name.to_string(), spine_item.fragment_position(name)?)))
                .collect()
        });
        let directory = match self.package.directory.as_str() {
            "" => String::new(),
            directory => format!("{directory}/"),
        };
        let images = tree
            .images
            .iter()
            .filter(|image| !image.is_gaiji)
            .map(|image| image.path.as_str())
            .filter(|path| {
                path.starts_with(&directory)
                    && IMAGE_EXTENSIONS.contains(&extension(path).to_lowercase().as_str())
                    && self.contains(path)
            })
            .map(|path| path[directory.len()..].to_string())
            .collect();

        SpineItemInfo {
            characters: spine_item.counts.total(),
            fragments,
            images,
        }
    }
}

fn extension(path: &str) -> &str {
    let name = &path[path.rfind('/').map_or(0, |slash| slash + 1)..];
    name.rfind('.')
        .filter(|&dot| dot > 0)
        .map_or("", |dot| &name[dot + 1..])
}

fn read(zip: &mut ZipArchive<File>, path: &str) -> Option<Vec<u8>> {
    let mut file = zip.by_name(path).ok()?;
    let mut bytes = Vec::with_capacity(file.size() as usize);
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn anchor_labels(nav: &str) -> Vec<(String, String)> {
    let text = replace_entities(nav);
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let Ok(document) = Document::parse_with_options(&text, options) else {
        return Vec::new();
    };
    let Some(toc) = document
        .descendants()
        .find(|node| node.tag_name().name() == "nav" && is_toc(*node))
    else {
        return Vec::new();
    };

    toc.descendants()
        .filter(|node| node.tag_name().name() == "a")
        .filter_map(|anchor| {
            Some((
                anchor.attribute("href")?.to_string(),
                text_without_ruby(anchor),
            ))
        })
        .collect()
}

fn is_toc(nav: Node) -> bool {
    nav.attributes().any(|attribute| {
        attribute.name() == "type"
            && attribute
                .value()
                .split_whitespace()
                .any(|kind| kind == "toc")
    })
}

fn text_without_ruby(node: Node) -> String {
    let text: String = node
        .descendants()
        .filter(|text| {
            text.is_text()
                && !text
                    .ancestors()
                    .any(|ancestor| matches!(ancestor.tag_name().name(), "rt" | "rp"))
        })
        .filter_map(|text| text.text())
        .collect();

    text.split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

fn local_path(href: Href) -> String {
    href.path().decode().trim_start_matches('/').to_string()
}

fn spine_index(spine: &[String], href: Href) -> Option<usize> {
    let path = local_path(href);
    spine
        .iter()
        .position(|spine_item_path| *spine_item_path == path)
}

pub fn decode(bytes: &[u8]) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    let label = ["encoding=", "charset="].iter().find_map(|key| {
        let rest = &head[head.find(key)? + key.len()..];
        rest.trim_start_matches(['"', '\''])
            .split(['"', '\'', ' ', ';', '>', '?', '/'])
            .next()
    });
    let encoding = label
        .and_then(|label| Encoding::for_label(label.as_bytes()))
        .unwrap_or(UTF_8);

    encoding.decode(bytes).0.into_owned()
}

pub fn link_target(spine: &[String], index: usize, href: &str) -> Option<(usize, Option<String>)> {
    if is_external(href) {
        return None;
    }

    let target = match href.starts_with('#') {
        true => index,
        false => {
            let path = resolve(&spine[index], href);
            spine
                .iter()
                .position(|spine_item_path| *spine_item_path == path)?
        }
    };

    Some((target, fragment(href)))
}

pub fn fragment(href: &str) -> Option<String> {
    href.split_once('#')
        .map(|(_, encoded)| percent_decode(encoded))
        .filter(|decoded| !decoded.is_empty())
}

pub fn is_external(href: &str) -> bool {
    href.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || "+-.".contains(ch))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_names_a_spine_item_by_its_path_from_the_one_it_is_in() {
        let spine = [
            "OEBPS/text/a.xhtml".to_string(),
            "OEBPS/notes/b c.xhtml".to_string(),
        ];

        assert_eq!(
            link_target(&spine, 0, "../notes/b%20c.xhtml#%E6%B3%A8"),
            Some((1, Some("注".to_string())))
        );
        assert_eq!(
            link_target(&spine, 1, "#here"),
            Some((1, Some("here".to_string())))
        );
        assert_eq!(link_target(&spine, 0, "a.xhtml#"), Some((0, None)));
        assert_eq!(link_target(&spine, 0, "missing.xhtml"), None);
        assert_eq!(link_target(&spine, 0, "https://example.com/a.xhtml"), None);
    }
}
