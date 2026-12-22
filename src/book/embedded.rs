use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use roxmltree::{Attribute, Node};

use super::{Store, read_image_size};
use crate::tree::{self, EmbeddedImage};

fn image_href<'a, 'input>(image: Node<'a, 'input>) -> Option<Attribute<'a, 'input>> {
    image
        .attributes()
        .find(|a| a.name() == "href" && a.namespace().is_none())
        .or_else(|| image.attribute_node(("http://www.w3.org/1999/xlink", "href")))
}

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
    Some(image_href(image?)?.value())
}

pub(super) fn svg(node: Node<'_, '_>) -> Option<EmbeddedImage> {
    let input = node.document().input_text();
    let source = &input[node.range()];
    let name = source[1..]
        .split([' ', '\t', '\r', '\n', '/', '>'])
        .next()?;
    let mut xml = format!("<{name}");
    let default = if name.contains(':') {
        node.default_namespace()
    } else {
        Some("http://www.w3.org/2000/svg")
    };
    let mut declare = |prefix: Option<&str>, uri: &str| {
        xml.push_str(" xmlns");
        if let Some(prefix) = prefix {
            xml.push(':');
            xml.push_str(prefix);
        }
        xml.push_str("=\"");
        xml.push_str(
            &uri.replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;"),
        );
        xml.push('"');
    };
    if let Some(uri) = default {
        declare(None, uri);
    }
    for ns in node.namespaces() {
        if let Some(prefix) = ns.name() {
            declare(Some(prefix), ns.uri());
        }
    }
    for attribute in node.attributes() {
        xml.push(' ');
        xml.push_str(&input[attribute.range()]);
    }
    if let Some(first) = node.first_child() {
        xml.push('>');
        xml.push_str(&input[first.range().start..node.range().end]);
    } else {
        xml.push_str("/>");
    }
    Some(EmbeddedImage {
        extension: "svg",
        bytes: xml.into_bytes().into(),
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
    let Some(document) = crate::svg::document(&bytes) else {
        return bytes;
    };
    let source = document.input_text();
    let mut remaining = 24 * 1024 * 1024usize;
    let mut out = String::new();
    let mut at = 0;
    for image in document
        .descendants()
        .filter(|node| node.has_tag_name("image"))
        .take(1024)
    {
        let Some(href) = image_href(image) else {
            continue;
        };
        let range = href.range_value();
        if range.start < at || range.start < image.range().start || range.end > image.range().end {
            continue;
        }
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
