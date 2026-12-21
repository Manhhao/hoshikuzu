use cssparser::Parser;

use super::properties::{Declaration, Keyword, Property, Value, parse_declaration, parse_values};
use super::types::*;
use super::values::{Color, Context, LengthPercentage, Rgba};

fn values(name: &str, text: &str) -> Vec<Value> {
    let context = Context::new(20.0, 10.0, (400.0, 300.0), false);
    parse_values(name, &mut Parser::new(text), &context).unwrap()
}

fn value(name: &str, text: &str) -> Value {
    values(name, text).remove(0)
}

fn rejects(name: &str, text: &str) -> bool {
    parse_declaration(name, text).is_none()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

#[test]
fn lengths_resolve_their_units_and_calc_keeps_the_percentage_apart() {
    assert_eq!(
        value("padding-top", "2em"),
        Value::PaddingTop(LengthPercentage::px(40.0))
    );
    assert_eq!(
        value("padding-top", "3rem"),
        Value::PaddingTop(LengthPercentage::px(30.0))
    );
    assert_eq!(
        value("padding-top", "10vw"),
        Value::PaddingTop(LengthPercentage::px(40.0))
    );
    assert_eq!(
        value("padding-top", "12pt"),
        Value::PaddingTop(LengthPercentage::px(16.0))
    );
    assert_eq!(
        value("padding-top", "calc(100% - 2px * 3)"),
        Value::PaddingTop(LengthPercentage {
            length: -6.0,
            percentage: Some(100.0),
        })
    );
    let Value::Width(Size::Length(width)) = value("width", "max(10px, 1em, min(5px, 2px))") else {
        panic!()
    };
    assert_eq!(width, LengthPercentage::px(20.0));
    let Value::PaddingTop(rounded) =
        value("padding-top", "round(max(0px, 1.5px - 0.06em), 1px / 64)")
    else {
        panic!()
    };
    assert!(near(rounded.length, 0.296_875));
}

#[test]
fn invalid_lengths_are_rejected() {
    assert!(rejects("padding-top", "-1px"));
    assert!(rejects("padding-top", "10"));
    assert!(rejects("width", "calc(10px + 2)"));
    assert!(rejects("margin-top", "10deg"));
    assert!(!rejects("margin-top", "0"));
    assert!(!rejects("margin-top", "-1px"));
}

#[test]
fn colors_take_every_syntax_the_sheets_use() {
    let color = |text: &str| match value("color", text) {
        Value::Color(Color::Rgba(rgba)) => rgba,
        other => panic!("{other:?}"),
    };
    assert_eq!(color("#ff8000"), Rgba::new(1.0, 128.0 / 255.0, 0.0, 1.0));
    assert_eq!(color("rgba(255, 0, 0, 0.5)"), Rgba::new(1.0, 0.0, 0.0, 0.5));
    assert_eq!(color("rgb(255 0 0 / 50%)"), Rgba::new(1.0, 0.0, 0.0, 0.5));
    assert_eq!(color("lime"), Rgba::new(0.0, 1.0, 0.0, 1.0));
    let red = color("hsl(0, 100%, 50%)");
    assert!(near(red.red, 1.0) && near(red.green, 0.0) && near(red.blue, 0.0));
    let blue = color("oklch(65% 0.2 260)");
    assert!(blue.blue > blue.red && blue.blue > blue.green);
    let mixed = color("color-mix(in srgb, #000 25%, #fff)");
    assert!(near(mixed.red, 0.75) && near(mixed.alpha, 1.0));
    let faded = color("color-mix(in srgb, red 5%, transparent)");
    assert!(near(faded.red, 1.0) && near(faded.alpha, 0.05));
    assert_eq!(
        color("light-dark(red, blue)"),
        Rgba::new(1.0, 0.0, 0.0, 1.0)
    );
    assert_eq!(
        value("color", "currentColor"),
        Value::Color(Color::CurrentColor)
    );
}

#[test]
fn shorthands_fill_their_sides_and_initial_values() {
    assert_eq!(
        values("margin", "1px 2px"),
        vec![
            Value::MarginTop(Auto::Length(LengthPercentage::px(1.0))),
            Value::MarginRight(Auto::Length(LengthPercentage::px(2.0))),
            Value::MarginBottom(Auto::Length(LengthPercentage::px(1.0))),
            Value::MarginLeft(Auto::Length(LengthPercentage::px(2.0))),
        ]
    );
    let border = values("border", "solid 2px red");
    assert_eq!(border.len(), 12);
    assert_eq!(border[9], Value::BorderLeftWidth(2.0));
    assert_eq!(border[10], Value::BorderLeftStyle(BorderStyle::Solid));
    assert_eq!(
        values("flex", "1"),
        vec![
            Value::FlexGrow(1.0),
            Value::FlexShrink(1.0),
            Value::FlexBasis(Size::Length(LengthPercentage::percent(0.0))),
        ]
    );
    assert_eq!(
        values("white-space", "pre-wrap"),
        vec![
            Value::WhiteSpaceCollapse(WhiteSpaceCollapse::Preserve),
            Value::TextWrapMode(TextWrapMode::Wrap),
        ]
    );
    assert_eq!(
        values("white-space", "nowrap"),
        vec![
            Value::WhiteSpaceCollapse(WhiteSpaceCollapse::Collapse),
            Value::TextWrapMode(TextWrapMode::NoWrap),
        ]
    );
    let font = values("font", "bold 12px/1.5 \"Hiragino Sans\", serif");
    assert_eq!(font[1], Value::FontWeight(700.0));
    assert_eq!(font[2], Value::FontSize(12.0));
    assert_eq!(font[3], Value::LineHeight(LineHeight::Number(1.5)));
    assert_eq!(
        font[4],
        Value::FontFamily(
            vec![
                Family::Named("Hiragino Sans".into()),
                Family::Generic("serif")
            ]
            .into()
        )
    );
    let background = values(
        "background",
        "url(a.png) no-repeat right 4px top / 10px, #fff",
    );
    assert_eq!(
        background[0],
        Value::BackgroundColor(Color::Rgba(Rgba::new(1.0, 1.0, 1.0, 1.0)))
    );
    assert!(rejects("background", "red, blue"));
}

#[test]
fn logical_names_wait_for_the_writing_mode_and_prefixed_names_are_read_as_the_property() {
    let declarations = parse_declaration("border-inline-start", "1px solid").unwrap();
    assert!(matches!(
        &declarations[0],
        Declaration::Logical(declaration)
            if matches!(**declaration, Declaration::Value(Value::BorderLeftWidth(width)) if width == 1.0)
    ));
    assert!(matches!(
        parse_declaration("-webkit-filter", "invert(1)").unwrap()[0],
        Declaration::Value(Value::Filter(_))
    ));
    assert!(matches!(
        parse_declaration("-epub-writing-mode", "vertical-rl").unwrap()[0],
        Declaration::Value(Value::WritingMode(WritingMode::VerticalRl))
    ));
    assert!(matches!(
        parse_declaration("-webkit-text-combine", "horizontal").unwrap()[0],
        Declaration::Value(Value::TextCombineUpright(TextCombineUpright::All))
    ));
}

#[test]
fn a_declaration_is_kept_as_text_when_it_needs_the_element() {
    assert!(matches!(
        parse_declaration("margin-top", "inherit").unwrap()[0],
        Declaration::Keyword(Property::MarginTop, Keyword::Inherit)
    ));
    assert!(matches!(
        parse_declaration("margin-top", "calc(2px * var(--scale))").unwrap()[0],
        Declaration::Variable(Property::MarginTop, ..)
    ));
    assert!(matches!(
        parse_declaration("margin-top", "1em").unwrap()[0],
        Declaration::Relative(Property::MarginTop, ..)
    ));
    assert!(matches!(
        parse_declaration("margin-top", "4px").unwrap()[0],
        Declaration::Value(_)
    ));
    assert!(matches!(
        parse_declaration("--gap", " 4px ").unwrap()[0],
        Declaration::Custom(ref name, ref text) if &**name == "--gap" && &**text == "4px"
    ));
}

#[test]
fn complex_values_parse_into_their_parts() {
    let Value::Filter(filter) = value("filter", "brightness(0.5) drop-shadow(1px 2px red)") else {
        panic!()
    };
    assert_eq!(filter.len(), 2);
    let Value::Transform(transform) = value("transform", "translate(10px, -50%) rotate(0.25turn)")
    else {
        panic!()
    };
    assert_eq!(transform[1], Transform::Rotate(90.0));
    let Value::GridTemplateColumns(GridTemplate::Tracks(tracks)) = value(
        "grid-template-columns",
        "[a] minmax(0, 1fr) repeat(2, 10px)",
    ) else {
        panic!()
    };
    assert_eq!(tracks.tracks.len(), 2);
    assert_eq!(tracks.names, vec![vec!["a".to_string()], vec![], vec![]]);
    let Value::BackgroundImage(images) = value(
        "background-image",
        "linear-gradient(to right, red, blue 50%)",
    ) else {
        panic!()
    };
    assert!(matches!(&images[0], Image::Gradient(gradient) if gradient.stops.len() == 2));
    let Value::ClipPath(ClipPath::Polygon(points)) =
        value("clip-path", "polygon(0 0, 100% 0, 50% 100%)")
    else {
        panic!()
    };
    assert_eq!(points.len(), 3);
    assert!(
        matches!(value("content", "counter(item) \". \""), Value::Content(Content::Items(items)) if items.len() == 2)
    );
}

#[test]
fn font_variant_numeric_takes_one_of_each_pair_and_resets_with_the_font_shorthand() {
    assert_eq!(
        value("font-variant-numeric", "tabular-nums slashed-zero"),
        Value::FontVariantNumeric(FontVariantNumeric(0b1000_1000))
    );
    assert_eq!(
        value("font-variant-numeric", "normal"),
        Value::FontVariantNumeric(FontVariantNumeric::NORMAL)
    );
    assert!(rejects(
        "font-variant-numeric",
        "tabular-nums proportional-nums"
    ));
    assert!(rejects("font-variant-numeric", "ordinal ordinal"));
    assert!(rejects("font-variant-numeric", "normal ordinal"));
    assert!(
        values("font", "12px serif")
            .contains(&Value::FontVariantNumeric(FontVariantNumeric::NORMAL))
    );
}
