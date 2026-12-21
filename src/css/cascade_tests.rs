use rustc_hash::FxHashMap;

use super::cascade::{Cascade, Rules, Styled};
use super::dom::{Dom, ElementState};
use super::properties::ComputedStyle;
use super::sheet::{Device, Origin, Sheet};
use super::types::{
    Auto, Display, EmphasisShape, Size, TextAlign, TextCombineUpright, TextEmphasisStyle,
};
use super::values::{Color, LengthPercentage, Rgba};

const DEVICE: Device = Device {
    width: 400.0,
    height: 300.0,
    scale: 2.0,
    dark: false,
};

fn styles(css: &str, build: impl FnOnce(&mut Dom, usize) -> Vec<usize>) -> Vec<ComputedStyle> {
    let mut dom = Dom::new();
    let root = dom.add_element(0, "html");
    let ids = build(&mut dom, root);
    let rules = Rules::new(vec![(
        Origin::Author,
        std::sync::Arc::new(Sheet::parse(css)),
    )]);
    let styled: Vec<Option<Styled>> =
        Cascade::new(&rules, DEVICE, &FxHashMap::default()).style_dom(&dom);
    ids.iter()
        .map(|&id| (*styled[id].as_ref().unwrap().style).clone())
        .collect()
}

fn margin_top(style: &ComputedStyle) -> f32 {
    match style.margin.margin_top {
        Auto::Length(LengthPercentage { length, .. }) => length,
        Auto::Auto => f32::NAN,
    }
}

#[test]
fn custom_properties_inherit_and_substitute_with_fallbacks() {
    let css = concat!(
        "html { --gap: 4px; --twice: calc(var(--gap) * 2); --loop: var(--loop); }",
        "div { margin-top: var(--twice); }",
        "p { --gap: 1px; margin-top: var(--twice); }",
        "span { margin-top: var(--missing, 7px); }",
        "b { margin-top: 3px; margin-top: var(--loop); }",
    );
    let styles = styles(css, |dom, root| {
        let div = dom.add_element(root, "div");
        let p = dom.add_element(div, "p");
        let span = dom.add_element(p, "span");
        let b = dom.add_element(span, "b");
        vec![div, p, span, b]
    });
    assert_eq!(margin_top(&styles[0]), 8.0);
    assert_eq!(margin_top(&styles[1]), 8.0);
    assert_eq!(margin_top(&styles[2]), 7.0);
    assert_eq!(margin_top(&styles[3]), 0.0);
}

#[test]
fn malformed_references_drop_the_declaration() {
    let css = concat!(
        "div { margin-top: 5px; margin-top: var(--a var(--b, 2px)); }",
        "p { --gap: 6px; --gap: var(-x); margin-top: var(--gap); }",
    );
    let styles = styles(css, |dom, root| {
        let div = dom.add_element(root, "div");
        let p = dom.add_element(div, "p");
        vec![div, p]
    });
    assert_eq!(margin_top(&styles[0]), 5.0);
    assert_eq!(margin_top(&styles[1]), 6.0);
}

#[test]
fn the_cascade_orders_importance_origin_and_the_style_attribute() {
    let css = concat!(
        "#a { margin-top: 1px; }",
        "div { margin-top: 2px !important; color: red; }",
        "p { color: inherit; font-size: 2em; margin-top: 1rem; }",
    );
    let styles = styles(css, |dom, root| {
        let div = dom.add_element(root, "div");
        dom.set_attribute(div, "id", "a");
        dom.set_attribute(div, "style", "margin-top: 3px");
        let p = dom.add_element(div, "p");
        dom.set_attribute(p, "style", "margin-top: 5px !important");
        vec![div, p]
    });
    assert_eq!(margin_top(&styles[0]), 2.0);
    assert_eq!(
        styles[1].inherited_text.color,
        Color::Rgba(Rgba::new(1.0, 0.0, 0.0, 1.0))
    );
    assert_eq!(styles[1].font.font_size, 32.0);
    assert_eq!(margin_top(&styles[1]), 5.0);
}

#[test]
fn computed_values_take_the_fix_ups_webkit_and_stylo_share() {
    let css = concat!(
        "div { display: flex; text-align: start; font-size: small; }",
        "span { float: left; }",
        "i { writing-mode: vertical-rl; }",
        "b { border-top: 0.3px solid; text-align: match-parent; font-weight: bolder; }",
    );
    let styles = styles(css, |dom, root| {
        let div = dom.add_element(root, "div");
        let span = dom.add_element(div, "span");
        let p = dom.add_element(root, "p");
        let i = dom.add_element(p, "i");
        let b = dom.add_element(div, "b");
        vec![root, div, span, i, b]
    });
    assert_eq!(styles[0].layout.display, Display::Block);
    assert_eq!(styles[1].font.font_size, 13.0);
    assert_eq!(styles[2].layout.display, Display::Block);
    assert_eq!(styles[3].layout.display, Display::InlineBlock);
    assert_eq!(styles[4].border.border_top_width, 0.5);
    assert_eq!(styles[4].inherited_text.text_align, TextAlign::Left);
    assert_eq!(styles[4].font.font_weight, 700.0);
}

