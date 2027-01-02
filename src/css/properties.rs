use std::borrow::Cow;
use std::sync::Arc;

use cssparser::{Parser, Token};

use super::types::*;
use super::values::{Color, Context, Error, LengthPercentage, Rgba, invalid};

macro_rules! properties {
    ($($group:ident $Group:ident $inherited:literal {
        $($name:literal $variant:ident $field:ident: $type:ty = $parse:path, $initial:expr;)*
    })*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Property {
            $($($variant,)*)*
        }

        impl Property {
            pub const ALL: &'static [Property] = &[$($(Property::$variant,)*)*];

            pub fn name(self) -> &'static str {
                match self {
                    $($(Property::$variant => $name,)*)*
                }
            }

            pub fn is_inherited(self) -> bool {
                match self {
                    $($(Property::$variant => $inherited,)*)*
                }
            }

            pub fn from_name(name: &str) -> Option<Property> {
                cssparser::match_ignore_ascii_case! { name,
                    $($($name => Some(Property::$variant),)*)*
                    _ => None,
                }
            }

            pub fn parse<'i>(self, input: &mut Parser<'i>, context: &Context) -> Result<Value, Error> {
                match self {
                    $($(Property::$variant => $parse(input, context).map(Value::$variant),)*)*
                }
            }
        }

        #[derive(Clone, PartialEq, Debug)]
        pub enum Value {
            $($($variant($type),)*)*
        }

        impl Value {
            pub fn property(&self) -> Property {
                match self {
                    $($(Value::$variant(_) => Property::$variant,)*)*
                }
            }
        }

        $(
            #[derive(Clone, PartialEq, Debug)]
            pub struct $Group {
                $(pub $field: $type,)*
            }
        )*

        #[derive(Clone, PartialEq, Debug)]
        pub struct ComputedStyle {
            $(pub $group: Group<$Group>,)*
        }

        impl ComputedStyle {
            fn initial_values() -> ComputedStyle {
                ComputedStyle {
                    $($group: Group::new($Group {
                        $($field: $initial,)*
                    }),)*
                }
            }

            pub fn inherited(parent: &ComputedStyle, initial: &ComputedStyle) -> ComputedStyle {
                ComputedStyle {
                    $($group: if $inherited { parent.$group.clone() } else { initial.$group.clone() },)*
                }
            }

            pub fn set(&mut self, value: Value) {
                match value {
                    $($(Value::$variant(value) => if self.$group.$field != value {
                        self.$group.$field = value;
                    },)*)*
                }
            }

            pub fn get(&self, property: Property) -> Value {
                match property {
                    $($(Property::$variant => Value::$variant(self.$group.$field.clone()),)*)*
                }
            }

            pub fn copy(&mut self, from: &ComputedStyle, property: Property) {
                match property {
                    $($(Property::$variant => self.$group.$field = from.$group.$field.clone(),)*)*
                }
            }
        }
    };
}

#[derive(Debug)]
pub struct Group<T>(Arc<T>);

impl<T> Group<T> {
    fn new(group: T) -> Group<T> {
        Group(Arc::new(group))
    }
}

impl<T> Clone for Group<T> {
    fn clone(&self) -> Group<T> {
        Group(self.0.clone())
    }
}

