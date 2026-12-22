use crate::css::properties::{Declaration, parse_declaration};
use crate::css::sheet::{RuleSource, Sheet, SourceDeclaration};
use crate::settings::Limits;

pub fn parse_sheet(text: &str, limits: &Limits) -> (Sheet, bool) {
    let mut has_size_limit = false;
    let mut strips_line_height = false;
    let mut sheet = Sheet::parse_with(
        text,
        Some(&mut |rule: RuleSource| {
            rewrite_rule(rule, limits, &mut has_size_limit, &mut strips_line_height)
        }),
    );
    if strips_line_height {
        sheet
            .rules
            .extend(Sheet::parse("body { line-height: 1.65 }").rules);
    }
    (sheet, has_size_limit)
}

fn rewrite_rule(
    rule: RuleSource,
    limits: &Limits,
    has_size_limit: &mut bool,
    strips_line_height: &mut bool,
) {
    let is_calibre = rule.starts_line && is_calibre_selector(rule.selectors);
    let limit = content_limit(&rule.source);
    *has_size_limit |= limit.is_some();
    if !is_calibre && limit.is_none() {
        return;
    }

    let strips_height = is_calibre
        && rule
            .source
            .iter()
            .any(|source| is_writing_mode(source.name));
    let mut declarations = Vec::new();
    for source in &rule.source {
        if is_calibre {
            if is_writing_mode(source.name)
                || (source.name.eq_ignore_ascii_case("height") && strips_height)
            {
                continue;
            }

            if source.name.eq_ignore_ascii_case("line-height") {
                *strips_line_height = true;
                continue;
            }

            if source.name.eq_ignore_ascii_case("text-indent")
                && !source.value.trim().starts_with('-')
            {
                declarations.extend(parsed("text-indent", "0"));
                continue;
            }
        }

        declarations.extend_from_slice(&rule.declarations[source.parsed.clone()]);
    }

    let max_size = limit
        .filter(|(limits_width, _)| limits.vertical == *limits_width)
        .map(|(limits_width, percent)| match limits_width {
            true => ("max-width", limits.content_width * percent / 100.0),
            false => ("max-height", limits.content_height * percent / 100.0),
        });
    if let (Some((name, px)), false) = (max_size, is_calibre) {
        declarations.extend(parsed(name, &format!("{px}px")));
    }

    *rule.declarations = declarations;
}

fn parsed(name: &str, value: &str) -> Vec<(Declaration, bool)> {
    parse_declaration(name, value)
        .into_iter()
        .flatten()
        .map(|declaration| (declaration, false))
        .collect()
}

fn is_writing_mode(name: &str) -> bool {
    ["writing-mode", "-webkit-writing-mode", "-epub-writing-mode"]
        .iter()
        .any(|wanted| name.eq_ignore_ascii_case(wanted))
}

fn is_calibre_selector(selector: &str) -> bool {
    let Some(name) = selector.strip_prefix('.') else {
        return false;
    };

    let all_digits = |rest: &str| rest.bytes().all(|byte| byte.is_ascii_digit());
    name == "body"
        || name.strip_prefix("calibre").is_some_and(all_digits)
        || name.strip_prefix('c').is_some_and(all_digits)
        || name
            .strip_prefix('p')
            .is_some_and(|rest| !rest.is_empty() && all_digits(rest))
}

fn content_limit(source: &[SourceDeclaration]) -> Option<(bool, f32)> {
    let find = |wanted: &dyn Fn(&str) -> bool| source.iter().find(|source| wanted(source.name));
    let mode = find(&is_writing_mode)?.value.trim().to_ascii_lowercase();
    let (name, limits_width) = if mode.starts_with("horizontal") {
        ("width", true)
    } else if mode.starts_with("vertical") {
        ("height", false)
    } else {
        return None;
    };
    let size =
        find(&|property| property.eq_ignore_ascii_case(name)).filter(|size| !size.important)?;
    let percent: f32 = size.value.trim().strip_suffix('%')?.trim().parse().ok()?;
    Some((limits_width, percent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::properties::Property;

    #[test]
    fn descriptors_accept_only_named_families_and_whole_weight_ranges() {
        let sheet = Sheet::parse(
            r#"
            @font-face{font-family:serif;src:local(X)}
            @font-face{font-family:"serif";font-weight:bold normal;src:local(X)}
            @font-face{font-family:Named;src:local(Y);font-weight:500;font-weight:bolder}
            @font-face{font-family:Other;src:local(Z);font-weight:400 1001}
        "#,
        );
        assert_eq!(sheet.font_faces.len(), 3);
        assert_eq!(sheet.font_faces[0].family.as_ref(), "\"serif\"");
        assert_eq!(sheet.font_faces[0].weight, Some((400, 700)));
        assert_eq!(sheet.font_faces[1].weight, Some((500, 500)));
        assert_eq!(sheet.font_faces[2].weight, None);
    }

    #[test]
    fn a_book_sheet_keeps_other_rules_and_finds_imports_and_font_faces() {
        let limits = Limits {
            vertical: true,
            content_width: 400.0,
            content_height: 600.0,
        };
        let css = concat!(
            "@import url(\"a.css\");\n",
            "@font-face { font-family: \"Mincho\"; src: local(\"Hiragino Mincho\") }\n",
            ".calibre1 { line-height: 2; text-indent: 1em; color: red }\n",
            "div { writing-mode: horizontal-tb; width: 50% }\n",
            "p { margin-top: 0 }",
        );
        let (sheet, has_size_limit) = parse_sheet(css, &limits);
        let properties = |index: usize| -> Vec<Property> {
            sheet.rules[index]
                .declarations
                .iter()
                .filter_map(|(declaration, _)| declaration.property())
                .collect()
        };

        assert_eq!(sheet.imports, ["a.css"]);
        assert_eq!(
            sheet.font_faces,
            [crate::css::sheet::FontFace {
                family: "mincho".into(),
                sources: vec![crate::css::sheet::FontSource::Local(
                    "Hiragino Mincho".into()
                )],
                ..Default::default()
            }]
        );
        assert!(has_size_limit);
        assert_eq!(properties(0), [Property::TextIndent, Property::Color]);
        assert_eq!(
            properties(1),
            [Property::WritingMode, Property::Width, Property::MaxWidth]
        );
        assert_eq!(properties(2), [Property::MarginTop]);
        assert_eq!(properties(3), [Property::LineHeight]);
    }
}
