use rustc_hash::FxHashMap;
use serde::Deserialize;

use super::build::{
    downstep_positions, is_mora_pitch_high, kana_morae, pitch_pattern, segment_furigana,
};
use super::commands::Files;
use super::mining::{DictionaryMedia, Mining};
use super::{FrequencyEntry, LookupResult, PitchPosition};

fn pitch_position_text(position: &PitchPosition) -> String {
    match position {
        PitchPosition::Pattern(pattern) => downstep_positions(pattern)
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(","),
        PitchPosition::Downstep(downstep) => downstep.to_string(),
    }
}

fn pitch_category(
    reading: &str,
    position: &PitchPosition,
    is_verb_or_adjective: bool,
) -> Option<&'static str> {
    let downstep = match position {
        PitchPosition::Pattern(pattern) => downstep_positions(pattern)[0],
        PitchPosition::Downstep(downstep) => *downstep,
    };

    match downstep {
        0 => Some("heiban"),
        _ if is_verb_or_adjective => (downstep > 0).then_some("kifuku"),
        1 => Some("atamadaka"),
        2.. => Some(if downstep as usize >= kana_morae(reading).len() {
            "odaka"
        } else {
            "nakadaka"
        }),
        _ => None,
    }
}

fn create_pronunciation_graph(mora_count: usize, position: &PitchPosition) -> String {
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" style=\"display:inline-block;vertical-align:middle;height:1.5em;\" focusable=\"false\" viewBox=\"0 0 {} 100\">",
        50 * (mora_count + 1)
    );

    if mora_count > 0 {
        let point = |mora_index: usize| {
            (
                mora_index * 50 + 25,
                if is_mora_pitch_high(mora_index, position) {
                    25
                } else {
                    75
                },
            )
        };
        let circle = |style: &str, (x, y): (usize, usize), radius: u32| {
            format!("<circle style=\"{style}\" cx=\"{x}\" cy=\"{y}\" r=\"{radius}\"></circle>")
        };
        let line = (0..mora_count)
            .map(|mora_index| format!("{} {}", point(mora_index).0, point(mora_index).1))
            .collect::<Vec<_>>()
            .join(" L");
        let ((x, y), (tail_x, tail_y)) = (point(mora_count - 1), point(mora_count));

        svg += &format!(
            "<path style=\"fill:none;stroke-width:5;stroke:currentColor;\" d=\"M{line}\"></path><path style=\"fill:none;stroke-width:5;stroke:currentColor;stroke-dasharray:5 5;\" d=\"M{x} {y} L{tail_x} {tail_y}\"></path>"
        );

        for mora_index in 0..mora_count {
            svg += &if is_mora_pitch_high(mora_index, position)
                && !is_mora_pitch_high(mora_index + 1, position)
            {
                circle(
                    "fill:none;stroke-width:5;stroke:currentColor;",
                    point(mora_index),
                    15,
                ) + &circle("fill:currentColor;", point(mora_index), 5)
            } else {
                circle(
                    "stroke-width:5;fill:currentColor;stroke:currentColor;",
                    point(mora_index),
                    15,
                )
            };
        }

        svg += &format!(
            "<path style=\"fill:none;stroke-width:5;stroke:currentColor;\" d=\"M0 13 L15 -13 L-15 -13 Z\" transform=\"translate({tail_x},{tail_y})\"></path>"
        );
    }

    svg + "</svg>"
}

fn frequency_harmonic_rank(frequencies: &[FrequencyEntry]) -> String {
    let mut seen = Vec::new();
    let mut values = Vec::new();
    for group in frequencies {
        if !group.dictionary.is_empty() && seen.contains(&group.dictionary.as_str()) {
            continue;
        }

        seen.push(group.dictionary.as_str());
        let Some(first) = group.frequencies.first() else {
            continue;
        };

        let parsed = first
            .display_value
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<f64>()
            .ok()
            .filter(|value| *value > 0.0);
        if let Some(value) = parsed.or(Some(first.value as f64).filter(|value| *value > 0.0)) {
            values.push(value);
        }
    }

    if values.is_empty() {
        return "9999999".into();
    }

    ((values.len() as f64 / values.iter().map(|value| 1.0 / value).sum::<f64>()).floor() as u64)
        .to_string()
}