impl<T: PartialEq> PartialEq for Group<T> {
    fn eq(&self, other: &Group<T>) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<T> std::ops::Deref for Group<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> std::ops::DerefMut for Group<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

const ZERO: LengthPercentage = LengthPercentage::ZERO;
const ZERO_RADIUS: (LengthPercentage, LengthPercentage) = (ZERO, ZERO);

properties! {
    font Font true {
        "font-family" FontFamily font_family: Arc<[Family]> = parse_font_family, Arc::new([Family::Generic("serif")]);
        "font-size" FontSize font_size: f32 = parse_font_size, 16.0;
        "font-weight" FontWeight font_weight: f32 = parse_font_weight, 400.0;
        "font-style" FontStyle font_style: FontStyle = FontStyle::parse, FontStyle::Normal;
        "font-variant-numeric" FontVariantNumeric font_variant_numeric: FontVariantNumeric = FontVariantNumeric::parse, FontVariantNumeric::NORMAL;
        "line-height" LineHeight line_height: LineHeight = LineHeight::parse, LineHeight::Normal;
        "letter-spacing" LetterSpacing letter_spacing: f32 = parse_spacing, 0.0;
        "word-spacing" WordSpacing word_spacing: f32 = parse_spacing, 0.0;
        "locale" Locale locale: Option<Arc<str>> = parse_locale, None;
        "line-box-contain" LineBoxContain line_box_contain_glyphs: bool = parse_line_box_contain, false;
    }
    inherited_text InheritedText true {
        "color" Color color: Color = parse_color, Color::Rgba(Rgba::BLACK);
        "text-align" TextAlign text_align: TextAlign = parse_text_align, TextAlign::Start;
        "text-align-last" TextAlignLast text_align_last: TextAlignLast = TextAlignLast::parse, TextAlignLast::Auto;
        "orphans" Orphans orphans: i32 = parse_line_count, 2;
        "widows" Widows widows: i32 = parse_line_count, 2;
        "text-indent" TextIndent text_indent: LengthPercentage = parse_any_lp, ZERO;
        "text-transform" TextTransform text_transform: TextTransform = TextTransform::parse, TextTransform::None;
        "white-space-collapse" WhiteSpaceCollapse white_space_collapse: WhiteSpaceCollapse = WhiteSpaceCollapse::parse, WhiteSpaceCollapse::Collapse;
        "text-wrap-mode" TextWrapMode text_wrap_mode: TextWrapMode = TextWrapMode::parse, TextWrapMode::Wrap;
        "word-break" WordBreak word_break: WordBreak = WordBreak::parse, WordBreak::Normal;
        "overflow-wrap" OverflowWrap overflow_wrap: OverflowWrap = OverflowWrap::parse, OverflowWrap::Normal;
        "hyphens" Hyphens hyphens: Hyphens = Hyphens::parse, Hyphens::Manual;
        "line-break" LineBreak line_break: LineBreak = LineBreak::parse, LineBreak::Auto;
        "text-shadow" TextShadow text_shadow: Arc<[Shadow]> = parse_text_shadow, Arc::new([]);
        "text-underline-offset" TextUnderlineOffset text_underline_offset: Option<LengthPercentage> = parse_text_underline_offset, None;
        "text-combine-upright" TextCombineUpright text_combine_upright: TextCombineUpright = parse_text_combine, TextCombineUpright::None;
        "text-emphasis-style" TextEmphasisStyle text_emphasis_style: TextEmphasisStyle = TextEmphasisStyle::parse, TextEmphasisStyle::None;
        "text-emphasis-position" TextEmphasisPosition text_emphasis_position: TextEmphasisPosition = TextEmphasisPosition::parse, TextEmphasisPosition::default();
        "text-emphasis-color" TextEmphasisColor text_emphasis_color: Color = parse_color, Color::CurrentColor;
        "ruby-position" RubyPosition ruby_position: RubyPosition = RubyPosition::parse, RubyPosition::Alternate;
    }
    inherited_box InheritedBox true {
        "visibility" Visibility visibility: Visibility = Visibility::parse, Visibility::Visible;
        "direction" Direction direction: Direction = Direction::parse, Direction::Ltr;
        "writing-mode" WritingMode writing_mode: WritingMode = WritingMode::parse, WritingMode::HorizontalTb;
        "text-orientation" TextOrientation text_orientation: TextOrientation = TextOrientation::parse, TextOrientation::Mixed;
        "image-rendering" ImageRendering image_rendering: ImageRendering = ImageRendering::parse, ImageRendering::Auto;
        "cursor" Cursor cursor: &'static str = parse_cursor, "auto";
        "pointer-events" PointerEvents pointer_events: PointerEvents = PointerEvents::parse, PointerEvents::Auto;
        "border-collapse" BorderCollapse border_collapse: BorderCollapse = BorderCollapse::parse, BorderCollapse::Separate;
        "border-spacing" BorderSpacing border_spacing: (f32, f32) = parse_border_spacing, (0.0, 0.0);
        "list-style-type" ListStyleType list_style_type: ListStyleType = ListStyleType::parse, ListStyleType::Name("disc".into());
        "list-style-position" ListStylePosition list_style_position: ListStylePosition = ListStylePosition::parse, ListStylePosition::Outside;
        "list-style-image" ListStyleImage list_style_image: Image = parse_list_image, Image::None;
        "quotes" Quotes quotes: Quotes = Quotes::parse, Quotes::Auto;
    }
    layout Layout false {
        "display" Display display: Display = Display::parse, Display::Inline;
        "float" Float float: Float = Float::parse, Float::None;
        "clear" Clear clear: Clear = Clear::parse, Clear::None;
        "overflow-x" OverflowX overflow_x: Overflow = Overflow::parse, Overflow::Visible;
        "overflow-y" OverflowY overflow_y: Overflow = Overflow::parse, Overflow::Visible;
        "vertical-align" VerticalAlign vertical_align: VerticalAlign = VerticalAlign::parse, VerticalAlign::Baseline;
        "break-inside" BreakInside break_inside: BreakInside = BreakInside::parse, BreakInside::Auto;
        "break-before" BreakBefore break_before: BreakAfter = BreakAfter::parse, BreakAfter::Auto;
        "break-after" BreakAfter break_after: BreakAfter = BreakAfter::parse, BreakAfter::Auto;
        "container-type" ContainerType container_type: ContainerType = ContainerType::parse, ContainerType::Normal;
        "container-name" ContainerName container_name: Arc<[String]> = parse_container_name, Arc::new([]);
        "table-layout" TableLayout table_layout: TableLayout = TableLayout::parse, TableLayout::Auto;
        "object-fit" ObjectFit object_fit: ObjectFit = ObjectFit::parse, ObjectFit::Fill;
        "user-select" UserSelect user_select: UserSelect = UserSelect::parse, UserSelect::Auto;
    }
    geometry Geometry false {
        "position" Position position: Position = Position::parse, Position::Static;
        "top" Top top: Auto = Auto::parse, Auto::Auto;
        "right" Right right: Auto = Auto::parse, Auto::Auto;
        "bottom" Bottom bottom: Auto = Auto::parse, Auto::Auto;
        "left" Left left: Auto = Auto::parse, Auto::Auto;
        "width" Width width: Size = Size::parse, Size::Auto;
        "height" Height height: Size = Size::parse, Size::Auto;
        "min-width" MinWidth min_width: Size = Size::parse, Size::Auto;
        "min-height" MinHeight min_height: Size = Size::parse, Size::Auto;
        "max-width" MaxWidth max_width: Size = Size::parse_maximum, Size::None;
        "max-height" MaxHeight max_height: Size = Size::parse_maximum, Size::None;
        "aspect-ratio" AspectRatio aspect_ratio: AspectRatio = AspectRatio::parse, AspectRatio { is_auto: true, ratio: None };
        "box-sizing" BoxSizing box_sizing: BoxSizing = BoxSizing::parse, BoxSizing::ContentBox;
        "z-index" ZIndex z_index: Option<i32> = parse_z_index, None;
        "flex-direction" FlexDirection flex_direction: FlexDirection = FlexDirection::parse, FlexDirection::Row;
        "flex-wrap" FlexWrap flex_wrap: FlexWrap = FlexWrap::parse, FlexWrap::NoWrap;
        "flex-grow" FlexGrow flex_grow: f32 = parse_non_negative_number, 0.0;
        "flex-shrink" FlexShrink flex_shrink: f32 = parse_non_negative_number, 1.0;
        "flex-basis" FlexBasis flex_basis: Size = Size::parse_flex_basis, Size::Auto;
        "order" Order order: i32 = parse_integer, 0;
        "align-items" AlignItems align_items: Alignment = parse_align_items, Alignment::Normal;
        "align-self" AlignSelf align_self: Alignment = parse_align_self, Alignment::Auto;
        "align-content" AlignContent align_content: Alignment = parse_align_content, Alignment::Normal;
        "justify-items" JustifyItems justify_items: Alignment = parse_justify_items, Alignment::Normal;
        "justify-self" JustifySelf justify_self: Alignment = parse_justify_self, Alignment::Auto;
        "justify-content" JustifyContent justify_content: Alignment = parse_justify_content, Alignment::Normal;
        "row-gap" RowGap row_gap: Option<LengthPercentage> = parse_gap, None;
        "column-gap" ColumnGap column_gap: Option<LengthPercentage> = parse_gap, None;
        "grid-template-rows" GridTemplateRows grid_template_rows: GridTemplate = GridTemplate::parse, GridTemplate::None;
        "grid-template-columns" GridTemplateColumns grid_template_columns: GridTemplate = GridTemplate::parse, GridTemplate::None;
        "grid-template-areas" GridTemplateAreas grid_template_areas: Option<Arc<[String]>> = parse_grid_areas, None;
        "grid-auto-flow" GridAutoFlow grid_auto_flow: GridAutoFlow = GridAutoFlow::parse, GridAutoFlow { is_column: false, is_dense: false };
        "grid-auto-rows" GridAutoRows grid_auto_rows: Arc<[TrackSize]> = parse_grid_auto_tracks, Arc::new([]);
        "grid-auto-columns" GridAutoColumns grid_auto_columns: Arc<[TrackSize]> = parse_grid_auto_tracks, Arc::new([]);
        "grid-row-start" GridRowStart grid_row_start: GridLine = GridLine::parse, GridLine::Auto;
        "grid-row-end" GridRowEnd grid_row_end: GridLine = GridLine::parse, GridLine::Auto;
        "grid-column-start" GridColumnStart grid_column_start: GridLine = GridLine::parse, GridLine::Auto;
        "grid-column-end" GridColumnEnd grid_column_end: GridLine = GridLine::parse, GridLine::Auto;
    }
    margin Margin false {
        "margin-top" MarginTop margin_top: Auto = Auto::parse, Auto::Length(ZERO);
        "margin-right" MarginRight margin_right: Auto = Auto::parse, Auto::Length(ZERO);
        "margin-bottom" MarginBottom margin_bottom: Auto = Auto::parse, Auto::Length(ZERO);
        "margin-left" MarginLeft margin_left: Auto = Auto::parse, Auto::Length(ZERO);
    }
    padding Padding false {
        "padding-top" PaddingTop padding_top: LengthPercentage = parse_padding, ZERO;
        "padding-right" PaddingRight padding_right: LengthPercentage = parse_padding, ZERO;
        "padding-bottom" PaddingBottom padding_bottom: LengthPercentage = parse_padding, ZERO;
        "padding-left" PaddingLeft padding_left: LengthPercentage = parse_padding, ZERO;
    }
    border Border false {
        "border-top-width" BorderTopWidth border_top_width: f32 = parse_border_width, 3.0;
        "border-right-width" BorderRightWidth border_right_width: f32 = parse_border_width, 3.0;
        "border-bottom-width" BorderBottomWidth border_bottom_width: f32 = parse_border_width, 3.0;
        "border-left-width" BorderLeftWidth border_left_width: f32 = parse_border_width, 3.0;
        "border-top-style" BorderTopStyle border_top_style: BorderStyle = BorderStyle::parse, BorderStyle::None;
        "border-right-style" BorderRightStyle border_right_style: BorderStyle = BorderStyle::parse, BorderStyle::None;
        "border-bottom-style" BorderBottomStyle border_bottom_style: BorderStyle = BorderStyle::parse, BorderStyle::None;
        "border-left-style" BorderLeftStyle border_left_style: BorderStyle = BorderStyle::parse, BorderStyle::None;
        "border-top-color" BorderTopColor border_top_color: Color = parse_color, Color::CurrentColor;
        "border-right-color" BorderRightColor border_right_color: Color = parse_color, Color::CurrentColor;
        "border-bottom-color" BorderBottomColor border_bottom_color: Color = parse_color, Color::CurrentColor;
        "border-left-color" BorderLeftColor border_left_color: Color = parse_color, Color::CurrentColor;
        "border-top-left-radius" BorderTopLeftRadius border_top_left_radius: (LengthPercentage, LengthPercentage) = parse_radius, ZERO_RADIUS;
        "border-top-right-radius" BorderTopRightRadius border_top_right_radius: (LengthPercentage, LengthPercentage) = parse_radius, ZERO_RADIUS;
        "border-bottom-right-radius" BorderBottomRightRadius border_bottom_right_radius: (LengthPercentage, LengthPercentage) = parse_radius, ZERO_RADIUS;
        "border-bottom-left-radius" BorderBottomLeftRadius border_bottom_left_radius: (LengthPercentage, LengthPercentage) = parse_radius, ZERO_RADIUS;
    }
    outline Outline false {
        "outline-width" OutlineWidth outline_width: f32 = parse_border_width, 3.0;
        "outline-style" OutlineStyle outline_style: OutlineStyle = OutlineStyle::parse, OutlineStyle::None;
        "outline-color" OutlineColor outline_color: Color = parse_color, Color::CurrentColor;
        "outline-offset" OutlineOffset outline_offset: f32 = parse_outline_offset, 0.0;
    }
    background Background false {
        "background-color" BackgroundColor background_color: Color = parse_color, Color::Rgba(Rgba::TRANSPARENT);
        "background-image" BackgroundImage background_image: Arc<[Image]> = parse_images, Arc::new([Image::None]);
        "background-position-x" BackgroundPositionX background_position_x: Arc<[LengthPercentage]> = parse_positions_x, Arc::new([LengthPercentage::percent(0.0)]);
        "background-position-y" BackgroundPositionY background_position_y: Arc<[LengthPercentage]> = parse_positions_y, Arc::new([LengthPercentage::percent(0.0)]);
        "background-size" BackgroundSize background_size: Arc<[BackgroundSize]> = parse_background_sizes, Arc::new([BackgroundSize::Explicit(None, None)]);
        "background-repeat" BackgroundRepeat background_repeat: Arc<[(Repeat, Repeat)]> = parse_repeats, Arc::new([(Repeat::Repeat, Repeat::Repeat)]);
        "background-clip" BackgroundClip background_clip: Arc<[BackgroundBox]> = parse_boxes, Arc::new([BackgroundBox::BorderBox]);
        "background-origin" BackgroundOrigin background_origin: Arc<[BackgroundBox]> = parse_boxes, Arc::new([BackgroundBox::PaddingBox]);
    }
    effects Effects false {
        "opacity" Opacity opacity: f32 = parse_opacity, 1.0;
        "filter" Filter filter: Arc<[Filter]> = parse_filter, Arc::new([]);
        "box-shadow" BoxShadow box_shadow: Arc<[Shadow]> = parse_box_shadow, Arc::new([]);
        "clip-path" ClipPath clip_path: ClipPath = ClipPath::parse, ClipPath::None;
        "mask-image" MaskImage mask_image: Arc<[Image]> = parse_images, Arc::new([Image::None]);
        "transform" Transform transform: Arc<[Transform]> = parse_transform, Arc::new([]);
        "transform-origin" TransformOrigin transform_origin: (LengthPercentage, LengthPercentage, f32) = parse_transform_origin, (LengthPercentage::percent(50.0), LengthPercentage::percent(50.0), 0.0);
    }
    text Text false {
        "text-decoration-line" TextDecorationLine text_decoration_line: TextDecorationLine = TextDecorationLine::parse, TextDecorationLine { underline: false, overline: false, line_through: false, blink: false };
        "text-decoration-style" TextDecorationStyle text_decoration_style: TextDecorationStyle = TextDecorationStyle::parse, TextDecorationStyle::Solid;
        "text-decoration-color" TextDecorationColor text_decoration_color: Color = parse_color, Color::CurrentColor;
        "text-decoration-thickness" TextDecorationThickness text_decoration_thickness: DecorationLength = DecorationLength::parse, DecorationLength::Auto;
    }
    counters Counters false {
        "content" Content content: Content = Content::parse, Content::Normal;
        "counter-reset" CounterReset counter_reset: Arc<[(String, i32)]> = parse_counters, Arc::new([]);
        "counter-increment" CounterIncrement counter_increment: Arc<[(String, i32)]> = parse_counters, Arc::new([]);
        "counter-set" CounterSet counter_set: Arc<[(String, i32)]> = parse_counters, Arc::new([]);
    }
}

fn parse_text<T>(
    text: &str,
    parse: impl for<'a> FnOnce(&mut Parser<'a>) -> Result<T, Error>,
) -> Option<T> {
    Parser::new(text).parse_entirely(parse).ok()
}

