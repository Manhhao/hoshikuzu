use std::sync::Arc;

use cssparser::{Parser, Token, match_ignore_ascii_case};
use unicode_segmentation::UnicodeSegmentation;

use super::values::{
    Color, Context, Error, LengthPercentage, invalid, parse_angle, parse_length_percentage,
    parse_number, parse_number_or_percentage,
};

macro_rules! keywords {
    ($name:ident { $($text:literal => $variant:ident),* $(,)? }) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum $name {
            $($variant),*
        }

        impl $name {
            pub fn name(self) -> &'static str {
                match self {
                    $($name::$variant => $text,)*
                }
            }

            pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<$name, Error> {
                let ident = input.expect_ident()?;
                Ok(match_ignore_ascii_case! { ident,
                    $($text => $name::$variant,)*
                    _ => return Err(invalid()),
                })
            }
        }
    };
}

keywords!(Position { "static" => Static, "relative" => Relative, "absolute" => Absolute, "fixed" => Fixed, "sticky" => Sticky });
keywords!(Float { "none" => None, "left" => Left, "right" => Right, "inline-start" => InlineStart, "inline-end" => InlineEnd });
keywords!(Clear { "none" => None, "left" => Left, "right" => Right, "both" => Both, "inline-start" => InlineStart, "inline-end" => InlineEnd });
keywords!(BoxSizing { "content-box" => ContentBox, "border-box" => BorderBox });
keywords!(Overflow { "visible" => Visible, "hidden" => Hidden, "clip" => Clip, "scroll" => Scroll, "auto" => Auto });
keywords!(Visibility { "visible" => Visible, "hidden" => Hidden, "collapse" => Collapse });
keywords!(BorderStyle { "none" => None, "hidden" => Hidden, "dotted" => Dotted, "dashed" => Dashed, "solid" => Solid, "double" => Double, "groove" => Groove, "ridge" => Ridge, "inset" => Inset, "outset" => Outset });
keywords!(OutlineStyle { "auto" => Auto, "none" => None, "dotted" => Dotted, "dashed" => Dashed, "solid" => Solid, "double" => Double, "groove" => Groove, "ridge" => Ridge, "inset" => Inset, "outset" => Outset });
keywords!(ObjectFit { "fill" => Fill, "contain" => Contain, "cover" => Cover, "none" => None, "scale-down" => ScaleDown });
keywords!(ImageRendering { "auto" => Auto, "smooth" => Smooth, "high-quality" => HighQuality, "crisp-edges" => CrispEdges, "pixelated" => Pixelated, "optimizespeed" => OptimizeSpeed, "optimizequality" => OptimizeQuality });
keywords!(PointerEvents { "auto" => Auto, "none" => None });
keywords!(UserSelect { "auto" => Auto, "text" => Text, "none" => None, "all" => All });
keywords!(FlexDirection { "row" => Row, "row-reverse" => RowReverse, "column" => Column, "column-reverse" => ColumnReverse });
keywords!(FlexWrap { "nowrap" => NoWrap, "wrap" => Wrap, "wrap-reverse" => WrapReverse });
keywords!(BorderCollapse { "separate" => Separate, "collapse" => Collapse });
keywords!(TableLayout { "auto" => Auto, "fixed" => Fixed });
keywords!(TextAlign { "start" => Start, "end" => End, "left" => Left, "right" => Right, "center" => Center, "justify" => Justify, "match-parent" => MatchParent, "-moz-center-or-inherit" => CenterOrInherit });
keywords!(TextAlignLast { "auto" => Auto, "start" => Start, "end" => End, "left" => Left, "right" => Right, "center" => Center, "justify" => Justify });
keywords!(BreakInside { "auto" => Auto, "avoid" => Avoid, "avoid-page" => AvoidPage, "avoid-column" => AvoidColumn });
keywords!(BreakAfter { "auto" => Auto, "avoid" => Avoid, "avoid-page" => AvoidPage, "avoid-column" => AvoidColumn, "always" => Always, "page" => Page, "left" => Left, "right" => Right, "column" => Column, "recto" => Recto, "verso" => Verso });
keywords!(TextTransform { "none" => None, "capitalize" => Capitalize, "uppercase" => Uppercase, "lowercase" => Lowercase, "full-width" => FullWidth, "full-size-kana" => FullSizeKana });
keywords!(WhiteSpaceCollapse { "collapse" => Collapse, "preserve" => Preserve, "preserve-breaks" => PreserveBreaks, "preserve-spaces" => PreserveSpaces, "break-spaces" => BreakSpaces });
keywords!(TextWrapMode { "wrap" => Wrap, "nowrap" => NoWrap });
keywords!(WordBreak { "normal" => Normal, "break-all" => BreakAll, "keep-all" => KeepAll, "break-word" => BreakWord });
keywords!(OverflowWrap { "normal" => Normal, "break-word" => BreakWord, "anywhere" => Anywhere });
keywords!(Hyphens { "none" => None, "manual" => Manual, "auto" => Auto });
keywords!(LineBreak { "auto" => Auto, "loose" => Loose, "normal" => Normal, "strict" => Strict, "anywhere" => Anywhere });
keywords!(WritingMode { "horizontal-tb" => HorizontalTb, "vertical-rl" => VerticalRl, "vertical-lr" => VerticalLr, "sideways-rl" => SidewaysRl, "sideways-lr" => SidewaysLr });
keywords!(TextOrientation { "mixed" => Mixed, "upright" => Upright, "sideways" => Sideways });
keywords!(RubyPosition { "over" => Over, "under" => Under, "alternate" => Alternate, "inter-character" => InterCharacter });
keywords!(ListStylePosition { "outside" => Outside, "inside" => Inside });
keywords!(TextCombineUpright { "none" => None, "all" => All });
keywords!(ContainerType { "normal" => Normal, "size" => Size, "inline-size" => InlineSize });
keywords!(EmphasisShape { "dot" => Dot, "circle" => Circle, "double-circle" => DoubleCircle, "triangle" => Triangle, "sesame" => Sesame });
keywords!(TextDecorationStyle { "solid" => Solid, "double" => Double, "dotted" => Dotted, "dashed" => Dashed, "wavy" => Wavy });
keywords!(Direction { "ltr" => Ltr, "rtl" => Rtl });
keywords!(BackgroundBox { "border-box" => BorderBox, "padding-box" => PaddingBox, "content-box" => ContentBox });
keywords!(Repeat { "repeat" => Repeat, "no-repeat" => NoRepeat, "space" => Space, "round" => Round });

impl BreakAfter {
    pub fn avoids(self) -> bool {
        matches!(self, Self::Avoid | Self::AvoidPage)
    }

    pub fn forces(self) -> bool {
        !matches!(self, Self::Auto | Self::AvoidColumn) && !self.avoids()
    }
}

fn is_ident<'i>(input: &mut Parser<'i>, name: &str) -> bool {
    input
        .try_parse(|input| input.expect_ident_matching(name))
        .is_ok()
}

pub fn parse_length<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    negative: bool,
) -> Result<f32, Error> {
    let calc = parse_length_percentage(input, false, negative)?;
    Ok(LengthPercentage::compute(&calc, context).length)
}

pub fn parse_lp<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    negative: bool,
) -> Result<LengthPercentage, Error> {
    let calc = parse_length_percentage(input, true, negative)?;
    Ok(LengthPercentage::compute(&calc, context))
}

pub fn parse_any_lp<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<LengthPercentage, Error> {
    parse_lp(input, context, true)
}

pub fn parse_padding<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<LengthPercentage, Error> {
    parse_lp(input, context, false)
}

pub fn parse_color<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Color, Error> {
    Ok(Color::parse(input)?.compute(context))
}

pub fn parse_f32<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    negative: bool,
) -> Result<f32, Error> {
    let calc = parse_number(input, negative)?;
    Ok(context.number(&calc))
}

pub fn parse_non_negative_number<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<f32, Error> {
    parse_f32(input, context, false)
}

pub fn parse_integer<'i>(input: &mut Parser<'i>, _: &Context) -> Result<i32, Error> {
    Ok(input.expect_integer()?)
}

pub fn parse_line_count<'i>(input: &mut Parser<'i>, _: &Context) -> Result<i32, Error> {
    let count = input.expect_integer()?;
    (count > 0).then_some(count).ok_or_else(invalid)
}

