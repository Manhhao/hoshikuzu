use std::borrow::Cow;

use quick_xml::{Reader, events::Event};

use crate::book::count::is_counted;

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

pub fn counted_text(html: &str) -> String {
    readable_text(html)
        .chars()
        .filter(|&ch| is_counted(ch))
        .collect()
}

pub fn readable_text(html: &str) -> String {
    entities(&visible(html, false), Destination::Text).into_owned()
}

pub fn replace_entities(html: &str) -> Cow<'_, str> {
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
        let xml = replace_entities(source);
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