fn reparse(text: &str, property: Property, context: &Context) -> Result<Value, Error> {
    parse_text(text, |input| property.parse(input, context)).ok_or_else(invalid)
}

fn parse_sides<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    properties: &[Property],
) -> Result<Vec<Value>, Error> {
    let mut slices = Vec::new();
    while slices.len() < 4 {
        let start = input.position();
        if input
            .try_parse(|input| properties[0].parse(input, context))
            .is_err()
        {
            break;
        }
        slices.push(input.slice_from(start));
    }
    if slices.is_empty() {
        return Err(invalid());
    }
    let pick = |index: usize| match (slices.len(), index) {
        (1, _) => 0,
        (2, 2) => 0,
        (2 | 3, 3) => 1,
        (_, index) => index,
    };
    (0..4)
        .map(|index| reparse(slices[pick(index)], properties[index], context))
        .collect()
}

fn parse_pair<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    properties: [Property; 2],
) -> Result<Vec<Value>, Error> {
    let start = input.position();
    let first = properties[0].parse(input, context)?;
    let text = input.slice_from(start);
    let second = match input.try_parse(|input| properties[1].parse(input, context)) {
        Ok(second) => second,
        Err(_) => reparse(text, properties[1], context)?,
    };
    Ok(vec![first, second])
}

