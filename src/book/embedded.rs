use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use roxmltree::{Document, Node};

use super::{Store, read_image_size};
use crate::tree::{self, EmbeddedImage};

pub(super) fn wrapped_image<'a>(svg: Node<'a, '_>) -> Option<&'a str> {
    let mut image = None;
    for node in svg.descendants().skip(1).filter(Node::is_element) {
        if node.has_attribute("transform") {
            return None;
        }
        match node.tag_name().name() {
            "title" | "desc" | "metadata" | "g" => {}
            "image" if image.is_none() => image = Some(node),
            _ => return None,
        }
    }
    tree::DocumentNode::local_attribute(image?, "href")
}

pub(super) fn svg(node: Node<'_, '_>) -> Option<EmbeddedImage> {
    let source = &node.document().input_text()[node.range()];
    let tag = source.split_once('>')?.0;
    let mut namespaces = String::new();
    if !tag.contains("xmlns=") {
        namespaces.push_str(r#" xmlns="http://www.w3.org/2000/svg""#);
    }
    if source.contains("xlink:") && !tag.contains("xmlns:xlink=") {
        namespaces.push_str(r#" xmlns:xlink="http://www.w3.org/1999/xlink""#);
    }
    let content = source.strip_prefix("<svg")?;
    Some(EmbeddedImage {
        extension: "svg",
        bytes: format!("<svg{namespaces}{content}").into_bytes().into(),
        size: tree::svg_size(node).unwrap_or((300.0, 150.0)),
    })
}

pub(super) fn data_image(url: &str) -> Option<EmbeddedImage> {
    let data = data_url::DataUrl::process(url).ok()?;
    if data.mime_type().type_ != "image" {
        return None;
    }
    let extension = match data.mime_type().subtype.as_str() {
        "png" => "png",
        "jpeg" | "jpg" => "jpg",
        "gif" => "gif",
        "svg+xml" => "svg",
        "webp" => "webp",
        "avif" => "avif",
        _ => return None,
    };
    let (bytes, _) = data.decode_to_vec().ok()?;
    let (width, height) = read_image_size(bytes.as_slice())?;
    Some(EmbeddedImage {
        extension,
        bytes: bytes.into(),
        size: (width as f32, height as f32),
    })
}

pub(super) fn with_resources(bytes: Vec<u8>, path: &str, store: &mut Store) -> Vec<u8> {
    let Ok(source) = std::str::from_utf8(&bytes) else {
        return bytes;
    };
    let Ok(document) = Document::parse(source) else {
        return bytes;
    };
    let mut remaining = 24 * 1024 * 1024usize;
    let mut out = String::new();
    let mut at = 0;
    for image in document
        .descendants()
        .filter(|node| node.has_tag_name("image"))
        .take(1024)
    {
        let Some(href) = image.attributes().find(|a| a.name() == "href") else {
            continue;
        };
        let target = href.value();
        if target.contains(':') || target.starts_with(['#', '/']) {
            continue;
        }
        let Some(data) = store.read(&tree::resolve(path, target)) else {
            continue;
        };
        let Ok(format) = image::guess_format(&data) else {
            continue;
        };
        let Some(left) = remaining.checked_sub(data.len()) else {
            break;
        };
        remaining = left;
        let range = href.range_value();
        out.push_str(&source[at..range.start]);
        out.push_str("data:");
        out.push_str(format.to_mime_type());
        out.push_str(";base64,");
        STANDARD.encode_string(data, &mut out);
        at = range.end;
    }
    if at == 0 {
        return bytes;
    }
    out.push_str(&source[at..]);
    out.into_bytes()
}