const GLOSSARY_OPEN: &str = "<div style=\"text-align: left;\" class=\"yomitan-glossary\"><ol>";
const GLOSSARY_CLOSE: &str = "</ol></div>";

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MinedCard {
    pub selection: String,
    pub selected_dictionary: String,
    pub audio: String,
}

#[derive(Default)]
pub struct CardContent {
    pub expression: String,
    pub reading: String,
    pub matched: String,
    pub furigana: String,
    pub furigana_plain: String,
    pub frequencies: String,
    pub frequency_harmonic_rank: String,
    pub glossary: String,
    pub pitch_accent_positions: String,
    pub pitch_accent_categories: String,
    pub pitch_accent_graphs: String,
    pub single_glossaries: FxHashMap<String, String>,
    pub media: Vec<DictionaryMedia>,
    pub mined: MinedCard,
}

fn construct_frequency_html(entry: &LookupResult) -> String {
    let items: String = entry
        .frequencies
        .iter()
        .flat_map(|group| {
            group
                .frequencies
                .iter()
                .map(move |frequency| (group, frequency))
        })
        .map(|(group, frequency)| {
            let value = if frequency.display_value.is_empty() {
                frequency.value.to_string()
            } else {
                frequency.display_value.clone()
            };
            format!("<li>{}: {value}</li>", group.dictionary)
        })
        .collect();

    if entry.frequencies.is_empty() {
        String::new()
    } else {
        format!("<ul style=\"text-align: left;\">{items}</ul>")
    }
}

fn pitch_positions(entry: &LookupResult) -> Vec<&PitchPosition> {
    entry
        .pitches
        .iter()
        .flat_map(|group| &group.pitches)
        .map(|accent| &accent.position)
        .collect()
}