fn parse_any_order<'i>(
    input: &mut Parser<'i>,
    context: &Context,
    properties: &[Property],
) -> Result<Vec<Option<Value>>, Error> {
    let mut values: Vec<Option<Value>> = vec![None; properties.len()];
    loop {
        let found = properties.iter().enumerate().find_map(|(index, property)| {
            if values[index].is_some() {
                return None;
            }
            input
                .try_parse(|input| property.parse(input, context))
                .ok()
                .map(|value| (index, value))
        });
        match found {
            Some((index, value)) => values[index] = Some(value),
            None => break,
        }
    }
    if values.iter().all(Option::is_none) {
        return Err(invalid());
    }
    Ok(values)
}

fn with_initial(properties: &[Property], values: Vec<Option<Value>>) -> Vec<Value> {
    let initial = ComputedStyle::initial();
    properties
        .iter()
        .zip(values)
        .map(|(&property, value)| value.unwrap_or_else(|| initial.get(property)))
        .collect()
}

pub fn shorthand_longhands(name: &str) -> Option<Vec<Property>> {
    use Property::*;
    let border_side = |side: usize| {
        let widths = [
            BorderTopWidth,
            BorderRightWidth,
            BorderBottomWidth,
            BorderLeftWidth,
        ];
        let styles = [
            BorderTopStyle,
            BorderRightStyle,
            BorderBottomStyle,
            BorderLeftStyle,
        ];
        let colors = [
            BorderTopColor,
            BorderRightColor,
            BorderBottomColor,
            BorderLeftColor,
        ];
        vec![widths[side], styles[side], colors[side]]
    };
    Some(match &*lowercase(name) {
        "margin" => vec![MarginTop, MarginRight, MarginBottom, MarginLeft],
        "padding" => vec![PaddingTop, PaddingRight, PaddingBottom, PaddingLeft],
        "inset" => vec![Top, Right, Bottom, Left],
        "border-width" => vec![
            BorderTopWidth,
            BorderRightWidth,
            BorderBottomWidth,
            BorderLeftWidth,
        ],
        "border-style" => vec![
            BorderTopStyle,
            BorderRightStyle,
            BorderBottomStyle,
            BorderLeftStyle,
        ],
        "border-color" => vec![
            BorderTopColor,
            BorderRightColor,
            BorderBottomColor,
            BorderLeftColor,
        ],
        "border-radius" => vec![
            BorderTopLeftRadius,
            BorderTopRightRadius,
            BorderBottomRightRadius,
            BorderBottomLeftRadius,
        ],
        "border-top" => border_side(0),
        "border-right" => border_side(1),
        "border-bottom" => border_side(2),
        "border-left" => border_side(3),
        "border" => (0..4).flat_map(border_side).collect(),
        "outline" => vec![OutlineWidth, OutlineStyle, OutlineColor],
        "background" => vec![
            BackgroundColor,
            BackgroundImage,
            BackgroundPositionX,
            BackgroundPositionY,
            BackgroundSize,
            BackgroundRepeat,
            BackgroundClip,
            BackgroundOrigin,
        ],
        "background-position" => vec![BackgroundPositionX, BackgroundPositionY],
        "font" => vec![
            FontStyle,
            FontWeight,
            FontSize,
            LineHeight,
            FontFamily,
            FontVariantNumeric,
        ],
        "flex" => vec![FlexGrow, FlexShrink, FlexBasis],
        "flex-flow" => vec![FlexDirection, FlexWrap],
        "gap" | "grid-gap" => vec![RowGap, ColumnGap],
        "grid-row" => vec![GridRowStart, GridRowEnd],
        "grid-column" => vec![GridColumnStart, GridColumnEnd],
        "grid-area" => vec![GridRowStart, GridColumnStart, GridRowEnd, GridColumnEnd],
        "list-style" => vec![ListStylePosition, ListStyleImage, ListStyleType],
        "overflow" => vec![OverflowX, OverflowY],
        "place-items" => vec![AlignItems, JustifyItems],
        "place-self" => vec![AlignSelf, JustifySelf],
        "place-content" => vec![AlignContent, JustifyContent],
        "text-decoration" => vec![
            TextDecorationLine,
            TextDecorationStyle,
            TextDecorationColor,
            TextDecorationThickness,
        ],
        "text-emphasis" => vec![TextEmphasisStyle, TextEmphasisColor],
        "container" => vec![ContainerName, ContainerType],
        "white-space" => vec![WhiteSpaceCollapse, TextWrapMode],
        "text-wrap" => vec![TextWrapMode],
        _ => return None,
    })
}

fn physical_side(side: &str) -> Option<&'static str> {
    Some(match side {
        "block-start" => "top",
        "block-end" => "bottom",
        "inline-start" => "left",
        "inline-end" => "right",
        _ => return None,
    })
}

fn physical_name(name: &str) -> Option<String> {
    let rest = name.strip_prefix("border-")?;
    let corner = match rest {
        "start-start-radius" => Some("top-left"),
        "start-end-radius" => Some("top-right"),
        "end-start-radius" => Some("bottom-left"),
        "end-end-radius" => Some("bottom-right"),
        _ => None,
    };
    if let Some(corner) = corner {
        return Some(format!("border-{corner}-radius"));
    }
    let (side, part) = match rest.rsplit_once('-') {
        Some((side, part)) if ["width", "style", "color"].contains(&part) => (side, Some(part)),
        _ => (rest, None),
    };
    let side = physical_side(side)?;
    Some(match part {
        Some(part) => format!("border-{side}-{part}"),
        None => format!("border-{side}"),
    })
}

