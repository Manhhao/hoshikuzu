use std::borrow::Cow;

use quick_xml::{Reader, events::Event};

use super::{Destination, entities};
use crate::book::count::is_counted;

pub fn counted_text(html: &str) -> String {
    readable_text(html)
        .chars()
        .filter(|&ch| is_counted(ch))
        .collect()
}

pub fn readable_text(html: &str) -> String {
    entities(&visible(html, false), Destination::Text).into_owned()
}

pub(super) fn xml_markup(html: &str) -> Cow<'_, str> {
    if !html.contains("<!--") && !html.contains("<![CDATA[") {
        return entities(html, Destination::Xml);
    }
    let mut text = String::with_capacity(html.len());
    let mut at = 0;
    for (start, _) in html.match_indices("<!") {
        if start < at {
            continue;
        }
        let section = &html[start..];
        let end = if let Some(comment) = section.strip_prefix("<!--") {
            comment.split_once("-->")
        } else if let Some(cdata) = section.strip_prefix("<![CDATA[") {
            cdata.split_once("]]>")
        } else {
            continue;
        };
        text.push_str(&entities(&html[at..start], Destination::Xml));
        at = end.map_or(html.len(), |(_, rest)| html.len() - rest.len());
        text.push_str(&html[start..at]);
    }
    text.push_str(&entities(&html[at..], Destination::Xml));
    Cow::Owned(text)
}

pub fn visible_markup(html: &str) -> String {
    visible(html, true)
}

fn visible(html: &str, keep_tags: bool) -> String {
    let mut reader = Reader::from_str(html);
    reader.config_mut().allow_dangling_amp = true;
    let mut out = String::with_capacity(html.len());
    let hidden = |name: &str| matches!(name, "rt" | "rp" | "script" | "style");

    loop {
        let start = reader.buffer_position() as usize;
        let event = match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(event) => event,
        };
        let raw = &html[start..reader.buffer_position() as usize];
        match event {
            Event::Start(tag) if hidden(tag.name().as_ref()) => {
                let _ = reader.read_to_end(tag.name());
            }
            Event::Empty(tag) if hidden(tag.name().as_ref()) => {}
            Event::Start(tag) if tag.name().as_ref() == "body" => {
                out.clear();
                if keep_tags {
                    out.push_str(raw);
                }
            }
            Event::End(tag) if tag.name().as_ref() == "body" => {
                if keep_tags {
                    out.push_str(raw);
                }
                break;
            }
            Event::Comment(_) => {}
            Event::CData(text) => {
                out.push_str(&quick_xml::escape::partial_escape(text.into_inner()))
            }
            Event::Text(_) | Event::GeneralRef(_) => out.push_str(raw),
            _ if keep_tags => out.push_str(raw),
            _ => {}
        }
    }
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
        assert_eq!(
            visible_markup("<p><!--x--><![CDATA[<a>&]]></p>"),
            "<p>&lt;a&gt;&amp;</p>"
        );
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
    fn markup_and_offsets_share_xml_tag_boundaries() {
        let html = r#"<body><ruby title='a>b'>A<rt title="a/>b">X</rt></ruby>。<rp/>B</body>"#;
        assert_eq!(
            visible_markup(html),
            r#"<body><ruby title='a>b'>A</ruby>。B</body>"#
        );
        assert_eq!(readable_text(html), "A。B");
        assert_eq!(source_offset(html, 1, "B"), 2);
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