pub fn parse_opacity<'i>(input: &mut Parser<'i>, _: &Context) -> Result<f32, Error> {
    Ok(parse_number_or_percentage(input)?.clamp(0.0, 1.0))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DisplayOutside {
    None,
    Inline,
    Block,
    TableCaption,
    InternalTable,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DisplayInside {
    None,
    Contents,
    Flow,
    FlowRoot,
    Flex,
    Grid,
    Table,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumn,
    TableColumnGroup,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Display {
    None,
    Contents,
    Block,
    Inline,
    InlineBlock,
    FlowRoot,
    InlineFlowRoot,
    ListItem,
    InlineListItem,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    InlineTable,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumn,
    TableColumnGroup,
    TableCaption,
    Ruby,
    RubyText,
}

impl Display {
    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<Display, Error> {
        let mut words = Vec::new();
        while let Ok(word) = input.try_parse(|input| input.expect_ident_cloned()) {
            words.push(word.to_ascii_lowercase());
        }
        let words: Vec<&str> = words.iter().map(String::as_str).collect();

        Ok(match words[..] {
            ["none"] => Display::None,
            ["contents"] => Display::Contents,
            ["block"] | ["block", "flow"] | ["flow", "block"] => Display::Block,
            ["inline"] | ["inline", "flow"] | ["flow", "inline"] => Display::Inline,
            ["inline-block"] | ["inline", "flow-root"] | ["flow-root", "inline"] => {
                Display::InlineBlock
            }
            ["flow-root"] | ["block", "flow-root"] | ["flow-root", "block"] => Display::FlowRoot,
            ["list-item"]
            | ["block", "list-item"]
            | ["list-item", "block"]
            | ["block", "flow", "list-item"] => Display::ListItem,
            ["inline", "list-item"] | ["list-item", "inline"] => Display::InlineListItem,
            ["flex"] | ["block", "flex"] | ["flex", "block"] => Display::Flex,
            ["inline-flex"] | ["inline", "flex"] | ["flex", "inline"] => Display::InlineFlex,
            ["grid"] | ["block", "grid"] | ["grid", "block"] => Display::Grid,
            ["inline-grid"] | ["inline", "grid"] | ["grid", "inline"] => Display::InlineGrid,
            ["table"] | ["block", "table"] => Display::Table,
            ["inline-table"] | ["inline", "table"] => Display::InlineTable,
            ["table-row-group"] => Display::TableRowGroup,
            ["table-header-group"] => Display::TableHeaderGroup,
            ["table-footer-group"] => Display::TableFooterGroup,
            ["table-row"] => Display::TableRow,
            ["table-cell"] => Display::TableCell,
            ["table-column"] => Display::TableColumn,
            ["table-column-group"] => Display::TableColumnGroup,
            ["table-caption"] => Display::TableCaption,
            ["ruby"] | ["inline", "ruby"] | ["ruby", "inline"] => Display::Ruby,
            ["ruby-text"] => Display::RubyText,
            _ => return Err(invalid()),
        })
    }

    pub fn is_none(self) -> bool {
        self == Display::None
    }

    pub fn outside(self) -> DisplayOutside {
        match self {
            Display::None | Display::Contents => DisplayOutside::None,
            Display::Inline
            | Display::InlineBlock
            | Display::InlineFlowRoot
            | Display::InlineListItem
            | Display::InlineFlex
            | Display::InlineGrid
            | Display::InlineTable
            | Display::Ruby
            | Display::RubyText => DisplayOutside::Inline,
            Display::TableCaption => DisplayOutside::TableCaption,
            Display::TableRowGroup
            | Display::TableHeaderGroup
            | Display::TableFooterGroup
            | Display::TableRow
            | Display::TableCell
            | Display::TableColumn
            | Display::TableColumnGroup => DisplayOutside::InternalTable,
            _ => DisplayOutside::Block,
        }
    }

    pub fn inside(self) -> DisplayInside {
        match self {
            Display::None => DisplayInside::None,
            Display::Contents => DisplayInside::Contents,
            Display::Block
            | Display::Inline
            | Display::ListItem
            | Display::InlineListItem
            | Display::TableCaption
            | Display::Ruby
            | Display::RubyText => DisplayInside::Flow,
            Display::InlineBlock | Display::FlowRoot | Display::InlineFlowRoot => {
                DisplayInside::FlowRoot
            }
            Display::Flex | Display::InlineFlex => DisplayInside::Flex,
            Display::Grid | Display::InlineGrid => DisplayInside::Grid,
            Display::Table | Display::InlineTable => DisplayInside::Table,
            Display::TableRowGroup => DisplayInside::TableRowGroup,
            Display::TableHeaderGroup => DisplayInside::TableHeaderGroup,
            Display::TableFooterGroup => DisplayInside::TableFooterGroup,
            Display::TableRow => DisplayInside::TableRow,
            Display::TableCell => DisplayInside::TableCell,
            Display::TableColumn => DisplayInside::TableColumn,
            Display::TableColumnGroup => DisplayInside::TableColumnGroup,
        }
    }

    pub fn is_list_item(self) -> bool {
        matches!(self, Display::ListItem | Display::InlineListItem)
    }

    pub fn is_inline_level(self) -> bool {
        matches!(
            self,
            Display::Inline
                | Display::InlineBlock
                | Display::InlineFlowRoot
                | Display::InlineListItem
                | Display::InlineFlex
                | Display::InlineGrid
                | Display::InlineTable
                | Display::Ruby
                | Display::RubyText
        )
    }

    pub fn inlinified(self) -> Display {
        match self {
            Display::Block => Display::InlineBlock,
            Display::FlowRoot => Display::InlineFlowRoot,
            Display::ListItem => Display::InlineListItem,
            Display::Flex => Display::InlineFlex,
            Display::Grid => Display::InlineGrid,
            Display::Table => Display::InlineTable,
            display => display,
        }
    }

    pub fn blockified(self) -> Display {
        match self {
            Display::Inline | Display::InlineBlock | Display::Ruby | Display::RubyText => {
                Display::Block
            }
            Display::InlineFlowRoot => Display::FlowRoot,
            Display::InlineListItem => Display::ListItem,
            Display::InlineFlex => Display::Flex,
            Display::InlineGrid => Display::Grid,
            Display::InlineTable => Display::Table,
            Display::TableRowGroup
            | Display::TableHeaderGroup
            | Display::TableFooterGroup
            | Display::TableRow
            | Display::TableCell
            | Display::TableColumn
            | Display::TableColumnGroup
            | Display::TableCaption => Display::Block,
            display => display,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Size {
    Auto,
    None,
    Length(LengthPercentage),
    MinContent,
    MaxContent,
    FitContent,
    Content,
}

impl Size {
    fn parse_with<'i>(
        input: &mut Parser<'i>,
        context: &Context,
        keyword: Size,
    ) -> Result<Size, Error> {
        if let Ok(length) = input.try_parse(|input| parse_lp(input, context, false)) {
            return Ok(Size::Length(length));
        }
        let ident = input.expect_ident_cloned()?;
        Ok(match_ignore_ascii_case! { &ident,
            "auto" if keyword == Size::Auto => Size::Auto,
            "none" if keyword == Size::None => Size::None,
            "content" if keyword == Size::Content => Size::Content,
            "auto" if keyword == Size::Content => Size::Auto,
            "min-content" | "-moz-min-content" => Size::MinContent,
            "max-content" | "-moz-max-content" => Size::MaxContent,
            "fit-content" | "-moz-fit-content" => Size::FitContent,
            _ => return Err(invalid()),
        })
    }

    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Size, Error> {
        Size::parse_with(input, context, Size::Auto)
    }

    pub fn parse_maximum<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Size, Error> {
        Size::parse_with(input, context, Size::None)
    }

    pub fn parse_flex_basis<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Size, Error> {
        Size::parse_with(input, context, Size::Content)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Auto {
    Auto,
    Length(LengthPercentage),
}

impl Auto {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Auto, Error> {
        if is_ident(input, "auto") {
            return Ok(Auto::Auto);
        }
        Ok(Auto::Length(parse_any_lp(input, context)?))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AspectRatio {
    pub is_auto: bool,
    pub ratio: Option<(f32, f32)>,
}

impl AspectRatio {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<AspectRatio, Error> {
        let mut is_auto = is_ident(input, "auto");
        let ratio = input
            .try_parse(|input| {
                let width = parse_f32(input, context, false)?;
                let height = match input.try_parse(|input| input.expect_delim('/')) {
                    Ok(()) => parse_f32(input, context, false)?,
                    Err(_) => 1.0,
                };
                Ok::<_, Error>((width, height))
            })
            .ok();
        is_auto |= is_ident(input, "auto");
        if !is_auto && ratio.is_none() {
            return Err(invalid());
        }
        Ok(AspectRatio { is_auto, ratio })
    }
}

pub fn parse_z_index<'i>(input: &mut Parser<'i>, _: &Context) -> Result<Option<i32>, Error> {
    if is_ident(input, "auto") {
        return Ok(None);
    }
    Ok(Some(input.expect_integer()?))
}

pub fn parse_border_width<'i>(input: &mut Parser<'i>, context: &Context) -> Result<f32, Error> {
    if let Ok(width) = input.try_parse(|input| parse_length(input, context, false)) {
        return Ok(width);
    }
    Ok(match_ignore_ascii_case! { input.expect_ident()?,
        "thin" => 1.0,
        "medium" => 3.0,
        "thick" => 5.0,
        _ => return Err(invalid()),
    })
}

pub fn parse_outline_offset<'i>(input: &mut Parser<'i>, context: &Context) -> Result<f32, Error> {
    parse_length(input, context, true)
}

pub fn parse_radius<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<(LengthPercentage, LengthPercentage), Error> {
    let horizontal = parse_padding(input, context)?;
    let vertical = input
        .try_parse(|input| parse_padding(input, context))
        .unwrap_or(horizontal);
    Ok((horizontal, vertical))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Alignment {
    Normal,
    Auto,
    Stretch,
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    Left,
    Right,
    SelfStart,
    SelfEnd,
    Baseline,
    LastBaseline,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Clone, Copy, PartialEq)]
pub enum AlignmentProperty {
    AlignItems,
    AlignSelf,
    AlignContent,
    JustifyItems,
    JustifySelf,
    JustifyContent,
}

impl Alignment {
    pub fn parse_for<'i>(
        input: &mut Parser<'i>,
        property: AlignmentProperty,
    ) -> Result<Alignment, Error> {
        use AlignmentProperty::*;

        let is_content = matches!(property, AlignContent | JustifyContent);
        let is_self = matches!(property, AlignSelf | JustifySelf);
        let is_justify = matches!(property, JustifyItems | JustifySelf | JustifyContent);
        let mut words = Vec::new();
        while let Ok(word) = input.try_parse(|input| input.expect_ident_cloned()) {
            words.push(word.to_ascii_lowercase());
        }
        let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
        if matches!(words.first(), Some(&("safe" | "unsafe"))) && words.len() == 2 {
            words.remove(0);
        }

        let position = |word: &str| match word {
            "start" => Some(Alignment::Start),
            "end" => Some(Alignment::End),
            "flex-start" => Some(Alignment::FlexStart),
            "flex-end" => Some(Alignment::FlexEnd),
            "center" => Some(Alignment::Center),
            "left" if is_justify => Some(Alignment::Left),
            "right" if is_justify => Some(Alignment::Right),
            "self-start" if !is_content => Some(Alignment::SelfStart),
            "self-end" if !is_content => Some(Alignment::SelfEnd),
            _ => None,
        };

        Ok(match words[..] {
            ["normal"] => Alignment::Normal,
            ["auto"] if is_self => Alignment::Auto,
            ["stretch"] => Alignment::Stretch,
            ["baseline"] | ["first", "baseline"] if !is_content || !is_justify => {
                Alignment::Baseline
            }
            ["last", "baseline"] if !is_content || !is_justify => Alignment::LastBaseline,
            ["space-between"] if is_content => Alignment::SpaceBetween,
            ["space-around"] if is_content => Alignment::SpaceAround,
            ["space-evenly"] if is_content => Alignment::SpaceEvenly,
            ["legacy"] if property == JustifyItems => Alignment::Normal,
            ["legacy", word] | [word, "legacy"]
                if property == JustifyItems && matches!(word, "left" | "right" | "center") =>
            {
                position(word).unwrap()
            }
            [word] => position(word).ok_or_else(invalid)?,
            _ => return Err(invalid()),
        })
    }
}

macro_rules! alignment_parser {
    ($name:ident, $property:ident) => {
        pub fn $name<'i>(input: &mut Parser<'i>, _: &Context) -> Result<Alignment, Error> {
            Alignment::parse_for(input, AlignmentProperty::$property)
        }
    };
}

alignment_parser!(parse_align_items, AlignItems);
alignment_parser!(parse_align_self, AlignSelf);
alignment_parser!(parse_align_content, AlignContent);
alignment_parser!(parse_justify_items, JustifyItems);
alignment_parser!(parse_justify_self, JustifySelf);
alignment_parser!(parse_justify_content, JustifyContent);

pub fn parse_gap<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Option<LengthPercentage>, Error> {
    if is_ident(input, "normal") {
        return Ok(None);
    }
    Ok(Some(parse_padding(input, context)?))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TrackBreadth {
    Length(LengthPercentage),
    Fraction(f32),
    Auto,
    MinContent,
    MaxContent,
}

impl TrackBreadth {
    fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<TrackBreadth, Error> {
        if let Ok(length) = input.try_parse(|input| parse_padding(input, context)) {
            return Ok(TrackBreadth::Length(length));
        }
        match input.next()?.clone() {
            Token::Dimension { value, unit, .. }
                if unit.eq_ignore_ascii_case("fr") && value >= 0.0 =>
            {
                Ok(TrackBreadth::Fraction(value))
            }
            Token::Ident(name) => Ok(match_ignore_ascii_case! { &name,
                "auto" => TrackBreadth::Auto,
                "min-content" => TrackBreadth::MinContent,
                "max-content" => TrackBreadth::MaxContent,
                _ => return Err(invalid()),
            }),
            _ => Err(invalid()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TrackSize {
    Breadth(TrackBreadth),
    MinMax(TrackBreadth, TrackBreadth),
    FitContent(LengthPercentage),
}

impl TrackSize {
    fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<TrackSize, Error> {
        if let Ok(breadth) = input.try_parse(|input| TrackBreadth::parse(input, context)) {
            return Ok(TrackSize::Breadth(breadth));
        }
        let name = input.expect_function()?.clone();
        input.parse_nested_block(|input| {
            Ok(match_ignore_ascii_case! { &name,
                "minmax" => {
                    let minimum = TrackBreadth::parse(input, context)?;
                    input.expect_comma()?;
                    let maximum = TrackBreadth::parse(input, context)?;
                    if matches!(minimum, TrackBreadth::Fraction(_)) {
                        return Err(invalid());
                    }
                    TrackSize::MinMax(minimum, maximum)
                },
                "fit-content" => TrackSize::FitContent(parse_padding(input, context)?),
                _ => return Err(invalid()),
            })
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RepeatCount {
    Count(i32),
    AutoFill,
    AutoFit,
}

#[derive(Clone, PartialEq, Debug)]
pub struct TrackRepeat {
    pub count: RepeatCount,
    pub sizes: Vec<TrackSize>,
    pub names: Vec<Vec<String>>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Track {
    Size(TrackSize),
    Repeat(TrackRepeat),
}

#[derive(Clone, PartialEq, Debug)]
pub struct TrackList {
    pub tracks: Vec<Track>,
    pub names: Vec<Vec<String>>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum GridTemplate {
    None,
    Masonry,
    Tracks(Arc<TrackList>),
}

fn parse_line_names<'i>(input: &mut Parser<'i>) -> Vec<String> {
    let mut names = Vec::new();
    while let Ok(more) = input.try_parse(|input| {
        input.expect_square_bracket_block()?;
        input.parse_nested_block(|input| {
            let mut names = Vec::new();
            while let Ok(name) = input.try_parse(|input| input.expect_ident_cloned()) {
                names.push(name.to_string());
            }
            input.expect_exhausted()?;
            Ok::<_, Error>(names)
        })
    }) {
        names.extend(more);
    }
    names
}

impl GridTemplate {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<GridTemplate, Error> {
        if is_ident(input, "none") {
            return Ok(GridTemplate::None);
        }
        if is_ident(input, "masonry") {
            return Ok(GridTemplate::Masonry);
        }

        let mut tracks = Vec::new();
        let mut names = vec![parse_line_names(input)];
        while !input.is_exhausted() {
            let repeat = input.try_parse(|input| {
                input.expect_function_matching("repeat")?;
                input.parse_nested_block(|input| {
                    let count = match input.next()?.clone() {
                        Token::Number {
                            int_value: Some(count),
                            ..
                        } if count > 0 => RepeatCount::Count(count),
                        Token::Ident(name) if name.eq_ignore_ascii_case("auto-fill") => {
                            RepeatCount::AutoFill
                        }
                        Token::Ident(name) if name.eq_ignore_ascii_case("auto-fit") => {
                            RepeatCount::AutoFit
                        }
                        _ => return Err(invalid()),
                    };
                    input.expect_comma()?;
                    let mut sizes = Vec::new();
                    let mut names = vec![parse_line_names(input)];
                    while !input.is_exhausted() {
                        sizes.push(TrackSize::parse(input, context)?);
                        names.push(parse_line_names(input));
                    }
                    if sizes.is_empty() {
                        return Err(invalid());
                    }
                    Ok(Track::Repeat(TrackRepeat {
                        count,
                        sizes,
                        names,
                    }))
                })
            });
            tracks.push(match repeat {
                Ok(track) => track,
                Err(_) => Track::Size(TrackSize::parse(input, context)?),
            });
            names.push(parse_line_names(input));
        }
        if tracks.is_empty() {
            return Err(invalid());
        }
        Ok(GridTemplate::Tracks(Arc::new(TrackList { tracks, names })))
    }
}

pub fn parse_grid_auto_tracks<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[TrackSize]>, Error> {
    let mut sizes = vec![TrackSize::parse(input, context)?];
    while let Ok(size) = input.try_parse(|input| TrackSize::parse(input, context)) {
        sizes.push(size);
    }
    if sizes == [TrackSize::Breadth(TrackBreadth::Auto)] {
        sizes.clear();
    }
    Ok(sizes.into())
}

pub fn parse_grid_areas<'i>(
    input: &mut Parser<'i>,
    _: &Context,
) -> Result<Option<Arc<[String]>>, Error> {
    if is_ident(input, "none") {
        return Ok(None);
    }
    let mut rows = Vec::new();
    while let Ok(row) = input.try_parse(|input| input.expect_string_cloned()) {
        rows.push(row.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    if rows.is_empty() {
        return Err(invalid());
    }
    Ok(Some(rows.into()))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GridAutoFlow {
    pub is_column: bool,
    pub is_dense: bool,
}

impl GridAutoFlow {
    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<GridAutoFlow, Error> {
        let mut flow = None;
        let mut is_dense = false;
        while let Ok(word) = input.try_parse(|input| input.expect_ident_cloned()) {
            match_ignore_ascii_case! { &word,
                "row" if flow.is_none() => flow = Some(false),
                "column" if flow.is_none() => flow = Some(true),
                "dense" if !is_dense => is_dense = true,
                _ => return Err(invalid()),
            }
        }
        if flow.is_none() && !is_dense {
            return Err(invalid());
        }
        Ok(GridAutoFlow {
            is_column: flow.unwrap_or(false),
            is_dense,
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum GridLine {
    Auto,
    Line(i32, Option<String>),
    Span(i32, Option<String>),
    Name(String),
}

impl GridLine {
    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<GridLine, Error> {
        if is_ident(input, "auto") {
            return Ok(GridLine::Auto);
        }
        let mut span = false;
        let mut number = None;
        let mut name = None;
        loop {
            if !span && is_ident(input, "span") {
                span = true;
            } else if number.is_none()
                && let Ok(value) = input.try_parse(|input| input.expect_integer())
            {
                number = Some(value);
            } else if name.is_none()
                && let Ok(value) = input.try_parse(|input| input.expect_ident_cloned())
            {
                name = Some(value.to_string());
            } else {
                break;
            }
        }
        Ok(match (span, number, name) {
            (true, Some(number), name) if number > 0 => GridLine::Span(number, name),
            (true, None, Some(name)) => GridLine::Span(1, Some(name)),
            (false, Some(number), name) if number != 0 => GridLine::Line(number, name),
            (false, None, Some(name)) => GridLine::Name(name),
            _ => return Err(invalid()),
        })
    }
}

pub fn parse_border_spacing<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<(f32, f32), Error> {
    let horizontal = parse_length(input, context, false)?;
    let vertical = input
        .try_parse(|input| parse_length(input, context, false))
        .unwrap_or(horizontal);
    Ok((horizontal, vertical))
}

#[derive(Clone, PartialEq, Debug)]
pub enum Family {
    Named(String),
    Generic(&'static str),
}

pub const GENERIC_FAMILIES: [&str; 14] = [
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "math",
    "emoji",
    "fangsong",
    "ui-serif",
    "ui-sans-serif",
    "ui-monospace",
    "ui-rounded",
    "-webkit-standard",
];

pub(crate) fn named_family(name: &str) -> Box<str> {
    let name = name.to_lowercase();
    if GENERIC_FAMILIES.contains(&name.as_str()) {
        format!("\"{name}\"").into()
    } else {
        name.into()
    }
}

pub fn parse_container_name<'i>(
    input: &mut Parser<'i>,
    _: &Context,
) -> Result<Arc<[String]>, Error> {
    if is_ident(input, "none") {
        return Ok(Arc::new([]));
    }
    let mut names = Vec::new();
    while let Ok(name) = input.try_parse(|input| input.expect_ident_cloned()) {
        if matches!(
            &*name.to_ascii_lowercase(),
            "and" | "or" | "not" | "none" | "normal"
        ) {
            return Err(invalid());
        }
        names.push(name.to_string());
    }
    if names.is_empty() {
        return Err(invalid());
    }
    Ok(names.into())
}

pub fn parse_font_family<'i>(input: &mut Parser<'i>, _: &Context) -> Result<Arc<[Family]>, Error> {
    let families = input.parse_comma_separated(|input| {
        if let Ok(name) = input.try_parse(|input| input.expect_string_cloned()) {
            return Ok(Family::Named(name.to_string()));
        }
        let first = input.expect_ident_cloned()?;
        let mut words = vec![first.to_string()];
        while let Ok(word) = input.try_parse(|input| input.expect_ident_cloned()) {
            words.push(word.to_string());
        }
        if words.len() == 1
            && let Some(generic) = GENERIC_FAMILIES
                .iter()
                .find(|generic| generic.eq_ignore_ascii_case(&words[0]))
        {
            return Ok(Family::Generic(generic));
        }
        if words.len() == 1
            && [
                "initial",
                "inherit",
                "unset",
                "default",
                "revert",
                "revert-layer",
            ]
            .iter()
            .any(|keyword| keyword.eq_ignore_ascii_case(&words[0]))
        {
            return Err(invalid());
        }
        Ok(Family::Named(words.join(" ")))
    })?;
    Ok(families.into())
}

pub fn parse_text_align<'i>(input: &mut Parser<'i>, context: &Context) -> Result<TextAlign, Error> {
    if let Ok(align) = input.try_parse(|input| TextAlign::parse(input, context)) {
        return Ok(align);
    }
    Ok(match_ignore_ascii_case! { input.expect_ident()?,
        "-webkit-center" => TextAlign::Center,
        "-webkit-left" => TextAlign::Left,
        "-webkit-right" => TextAlign::Right,
        "-webkit-auto" => TextAlign::Start,
        _ => return Err(invalid()),
    })
}

pub fn parse_text_combine<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<TextCombineUpright, Error> {
    if let Ok(combine) = input.try_parse(|input| TextCombineUpright::parse(input, context)) {
        return Ok(combine);
    }
    input.expect_ident_matching("horizontal")?;
    Ok(TextCombineUpright::All)
}

pub fn parse_line_box_contain<'i>(input: &mut Parser<'i>, _: &Context) -> Result<bool, Error> {
    let mut glyphs = None;
    while let Ok(word) = input.try_parse(|input| input.expect_ident_cloned()) {
        glyphs = Some(glyphs.unwrap_or(false) || word.eq_ignore_ascii_case("glyphs"));
    }
    glyphs.ok_or_else(invalid)
}

pub fn parse_locale<'i>(input: &mut Parser<'i>, _: &Context) -> Result<Option<Arc<str>>, Error> {
    if is_ident(input, "auto") {
        return Ok(None);
    }
    let locale = input.expect_string_cloned()?;
    Ok(Some(locale.as_ref().into()))
}

pub fn parse_font_size<'i>(input: &mut Parser<'i>, context: &Context) -> Result<f32, Error> {
    if let Ok(size) = input.try_parse(|input| parse_lp(input, context, false)) {
        return Ok(size.resolve(context.font_size()));
    }
    Ok(match_ignore_ascii_case! { input.expect_ident()?,
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        "larger" => context.font_size() * 1.2,
        "smaller" => context.font_size() / 1.2,
        "-webkit-ruby-text" => context.font_size() / 2.0,
        _ => return Err(invalid()),
    })
}

pub fn parse_font_weight<'i>(input: &mut Parser<'i>, context: &Context) -> Result<f32, Error> {
    if let Ok(weight) = input.try_parse(|input| parse_f32(input, context, false)) {
        return if (1.0..=1000.0).contains(&weight) {
            Ok(weight)
        } else {
            Err(invalid())
        };
    }
    Ok(match_ignore_ascii_case! { input.expect_ident()?,
        "normal" => 400.0,
        "bold" => 700.0,
        "bolder" => -1.0,
        "lighter" => -2.0,
        _ => return Err(invalid()),
    })
}

pub fn relative_font_weight(weight: f32, parent: f32) -> f32 {
    match weight {
        -1.0 if parent < 350.0 => 400.0,
        -1.0 if parent < 550.0 => 700.0,
        -1.0 => parent.max(900.0),
        -2.0 if parent < 550.0 => parent.min(100.0),
        -2.0 if parent < 750.0 => 400.0,
        -2.0 => 700.0,
        weight => weight,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique(f32),
}

impl FontStyle {
    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<FontStyle, Error> {
        Ok(match_ignore_ascii_case! { input.expect_ident()?,
            "normal" => FontStyle::Normal,
            "italic" => FontStyle::Italic,
            "oblique" => FontStyle::Oblique(input.try_parse(parse_angle).unwrap_or(14.0)),
            _ => return Err(invalid()),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct FontVariantNumeric(pub u8);

const NUMERIC_KEYWORDS: [&str; 8] = [
    "lining-nums",
    "oldstyle-nums",
    "proportional-nums",
    "tabular-nums",
    "diagonal-fractions",
    "stacked-fractions",
    "ordinal",
    "slashed-zero",
];
const NUMERIC_FEATURES: [[u8; 4]; 8] = [
    *b"lnum", *b"onum", *b"pnum", *b"tnum", *b"frac", *b"afrc", *b"ordn", *b"zero",
];
const NUMERIC_PAIRS: [u8; 3] = [0b11, 0b1100, 0b11_0000];

impl FontVariantNumeric {
    pub const NORMAL: FontVariantNumeric = FontVariantNumeric(0);

    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<FontVariantNumeric, Error> {
        if is_ident(input, "normal") {
            return Ok(FontVariantNumeric::NORMAL);
        }

        let mut bits = 0u8;
        while let Ok(ident) = input.try_parse(|input| input.expect_ident().cloned()) {
            let index = NUMERIC_KEYWORDS
                .iter()
                .position(|keyword| ident.eq_ignore_ascii_case(keyword))
                .ok_or_else(invalid)?;
            let bit = 1 << index;
            let pair = NUMERIC_PAIRS.iter().find(|&&pair| pair & bit != 0);
            if bits & pair.copied().unwrap_or(bit) != 0 {
                return Err(invalid());
            }
            bits |= bit;
        }

        match bits {
            0 => Err(invalid()),
            bits => Ok(FontVariantNumeric(bits)),
        }
    }

    pub fn keywords(self) -> impl Iterator<Item = &'static str> {
        NUMERIC_KEYWORDS
            .into_iter()
            .enumerate()
            .filter(move |&(index, _)| self.0 & (1 << index) != 0)
            .map(|(_, keyword)| keyword)
    }

    pub fn features(self) -> impl Iterator<Item = [u8; 4]> {
        NUMERIC_FEATURES
            .into_iter()
            .enumerate()
            .filter(move |&(index, _)| self.0 & (1 << index) != 0)
            .map(|(_, feature)| feature)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LineHeight {
    Normal,
    Number(f32),
    Length(f32),
}

impl LineHeight {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<LineHeight, Error> {
        if is_ident(input, "normal") {
            return Ok(LineHeight::Normal);
        }
        if let Ok(number) = input.try_parse(|input| parse_f32(input, context, false)) {
            return Ok(LineHeight::Number(number));
        }
        let length = parse_padding(input, context)?;
        Ok(LineHeight::Length(length.resolve(context.font_size())))
    }
}

pub fn parse_spacing<'i>(input: &mut Parser<'i>, context: &Context) -> Result<f32, Error> {
    if is_ident(input, "normal") {
        return Ok(0.0);
    }
    Ok(parse_any_lp(input, context)?.resolve(context.font_size()))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TextDecorationLine {
    pub underline: bool,
    pub overline: bool,
    pub line_through: bool,
    pub blink: bool,
}

impl TextDecorationLine {
    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<TextDecorationLine, Error> {
        let mut line = TextDecorationLine::default();
        if is_ident(input, "none") {
            return Ok(line);
        }
        let mut any = false;
        while let Ok(word) = input.try_parse(|input| input.expect_ident_cloned()) {
            let flag = match_ignore_ascii_case! { &word,
                "underline" => &mut line.underline,
                "overline" => &mut line.overline,
                "line-through" => &mut line.line_through,
                "blink" => &mut line.blink,
                _ => return Err(invalid()),
            };
            if *flag {
                return Err(invalid());
            }
            *flag = true;
            any = true;
        }
        if !any {
            return Err(invalid());
        }
        Ok(line)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DecorationLength {
    Auto,
    FromFont,
    Length(LengthPercentage),
}

impl DecorationLength {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<DecorationLength, Error> {
        if is_ident(input, "auto") {
            return Ok(DecorationLength::Auto);
        }
        if is_ident(input, "from-font") {
            return Ok(DecorationLength::FromFont);
        }
        Ok(DecorationLength::Length(parse_any_lp(input, context)?))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
    Top,
    TextTop,
    Middle,
    Bottom,
    TextBottom,
    Length(LengthPercentage),
}

impl VerticalAlign {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<VerticalAlign, Error> {
        if let Ok(length) = input.try_parse(|input| parse_any_lp(input, context)) {
            return Ok(VerticalAlign::Length(length));
        }
        Ok(match_ignore_ascii_case! { input.expect_ident()?,
            "baseline" => VerticalAlign::Baseline,
            "sub" => VerticalAlign::Sub,
            "super" => VerticalAlign::Super,
            "top" => VerticalAlign::Top,
            "text-top" => VerticalAlign::TextTop,
            "middle" => VerticalAlign::Middle,
            "bottom" => VerticalAlign::Bottom,
            "text-bottom" => VerticalAlign::TextBottom,
            _ => return Err(invalid()),
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum ListStyleType {
    None,
    Name(String),
    String(String),
}

impl ListStyleType {
    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<ListStyleType, Error> {
        if let Ok(text) = input.try_parse(|input| input.expect_string_cloned()) {
            return Ok(ListStyleType::String(text.to_string()));
        }
        let name = input.expect_ident_cloned()?;
        if name.eq_ignore_ascii_case("none") {
            return Ok(ListStyleType::None);
        }
        if ["inherit", "initial", "unset", "default", "revert"]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            return Err(invalid());
        }
        Ok(ListStyleType::Name(name.to_ascii_lowercase()))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum ContentItem {
    String(String),
    Attribute(String),
    Counter(String, ListStyleType),
    Counters(String, String, ListStyleType),
    OpenQuote,
    CloseQuote,
    NoOpenQuote,
    NoCloseQuote,
    Url(String),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Content {
    Normal,
    None,
    Items(Arc<[ContentItem]>),
}

impl Content {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Content, Error> {
        if is_ident(input, "normal") {
            return Ok(Content::Normal);
        }
        if is_ident(input, "none") {
            return Ok(Content::None);
        }
        let mut items = Vec::new();
        loop {
            let Ok(token) = input.next().cloned() else {
                break;
            };
            items.push(match token {
                Token::QuotedString(text) => ContentItem::String(text.to_string()),
                Token::UnquotedUrl(url) => ContentItem::Url(url.to_string()),
                Token::Ident(name) => match_ignore_ascii_case! { &name,
                    "open-quote" => ContentItem::OpenQuote,
                    "close-quote" => ContentItem::CloseQuote,
                    "no-open-quote" => ContentItem::NoOpenQuote,
                    "no-close-quote" => ContentItem::NoCloseQuote,
                    _ => return Err(invalid()),
                },
                Token::Function(name) => input.parse_nested_block(|input| {
                    Ok(match_ignore_ascii_case! { &name,
                        "attr" => ContentItem::Attribute(input.expect_ident()?.to_string()),
                        "counter" => {
                            let name = input.expect_ident()?.to_string();
                            let style = match input.try_parse(|input| input.expect_comma()) {
                                Ok(()) => ListStyleType::parse(input, context)?,
                                Err(_) => ListStyleType::Name("decimal".into()),
                            };
                            ContentItem::Counter(name, style)
                        },
                        "counters" => {
                            let name = input.expect_ident()?.to_string();
                            input.expect_comma()?;
                            let separator = input.expect_string()?.to_string();
                            let style = match input.try_parse(|input| input.expect_comma()) {
                                Ok(()) => ListStyleType::parse(input, context)?,
                                Err(_) => ListStyleType::Name("decimal".into()),
                            };
                            ContentItem::Counters(name, separator, style)
                        },
                        "url" => ContentItem::Url(input.expect_string()?.to_string()),
                        _ => return Err(invalid()),
                    })
                })?,
                _ => return Err(invalid()),
            });
        }
        if items.is_empty() {
            return Err(invalid());
        }
        Ok(Content::Items(items.into()))
    }
}

pub fn parse_counters<'i>(
    input: &mut Parser<'i>,
    _: &Context,
) -> Result<Arc<[(String, i32)]>, Error> {
    if is_ident(input, "none") {
        return Ok(Arc::new([]));
    }
    let mut counters = Vec::new();
    while let Ok(name) = input.try_parse(|input| input.expect_ident_cloned()) {
        if ["none", "inherit", "initial", "unset", "default"]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            return Err(invalid());
        }
        let value = input.try_parse(|input| input.expect_integer()).ok();
        counters.push((name.to_string(), value.unwrap_or(i32::MIN)));
    }
    if counters.is_empty() {
        return Err(invalid());
    }
    Ok(counters.into())
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct TextEmphasisPosition {
    pub under: bool,
    pub left: bool,
}

impl TextEmphasisPosition {
    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<Self, Error> {
        let side = |input: &mut Parser<'i>| {
            if is_ident(input, "left") {
                Some(true)
            } else if is_ident(input, "right") {
                Some(false)
            } else {
                None
            }
        };
        let first = side(input);
        let under = if is_ident(input, "under") {
            true
        } else if is_ident(input, "over") {
            false
        } else {
            return Err(invalid());
        };
        let left = first.or_else(|| side(input)).unwrap_or_default();
        Ok(Self { under, left })
    }

    pub fn after(self, vertical: bool) -> bool {
        if vertical { self.left } else { self.under }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum TextEmphasisStyle {
    None,
    Shape {
        is_open: bool,
        shape: Option<EmphasisShape>,
    },
    Text(Arc<str>),
}

impl TextEmphasisStyle {
    pub fn parse<'i>(
        input: &mut Parser<'i>,
        context: &Context,
    ) -> Result<TextEmphasisStyle, Error> {
        if is_ident(input, "none") {
            return Ok(TextEmphasisStyle::None);
        }
        if let Ok(text) = input.try_parse(|input| input.expect_string_cloned()) {
            let mark = text.graphemes(true).next().unwrap_or_default();
            return Ok(TextEmphasisStyle::Text(mark.into()));
        }

        let (mut is_open, mut shape) = (None, None);
        loop {
            if is_open.is_none() && is_ident(input, "filled") {
                is_open = Some(false);
            } else if is_open.is_none() && is_ident(input, "open") {
                is_open = Some(true);
            } else if let Some(found) = shape
                .is_none()
                .then(|| {
                    input
                        .try_parse(|input| EmphasisShape::parse(input, context))
                        .ok()
                })
                .flatten()
            {
                shape = Some(found);
            } else {
                break;
            }
        }

        if is_open.is_none() && shape.is_none() {
            return Err(invalid());
        }
        Ok(TextEmphasisStyle::Shape {
            is_open: is_open.unwrap_or(false),
            shape,
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Quotes {
    Auto,
    None,
    Pairs(Arc<[(String, String)]>),
}

impl Quotes {
    pub fn parse<'i>(input: &mut Parser<'i>, _: &Context) -> Result<Quotes, Error> {
        if is_ident(input, "auto") {
            return Ok(Quotes::Auto);
        }
        if is_ident(input, "none") {
            return Ok(Quotes::None);
        }
        let mut pairs = Vec::new();
        while let Ok(open) = input.try_parse(|input| input.expect_string_cloned()) {
            let close = input.expect_string_cloned()?;
            pairs.push((open.to_string(), close.to_string()));
        }
        if pairs.is_empty() {
            return Err(invalid());
        }
        Ok(Quotes::Pairs(pairs.into()))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
    pub is_inset: bool,
}

impl Shadow {
    fn parse<'i>(
        input: &mut Parser<'i>,
        context: &Context,
        has_spread: bool,
    ) -> Result<Shadow, Error> {
        let mut color = None;
        let mut lengths = None;
        let mut is_inset = false;
        loop {
            if has_spread && !is_inset && is_ident(input, "inset") {
                is_inset = true;
                continue;
            }
            if color.is_none()
                && let Ok(value) = input.try_parse(|input| parse_color(input, context))
            {
                color = Some(value);
                continue;
            }
            if lengths.is_none()
                && let Ok(value) = input.try_parse(|input| {
                    let x = parse_length(input, context, true)?;
                    let y = parse_length(input, context, true)?;
                    let blur = input
                        .try_parse(|input| parse_length(input, context, false))
                        .unwrap_or(0.0);
                    let spread = if has_spread {
                        input
                            .try_parse(|input| parse_length(input, context, true))
                            .unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    Ok::<_, Error>((x, y, blur, spread))
                })
            {
                lengths = Some(value);
                continue;
            }
            break;
        }
        let (x, y, blur, spread) = lengths.ok_or_else(invalid)?;
        Ok(Shadow {
            x,
            y,
            blur,
            spread,
            color: color.unwrap_or(Color::CurrentColor),
            is_inset,
        })
    }
}

fn parse_shadows<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    has_spread: bool,
) -> Result<Arc<[Shadow]>, Error> {
    if is_ident(input, "none") {
        return Ok(Arc::new([]));
    }
    Ok(input
        .parse_comma_separated(|input| Shadow::parse(input, context, has_spread))?
        .into())
}

pub fn parse_box_shadow<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[Shadow]>, Error> {
    parse_shadows(input, context, true)
}

pub fn parse_text_shadow<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[Shadow]>, Error> {
    parse_shadows(input, context, false)
}

#[derive(Clone, PartialEq, Debug)]
pub enum Filter {
    Blur(f32),
    Brightness(f32),
    Contrast(f32),
    Grayscale(f32),
    HueRotate(f32),
    Invert(f32),
    Opacity(f32),
    Saturate(f32),
    Sepia(f32),
    DropShadow(Shadow),
    Url(String),
}

pub fn parse_filter<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Arc<[Filter]>, Error> {
    if is_ident(input, "none") {
        return Ok(Arc::new([]));
    }
    let mut filters = Vec::new();
    while !input.is_exhausted() {
        if let Ok(url) = input.try_parse(|input| input.expect_url()) {
            filters.push(Filter::Url(url.to_string()));
            continue;
        }
        let name = input.expect_function()?.clone();
        filters.push(input.parse_nested_block(|input| {
            let amount = |input: &mut Parser<'i>, maximum: f32| -> Result<f32, Error> {
                if input.is_exhausted() {
                    return Ok(1.0);
                }
                let value = parse_number_or_percentage(input)?;
                if value < 0.0 {
                    return Err(invalid());
                }
                Ok(value.min(maximum))
            };
            Ok(match_ignore_ascii_case! { &name,
                "blur" => Filter::Blur(if input.is_exhausted() { 0.0 } else { parse_length(input, context, false)? }),
                "brightness" => Filter::Brightness(amount(input, f32::INFINITY)?),
                "contrast" => Filter::Contrast(amount(input, f32::INFINITY)?),
                "grayscale" => Filter::Grayscale(amount(input, 1.0)?),
                "hue-rotate" => Filter::HueRotate(if input.is_exhausted() { 0.0 } else { parse_angle(input)? }),
                "invert" => Filter::Invert(amount(input, 1.0)?),
                "opacity" => Filter::Opacity(amount(input, 1.0)?),
                "saturate" => Filter::Saturate(amount(input, f32::INFINITY)?),
                "sepia" => Filter::Sepia(amount(input, 1.0)?),
                "drop-shadow" => Filter::DropShadow(Shadow::parse(input, context, false)?),
                _ => return Err(invalid()),
            })
        })?);
    }
    if filters.is_empty() {
        return Err(invalid());
    }
    Ok(filters.into())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Transform {
    Translate(LengthPercentage, LengthPercentage),
    Scale(f32, f32),
    Rotate(f32),
    Skew(f32, f32),
    Matrix([f32; 6]),
}

pub fn parse_transform<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[Transform]>, Error> {
    if is_ident(input, "none") {
        return Ok(Arc::new([]));
    }
    let mut transforms = Vec::new();
    while !input.is_exhausted() {
        let name = input.expect_function()?.clone();
        transforms.push(input.parse_nested_block(|input| {
            let angle = |input: &mut Parser<'i>| parse_angle(input);
            let number = |input: &mut Parser<'i>| parse_number_or_percentage(input);
            let second = |input: &mut Parser<'i>| input.try_parse(|input| input.expect_comma()).is_ok();
            Ok(match_ignore_ascii_case! { &name,
                "translate" => {
                    let x = parse_any_lp(input, context)?;
                    let y = if second(input) { parse_any_lp(input, context)? } else { LengthPercentage::ZERO };
                    Transform::Translate(x, y)
                },
                "translatex" => Transform::Translate(parse_any_lp(input, context)?, LengthPercentage::ZERO),
                "translatey" => Transform::Translate(LengthPercentage::ZERO, parse_any_lp(input, context)?),
                "scale" => {
                    let x = number(input)?;
                    let y = if second(input) { number(input)? } else { x };
                    Transform::Scale(x, y)
                },
                "scalex" => Transform::Scale(number(input)?, 1.0),
                "scaley" => Transform::Scale(1.0, number(input)?),
                "rotate" | "rotatez" => Transform::Rotate(angle(input)?),
                "skew" => {
                    let x = angle(input)?;
                    let y = if second(input) { angle(input)? } else { 0.0 };
                    Transform::Skew(x, y)
                },
                "skewx" => Transform::Skew(angle(input)?, 0.0),
                "skewy" => Transform::Skew(0.0, angle(input)?),
                "matrix" => {
                    let mut values = [0.0; 6];
                    for (index, value) in values.iter_mut().enumerate() {
                        if index > 0 {
                            input.expect_comma()?;
                        }
                        *value = parse_f32(input, context, true)?;
                    }
                    Transform::Matrix(values)
                },
                _ => return Err(invalid()),
            })
        })?);
    }
    Ok(transforms.into())
}

pub type Point = (LengthPercentage, LengthPercentage);

fn position_keyword(name: &str) -> Option<(bool, f32)> {
    Some(match_ignore_ascii_case! { name,
        "left" => (true, 0.0),
        "right" => (true, 100.0),
        "top" => (false, 0.0),
        "bottom" => (false, 100.0),
        "center" => return Some((true, 50.0)),
        _ => return None,
    })
}

fn offset_from(percentage: f32, offset: LengthPercentage) -> LengthPercentage {
    if percentage == 100.0 {
        LengthPercentage {
            length: -offset.length,
            percentage: Some(100.0 - offset.percentage.unwrap_or(0.0)),
        }
    } else {
        LengthPercentage {
            length: offset.length,
            percentage: offset.percentage.or(Some(0.0)),
        }
    }
}

pub fn parse_position<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Point, Error> {
    parse_position_of(input, context, 4)
}

fn parse_position_of<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    most: usize,
) -> Result<Point, Error> {
    enum Part {
        Keyword(Option<bool>, f32),
        Length(LengthPercentage),
    }

    let mut parts = Vec::new();
    while parts.len() < most {
        if let Ok(length) = input.try_parse(|input| parse_any_lp(input, context)) {
            parts.push(Part::Length(length));
        } else if let Ok(keyword) = input.try_parse(|input| {
            let name = input.expect_ident_cloned()?;
            let keyword = position_keyword(&name).ok_or_else(invalid)?;
            Ok::<_, Error>(if name.eq_ignore_ascii_case("center") {
                Part::Keyword(None, 50.0)
            } else {
                Part::Keyword(Some(keyword.0), keyword.1)
            })
        }) {
            parts.push(keyword);
        } else {
            break;
        }
    }

    let percent = LengthPercentage::percent;
    Ok(match &parts[..] {
        [Part::Length(x)] => (*x, percent(50.0)),
        [Part::Keyword(Some(false), y)] => (percent(50.0), percent(*y)),
        [Part::Keyword(_, x)] => (percent(*x), percent(50.0)),
        [Part::Length(x), Part::Length(y)] => (*x, *y),
        [Part::Length(x), Part::Keyword(horizontal, y)] if *horizontal != Some(true) => {
            (*x, percent(*y))
        }
        [Part::Keyword(horizontal, x), Part::Length(y)] if *horizontal != Some(false) => {
            (percent(*x), *y)
        }
        [Part::Keyword(first, a), Part::Keyword(second, b)] => match (first, second) {
            (Some(false), _) | (None, Some(true)) => (percent(*b), percent(*a)),
            (_, Some(true)) => return Err(invalid()),
            _ => (percent(*a), percent(*b)),
        },
        [
            Part::Keyword(first, a),
            Part::Length(offset_a),
            Part::Keyword(second, b),
            Part::Length(offset_b),
        ] if first.is_some() && second.is_some() && first != second => {
            let first_point = offset_from(*a, *offset_a);
            let second_point = offset_from(*b, *offset_b);
            if *first == Some(true) {
                (first_point, second_point)
            } else {
                (second_point, first_point)
            }
        }
        [
            Part::Keyword(first, a),
            Part::Length(offset),
            Part::Keyword(second, b),
        ] if first.is_some() && first != second => {
            let point = offset_from(*a, *offset);
            if *first == Some(true) {
                (point, percent(*b))
            } else {
                (percent(*b), point)
            }
        }
        [
            Part::Keyword(first, a),
            Part::Keyword(second, b),
            Part::Length(offset),
        ] if second.is_some() && first != second => {
            let point = offset_from(*b, *offset);
            if *second == Some(true) {
                (point, percent(*a))
            } else {
                (percent(*a), point)
            }
        }
        _ => return Err(invalid()),
    })
}

pub fn parse_transform_origin<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<(LengthPercentage, LengthPercentage, f32), Error> {
    let point = parse_position_of(input, context, 2)?;
    let depth = input
        .try_parse(|input| parse_length(input, context, true))
        .unwrap_or(0.0);
    Ok((point.0, point.1, depth))
}

#[derive(Clone, PartialEq, Debug)]
pub enum GradientShape {
    Linear(GradientDirection),
    Radial {
        is_circle: bool,
        size: RadialSize,
        center: Point,
    },
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum GradientDirection {
    Angle(f32),
    Corner(i8, i8),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RadialSize {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
    Explicit(LengthPercentage, LengthPercentage),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Gradient {
    pub shape: GradientShape,
    pub stops: Vec<(Color, Option<LengthPercentage>)>,
    pub is_repeating: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Image {
    None,
    Url(String),
    Gradient(Box<Gradient>),
}

impl Image {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Image, Error> {
        if is_ident(input, "none") {
            return Ok(Image::None);
        }
        if let Ok(url) = input.try_parse(|input| input.expect_url()) {
            return Ok(Image::Url(url.to_string()));
        }
        let name = input.expect_function()?.clone().to_ascii_lowercase();
        let is_repeating = name.starts_with("repeating-");
        input.parse_nested_block(|input| {
            let shape = match name.trim_start_matches("repeating-") {
                "linear-gradient" => {
                    let direction = input
                        .try_parse(|input| {
                            let direction = match input.try_parse(parse_angle) {
                                Ok(angle) => GradientDirection::Angle(angle),
                                Err(_) => {
                                    input.expect_ident_matching("to")?;
                                    let mut x = 0;
                                    let mut y = 0;
                                    while let Ok(word) =
                                        input.try_parse(|input| input.expect_ident_cloned())
                                    {
                                        match_ignore_ascii_case! { &word,
                                            "left" if x == 0 => x = -1,
                                            "right" if x == 0 => x = 1,
                                            "top" if y == 0 => y = -1,
                                            "bottom" if y == 0 => y = 1,
                                            _ => return Err(invalid()),
                                        }
                                    }
                                    match (x, y) {
                                        (0, 0) => return Err(invalid()),
                                        (0, -1) => GradientDirection::Angle(0.0),
                                        (1, 0) => GradientDirection::Angle(90.0),
                                        (0, 1) => GradientDirection::Angle(180.0),
                                        (-1, 0) => GradientDirection::Angle(270.0),
                                        (x, y) => GradientDirection::Corner(x, y),
                                    }
                                }
                            };
                            input.expect_comma()?;
                            Ok::<_, Error>(direction)
                        })
                        .unwrap_or(GradientDirection::Angle(180.0));
                    GradientShape::Linear(direction)
                }
                "radial-gradient" => input
                    .try_parse(|input| {
                        let mut is_circle = None;
                        let mut size = None;
                        let mut center = None;
                        loop {
                            if is_circle.is_none() && is_ident(input, "circle") {
                                is_circle = Some(true);
                            } else if is_circle.is_none() && is_ident(input, "ellipse") {
                                is_circle = Some(false);
                            } else if size.is_none()
                                && let Ok(value) = input.try_parse(|input| {
                                    Ok::<_, Error>(
                                        match_ignore_ascii_case! { input.expect_ident()?,
                                            "closest-side" => RadialSize::ClosestSide,
                                            "farthest-side" => RadialSize::FarthestSide,
                                            "closest-corner" => RadialSize::ClosestCorner,
                                            "farthest-corner" => RadialSize::FarthestCorner,
                                            _ => return Err(invalid()),
                                        },
                                    )
                                })
                            {
                                size = Some(value);
                            } else if size.is_none()
                                && let Ok(first) =
                                    input.try_parse(|input| parse_padding(input, context))
                            {
                                let second =
                                    input.try_parse(|input| parse_padding(input, context)).ok();
                                size = Some(RadialSize::Explicit(first, second.unwrap_or(first)));
                                if second.is_none() {
                                    is_circle = is_circle.or(Some(true));
                                }
                            } else if center.is_none() && is_ident(input, "at") {
                                center = Some(parse_position(input, context)?);
                            } else {
                                break;
                            }
                        }
                        if is_circle.is_none() && size.is_none() && center.is_none() {
                            return Err(invalid());
                        }
                        input.expect_comma()?;
                        Ok::<_, Error>(GradientShape::Radial {
                            is_circle: is_circle.unwrap_or(false),
                            size: size.unwrap_or(RadialSize::FarthestCorner),
                            center: center.unwrap_or((
                                LengthPercentage::percent(50.0),
                                LengthPercentage::percent(50.0),
                            )),
                        })
                    })
                    .unwrap_or(GradientShape::Radial {
                        is_circle: false,
                        size: RadialSize::FarthestCorner,
                        center: (
                            LengthPercentage::percent(50.0),
                            LengthPercentage::percent(50.0),
                        ),
                    }),
                _ => return Err(invalid()),
            };

            let mut stops = Vec::new();
            for stop in input.parse_comma_separated(|input| {
                let mut color = input.try_parse(|input| parse_color(input, context)).ok();
                let first = input.try_parse(|input| parse_any_lp(input, context)).ok();
                let second = input.try_parse(|input| parse_any_lp(input, context)).ok();
                if color.is_none() && first.is_some() {
                    color = input.try_parse(|input| parse_color(input, context)).ok();
                }
                if color.is_none() && (first.is_none() || second.is_some()) {
                    return Err(invalid());
                }
                Ok((color, first, second))
            })? {
                match stop {
                    (Some(color), first, second) => {
                        stops.push((color.clone(), first));
                        if let Some(second) = second {
                            stops.push((color, Some(second)));
                        }
                    }
                    (None, Some(_), _) => {}
                    _ => return Err(invalid()),
                }
            }
            if stops.len() < 2 {
                return Err(invalid());
            }

            Ok(Image::Gradient(Box::new(Gradient {
                shape,
                stops,
                is_repeating,
            })))
        })
    }
}

pub fn parse_images<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Arc<[Image]>, Error> {
    Ok(input
        .parse_comma_separated(|input| Image::parse(input, context))?
        .into())
}

pub fn parse_list_image<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Image, Error> {
    Image::parse(input, context)
}

pub fn parse_positions<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    horizontal: bool,
) -> Result<Arc<[LengthPercentage]>, Error> {
    Ok(input
        .parse_comma_separated(|input| {
            if let Ok(length) = input.try_parse(|input| parse_any_lp(input, context)) {
                return Ok(length);
            }
            let name = input.expect_ident_cloned()?;
            let (is_horizontal, percentage) = position_keyword(&name).ok_or_else(invalid)?;
            if is_horizontal != horizontal && !name.eq_ignore_ascii_case("center") {
                return Err(invalid());
            }
            let offset = input.try_parse(|input| parse_any_lp(input, context)).ok();
            Ok(match offset {
                Some(offset) if !name.eq_ignore_ascii_case("center") => {
                    offset_from(percentage, offset)
                }
                Some(_) => return Err(invalid()),
                None => LengthPercentage::percent(percentage),
            })
        })?
        .into())
}

pub fn parse_positions_x<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[LengthPercentage]>, Error> {
    parse_positions(input, context, true)
}

pub fn parse_positions_y<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[LengthPercentage]>, Error> {
    parse_positions(input, context, false)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BackgroundSize {
    Cover,
    Contain,
    Explicit(Option<LengthPercentage>, Option<LengthPercentage>),
}

impl BackgroundSize {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<BackgroundSize, Error> {
        if is_ident(input, "cover") {
            return Ok(BackgroundSize::Cover);
        }
        if is_ident(input, "contain") {
            return Ok(BackgroundSize::Contain);
        }
        let one = |input: &mut Parser<'i>| -> Result<Option<LengthPercentage>, Error> {
            if is_ident(input, "auto") {
                return Ok(None);
            }
            Ok(Some(parse_padding(input, context)?))
        };
        let width = one(input)?;
        let height = input.try_parse(one).unwrap_or(None);
        Ok(BackgroundSize::Explicit(width, height))
    }
}

pub fn parse_background_sizes<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[BackgroundSize]>, Error> {
    Ok(input
        .parse_comma_separated(|input| BackgroundSize::parse(input, context))?
        .into())
}

pub fn parse_repeat<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<(Repeat, Repeat), Error> {
    if is_ident(input, "repeat-x") {
        return Ok((Repeat::Repeat, Repeat::NoRepeat));
    }
    if is_ident(input, "repeat-y") {
        return Ok((Repeat::NoRepeat, Repeat::Repeat));
    }
    let horizontal = Repeat::parse(input, context)?;
    let vertical = input
        .try_parse(|input| Repeat::parse(input, context))
        .unwrap_or(horizontal);
    Ok((horizontal, vertical))
}

pub fn parse_repeats<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[(Repeat, Repeat)]>, Error> {
    Ok(input
        .parse_comma_separated(|input| parse_repeat(input, context))?
        .into())
}

pub fn parse_boxes<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Arc<[BackgroundBox]>, Error> {
    Ok(input
        .parse_comma_separated(|input| BackgroundBox::parse(input, context))?
        .into())
}

#[derive(Clone, PartialEq, Debug)]
pub enum ShapeRadius {
    ClosestSide,
    FarthestSide,
    Length(LengthPercentage),
}

#[derive(Clone, PartialEq, Debug)]
pub enum ClipPath {
    None,
    Url(String),
    Inset([LengthPercentage; 4]),
    Circle(ShapeRadius, Point),
    Ellipse(ShapeRadius, ShapeRadius, Point),
    Polygon(Arc<[Point]>),
}

impl ClipPath {
    pub fn parse<'i>(input: &mut Parser<'i>, context: &Context) -> Result<ClipPath, Error> {
        if is_ident(input, "none") {
            return Ok(ClipPath::None);
        }
        if let Ok(url) = input.try_parse(|input| input.expect_url()) {
            return Ok(ClipPath::Url(url.to_string()));
        }
        let center = |input: &mut Parser<'i>| -> Result<Point, Error> {
            if is_ident(input, "at") {
                return parse_position(input, context);
            }
            Ok((
                LengthPercentage::percent(50.0),
                LengthPercentage::percent(50.0),
            ))
        };
        let radius = |input: &mut Parser<'i>| -> Result<ShapeRadius, Error> {
            if is_ident(input, "closest-side") {
                return Ok(ShapeRadius::ClosestSide);
            }
            if is_ident(input, "farthest-side") {
                return Ok(ShapeRadius::FarthestSide);
            }
            Ok(ShapeRadius::Length(parse_padding(input, context)?))
        };
        let name = input.expect_function()?.clone();
        let path = input.parse_nested_block(|input| {
            Ok(match_ignore_ascii_case! { &name,
                "inset" => {
                    let mut sides = vec![parse_any_lp(input, context)?];
                    while sides.len() < 4 {
                        match input.try_parse(|input| parse_any_lp(input, context)) {
                            Ok(side) => sides.push(side),
                            Err(_) => break,
                        }
                    }
                    if is_ident(input, "round") {
                        while input.next().is_ok() {}
                    }
                    let side = |index: usize| sides[match (sides.len(), index) {
                        (1, _) => 0,
                        (2, 2) => 0,
                        (2 | 3, 3) => 1,
                        (_, index) => index,
                    }];
                    ClipPath::Inset([side(0), side(1), side(2), side(3)])
                },
                "circle" => {
                    let radius = input.try_parse(radius).unwrap_or(ShapeRadius::ClosestSide);
                    ClipPath::Circle(radius, center(input)?)
                },
                "ellipse" => {
                    let radii = input
                        .try_parse(|input| Ok::<_, Error>((radius(input)?, radius(input)?)))
                        .unwrap_or((ShapeRadius::ClosestSide, ShapeRadius::ClosestSide));
                    ClipPath::Ellipse(radii.0, radii.1, center(input)?)
                },
                "polygon" => {
                    input.try_parse(|input| {
                        input.expect_ident_matching("nonzero").or_else(|_| input.expect_ident_matching("evenodd"))?;
                        input.expect_comma()
                    }).ok();
                    let points = input.parse_comma_separated(|input| {
                        Ok((parse_any_lp(input, context)?, parse_any_lp(input, context)?))
                    })?;
                    ClipPath::Polygon(points.into())
                },
                _ => return Err(invalid()),
            })
        })?;
        while input
            .try_parse(|input| BackgroundBox::parse(input, context))
            .is_ok()
        {}
        Ok(path)
    }
}

pub fn parse_cursor<'i>(input: &mut Parser<'i>, _: &Context) -> Result<&'static str, Error> {
    while input
        .try_parse(|input| {
            input.expect_url()?;
            input
                .try_parse(|input| {
                    input.expect_number()?;
                    input.expect_number()
                })
                .ok();
            input.expect_comma()
        })
        .is_ok()
    {}
    let name = input.expect_ident()?;
    CURSORS
        .iter()
        .find(|cursor| cursor.eq_ignore_ascii_case(name))
        .copied()
        .ok_or_else(invalid)
}

const CURSORS: [&str; 36] = [
    "auto",
    "default",
    "none",
    "context-menu",
    "help",
    "pointer",
    "progress",
    "wait",
    "cell",
    "crosshair",
    "text",
    "vertical-text",
    "alias",
    "copy",
    "move",
    "no-drop",
    "not-allowed",
    "grab",
    "grabbing",
    "e-resize",
    "n-resize",
    "ne-resize",
    "nw-resize",
    "s-resize",
    "se-resize",
    "sw-resize",
    "w-resize",
    "ew-resize",
    "ns-resize",
    "nesw-resize",
    "nwse-resize",
    "col-resize",
    "row-resize",
    "all-scroll",
    "zoom-in",
    "zoom-out",
];

pub fn parse_text_underline_offset<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Option<LengthPercentage>, Error> {
    if is_ident(input, "auto") {
        return Ok(None);
    }
    Ok(Some(parse_any_lp(input, context)?))
}