pub fn alias(name: &str) -> Option<Property> {
    use Property::*;
    let name = lowercase(name);
    if let Some(physical) = physical_name(&name) {
        return Property::from_name(&physical);
    }
    Some(match &*name {
        "-webkit-filter" => Filter,
        "word-wrap" => OverflowWrap,
        "-webkit-user-select" => UserSelect,
        "-webkit-text-emphasis-style" => TextEmphasisStyle,
        "page-break-inside" | "column-break-inside" => BreakInside,
        "page-break-before" | "column-break-before" => BreakBefore,
        "page-break-after" | "column-break-after" => BreakAfter,
        "-webkit-line-box-contain" => LineBoxContain,
        "text-combine" | "text-combine-horizontal" => TextCombineUpright,
        "-webkit-locale" => Locale,
        "-webkit-text-emphasis-color" => TextEmphasisColor,
        "grid-row-gap" => RowGap,
        "grid-column-gap" => ColumnGap,
        "margin-inline-start" | "margin-start" => MarginLeft,
        "margin-end" => MarginRight,
        "padding-start" => PaddingLeft,
        "padding-end" => PaddingRight,
        "margin-inline-end" => MarginRight,
        "margin-block-start" => MarginTop,
        "margin-block-end" => MarginBottom,
        "padding-inline-start" => PaddingLeft,
        "padding-inline-end" => PaddingRight,
        "padding-block-start" => PaddingTop,
        "padding-block-end" => PaddingBottom,
        "inset-inline-start" => Left,
        "inset-inline-end" => Right,
        "inset-block-start" => Top,
        "inset-block-end" => Bottom,
        "inline-size" => Width,
        "block-size" => Height,
        "min-inline-size" => MinWidth,
        "min-block-size" => MinHeight,
        "max-inline-size" => MaxWidth,
        "max-block-size" => MaxHeight,
        _ => return None,
    })
}

fn logical_pair(name: &str) -> Option<[Property; 2]> {
    use Property::*;
    Some(match &*lowercase(name) {
        "margin-inline" => [MarginLeft, MarginRight],
        "margin-block" => [MarginTop, MarginBottom],
        "padding-inline" => [PaddingLeft, PaddingRight],
        "padding-block" => [PaddingTop, PaddingBottom],
        "inset-inline" => [Left, Right],
        "inset-block" => [Top, Bottom],
        _ => return None,
    })
}

pub fn parse_shorthand<'i>(
    name: &str,
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Vec<Value>, Error> {
    let name = shorthand_name(name);
    if let Some(pair) = logical_pair(&name) {
        return parse_pair(input, context, pair);
    }
    let longhands = shorthand_longhands(&name).ok_or_else(invalid)?;
    Ok(match name.as_str() {
        "margin" | "padding" | "inset" | "border-width" | "border-style" | "border-color" => {
            parse_sides(input, context, &longhands)?
        }
        "border-radius" => parse_border_radius(input, context)?,
        "border-top" | "border-right" | "border-bottom" | "border-left" | "outline" => {
            let values = parse_any_order(input, context, &longhands)?;
            with_initial(&longhands, values)
        }
        "border" => {
            let start = input.position();
            parse_any_order(input, context, &longhands[..3])?;
            let text = input.slice_from(start);
            let mut values = Vec::new();
            for side in longhands.chunks(3) {
                let side_values = parse_text(text, |input| parse_any_order(input, context, side))
                    .ok_or_else(invalid)?;
                values.extend(with_initial(side, side_values));
            }
            values
        }
        "background" => parse_background(input, context)?,
        "background-position" => {
            let points = input.parse_comma_separated(|input| parse_position(input, context))?;
            vec![
                Value::BackgroundPositionX(points.iter().map(|point| point.0).collect()),
                Value::BackgroundPositionY(points.iter().map(|point| point.1).collect()),
            ]
        }
        "font" => parse_font(input, context)?,
        "flex" => parse_flex(input, context)?,
        "flex-flow" => with_initial(&longhands, parse_any_order(input, context, &longhands)?),
        "gap" | "grid-gap" => parse_pair(input, context, [Property::RowGap, Property::ColumnGap])?,
        "grid-row" | "grid-column" => {
            let start = longhands[0].parse(input, context)?;
            let end = match input.try_parse(|input| input.expect_delim('/')) {
                Ok(()) => longhands[1].parse(input, context)?,
                Err(_) => line_value(
                    longhands[1],
                    match &start {
                        Value::GridRowStart(GridLine::Name(name))
                        | Value::GridColumnStart(GridLine::Name(name)) => {
                            GridLine::Name(name.clone())
                        }
                        _ => GridLine::Auto,
                    },
                ),
            };
            vec![start, end]
        }
        "grid-area" => {
            let mut lines = vec![GridLine::parse(input, context)?];
            while lines.len() < 4 && input.try_parse(|input| input.expect_delim('/')).is_ok() {
                lines.push(GridLine::parse(input, context)?);
            }
            let named_or_auto = |line: &GridLine| match line {
                GridLine::Name(name) => GridLine::Name(name.clone()),
                _ => GridLine::Auto,
            };
            let row_start = lines[0].clone();
            let column_start = lines
                .get(1)
                .cloned()
                .unwrap_or_else(|| named_or_auto(&row_start));
            let row_end = lines
                .get(2)
                .cloned()
                .unwrap_or_else(|| named_or_auto(&row_start));
            let column_end = lines
                .get(3)
                .cloned()
                .unwrap_or_else(|| named_or_auto(&column_start));
            vec![
                Value::GridRowStart(row_start),
                Value::GridColumnStart(column_start),
                Value::GridRowEnd(row_end),
                Value::GridColumnEnd(column_end),
            ]
        }
        "list-style" => {
            let none = input
                .try_parse(|input| input.expect_ident_matching("none"))
                .is_ok();
            let mut values = parse_any_order(input, context, &longhands)
                .unwrap_or_else(|_| vec![None, None, None]);
            if none {
                if values[1].is_none() {
                    values[1] = Some(Value::ListStyleImage(Image::None));
                }
                if values[2].is_none() {
                    values[2] = Some(Value::ListStyleType(ListStyleType::None));
                } else if values[1] != Some(Value::ListStyleImage(Image::None)) {
                    return Err(invalid());
                }
            } else if values.iter().all(Option::is_none) {
                return Err(invalid());
            }
            with_initial(&longhands, values)
        }
        "overflow" | "place-items" | "place-self" | "place-content" => {
            parse_pair(input, context, [longhands[0], longhands[1]])?
        }
        "container" => {
            let name = parse_container_name(input, context)?;
            let kind = if input.try_parse(|input| input.expect_delim('/')).is_ok() {
                ContainerType::parse(input, context)?
            } else {
                ContainerType::Normal
            };
            vec![Value::ContainerName(name), Value::ContainerType(kind)]
        }
        "text-decoration" | "text-emphasis" => {
            let values = parse_any_order(input, context, &longhands)?;
            with_initial(&longhands, values)
        }
        "white-space" => {
            let keyword = input.try_parse(|input| {
                Ok::<_, Error>(cssparser::match_ignore_ascii_case! { input.expect_ident()?,
                    "normal" => (WhiteSpaceCollapse::Collapse, TextWrapMode::Wrap),
                    "pre" => (WhiteSpaceCollapse::Preserve, TextWrapMode::NoWrap),
                    "pre-wrap" => (WhiteSpaceCollapse::Preserve, TextWrapMode::Wrap),
                    "pre-line" => (WhiteSpaceCollapse::PreserveBreaks, TextWrapMode::Wrap),
                    _ => return Err(invalid()),
                })
            });
            match keyword {
                Ok((collapse, wrap)) => vec![
                    Value::WhiteSpaceCollapse(collapse),
                    Value::TextWrapMode(wrap),
                ],
                Err(_) => with_initial(&longhands, parse_any_order(input, context, &longhands)?),
            }
        }
        "text-wrap" => vec![Property::TextWrapMode.parse(input, context)?],
        _ => return Err(invalid()),
    })
}

