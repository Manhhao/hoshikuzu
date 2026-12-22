use std::borrow::Cow;

use super::{Destination, entities};
use crate::book::count::is_counted;

pub fn counted_text(html: &str) -> String {
    readable_text(html)
        .chars()
        .filter(|&ch| is_counted(ch))
        .collect()
}

pub fn readable_text(html: &str) -> String {
    entities(&remove_tags(&visible_markup(html)), Destination::Text).into_owned()
}

pub(super) fn markup(html: &str, destination: Destination) -> Cow<'_, str> {
    let xml = destination == Destination::Xml;
    let ordinary = |s| {
        if xml {
            entities(s, Destination::Xml)
        } else {
            Cow::Borrowed(s)
        }
    };
    if !html.contains("<!--") && !html.contains("<![CDATA[") {
        return ordinary(html);
    }
    let mut text = String::with_capacity(html.len());
    let mut at = 0;
    for (start, _) in html.match_indices("<!") {
        if start < at {
            continue;
        }
        let section = &html[start..];
        let (prefix, end) = if section.starts_with("<!--") {
            ("<!--", "-->")
        } else if section.starts_with("<![CDATA[") {
            ("<![CDATA[", "]]>")
        } else {
            continue;
        };
        text.push_str(&ordinary(&html[at..start]));
        let Some((content, rest)) = section[prefix.len()..].split_once(end) else {
            if xml {
                text.push_str(section);
            }
            return Cow::Owned(text);
        };
        at = html.len() - rest.len();
        if xml {
            text.push_str(&html[start..at]);
        } else if end == "]]>" {
            for ch in content.chars() {
                match ch {
                    '&' => text.push_str("&amp;"),
                    '<' => text.push_str("&lt;"),
                    '>' => text.push_str("&gt;"),
                    _ => text.push(ch),
                }
            }
        }
    }
    text.push_str(&ordinary(&html[at..]));
    Cow::Owned(text)
}

pub fn visible_markup(html: &str) -> String {
    let html = markup(html, Destination::Text);
    remove_elements(body(&html), &["rt", "rp", "script", "style"])
}

fn body(html: &str) -> &str {
    html.find("<body")
        .and_then(|start| {
            let end = html[start + 5..].find("</body>")? + start + 5 + "</body>".len();
            Some(&html[start..end])
        })
        .unwrap_or(html)
}

fn remove_elements(text: &str, names: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let element_end = names.iter().find_map(|name| {
            let after_name = tail.strip_prefix('<')?.strip_prefix(name)?;
            if !after_name.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/') {
                return None;
            }
            let open_end = tail.len() - after_name.len() + after_name.find('>')? + 1;
            if tail[..open_end].ends_with("/>") {
                return Some(open_end);
            }
            let close = format!("</{name}>");
            Some(open_end + tail[open_end..].find(&close)? + close.len())
        });

        match element_end {
            Some(end) => rest = &tail[end..],
            None => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);

    out
}

pub(crate) fn remove_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let tag_end = tail.find('>').filter(|&end| end > 1).map(|end| end + 1);

        match tag_end {
            Some(end) => rest = &tail[end..],
            None => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);

    out
}

pub fn source_offset(source: &str, characters: usize, selected: &str) -> usize {
    let lead = selected
        .chars()
        .take_while(|&ch| !is_counted(ch))
        .filter(|ch| !ch.is_whitespace())
        .count();
    let text: Vec<char> = readable_text(source).chars().collect();
    let first = text
        .iter()
        .enumerate()
        .filter(|&(_, &ch)| is_counted(ch))
        .nth(characters)
        .map_or(text.len(), |(at, _)| at);

    text[..first]
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, ch)| !ch.is_whitespace())
        .take(lead)
        .last()
        .map_or(first, |(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_with_markup_contribute_neither_body_text_nor_offsets() {
        let html = "<!--<body>誤</body>--><body>前<!--<div>é</div><p>消す</p>-->後</body>";
        assert_eq!(readable_text(html), "前後");
        assert_eq!(counted_text(html), "前後");
        assert_eq!(source_offset(html, 1, "後"), 1);
        assert_eq!(readable_text("<body>前<!--以降"), "前");
    }

    #[test]
    fn references_respect_xml_boundaries_and_cdata_is_literal_text() {
        for (html, text) in [
            ("<p>&#93;&#93;></p>", "]]>"),
            ("<p><!-- &#45;&#45; -->字</p>", "字"),
            (
                "<p><![CDATA[&#65;<rt>字</rt><!--x-->]]></p>",
                "&#65;<rt>字</rt><!--x-->",
            ),
            ("<p>&#x5d;]>&#0;&#x110000;</p>", "]]>��"),
        ] {
            let xml = super::super::replace_entities(html);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            let body: String = doc
                .descendants()
                .filter(|n| n.is_text())
                .filter_map(|n| n.text())
                .collect();
            assert_eq!(body, text);
            assert_eq!(readable_text(html), text);
        }
        let source = "<p>前<![CDATA[&#65;]]>後</p>";
        assert_eq!(counted_text(source), "前65後");
        assert_eq!(source_offset(source, 3, "後"), 6);
    }

    #[test]
    fn counted_text_keeps_the_readable_letters_of_the_body() {
        let html = concat!(
            "<html><head><title>題</title><style>p{}</style></head>",
            "<body><p>漢<ruby>字<rp>(</rp><rt>じ</rt><rp>)</rp></ruby>、かな。</p>",
            "<script>x</script><p>&#12354;&amp;quot;&lt;b&gt; ab１</p></body></html>"
        );

        assert_eq!(counted_text(html), "漢字かなあquotbab１");
        assert_eq!(counted_text("<p>本<>文</p>"), "本文");
        assert_eq!(counted_text("&#xg;").chars().count(), 2);
    }

    #[test]
    fn character_references_decode_once_in_text_and_remain_text_in_xml() {
        let source = "<body>&#X2A83D;&#12354;&#60;b&#62;&amp;lt;&quot;&apos;&eacute;&amp;</body>";
        let xml = super::super::replace_entities(source);
        let document = roxmltree::Document::parse(&xml).unwrap();
        let text = readable_text(source);
        assert_eq!(text, "\u{2a83d}あ<b>&lt;\"'é&");
        assert_eq!(document.root_element().text(), Some(text.as_str()));
        assert_eq!(counted_text(source), "\u{2a83d}あblt");
        assert_eq!(readable_text("&#0;&#xD800;&#x110000;&#xg;"), "���&#xg;");
    }

    #[test]
    fn offsets_follow_the_same_visible_text_as_selections() {
        for hidden in [
            "<script>x</script>",
            "<script><![CDATA[x]]></script>",
            "<style>p{}</style>",
            "<style><![CDATA[p{}]]></style>",
            "<!--<style>--><script>y</script>",
        ] {
            let html = format!("<body>{hidden}<p>A。<ruby>B<rt>び</rt></ruby></p></body>");
            assert_eq!(readable_text(&html), "A。B");
            assert_eq!(source_offset(&html, 1, "B"), 2);
            assert_eq!(source_offset(&html, 1, "。B"), 1);
            assert_eq!(source_offset(&html, 2, ""), 3);
        }
    }

    #[test]
    fn a_source_offset_counts_decoded_text_without_readings_and_takes_the_selection_s_lead() {
        let source = "<body><p>&amp;&#12354;<ruby>漢<rt>かん</rt></ruby>&nbsp;「字</p></body>";

        assert_eq!(source_offset(source, 2, "字"), 5);
        assert_eq!(source_offset(source, 2, "「字"), 4);
        assert_eq!(source_offset(source, 9, ""), 6);
    }
}