#[test]
fn ruby_and_its_text_are_displays_of_their_own_and_inlinify_their_blocks() {
    let css = concat!(
        "ruby { display: ruby; } rt { display: ruby-text; }",
        "div { display: flex; } i { float: left; display: ruby; } p { display: block; }",
    );
    let styles = styles(css, |dom, root| {
        let ruby = dom.add_element(root, "ruby");
        let rt = dom.add_element(ruby, "rt");
        let div = dom.add_element(root, "div");
        let flex_item = dom.add_element(div, "rt");
        let float = dom.add_element(root, "i");
        let block = dom.add_element(ruby, "p");
        vec![ruby, rt, flex_item, float, block]
    });
    assert_eq!(styles[0].layout.display, Display::Ruby);
    assert_eq!(styles[1].layout.display, Display::RubyText);
    assert_eq!(styles[2].layout.display, Display::Block);
    assert_eq!(styles[3].layout.display, Display::Block);
    assert_eq!(styles[4].layout.display, Display::InlineBlock);
}

#[test]
fn emphasis_marks_take_their_shape_from_the_writing_mode_when_left_out() {
    let css = concat!(
        "div { text-emphasis-style: open; }",
        "p { writing-mode: vertical-rl; text-emphasis: filled red; }",
        "span { -webkit-text-emphasis-style: \"*x\"; text-combine-upright: all; }",
    );
    let styles = styles(css, |dom, root| {
        let div = dom.add_element(root, "div");
        let p = dom.add_element(root, "p");
        let span = dom.add_element(p, "span");
        vec![div, p, span]
    });
    let shape = |is_open, shape| TextEmphasisStyle::Shape {
        is_open,
        shape: Some(shape),
    };
    assert_eq!(
        styles[0].inherited_text.text_emphasis_style,
        shape(true, EmphasisShape::Circle)
    );
    assert_eq!(
        styles[1].inherited_text.text_emphasis_style,
        shape(false, EmphasisShape::Sesame)
    );
    assert_eq!(
        styles[1].inherited_text.text_emphasis_color,
        Color::Rgba(Rgba::new(1.0, 0.0, 0.0, 1.0))
    );
    assert_eq!(
        styles[2].inherited_text.text_emphasis_style,
        TextEmphasisStyle::Text("*".into())
    );
    assert_eq!(
        styles[2].inherited_text.text_combine_upright,
        TextCombineUpright::All
    );
}

#[test]
fn twins_share_a_style_only_where_no_selector_tells_them_apart() {
    let css = concat!(
        "li:first-child { margin-top: 1px; }",
        "li + li { margin-top: 2px; }",
        "li:last-child { margin-top: 3px; }",
        ".a span { margin-top: 5px; }",
        "p:has(b) { margin-top: 7px; }",
    );
    let styles = styles(css, |dom, root| {
        let list = dom.add_element(root, "ul");
        let items: Vec<usize> = (0..3).map(|_| dom.add_element(list, "li")).collect();
        let marked = dom.add_element(root, "div");
        dom.set_attribute(marked, "class", "a");
        let plain = dom.add_element(root, "div");
        let spans: Vec<usize> = [marked, plain]
            .into_iter()
            .map(|div| {
                let p = dom.add_element(div, "p");
                dom.add_element(p, "span")
            })
            .collect();
        let with_b = dom.add_element(root, "p");
        dom.add_element(with_b, "b");
        let without_b = dom.add_element(root, "p");
        dom.add_element(without_b, "i");
        [items, spans, vec![with_b, without_b]].concat()
    });
    let tops: Vec<f32> = styles.iter().map(margin_top).collect();
    assert_eq!(tops, [1.0, 2.0, 3.0, 5.0, 0.0, 7.0, 0.0]);
}

#[test]
fn logical_properties_follow_each_elements_writing_mode() {
    let css = concat!(
        "p { margin-block-start: 1px; padding-inline-start: 2px; inline-size: 30px; }",
        ".rl { writing-mode: vertical-rl; } .lr { writing-mode: vertical-lr; }",
        ".rl { margin-right: 9px; margin-block-start: 3px; }",
    );
    let styles = styles(css, |dom, root| {
        ["", "rl", "lr"]
            .into_iter()
            .map(|class| {
                let p = dom.add_element(root, "p");
                dom.set_attribute(p, "class", class);
                p
            })
            .collect()
    });
    let length = |value: &LengthPercentage| value.length;
    let edges = |style: &ComputedStyle| {
        (
            [
                &style.margin.margin_top,
                &style.margin.margin_right,
                &style.margin.margin_left,
            ]
            .map(|margin| match margin {
                Auto::Length(value) => value.length,
                Auto::Auto => f32::NAN,
            }),
            [&style.padding.padding_top, &style.padding.padding_left].map(length),
        )
    };
    assert_eq!(edges(&styles[0]), ([1.0, 0.0, 0.0], [0.0, 2.0]));
    assert_eq!(edges(&styles[1]), ([0.0, 3.0, 0.0], [2.0, 0.0]));
    assert_eq!(edges(&styles[2]), ([0.0, 0.0, 1.0], [2.0, 0.0]));
    assert!(
        matches!(styles[1].geometry.height, Size::Length(LengthPercentage { length, .. }) if length == 30.0)
    );
}