fn parse_corners<'i>(
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<[LengthPercentage; 4], Error> {
    let mut corners = vec![parse_padding(input, context)?];
    while corners.len() < 4 {
        match input.try_parse(|input| parse_padding(input, context)) {
            Ok(corner) => corners.push(corner),
            Err(_) => break,
        }
    }
    let pick = |index: usize| match (corners.len(), index) {
        (1, _) => 0,
        (2, 2) => 0,
        (2 | 3, 3) => 1,
        (_, index) => index,
    };
    Ok([
        corners[pick(0)],
        corners[pick(1)],
        corners[pick(2)],
        corners[pick(3)],
    ])
}

fn parse_border_radius<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Vec<Value>, Error> {
    let horizontal = parse_corners(input, context)?;
    let vertical = match input.try_parse(|input| input.expect_delim('/')) {
        Ok(()) => parse_corners(input, context)?,
        Err(_) => horizontal,
    };
    Ok(vec![
        Value::BorderTopLeftRadius((horizontal[0], vertical[0])),
        Value::BorderTopRightRadius((horizontal[1], vertical[1])),
        Value::BorderBottomRightRadius((horizontal[2], vertical[2])),
        Value::BorderBottomLeftRadius((horizontal[3], vertical[3])),
    ])
}

fn line_value(property: Property, line: GridLine) -> Value {
    match property {
        Property::GridRowEnd => Value::GridRowEnd(line),
        Property::GridColumnEnd => Value::GridColumnEnd(line),
        Property::GridRowStart => Value::GridRowStart(line),
        _ => Value::GridColumnStart(line),
    }
}

fn parse_background<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Vec<Value>, Error> {
    let mut color = Color::Rgba(Rgba::TRANSPARENT);
    let mut images = Vec::new();
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let mut sizes = Vec::new();
    let mut repeats = Vec::new();
    let mut clips = Vec::new();
    let mut origins = Vec::new();

    let layers = input.parse_comma_separated(|input| {
        let mut layer_color = None;
        let mut image = None;
        let mut position = None;
        let mut size = None;
        let mut repeat = None;
        let mut boxes = Vec::new();
        loop {
            if layer_color.is_none()
                && let Ok(value) = input.try_parse(|input| parse_color(input, context))
            {
                layer_color = Some(value);
            } else if image.is_none()
                && let Ok(value) = input.try_parse(|input| Image::parse(input, context))
            {
                image = Some(value);
            } else if position.is_none()
                && let Ok(value) = input.try_parse(|input| parse_position(input, context))
            {
                position = Some(value);
                if input.try_parse(|input| input.expect_delim('/')).is_ok() {
                    size = Some(BackgroundSize::parse(input, context)?);
                }
            } else if repeat.is_none()
                && let Ok(value) = input.try_parse(|input| parse_repeat(input, context))
            {
                repeat = Some(value);
            } else if boxes.len() < 2
                && let Ok(value) = input.try_parse(|input| BackgroundBox::parse(input, context))
            {
                boxes.push(value);
            } else {
                break;
            }
        }
        if layer_color.is_none()
            && image.is_none()
            && position.is_none()
            && repeat.is_none()
            && boxes.is_empty()
        {
            return Err(invalid());
        }
        Ok((layer_color, image, position, size, repeat, boxes))
    })?;

    let count = layers.len();
    for (index, (layer_color, image, position, size, repeat, boxes)) in
        layers.into_iter().enumerate()
    {
        if let Some(layer_color) = layer_color {
            if index + 1 != count {
                return Err(invalid());
            }
            color = layer_color;
        }
        let position = position.unwrap_or((
            LengthPercentage::percent(0.0),
            LengthPercentage::percent(0.0),
        ));
        images.push(image.unwrap_or(Image::None));
        xs.push(position.0);
        ys.push(position.1);
        sizes.push(size.unwrap_or(BackgroundSize::Explicit(None, None)));
        repeats.push(repeat.unwrap_or((Repeat::Repeat, Repeat::Repeat)));
        origins.push(boxes.first().copied().unwrap_or(BackgroundBox::PaddingBox));
        clips.push(
            boxes
                .get(1)
                .or(boxes.first())
                .copied()
                .unwrap_or(BackgroundBox::BorderBox),
        );
    }

    Ok(vec![
        Value::BackgroundColor(color),
        Value::BackgroundImage(images.into()),
        Value::BackgroundPositionX(xs.into()),
        Value::BackgroundPositionY(ys.into()),
        Value::BackgroundSize(sizes.into()),
        Value::BackgroundRepeat(repeats.into()),
        Value::BackgroundClip(clips.into()),
        Value::BackgroundOrigin(origins.into()),
    ])
}

const FONT_VARIANTS: [&str; 9] = [
    "small-caps",
    "condensed",
    "expanded",
    "semi-condensed",
    "semi-expanded",
    "ultra-condensed",
    "extra-condensed",
    "extra-expanded",
    "ultra-expanded",
];