fn construct_pitch_accent_graphs_html(
    entry: &LookupResult,
    reading: &str,
    deduplicate_pitch_accents: bool,
) -> String {
    let mora_count = kana_morae(reading).len();
    let mut seen = Vec::new();
    let graphs: Vec<String> = pitch_positions(entry)
        .into_iter()
        .filter(|position| {
            !deduplicate_pitch_accents || {
                let pattern = pitch_pattern(position, mora_count);
                !seen.contains(&pattern) && {
                    seen.push(pattern);
                    true
                }
            }
        })
        .map(|position| create_pronunciation_graph(mora_count, position))
        .collect();

    match graphs.len() {
        0 => String::new(),
        1 => graphs[0].clone(),
        _ => format!(
            "<ol>{}</ol>",
            graphs
                .iter()
                .map(|graph| format!("<li>{graph}</li>"))
                .collect::<String>()
        ),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub entry: LookupResult,
    pub styles: FxHashMap<String, String>,
    pub collects_media: bool,
    pub compact_glossaries: bool,
    pub excluded_dictionaries: Vec<String>,
    pub deduplicate_pitch_accents: bool,
    #[serde(flatten)]
    pub mined: MinedCard,
}

pub fn card_content(card: Card, files: Option<&dyn Files>) -> CardContent {
    let entry = &card.entry;
    let (expression, reading) = (entry.expression.clone(), entry.reading.clone());
    let segments = segment_furigana(&expression, &reading);
    let furigana: String = segments
        .iter()
        .map(|(text, furigana)| {
            if furigana.is_empty() {
                text.clone()
            } else {
                format!("<ruby>{text}<rt>{furigana}</rt></ruby>")
            }
        })
        .collect();
    let furigana_plain: String = segments
        .iter()
        .map(|(text, kana)| {
            if kana.is_empty() {
                format!("{text} ")
            } else {
                format!("{text}[{kana}]")
            }
        })
        .collect();

    let (_, single_glossaries, media) = Mining::new(
        &card.styles,
        card.collects_media,
        card.compact_glossaries,
        1.0,
        files,
    )
    .glossary_fields(&entry.glossaries);
    let glossary = single_glossaries
        .iter()
        .filter(|(name, _)| !card.excluded_dictionaries.contains(name))
        .map(|(_, html)| &html[GLOSSARY_OPEN.len()..html.len() - GLOSSARY_CLOSE.len()])
        .collect::<String>();

    let positions = pitch_positions(entry);
    let positions_html = positions.iter().map(|position| format!("<li><span style=\"display:inline;\"><span>[</span><span>{}</span><span>]</span></span></li>", pitch_position_text(position))).collect::<String>();
    let is_verb_or_adjective = entry
        .rules
        .iter()
        .any(|tag| tag.starts_with('v') || tag.starts_with("adj-i"));
    let mut categories: Vec<&str> = Vec::new();
    for category in positions
        .iter()
        .filter_map(|position| pitch_category(&reading, position, is_verb_or_adjective))
    {
        if !categories.contains(&category) {
            categories.push(category);
        }
    }

    CardContent {
        frequencies: construct_frequency_html(entry),
        frequency_harmonic_rank: frequency_harmonic_rank(&entry.frequencies),
        glossary: format!("{GLOSSARY_OPEN}{glossary}{GLOSSARY_CLOSE}"),
        pitch_accent_positions: if positions.is_empty() {
            String::new()
        } else {
            format!("<ol>{positions_html}</ol>")
        },
        pitch_accent_categories: categories.join(","),
        pitch_accent_graphs: construct_pitch_accent_graphs_html(
            entry,
            &reading,
            card.deduplicate_pitch_accents,
        ),
        expression,
        reading,
        matched: entry.matched.clone(),
        furigana,
        furigana_plain,
        single_glossaries: single_glossaries.into_iter().collect(),
        media,
        mined: card.mined,
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TermDictionary {
    pub title: String,
    pub category: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FieldContext {
    #[serde(skip)]
    pub card: CardContent,
    pub dictionaries: Vec<TermDictionary>,
    pub sentence: String,
    pub cloze_offset: Option<usize>,
    pub document_title: Option<String>,
    pub selected_glossary_fallback: String,
    pub popup_selection_text_fallback: String,
    pub extra: FxHashMap<String, String>,
}

impl FieldContext {
    pub fn fill(&self, template: &str) -> String {
        replace_handlebars(template, |handlebar| self.value(handlebar))
    }

    pub fn tags(&self, template: &str) -> String {
        replace_handlebars(template, |handlebar| {
            self.value(handlebar)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join("_")
        })
    }

    fn value(&self, handlebar: &str) -> String {
        if let Some(value) = self.extra.get(handlebar) {
            return value.clone();
        }

        let card = &self.card;
        if let Some(name) = handlebar
            .strip_prefix("{single-glossary-")
            .and_then(|rest| rest.strip_suffix('}'))
        {
            let glossary = |name: &str| {
                card.single_glossaries
                    .get(name)
                    .cloned()
                    .unwrap_or_default()
            };
            return match (
                name.strip_suffix("-brief"),
                name.strip_suffix("-no-dictionary"),
            ) {
                (Some(base), _) => strip_glossary_headers(&glossary(base)),
                (_, Some(base)) => strip_dictionary_name(&glossary(base)),
                _ => glossary(name),
            };
        }

        let (base, form) = [
            ("-brief}", Form::Brief),
            ("-no-dictionary}", Form::NoDictionary),
        ]
        .into_iter()
        .find_map(|(suffix, form)| Some((format!("{}}}", handlebar.strip_suffix(suffix)?), form)))
        .unwrap_or((handlebar.to_string(), Form::Full));
        let glossary = match base.as_str() {
            "{glossary}" => Some(card.glossary.clone()),
            "{glossary-first}" => Some(self.first_glossary(None)),
            "{monolingual-definition}" => Some(self.first_glossary(Some("monolingual"))),
            "{bilingual-definition}" => Some(self.first_glossary(Some("bilingual"))),
            "{monolingual-definition-fallback}" => {
                Some(self.glossary_or(Some("monolingual"), "bilingual"))
            }
            "{bilingual-definition-fallback}" => {
                Some(self.glossary_or(Some("bilingual"), "monolingual"))
            }
            "{selected-glossary}" => Some(
                card.single_glossaries
                    .get(&card.mined.selected_dictionary)
                    .cloned()
                    .unwrap_or_else(|| self.fallback(&self.selected_glossary_fallback)),
            ),
            _ => None,
        };
        if let Some(glossary) = glossary {
            return match form {
                Form::Full => glossary,
                Form::Brief => strip_glossary_headers(&glossary),
                Form::NoDictionary => strip_dictionary_name(&glossary),
            };
        }

        let cloze = || cloze_parts(&self.sentence, &card.matched, self.cloze_offset);
        match handlebar {
            "{expression}" => card.expression.clone(),
            "{reading}" => card.reading.clone(),
            "{furigana}" => card.furigana.clone(),
            "{furigana-plain}" => card.furigana_plain.clone(),
            "{frequencies}" => card.frequencies.clone(),
            "{frequency-harmonic-rank}" => card.frequency_harmonic_rank.clone(),
            "{pitch-accent-positions}" => card.pitch_accent_positions.clone(),
            "{pitch-accent-categories}" => card.pitch_accent_categories.clone(),
            "{pitch-accent-graphs}" => card.pitch_accent_graphs.clone(),
            "{pitch-accent-graphs-first}" => first_svg(&card.pitch_accent_graphs).to_string(),
            "{sentence}" => {
                let (prefix, body, suffix) = cloze();
                format!("{prefix}<b>{body}</b>{suffix}")
            }
            "{cloze-prefix}" => cloze().0.to_string(),
            "{cloze-body}" => cloze().1.to_string(),
            "{cloze-suffix}" => cloze().2.to_string(),
            "{document-title}" => self.document_title.clone().unwrap_or_default(),
            "{popup-selection-text}" => match card.mined.selection.as_str() {
                "" => self.fallback(&self.popup_selection_text_fallback),
                selection => selection.to_string(),
            },
            "{audio}" => card.mined.audio.clone(),
            _ => String::new(),
        }
    }

    fn first_glossary(&self, category: Option<&str>) -> String {
        self.dictionaries
            .iter()
            .filter(|dictionary| dictionary.category != "exclude")
            .filter(|dictionary| category.is_none_or(|category| dictionary.category == category))
            .find_map(|dictionary| self.card.single_glossaries.get(&dictionary.title))
            .cloned()
            .unwrap_or_default()
    }

    fn glossary_or(&self, primary: Option<&str>, secondary: &str) -> String {
        match self.first_glossary(primary) {
            glossary if glossary.is_empty() => self.first_glossary(Some(secondary)),
            glossary => glossary,
        }
    }

    fn fallback(&self, handlebar: &str) -> String {
        match handlebar.starts_with("{selected-glossary") || handlebar == "{popup-selection-text}" {
            true => String::new(),
            false => self.value(handlebar),
        }
    }
}

#[derive(Clone, Copy)]
enum Form {
    Full,
    Brief,
    NoDictionary,
}

fn replace_handlebars(template: &str, mut value: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        match tail.find('}') {
            Some(end) => {
                out.push_str(&value(&tail[..end + 1]));
                rest = &tail[end + 1..];
            }
            None => {
                out.push_str(tail);
                rest = "";
            }
        }
    }
    out.push_str(rest);

    out
}

fn replace_glossary_headers(
    html: &str,
    allows_empty: bool,
    replace: impl Fn(&str, &str) -> String,
) -> String {
    const OPEN: &str = "<li data-dictionary=\"";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;

    while let Some(start) = rest.find(OPEN) {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let header = (|| {
            let after_open = &tail[OPEN.len()..];
            let dictionary = &after_open[..after_open.find('"')?];
            let after_dictionary = after_open[dictionary.len()..].strip_prefix("\"><i>")?;
            let label = &after_dictionary[..after_dictionary.find('<')?];
            let after_label = after_dictionary[label.len()..].strip_prefix("</i> ")?;
            (allows_empty || !dictionary.is_empty())
                .then(|| (dictionary, label, tail.len() - after_label.len()))
        })();

        match header {
            Some((dictionary, label, end)) => {
                out.push_str(&replace(dictionary, label));
                rest = &tail[end..];
            }
            None => {
                out.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);

    out
}

fn strip_glossary_headers(html: &str) -> String {
    replace_glossary_headers(html, true, |dictionary, _| {
        format!("<li data-dictionary=\"{dictionary}\">")
    })
}

fn strip_dictionary_name(html: &str) -> String {
    replace_glossary_headers(html, false, |dictionary, label| {
        let stripped = label.replace(&format!(", {dictionary})"), ")");
        match stripped == format!("({dictionary})") {
            true => format!("<li data-dictionary=\"{dictionary}\">"),
            false => format!("<li data-dictionary=\"{dictionary}\"><i>{stripped}</i> "),
        }
    })
}

fn first_svg(html: &str) -> &str {
    html.match_indices("<svg")
        .find(|(at, _)| {
            !html[at + 4..]
                .chars()
                .next()
                .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
        })
        .and_then(|(at, _)| Some(&html[at..at + html[at..].find("</svg>")? + "</svg>".len()]))
        .unwrap_or("")
}

fn cloze_parts<'a>(
    sentence: &'a str,
    matched: &str,
    offset: Option<usize>,
) -> (&'a str, &'a str, &'a str) {
    if matched.is_empty() {
        return (sentence, "", "");
    }

    let at_offset = offset
        .and_then(|offset| utf16_to_byte(sentence, offset))
        .filter(|&start| sentence[start..].starts_with(matched));
    match at_offset.or_else(|| sentence.find(matched)) {
        Some(start) => (
            &sentence[..start],
            &sentence[start..start + matched.len()],
            &sentence[start + matched.len()..],
        ),
        None => (sentence, "", ""),
    }
}

fn utf16_to_byte(text: &str, offset: usize) -> Option<usize> {
    let mut units = 0;
    for (at, ch) in text.char_indices() {
        if units == offset {
            return Some(at);
        }
        units += ch.len_utf16();
    }

    (units == offset).then_some(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::{Frequency, GlossaryEntry, Pitch, PitchEntry};

    fn glossary(dictionary: &str, content: &str) -> GlossaryEntry {
        GlossaryEntry {
            dictionary: dictionary.into(),
            content: content.into(),
            definition_tags: String::new(),
            term_tags: String::new(),
        }
    }

    fn image(path: &str) -> String {
        format!(r#"[{{"type":"structured-content","content":{{"tag":"img","path":"{path}"}}}}]"#)
    }

    fn frequencies(dictionary: &str, value: i64, display_value: &str) -> FrequencyEntry {
        FrequencyEntry {
            dictionary: dictionary.into(),
            frequencies: vec![Frequency {
                value,
                display_value: display_value.into(),
            }],
        }
    }

    fn entry() -> LookupResult {
        LookupResult {
            expression: "食べ物".into(),
            reading: "たべもの".into(),
            matched: "食べ物".into(),
            glossaries: vec![
                glossary("A", r#"["food"]"#),
                glossary("B", &image("img/b.png")),
                glossary("C", &image("img/c.png")),
            ],
            pitches: vec![PitchEntry {
                dictionary: "P".into(),
                pitches: vec![Pitch {
                    position: PitchPosition::Downstep(3),
                    nasal: vec![],
                    devoice: vec![],
                }],
                transcriptions: vec![],
            }],
            frequencies: vec![frequencies("F", 5, "")],
            ..Default::default()
        }
    }

    fn card(entry: LookupResult) -> Card {
        Card {
            entry,
            styles: FxHashMap::default(),
            collects_media: true,
            compact_glossaries: false,
            excluded_dictionaries: vec![],
            deduplicate_pitch_accents: true,
            mined: mined(),
        }
    }

    fn mined() -> MinedCard {
        MinedCard {
            selection: "selected".into(),
            selected_dictionary: "C".into(),
            audio: "audio.mp3".into(),
        }
    }

    #[test]
    fn a_broken_definition_does_not_mask_the_first_usable_dictionary() {
        let mut term = entry();
        term.glossaries = vec![
            glossary("A", "{"),
            glossary("B", r#"["two"]"#),
            glossary("B", &image("b.png")),
        ];
        term.glossaries[0].definition_tags = "wrong".into();
        term.glossaries[1].definition_tags = "valid".into();
        let context = FieldContext {
            card: card_content(card(term), None),
            dictionaries: [("A", "monolingual"), ("B", "bilingual")]
                .into_iter()
                .map(|(title, category)| TermDictionary {
                    title: title.into(),
                    category: category.into(),
                })
                .collect(),
            ..Default::default()
        };
        for field in ["{glossary-first}", "{monolingual-definition-fallback}"] {
            let value = context.fill(field);
            assert!(value.contains("two"));
            assert!(!value.contains("wrong"));
        }
        assert!(context.card.glossary.contains("valid"));
        assert!(context.card.glossary.contains("hoshi_dict_0.png"));
        assert!(!context.card.glossary.contains("dictionary=\"A\""));
    }

    #[test]
    fn unusable_glosses_do_not_claim_fields_labels_or_media() {
        for invalid in [
            r#"[{"type":"image","path":" "}]"#,
            r#"[{"type":"structured-content","content":{"tag":"unsupported","path":"lost.png"}}]"#,
            "[null]",
            r#"["   "]"#,
            r#"[{"type":"text","text":""}]"#,
            r#"[{"type":"broken","path":"orphan.png"}]"#,
            r#"[{"type":"structured-content","content":{"tag":"span","content":[]}}]"#,
        ] {
            let mut term = entry();
            term.glossaries = vec![
                glossary("A", invalid),
                glossary("B", r#"[null,{"type":"broken","path":"bad.png"},"valid"]"#),
                glossary("B", &image("good.png")),
            ];
            let context = FieldContext {
                card: card_content(card(term), None),
                dictionaries: [("A", "monolingual"), ("B", "bilingual")]
                    .into_iter()
                    .map(|(title, category)| TermDictionary {
                        title: title.into(),
                        category: category.into(),
                    })
                    .collect(),
                ..Default::default()
            };
            for field in ["{glossary-first}", "{monolingual-definition-fallback}"] {
                let html = context.fill(field);
                assert!(html.contains("valid"), "{invalid}");
                assert!(!html.contains("<li></li>"));
                assert!(html.contains("hoshi_dict_0.png"));
            }
            assert_eq!(context.card.media.len(), 1);
            assert_eq!(context.card.media[0].path, "good.png");
        }
    }

    #[test]
    fn fields_fill_placeholders_from_the_card_and_strip_glossary_headers() {
        let glossary = r#"<li data-dictionary="J"><i>(n, J)</i> 本</li>"#;
        let context = FieldContext {
            card: CardContent {
                expression: "本".into(),
                matched: "本".into(),
                pitch_accent_graphs: "<svg a></svg><svg b></svg>".into(),
                glossary: glossary.into(),
                single_glossaries: FxHashMap::from_iter([
                    ("J".to_string(), glossary.to_string()),
                    ("M".to_string(), "mono".to_string()),
                ]),
                ..CardContent::default()
            },
            dictionaries: vec![
                TermDictionary {
                    title: "X".into(),
                    category: "exclude".into(),
                },
                TermDictionary {
                    title: "J".into(),
                    category: "bilingual".into(),
                },
                TermDictionary {
                    title: "M".into(),
                    category: "monolingual".into(),
                },
            ],
            sentence: "本を読む。本".to_string(),
            cloze_offset: Some(5),
            popup_selection_text_fallback: "{expression}".to_string(),
            extra: FxHashMap::from_iter([("{book-cover}".to_string(), "cover".to_string())]),
            ..FieldContext::default()
        };

        assert_eq!(
            context.fill("{expression}：{book-cover}{unknown}"),
            "本：cover"
        );
        assert_eq!(
            context.fill("{glossary-brief}"),
            r#"<li data-dictionary="J">本</li>"#
        );
        assert_eq!(
            context.fill("{glossary-no-dictionary}"),
            r#"<li data-dictionary="J"><i>(n)</i> 本</li>"#
        );
        assert_eq!(context.fill("{glossary-first}"), glossary);
        assert_eq!(context.fill("{monolingual-definition-brief}"), "mono");
        assert_eq!(context.fill("{pitch-accent-graphs-first}"), "<svg a></svg>");
        assert_eq!(
            context.fill("{cloze-prefix}|{cloze-body}|{cloze-suffix}"),
            "本を読む。|本|"
        );
        assert_eq!(context.fill("{popup-selection-text}"), "本");
        assert_eq!(context.tags("a {sentence}"), "a 本を読む。<b>本</b>");
    }

    #[test]
    fn the_glossary_leaves_excluded_dictionaries_out_and_keeps_their_media_names() {
        let excluded = ["B".to_string()];
        let card = card_content(
            Card {
                excluded_dictionaries: excluded.to_vec(),
                ..card(entry())
            },
            None,
        );
        let glossary = &card.glossary;

        assert!(glossary.contains(r#"data-dictionary="A""#));
        assert!(!glossary.contains(r#"data-dictionary="B""#));
        assert!(glossary.contains(r#"src="hoshi_dict_1.png""#));
        assert!(card.single_glossaries["B"].contains(r#"src="hoshi_dict_0.png""#));

        let files: Vec<_> = card
            .media
            .iter()
            .map(|media| {
                (
                    media.dictionary.as_str(),
                    media.path.as_str(),
                    media.filename.as_str(),
                )
            })
            .collect();
        assert_eq!(
            files,
            [
                ("B", "img/b.png", "hoshi_dict_0.png"),
                ("C", "img/c.png", "hoshi_dict_1.png")
            ]
        );
    }

    #[test]
    fn without_media_an_image_is_its_alt_text() {
        let entry = LookupResult {
            glossaries: vec![glossary(
                "D",
                r#"[{"type":"structured-content","content":{"tag":"img","path":"img/d.png","alt":"字"}}]"#,
            )],
            ..entry()
        };
        let card = card_content(
            Card {
                collects_media: false,
                ..card(entry)
            },
            None,
        );

        assert!(card.media.is_empty());
        assert!(card.glossary.contains("<i>(D)</i> <span>字</span>"));
    }

    #[test]
    fn an_image_sized_in_em_keeps_its_size_when_the_file_gives_the_natural_size() {
        struct Icon;
        impl Files for Icon {
            fn read(&self, _: &str, _: &str) -> Option<Vec<u8>> {
                None
            }
            fn image_size(&self, _: &str, _: &str) -> Option<(f64, f64)> {
                Some((64.0, 64.0))
            }
        }

        let sized = |files: Option<&dyn Files>| {
            let entry = LookupResult {
                glossaries: vec![glossary(
                    "D",
                    r#"[{"type":"structured-content","content":{"tag":"img","path":"img/d.png","width":1,"height":1,"sizeUnits":"em"}}]"#,
                )],
                ..entry()
            };
            card_content(card(entry), files).glossary
        };

        let glossary = sized(Some(&Icon));
        assert!(glossary.contains("font-size:1px;font-size:1em;width: 1em;"));
        assert!(glossary.contains(r#"<img width="28" height="28""#));
        assert!(!sized(None).contains("font-size:1em"));
    }

    #[test]
    fn a_glossary_label_holds_the_tags_and_the_dictionary_without_repeats() {
        let tagged = |dictionary: &str, definition_tags: &str| GlossaryEntry {
            definition_tags: definition_tags.into(),
            ..glossary(dictionary, r#"["本"]"#)
        };
        let glossaries = [
            tagged("J", "1 n uk"),
            tagged("J", "n"),
            tagged("J", "vs arch"),
            tagged("M", ""),
            tagged("M", ""),
        ];
        let styles = FxHashMap::default();
        let (glossary, single_glossaries, _) =
            Mining::new(&styles, false, false, 1.0, None).glossary_fields(&glossaries);

        let japanese = concat!(
            r#"<li data-dictionary="J"><i>(1, n, uk, J)</i> 本</li>"#,
            r#"<li data-dictionary="J">本</li>"#,
            r#"<li data-dictionary="J"><i>(vs, arch)</i> 本</li>"#,
        );
        let monolingual = concat!(
            r#"<li data-dictionary="M"><i>(M)</i> 本</li>"#,
            r#"<li data-dictionary="M">本</li>"#,
        );
        assert_eq!(
            glossary,
            format!("{GLOSSARY_OPEN}{japanese}{monolingual}</ol></div>")
        );
        assert_eq!(
            single_glossaries[1].1,
            format!("{GLOSSARY_OPEN}{monolingual}</ol></div>")
        );
    }

    #[test]
    fn the_fields_carry_reading_pitch_frequency_and_what_was_mined() {
        let card = card_content(card(entry()), None);

        assert_eq!(
            card.furigana,
            "<ruby>食<rt>た</rt></ruby>べ<ruby>物<rt>もの</rt></ruby>"
        );
        assert_eq!(card.furigana_plain, "食[た]べ 物[もの]");
        assert_eq!(
            card.pitch_accent_positions,
            "<ol><li><span style=\"display:inline;\"><span>[</span><span>3</span><span>]</span></span></li></ol>"
        );
        assert_eq!(card.pitch_accent_categories, "nakadaka");
        assert!(card.pitch_accent_graphs.starts_with("<svg"));
        assert_eq!(
            card.frequencies,
            "<ul style=\"text-align: left;\"><li>F: 5</li></ul>"
        );
        assert_eq!(card.frequency_harmonic_rank, "5");
        assert_eq!(card.mined.selection, "selected");
        assert_eq!(card.mined.selected_dictionary, "C");
        assert_eq!(card.mined.audio, "audio.mp3");
    }

    #[test]
    fn furigana_splits_at_kana_and_falls_back_to_the_whole_reading() {
        let pairs = |expression: &str, reading: &str| {
            segment_furigana(expression, reading)
                .into_iter()
                .map(|(text, furigana)| format!("{text}:{furigana}"))
                .collect::<Vec<_>>()
        };

        assert_eq!(pairs("お茶", "おちゃ"), ["お:", "茶:ちゃ"]);
        assert_eq!(pairs("食べる", "たびる"), ["食べる:たびる"]);
        assert_eq!(pairs("ねこ", "ねこ"), ["ねこ:"]);
    }

    #[test]
    fn pitch_categories_and_the_harmonic_rank() {
        let category = |reading: &str, position: PitchPosition, is_verb_or_adjective: bool| {
            pitch_category(reading, &position, is_verb_or_adjective)
        };

        assert_eq!(
            category("はし", PitchPosition::Downstep(0), false),
            Some("heiban")
        );
        assert_eq!(
            category("はし", PitchPosition::Downstep(1), false),
            Some("atamadaka")
        );
        assert_eq!(
            category("はし", PitchPosition::Downstep(2), false),
            Some("odaka")
        );
        assert_eq!(
            category("たべる", PitchPosition::Downstep(2), true),
            Some("kifuku")
        );
        assert_eq!(
            category("はし", PitchPosition::Pattern("LHL".into()), false),
            Some("odaka")
        );
        assert_eq!(
            pitch_position_text(&PitchPosition::Pattern("HLLHL".into())),
            "1,4"
        );
        assert_eq!(kana_morae("きょう"), ["きょ", "う"]);

        let frequency_entries = [
            frequencies("A", 999, "100㋕"),
            frequencies("B", 300, ""),
            frequencies("A", 1, ""),
        ];
        assert_eq!(frequency_harmonic_rank(&frequency_entries), "150");
        assert_eq!(frequency_harmonic_rank(&[]), "9999999");
    }

    #[test]
    fn malformed_glossaries_leave_other_definitions_available() {
        let entry = LookupResult {
            glossaries: vec![
                glossary("A", "{"),
                glossary("B", "null"),
                glossary("C", r#"["word"]"#),
            ],
            ..LookupResult::default()
        };
        assert!(card_content(card(entry), None).glossary.contains("word"));
    }
}