#[test]
fn generated_boxes_take_their_own_rules_with_the_element_as_parent() {
    use super::selectors::PseudoElement;
    use super::types::{Content, ContentItem};

    let mut dom = Dom::new();
    let root = dom.add_element(0, "html");
    let list = dom.add_element(root, "ul");
    let item = dom.add_element(list, "li");
    let flex = dom.add_element(root, "div");
    let css = concat!(
        "li { display: list-item; color: blue; font-size: 20px; }",
        "li::marker { font-size: 0.5em; }",
        "li::before { content: counter(item) \". \"; }",
        "div { display: flex; }",
        "div::after { content: \"x\"; }",
        "div::first-letter { font-weight: bold; }",
    );
    let rules = Rules::new(vec![(
        Origin::Author,
        std::sync::Arc::new(Sheet::parse(css)),
    )]);
    let styled = Cascade::new(&rules, DEVICE, &FxHashMap::default()).style_dom(&dom);
    let item = styled[item].as_ref().unwrap();
    let flex = styled[flex].as_ref().unwrap();

    let marker = item.pseudo(PseudoElement::Marker).unwrap();
    assert_eq!(marker.font.font_size, 10.0);
    assert_eq!(
        marker.inherited_text.color,
        Color::Rgba(Rgba::new(0.0, 0.0, 1.0, 1.0))
    );
    let before = item.pseudo(PseudoElement::Before).unwrap();
    assert!(
        matches!(&before.counters.content, Content::Items(items) if matches!(&items[0], ContentItem::Counter(name, _) if name == "item"))
    );
    assert!(item.pseudo(PseudoElement::After).is_none());
    assert_eq!(
        flex.pseudo(PseudoElement::After).unwrap().layout.display,
        Display::Block
    );
    assert_eq!(
        flex.pseudo(PseudoElement::FirstLetter)
            .unwrap()
            .font
            .font_weight,
        700.0
    );
    assert!(flex.pseudo(PseudoElement::Marker).is_none());
}

#[test]
fn a_restyle_after_a_change_equals_a_full_restyle() {
    use super::restyle::Change;

    let css = concat!(
        "a:hover { color: red; }",
        "details[open] > summary { margin-top: 1px; }",
        "details:not([open]) > :not(summary) { display: none; }",
        ".x + p { margin-top: 2px; }",
        "section:has(.y) { margin-top: 3px; }",
        "section p { font-size: 1.5em; }",
    );
    let mut dom = Dom::new();
    let root = dom.add_element(0, "html");
    let section = dom.add_element(root, "section");
    let link = dom.add_element(section, "a");
    let details = dom.add_element(section, "details");
    dom.add_element(details, "summary");
    let body = dom.add_element(details, "div");
    let inner = dom.add_element(body, "p");
    let first = dom.add_element(section, "span");
    let next = dom.add_element(section, "p");
    let rules = Rules::new(vec![(
        Origin::Author,
        std::sync::Arc::new(Sheet::parse(css)),
    )]);
    let widths = FxHashMap::default();
    let mut cascade = Cascade::new(&rules, DEVICE, &widths);
    let mut styles = cascade.style_dom(&dom);
    assert!(styles[inner].is_none());

    let same = |styles: &[Option<Styled>], dom: &Dom| {
        let fresh = Cascade::new(&rules, DEVICE, &FxHashMap::default()).style_dom(dom);
        fresh
            .iter()
            .zip(styles)
            .all(|(fresh, styled)| match (fresh, styled) {
                (Some(fresh), Some(styled)) => *fresh.style == *styled.style,
                (None, None) => true,
                _ => false,
            })
    };

    dom.element_mut(link).state = ElementState::HOVER;
    cascade.restyle(
        &dom,
        &mut styles,
        &[(link, Change::State(ElementState::HOVER))],
    );
    assert!(same(&styles, &dom));
    assert_eq!(
        styles[link].as_ref().unwrap().style.inherited_text.color,
        Color::Rgba(Rgba::new(1.0, 0.0, 0.0, 1.0))
    );

    dom.set_attribute(details, "open", "");
    cascade.restyle(
        &dom,
        &mut styles,
        &[(details, Change::Attribute("open".into()))],
    );
    assert!(same(&styles, &dom));
    assert_eq!(styles[inner].as_ref().unwrap().style.font.font_size, 24.0);

    dom.set_attribute(first, "class", "x y");
    cascade.restyle(
        &dom,
        &mut styles,
        &[
            (first, Change::Class("x".into())),
            (first, Change::Class("y".into())),
        ],
    );
    assert!(same(&styles, &dom));
    assert_eq!(
        margin_top(styles[next].as_ref().unwrap().style.as_ref()),
        2.0
    );
    assert_eq!(
        margin_top(styles[section].as_ref().unwrap().style.as_ref()),
        3.0
    );
}
