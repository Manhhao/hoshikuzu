use super::cascade::{Matching, Rules};
use super::dom::{Dom, ElementState};
use super::properties::{Declaration, Value};
use super::selectors::PseudoElement;
use super::sheet::{Device, MediaList, Origin, Sheet};
use super::values::LengthPercentage;

const DEVICE: Device = Device {
    width: 400.0,
    height: 300.0,
    scale: 1.0,
    dark: false,
};

type Element<'a> = (usize, &'a str, &'a [(&'a str, &'a str)]);

struct Page<'a> {
    dom: Dom<'a>,
    ids: Vec<usize>,
}

fn page<'a>(elements: &[Element<'a>]) -> Page<'a> {
    let mut dom = Dom::new();
    let mut ids = vec![dom.add_element(0, "html")];
    for &(parent, tag, attributes) in elements {
        let id = dom.add_element(ids[parent], tag);
        for &(name, value) in attributes {
            dom.set_attribute(id, name, value);
        }
        ids.push(id);
    }
    Page { dom, ids }
}

fn padding_tops(
    rules: &Rules,
    page: &Page,
    index: usize,
    pseudo: Option<PseudoElement>,
) -> Vec<f32> {
    rules
        .matched(
            &page.dom.nodes[page.ids[index]],
            pseudo,
            &DEVICE,
            None,
            &mut Matching::default(),
            &|_| false,
            None,
        )
        .iter()
        .flat_map(|matched| matched.declarations.iter())
        .filter_map(|(declaration, _)| match declaration {
            Declaration::Value(Value::PaddingTop(LengthPercentage { length, .. })) => Some(*length),
            _ => None,
        })
        .collect()
}

fn rules(css: &str) -> Rules {
    Rules::new(vec![(
        Origin::Author,
        std::sync::Arc::new(Sheet::parse(css)),
    )])
}

#[test]
fn nested_rules_take_their_parent_and_keep_source_order() {
    let rules = rules(
        ".a { padding-top: 1px; .b { padding-top: 2px; } & > .c { padding-top: 3px; } padding-top: 4px; &.d { padding-top: 5px; } }",
    );
    let page = page(&[
        (0, "div", &[("class", "a d")]),
        (1, "span", &[("class", "b")]),
        (1, "span", &[("class", "c")]),
        (2, "span", &[("class", "c")]),
    ]);
    assert_eq!(padding_tops(&rules, &page, 1, None), vec![1.0, 4.0, 5.0]);
    assert_eq!(padding_tops(&rules, &page, 2, None), vec![2.0]);
    assert_eq!(padding_tops(&rules, &page, 3, None), vec![3.0]);
    assert!(padding_tops(&rules, &page, 4, None).is_empty());
}

#[test]
fn media_rules_apply_by_the_device() {
    let rules = rules(concat!(
        "div { @media (min-width: 300px) { padding-top: 1px; } }",
        "@media (max-width: 300px) { div { padding-top: 2px; } }",
        "@media screen and (prefers-color-scheme: light) { div { padding-top: 3px; } }",
        "@media (300px < width <= 400px) { div { padding-top: 4px; } }",
        "@media not print { div { padding-top: 5px; } }",
        "@media (unknown-feature: 1) { div { padding-top: 6px; } }",
        "@media print, (orientation: landscape) { div { padding-top: 7px; } }",
    ));
    let page = page(&[(0, "div", &[])]);
    let mut tops = padding_tops(&rules, &page, 1, None);
    tops.sort_by(f32::total_cmp);
    assert_eq!(tops, vec![1.0, 3.0, 4.0, 5.0, 7.0]);
    let dark = Device {
        dark: true,
        ..DEVICE
    };
    assert!(!MediaList::parse("(prefers-color-scheme: light)").matches(&dark));
    assert!(MediaList::parse("(prefers-color-scheme: dark)").matches(&dark));
    assert!(MediaList::parse("(min-width: 20em)").matches(&DEVICE));
    assert!(!MediaList::parse("(min-width: 30em)").matches(&DEVICE));
}

#[test]
fn pseudo_classes_match_as_selectors_says() {
    let rules = rules(concat!(
        "li:first-child { padding-top: 1px; }",
        "li:nth-child(2) { padding-top: 2px; }",
        "li:not(.x) { padding-top: 3px; }",
        "ul:has(> .x) { padding-top: 4px; }",
        "li:hover { padding-top: 5px; }",
        "li:lang(ja) { padding-top: 6px; }",
        "li:empty { padding-top: 7px; }",
        "ul:is(.list) { padding-top: 8px; }",
        "a:link { padding-top: 9px; }",
    ));
    let mut page = page(&[
        (0, "ul", &[("class", "list"), ("lang", "ja-JP")]),
        (1, "li", &[("class", "x")]),
        (1, "li", &[]),
        (3, "a", &[("href", "#")]),
    ]);
    page.dom.element_mut(page.ids[2]).state = ElementState::HOVER;
    assert_eq!(padding_tops(&rules, &page, 1, None), vec![4.0, 8.0]);
    assert_eq!(
        padding_tops(&rules, &page, 2, None),
        vec![1.0, 5.0, 6.0, 7.0]
    );
    assert_eq!(padding_tops(&rules, &page, 3, None), vec![2.0, 3.0, 6.0]);
    assert_eq!(padding_tops(&rules, &page, 4, None), vec![9.0]);
}

#[test]
fn specificity_and_order_sort_the_matches() {
    let rules = rules(concat!(
        "#a { padding-top: 1px; }",
        ".b { padding-top: 2px; }",
        "div { padding-top: 3px; }",
        ":where(#a) { padding-top: 4px; }",
        ".b { padding-top: 5px; }",
    ));
    let page = page(&[(0, "div", &[("id", "a"), ("class", "b")])]);
    assert_eq!(
        padding_tops(&rules, &page, 1, None),
        vec![4.0, 3.0, 2.0, 5.0, 1.0]
    );
}

#[test]
fn pseudo_element_rules_match_only_their_pseudo_element() {
    let rules = rules(
        "p::before { padding-top: 1px; } p::after { padding-top: 2px; } p { padding-top: 3px; }",
    );
    let page = page(&[(0, "p", &[])]);
    assert_eq!(padding_tops(&rules, &page, 1, None), vec![3.0]);
    assert_eq!(
        padding_tops(&rules, &page, 1, Some(PseudoElement::Before)),
        vec![1.0]
    );
    assert_eq!(
        padding_tops(&rules, &page, 1, Some(PseudoElement::After)),
        vec![2.0]
    );
}

#[test]
fn a_dictionary_sheet_nested_in_its_scope_applies_inside_it_only() {
    let rules = rules(concat!(
        ":where(div)[data-dictionary=\"D\"] {\n",
        "@media (prefers-color-scheme: light) { padding-top: 1px; }\n",
        "span { padding-top: 2px; }\n",
        "}",
    ));
    let page = page(&[
        (0, "div", &[("data-dictionary", "D")]),
        (1, "span", &[]),
        (0, "span", &[]),
    ]);
    assert_eq!(padding_tops(&rules, &page, 1, None), vec![1.0]);
    assert_eq!(padding_tops(&rules, &page, 2, None), vec![2.0]);
    assert!(padding_tops(&rules, &page, 3, None).is_empty());
}