fn parse_font<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Vec<Value>, Error> {
    let mut style = None;
    let mut weight = None;
    for _ in 0..4 {
        if input
            .try_parse(|input| input.expect_ident_matching("normal"))
            .is_ok()
        {
            continue;
        }
        if style.is_none()
            && let Ok(value) = input.try_parse(|input| FontStyle::parse(input, context))
        {
            style = Some(value);
        } else if weight.is_none()
            && let Ok(value) = input.try_parse(|input| parse_font_weight(input, context))
        {
            weight = Some(value);
        } else if input
            .try_parse(|input| {
                let ident = input.expect_ident()?;
                FONT_VARIANTS
                    .iter()
                    .any(|variant| ident.eq_ignore_ascii_case(variant))
                    .then_some(())
                    .ok_or_else(invalid)
            })
            .is_err()
        {
            break;
        }
    }
    let size = parse_font_size(input, context)?;
    let line_height = match input.try_parse(|input| input.expect_delim('/')) {
        Ok(()) => LineHeight::parse(input, context)?,
        Err(_) => LineHeight::Normal,
    };
    let family = parse_font_family(input, context)?;
    Ok(vec![
        Value::FontStyle(style.unwrap_or(FontStyle::Normal)),
        Value::FontWeight(weight.unwrap_or(400.0)),
        Value::FontSize(size),
        Value::LineHeight(line_height),
        Value::FontFamily(family),
        Value::FontVariantNumeric(FontVariantNumeric::NORMAL),
    ])
}

fn parse_flex<'i>(input: &mut Parser<'i>, context: &Context) -> Result<Vec<Value>, Error> {
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(vec![
            Value::FlexGrow(0.0),
            Value::FlexShrink(0.0),
            Value::FlexBasis(Size::Auto),
        ]);
    }
    let mut grow = None;
    let mut shrink = None;
    let mut basis = None;
    loop {
        if grow.is_none()
            && let Ok(value) = input.try_parse(|input| parse_non_negative_number(input, context))
        {
            grow = Some(value);
            shrink = input
                .try_parse(|input| parse_non_negative_number(input, context))
                .ok();
        } else if basis.is_none()
            && let Ok(value) = input.try_parse(|input| Size::parse_flex_basis(input, context))
        {
            basis = Some(value);
        } else {
            break;
        }
    }
    if grow.is_none() && basis.is_none() {
        return Err(invalid());
    }
    Ok(vec![
        Value::FlexGrow(grow.unwrap_or(1.0)),
        Value::FlexShrink(shrink.unwrap_or(1.0)),
        Value::FlexBasis(basis.unwrap_or(if grow.is_some() {
            Size::Length(LengthPercentage::percent(0.0))
        } else {
            Size::Auto
        })),
    ])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keyword {
    Initial,
    Inherit,
    Unset,
    Revert,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Declaration {
    Value(Value),
    Keyword(Property, Keyword),
    Relative(Property, Arc<str>, Arc<str>),
    Variable(Property, Arc<str>, Arc<str>),
    Custom(Arc<str>, Arc<str>),
    Logical(Box<Declaration>),
}

impl Declaration {
    pub fn property(&self) -> Option<Property> {
        match self {
            Declaration::Value(value) => Some(value.property()),
            Declaration::Keyword(property, _)
            | Declaration::Relative(property, ..)
            | Declaration::Variable(property, ..) => Some(*property),
            Declaration::Custom(..) => None,
            Declaration::Logical(declaration) => declaration.property(),
        }
    }
}

const SIDES: [[Property; 4]; 6] = {
    use Property::*;
    [
        [MarginTop, MarginRight, MarginBottom, MarginLeft],
        [PaddingTop, PaddingRight, PaddingBottom, PaddingLeft],
        [
            BorderTopWidth,
            BorderRightWidth,
            BorderBottomWidth,
            BorderLeftWidth,
        ],
        [
            BorderTopStyle,
            BorderRightStyle,
            BorderBottomStyle,
            BorderLeftStyle,
        ],
        [
            BorderTopColor,
            BorderRightColor,
            BorderBottomColor,
            BorderLeftColor,
        ],
        [Top, Right, Bottom, Left],
    ]
};

const AXES: [[Property; 2]; 3] = {
    use Property::*;
    [
        [Width, Height],
        [MinWidth, MinHeight],
        [MaxWidth, MaxHeight],
    ]
};

pub fn flow_relative(property: Property, writing_mode: WritingMode) -> Property {
    let side = |side: usize| match writing_mode {
        WritingMode::HorizontalTb => side,
        WritingMode::VerticalRl | WritingMode::SidewaysRl => (side + 1) % 4,
        WritingMode::VerticalLr | WritingMode::SidewaysLr => 3 - side,
    };
    for sides in SIDES {
        if let Some(index) = sides.iter().position(|&own| own == property) {
            return sides[side(index)];
        }
    }
    for axes in AXES {
        if let Some(index) = axes.iter().position(|&own| own == property) {
            return match writing_mode {
                WritingMode::HorizontalTb => property,
                _ => axes[1 - index],
            };
        }
    }
    property
}

impl Value {
    pub fn moved(self, target: Property) -> Value {
        macro_rules! group {
            ($value:expr, $($variant:ident),+) => {
                match target {
                    $(Property::$variant => Value::$variant($value),)+
                    _ => unreachable!(),
                }
            };
        }
        match self {
            Value::MarginTop(value)
            | Value::MarginRight(value)
            | Value::MarginBottom(value)
            | Value::MarginLeft(value) => {
                group!(value, MarginTop, MarginRight, MarginBottom, MarginLeft)
            }
            Value::PaddingTop(value)
            | Value::PaddingRight(value)
            | Value::PaddingBottom(value)
            | Value::PaddingLeft(value) => {
                group!(value, PaddingTop, PaddingRight, PaddingBottom, PaddingLeft)
            }
            Value::BorderTopWidth(value)
            | Value::BorderRightWidth(value)
            | Value::BorderBottomWidth(value)
            | Value::BorderLeftWidth(value) => group!(
                value,
                BorderTopWidth,
                BorderRightWidth,
                BorderBottomWidth,
                BorderLeftWidth
            ),
            Value::BorderTopStyle(value)
            | Value::BorderRightStyle(value)
            | Value::BorderBottomStyle(value)
            | Value::BorderLeftStyle(value) => group!(
                value,
                BorderTopStyle,
                BorderRightStyle,
                BorderBottomStyle,
                BorderLeftStyle
            ),
            Value::BorderTopColor(value)
            | Value::BorderRightColor(value)
            | Value::BorderBottomColor(value)
            | Value::BorderLeftColor(value) => group!(
                value,
                BorderTopColor,
                BorderRightColor,
                BorderBottomColor,
                BorderLeftColor
            ),
            Value::Top(value) | Value::Right(value) | Value::Bottom(value) | Value::Left(value) => {
                group!(value, Top, Right, Bottom, Left)
            }
            Value::Width(value) | Value::Height(value) => group!(value, Width, Height),
            Value::MinWidth(value) | Value::MinHeight(value) => group!(value, MinWidth, MinHeight),
            Value::MaxWidth(value) | Value::MaxHeight(value) => group!(value, MaxWidth, MaxHeight),
            value => value,
        }
    }
}

pub fn has_variable(text: &str) -> bool {
    let mentions_function = text
        .as_bytes()
        .windows(4)
        .any(|window| window.eq_ignore_ascii_case(b"var(") || window.eq_ignore_ascii_case(b"env("));
    mentions_function && contains_variable(&mut Parser::new(text))
}

fn contains_variable(input: &mut Parser) -> bool {
    let mut found = false;
    while let Ok(token) = input.next_including_whitespace_and_comments() {
        let has_block = match token {
            Token::Function(name)
                if name.eq_ignore_ascii_case("var") || name.eq_ignore_ascii_case("env") =>
            {
                found = true;
                false
            }
            Token::Function(_)
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock
            | Token::CurlyBracketBlock => true,
            _ => false,
        };
        if has_block {
            found |= input
                .parse_nested_block(|input| Ok::<_, Error>(contains_variable(input)))
                .unwrap_or(false);
        }
    }
    found
}

fn has_invalid_reference(input: &mut Parser) -> bool {
    while let Ok(token) = input.next_including_whitespace_and_comments() {
        let invalid = match token.clone() {
            Token::Function(name)
                if name.eq_ignore_ascii_case("var") || name.eq_ignore_ascii_case("env") =>
            {
                let is_var = name.eq_ignore_ascii_case("var");
                input
                    .parse_nested_block(|input| Ok::<_, Error>(!is_valid_reference(input, is_var)))
                    .unwrap_or(true)
            }
            Token::Function(_)
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock
            | Token::CurlyBracketBlock => input
                .parse_nested_block(|input| Ok::<_, Error>(has_invalid_reference(input)))
                .unwrap_or(false),
            _ => false,
        };
        if invalid {
            return true;
        }
    }
    false
}

fn is_valid_reference(input: &mut Parser, is_var: bool) -> bool {
    let is_name = match input.next() {
        Ok(Token::Ident(name)) => !is_var || (name.starts_with("--") && name.len() > 2),
        _ => false,
    };

    is_name
        && (input.is_exhausted() || (input.expect_comma().is_ok() && !has_invalid_reference(input)))
}

fn shorthand_name(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    if name == "-webkit-border-radius" {
        return "border-radius".into();
    }
    if name == "-webkit-text-emphasis" {
        return "text-emphasis".into();
    }
    physical_name(&name).unwrap_or(name)
}

pub fn longhands(name: &str) -> Option<Vec<Property>> {
    Property::from_name(name)
        .or_else(|| alias(name))
        .map(|property| vec![property])
        .or_else(|| logical_pair(name).map(Vec::from))
        .or_else(|| shorthand_longhands(&shorthand_name(name)))
}

pub fn parse_values<'i>(
    name: &str,
    input: &mut Parser<'i>,
    context: &Context,
) -> Result<Vec<Value>, Error> {
    let values = match Property::from_name(name).or_else(|| alias(name)) {
        Some(property) => vec![property.parse(input, context)?],
        None => parse_shorthand(name, input, context)?,
    };
    input.expect_exhausted()?;
    Ok(values)
}

