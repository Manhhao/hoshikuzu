use crate::book::count::is_counted;
use crate::book::replace_entities;

pub fn counted_text(html: &str) -> String {
    readable_text(html)
        .chars()
        .filter(|&ch| is_counted(ch))
        .collect()
}

pub fn readable_text(html: &str) -> String {
    replace_text_entities(&remove_tags(&visible_markup(html)))
}

pub(crate) fn visible_markup(html: &str) -> String {
    let text = remove_elements(body(html), &["rt", "rp"], false);

    remove_elements(&text, &["script", "style"], false)
}

pub(crate) fn replace_text_entities(text: &str) -> String {
    remove_numeric_entities(text)
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn body(html: &str) -> &str {
    html.find("<body")
        .and_then(|start| {
            let end = html[start + 5..].find("</body>")? + start + 5 + "</body>".len();
            Some(&html[start..end])
        })
        .unwrap_or(html)
}

fn remove_elements(text: &str, names: &[&str], closes_any: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let element_end = names.iter().find_map(|name| {
            let after_name = tail.strip_prefix('<')?.strip_prefix(name)?;
            let open_end = tail.len() - after_name.len() + after_name.find('>')? + 1;
            let closes: Vec<String> = match closes_any {
                true => names.iter().map(|name| format!("</{name}>")).collect(),
                false => vec![format!("</{name}>")],
            };
            closes
                .iter()
                .filter_map(|close| {
                    Some(open_end + tail[open_end..].find(close.as_str())? + close.len())
                })
                .min()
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

fn remove_numeric_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find("&#") {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let digits = tail[2..].strip_prefix(['x', 'X']).unwrap_or(&tail[2..]);
        let digit_count = digits.bytes().take_while(u8::is_ascii_hexdigit).count();
        let is_entity = digit_count > 0 && digits[digit_count..].starts_with(';');

        match is_entity {
            true => rest = &digits[digit_count + 1..],
            false => {
                out.push('&');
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
    let text = remove_tags(&remove_elements(body(source), &["rt", "rp"], true));
    let text: Vec<char> = decode_entities(&text).chars().collect();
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

fn decode_entities(text: &str) -> String {
    let text = replace_entities(text);
    let mut out = String::with_capacity(text.len());
    let mut rest = &*text;

    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let end = tail
            .bytes()
            .position(|byte| !(byte.is_ascii_alphanumeric() || byte == b'#'))
            .unwrap_or(tail.len());
        let decoded = tail[end..]
            .starts_with(';')
            .then(|| decode_entity(&tail[..end]))
            .flatten();

        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);

    out
}

fn decode_entity(name: &str) -> Option<char> {
    let number = match name.strip_prefix('#') {
        Some(digits) => match digits.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => digits.parse().ok(),
        },
        None => None,
    };

    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => number.and_then(char::from_u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counted_text_keeps_the_readable_letters_of_the_body() {
        let html = concat!(
            "<html><head><title>題</title><style>p{}</style></head>",
            "<body><p>漢<ruby>字<rp>(</rp><rt>じ</rt><rp>)</rp></ruby>、かな。</p>",
            "<script>x</script><p>&#12354;&amp;quot;&lt;b&gt; ab１</p></body></html>"
        );

        assert_eq!(counted_text(html).chars().count(), 4 + 4 + 1 + 3);
        assert_eq!(counted_text("<p>本<>文</p>"), "本文");
        assert_eq!(counted_text("&#xg;").chars().count(), 2);
    }

    #[test]
    fn a_source_offset_counts_decoded_text_without_readings_and_takes_the_selection_s_lead() {
        let source = "<body><p>&amp;&#12354;<ruby>漢<rt>かん</rt></ruby>&nbsp;「字</p></body>";

        assert_eq!(source_offset(source, 2, "字"), 5);
        assert_eq!(source_offset(source, 2, "「字"), 4);
        assert_eq!(source_offset(source, 9, ""), 6);
    }
}