fn known_name(name: &str) -> &str {
    let unprefixed = ["-webkit-", "-epub-"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix));
    match unprefixed {
        Some(unprefixed) if longhands(name).is_none() && longhands(unprefixed).is_some() => {
            unprefixed
        }
        _ => name,
    }
}

fn lowercase(name: &str) -> Cow<'_, str> {
    match name.bytes().any(|byte| byte.is_ascii_uppercase()) {
        true => Cow::Owned(name.to_ascii_lowercase()),
        false => Cow::Borrowed(name),
    }
}

pub fn is_property(name: &str) -> bool {
    name.starts_with("--")
        || Property::from_name(name).is_some()
        || longhands(known_name(&lowercase(name))).is_some()
}

pub fn parse_declaration(name: &str, text: &str) -> Option<Vec<Declaration>> {
    if name.starts_with("--") {
        return (!has_invalid_reference(&mut Parser::new(text)))
            .then(|| vec![Declaration::Custom(name.into(), text.trim().into())]);
    }
    let lowercase_name = lowercase(name);
    let name = known_name(&lowercase_name);
    let declarations = parse_physical(name, text)?;
    Some(if is_logical(name) {
        declarations
            .into_iter()
            .map(|declaration| Declaration::Logical(Box::new(declaration)))
            .collect()
    } else {
        declarations
    })
}

fn is_logical(name: &str) -> bool {
    name.contains("-inline")
        || name.contains("-block")
        || name.starts_with("inline-size")
        || name.starts_with("block-size")
        || matches!(
            name,
            "margin-start" | "margin-end" | "padding-start" | "padding-end"
        )
}

fn parse_physical(name: &str, text: &str) -> Option<Vec<Declaration>> {
    let mut parser = Parser::new(text);
    if let Ok(keyword) = parser.try_parse(|input| {
        let ident = input.expect_ident()?;
        let keyword = cssparser::match_ignore_ascii_case! { ident,
            "initial" => Keyword::Initial,
            "inherit" => Keyword::Inherit,
            "unset" => Keyword::Unset,
            "revert" | "revert-layer" => Keyword::Revert,
            _ => return Err(invalid()),
        };
        input.expect_exhausted()?;
        Ok(keyword)
    }) {
        return Some(
            longhands(name)?
                .into_iter()
                .map(|property| Declaration::Keyword(property, keyword))
                .collect(),
        );
    }

    if has_variable(text) {
        if has_invalid_reference(&mut Parser::new(text)) {
            return None;
        }

        let (name, text): (Arc<str>, Arc<str>) = (name.into(), text.trim().into());
        return Some(
            longhands(&name)?
                .into_iter()
                .map(|property| Declaration::Variable(property, name.clone(), text.clone()))
                .collect(),
        );
    }

    let context = Context::detached();
    let values = parse_values(name, &mut parser, &context).ok()?;
    if context.is_read() {
        let (name, text): (Arc<str>, Arc<str>) = (name.into(), text.trim().into());
        return Some(
            values
                .iter()
                .map(|value| Declaration::Relative(value.property(), name.clone(), text.clone()))
                .collect(),
        );
    }
    Some(values.into_iter().map(Declaration::Value).collect())
}

static INITIAL: std::sync::LazyLock<Arc<ComputedStyle>> =
    std::sync::LazyLock::new(|| Arc::new(ComputedStyle::initial_values()));

impl ComputedStyle {
    pub fn initial() -> Arc<ComputedStyle> {
        INITIAL.clone()
    }

    pub fn anonymous(parent: &ComputedStyle) -> ComputedStyle {
        ComputedStyle::inherited(parent, &INITIAL)
    }
}
