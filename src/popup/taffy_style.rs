use taffy::prelude::{TaffyAuto, TaffyFitContent, TaffyMaxContent, TaffyMinContent, TaffyZero};
use taffy::style_helpers::FromFr;
use taffy::{MaxTrackSizingFunction, MinTrackSizingFunction};

use crate::css::properties::ComputedStyle;
use crate::css::types::{
    Alignment, Auto, BorderStyle, BoxSizing, Clear, Direction, Display, DisplayInside,
    FlexDirection, FlexWrap, Float, GridLine, GridTemplate, Overflow, Position, RepeatCount, Size,
    Track, TrackBreadth, TrackRepeat, TrackSize, VerticalAlign,
};
use crate::css::values::LengthPercentage;

fn inside(display: Display) -> DisplayInside {
    display.inside()
}

pub fn display(input: Display) -> taffy::Display {
    match inside(input) {
        DisplayInside::None => taffy::Display::None,
        DisplayInside::Flex => taffy::Display::Flex,
        DisplayInside::Grid | DisplayInside::Table => taffy::Display::Grid,
        DisplayInside::Flow | DisplayInside::TableCell => taffy::Display::Block,
        DisplayInside::FlowRoot => taffy::Display::FlowRoot,
        _ => taffy::Display::DEFAULT,
    }
}

pub fn resolve_calc_value(calc: taffy::CalcHandle, parent_size: f32) -> f32 {
    unsafe { &*(calc.ptr() as *const LengthPercentage) }.resolve(parent_size)
}

pub fn length_percentage(value: &LengthPercentage) -> taffy::LengthPercentage {
    match value.percentage {
        None => taffy::LengthPercentage::length(value.length),
        Some(percentage) if value.length == 0.0 => {
            taffy::LengthPercentage::percent(percentage / 100.0)
        }
        Some(_) => taffy::LengthPercentage::calc(taffy::CalcHandle::from_ptr(
            value as *const LengthPercentage as *const (),
        )),
    }
}

fn dimension(value: &Size) -> taffy::Dimension {
    match value {
        Size::Length(length) => length_percentage(length).into(),
        Size::MinContent => taffy::Dimension::min_content(),
        Size::MaxContent => taffy::Dimension::max_content(),
        Size::FitContent => taffy::Dimension::fit_content(),
        Size::Content => taffy::Dimension::content(),
        Size::Auto | Size::None => taffy::Dimension::AUTO,
    }
}

fn limit(value: &Size) -> taffy::LengthPercentageAuto {
    match value {
        Size::Length(length) => length_percentage(length).into(),
        _ => taffy::LengthPercentageAuto::AUTO,
    }
}

fn auto(value: &Auto) -> taffy::LengthPercentageAuto {
    match value {
        Auto::Auto => taffy::LengthPercentageAuto::AUTO,
        Auto::Length(length) => length_percentage(length).into(),
    }
}

fn border(width: f32, style: BorderStyle) -> taffy::LengthPercentage {
    if matches!(style, BorderStyle::None | BorderStyle::Hidden) {
        return taffy::style_helpers::zero();
    }
    taffy::style_helpers::length(width)
}

fn overflow(input: Overflow) -> taffy::Overflow {
    match input {
        Overflow::Visible => taffy::Overflow::Visible,
        Overflow::Clip => taffy::Overflow::Clip,
        Overflow::Hidden => taffy::Overflow::Hidden,
        Overflow::Scroll | Overflow::Auto => taffy::Overflow::Scroll,
    }
}

fn content_alignment(input: Alignment, display: Display) -> taffy::AlignContent {
    let mut align = match input {
        Alignment::Start | Alignment::Left | Alignment::Baseline => taffy::AlignContent::START,
        Alignment::End | Alignment::Right | Alignment::LastBaseline => taffy::AlignContent::END,
        Alignment::FlexStart => taffy::AlignContent::FLEX_START,
        Alignment::Stretch => taffy::AlignContent::STRETCH,
        Alignment::FlexEnd => taffy::AlignContent::FLEX_END,
        Alignment::Center => taffy::AlignContent::CENTER,
        Alignment::SpaceBetween => taffy::AlignContent::SPACE_BETWEEN,
        Alignment::SpaceAround => taffy::AlignContent::SPACE_AROUND,
        Alignment::SpaceEvenly => taffy::AlignContent::SPACE_EVENLY,
        _ => return taffy::AlignContent::NORMAL,
    };
    if matches!(
        inside(display),
        DisplayInside::Flow | DisplayInside::FlowRoot | DisplayInside::TableCell
    ) {
        align.safety = taffy::AlignmentSafety::Safe;
    }
    align
}

fn table_cell_vertical_align(style: &ComputedStyle) -> Option<taffy::AlignContent> {
    let mut align = match style.layout.vertical_align {
        VerticalAlign::Top => taffy::AlignContent::START,
        VerticalAlign::Bottom => taffy::AlignContent::END,
        VerticalAlign::Middle => taffy::AlignContent::CENTER,
        _ => return None,
    };
    align.safety = taffy::AlignmentSafety::Safe;
    Some(align)
}

fn justify_content_in(
    input: Alignment,
    left_is_end: Option<bool>,
    display: Display,
) -> taffy::AlignContent {
    let is_right = match input {
        Alignment::Left => false,
        Alignment::Right => true,
        _ => return content_alignment(input, display),
    };
    match left_is_end {
        Some(left_is_end) if is_right != left_is_end => taffy::AlignContent::END,
        _ => taffy::AlignContent::START,
    }
}

fn item_alignment(input: Alignment, is_horizontal_rtl: bool) -> Option<taffy::AlignItems> {
    Some(match input {
        Alignment::Normal => taffy::AlignItems::NORMAL,
        Alignment::Stretch => taffy::AlignItems::STRETCH,
        Alignment::FlexStart => taffy::AlignItems::FLEX_START,
        Alignment::FlexEnd => taffy::AlignItems::FLEX_END,
        Alignment::SelfStart => taffy::AlignItems::SELF_START,
        Alignment::SelfEnd => taffy::AlignItems::SELF_END,
        Alignment::Start => taffy::AlignItems::START,
        Alignment::End | Alignment::LastBaseline => taffy::AlignItems::END,
        Alignment::Left if is_horizontal_rtl => taffy::AlignItems::END,
        Alignment::Left => taffy::AlignItems::START,
        Alignment::Right if is_horizontal_rtl => taffy::AlignItems::START,
        Alignment::Right => taffy::AlignItems::END,
        Alignment::Center => taffy::AlignItems::CENTER,
        Alignment::Baseline => taffy::AlignItems::BASELINE,
        _ => return None,
    })
}

fn oof_item_alignment(
    input: Alignment,
    is_inline_axis: bool,
    is_item_rtl: bool,
) -> Option<taffy::AlignItems> {
    Some(match input {
        Alignment::Left | Alignment::Right if !is_inline_axis => taffy::AlignItems::START,
        Alignment::Left if is_item_rtl => taffy::AlignItems::SELF_END,
        Alignment::Left => taffy::AlignItems::SELF_START,
        Alignment::Right if is_item_rtl => taffy::AlignItems::SELF_START,
        Alignment::Right => taffy::AlignItems::SELF_END,
        _ => return item_alignment(input, is_item_rtl),
    })
}

fn gap(input: &Option<LengthPercentage>) -> taffy::LengthPercentage {
    input
        .as_ref()
        .map_or(taffy::LengthPercentage::ZERO, length_percentage)
}

fn grid_line(input: &GridLine) -> taffy::GridPlacement<String> {
    let saturating = |value: i32| value.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    match input {
        GridLine::Auto => taffy::GridPlacement::Auto,
        GridLine::Span(count, None) => taffy::GridPlacement::Span(saturating(*count).max(0) as u16),
        GridLine::Span(count, Some(name)) => {
            taffy::GridPlacement::NamedSpan(name.clone(), saturating(*count).max(0) as u16)
        }
        GridLine::Line(line, Some(name)) => {
            taffy::GridPlacement::NamedLine(name.clone(), saturating(*line))
        }
        GridLine::Line(line, None) => taffy::style_helpers::line(saturating(*line)),
        GridLine::Name(name) => taffy::GridPlacement::NamedLine(name.clone(), 0),
    }
}

fn min_track(input: &TrackBreadth) -> MinTrackSizingFunction {
    match input {
        TrackBreadth::Length(length) => MinTrackSizingFunction::from(length_percentage(length)),
        TrackBreadth::Fraction(_) | TrackBreadth::Auto => MinTrackSizingFunction::AUTO,
        TrackBreadth::MinContent => MinTrackSizingFunction::MIN_CONTENT,
        TrackBreadth::MaxContent => MinTrackSizingFunction::MAX_CONTENT,
    }
}

fn max_track(input: &TrackBreadth) -> MaxTrackSizingFunction {
    match input {
        TrackBreadth::Length(length) => MaxTrackSizingFunction::from(length_percentage(length)),
        TrackBreadth::Fraction(fraction) => MaxTrackSizingFunction::from_fr(*fraction),
        TrackBreadth::Auto => MaxTrackSizingFunction::AUTO,
        TrackBreadth::MinContent => MaxTrackSizingFunction::MIN_CONTENT,
        TrackBreadth::MaxContent => MaxTrackSizingFunction::MAX_CONTENT,
    }
}

pub fn track_size(input: &TrackSize) -> taffy::TrackSizingFunction {
    match input {
        TrackSize::Breadth(breadth) => taffy::MinMax {
            min: min_track(breadth),
            max: max_track(breadth),
        },
        TrackSize::MinMax(min, max) => taffy::MinMax {
            min: min_track(min),
            max: max_track(max),
        },
        TrackSize::FitContent(limit) => taffy::MinMax {
            min: MinTrackSizingFunction::AUTO,
            max: MaxTrackSizingFunction::fit_content(length_percentage(limit)),
        },
    }
}

fn track_repeat(input: RepeatCount) -> taffy::RepetitionCount {
    match input {
        RepeatCount::Count(count) => {
            taffy::RepetitionCount::Count(count.clamp(0, u16::MAX as i32) as u16)
        }
        RepeatCount::AutoFill => taffy::RepetitionCount::AutoFill,
        RepeatCount::AutoFit => taffy::RepetitionCount::AutoFit,
    }
}

type LineNames<'a> = core::iter::Map<
    core::slice::Iter<'a, Vec<String>>,
    fn(&Vec<String>) -> core::slice::Iter<'_, String>,
>;

fn line_names(names: &[Vec<String>]) -> LineNames<'_> {
    names.iter().map(|names| names.iter())
}

pub struct RepetitionWrapper<'a>(&'a TrackRepeat);

impl taffy::GenericRepetition for RepetitionWrapper<'_> {
    type CustomIdent = String;

    type RepetitionTrackList<'a>
        = core::iter::Map<
        core::slice::Iter<'a, TrackSize>,
        fn(&TrackSize) -> taffy::TrackSizingFunction,
    >
    where
        Self: 'a;

    type TemplateLineNames<'a>
        = LineNames<'a>
    where
        Self: 'a;

    fn count(&self) -> taffy::RepetitionCount {
        track_repeat(self.0.count)
    }

    fn tracks(&self) -> Self::RepetitionTrackList<'_> {
        self.0.sizes.iter().map(track_size)
    }

    fn lines_names(&self) -> Self::TemplateLineNames<'_> {
        line_names(&self.0.names)
    }
}

fn template_component(
    track: &Track,
) -> taffy::GenericGridTemplateComponent<String, RepetitionWrapper<'_>> {
    match track {
        Track::Size(size) => taffy::GenericGridTemplateComponent::Single(track_size(size)),
        Track::Repeat(repeat) => {
            taffy::GenericGridTemplateComponent::Repeat(RepetitionWrapper(repeat))
        }
    }
}

pub fn grid_template_areas(rows: &[String]) -> Vec<taffy::GridTemplateArea<String>> {
    let mut areas: Vec<taffy::GridTemplateArea<String>> = Vec::new();
    for (row, text) in rows.iter().enumerate() {
        for (column, name) in text.split_whitespace().enumerate() {
            if name.chars().all(|c| c == '.') {
                continue;
            }
            let (row, column) = (row as u16 + 1, column as u16 + 1);
            match areas.iter_mut().find(|area| area.name == name) {
                Some(area) => {
                    area.row_end = area.row_end.max(row + 1);
                    area.column_end = area.column_end.max(column + 1);
                }
                None => areas.push(taffy::GridTemplateArea {
                    name: name.to_string(),
                    row_start: row,
                    row_end: row + 1,
                    column_start: column,
                    column_end: column + 1,
                }),
            }
        }
    }
    areas
}

type TemplateTracks<'a> = core::iter::Map<
    core::slice::Iter<'a, Track>,
    fn(&'a Track) -> taffy::GenericGridTemplateComponent<String, RepetitionWrapper<'a>>,
>;

fn template_tracks(template: &GridTemplate) -> Option<TemplateTracks<'_>> {
    match template {
        GridTemplate::Tracks(list) => Some(list.tracks.iter().map(template_component)),
        GridTemplate::None | GridTemplate::Masonry => None,
    }
}

fn template_names(template: &GridTemplate) -> Option<LineNames<'_>> {
    match template {
        GridTemplate::Tracks(list) => Some(line_names(&list.names)),
        GridTemplate::None | GridTemplate::Masonry => None,
    }
}

pub struct TaffyStyle<'a> {
    pub style: &'a ComputedStyle,
}

impl TaffyStyle<'_> {
    fn is_rtl(&self) -> bool {
        self.style.inherited_box.direction == Direction::Rtl
    }

    fn block_item_alignment(&self, input: Alignment) -> Option<taffy::AlignItems> {
        oof_item_alignment(input, false, false)
    }

    fn content_left_is_end(&self, main_is_inline: bool) -> Option<bool> {
        main_is_inline.then_some(self.is_rtl())
    }

    fn justify_content(&self) -> taffy::JustifyContent {
        let main_is_inline = matches!(
            self.style.geometry.flex_direction,
            FlexDirection::Row | FlexDirection::RowReverse
        );
        justify_content_in(
            self.style.geometry.justify_content,
            self.content_left_is_end(main_is_inline),
            self.style.layout.display,
        )
    }

    fn grid_row_placement(&self) -> taffy::Line<taffy::GridPlacement<String>> {
        taffy::Line {
            start: grid_line(&self.style.geometry.grid_row_start),
            end: grid_line(&self.style.geometry.grid_row_end),
        }
    }

    fn grid_column_placement(&self) -> taffy::Line<taffy::GridPlacement<String>> {
        taffy::Line {
            start: grid_line(&self.style.geometry.grid_column_start),
            end: grid_line(&self.style.geometry.grid_column_end),
        }
    }
}

impl taffy::CoreStyle for TaffyStyle<'_> {
    type CustomIdent = String;

    fn box_generation_mode(&self) -> taffy::BoxGenerationMode {
        match self.style.layout.display {
            Display::None => taffy::BoxGenerationMode::None,
            _ => taffy::BoxGenerationMode::Normal,
        }
    }

    fn is_block(&self) -> bool {
        display(self.style.layout.display) == taffy::Display::Block
    }

    fn box_sizing(&self) -> taffy::BoxSizing {
        match self.style.geometry.box_sizing {
            BoxSizing::BorderBox => taffy::BoxSizing::BorderBox,
            BoxSizing::ContentBox => taffy::BoxSizing::ContentBox,
        }
    }

    fn direction(&self) -> taffy::Direction {
        if self.is_rtl() {
            taffy::Direction::Rtl
        } else {
            taffy::Direction::Ltr
        }
    }

    fn overflow(&self) -> taffy::Point<taffy::Overflow> {
        taffy::Point {
            x: overflow(self.style.layout.overflow_x),
            y: overflow(self.style.layout.overflow_y),
        }
    }

    fn scrollbar_width(&self) -> f32 {
        0.0
    }

    fn contain(&self) -> taffy::Contain {
        taffy::Contain::NONE
    }

    fn position(&self) -> taffy::Position {
        match self.style.geometry.position {
            Position::Static => taffy::Position::Static,
            Position::Relative => taffy::Position::Relative,
            Position::Absolute => taffy::Position::Absolute,
            Position::Fixed => taffy::Position::Fixed,
            Position::Sticky => taffy::Position::Sticky,
        }
    }

    fn is_containing_block(&self) -> taffy::ContainingBlockClaims {
        let fixed =
            !self.style.effects.transform.is_empty() || !self.style.effects.filter.is_empty();
        taffy::ContainingBlockClaims {
            absolute: self.style.geometry.position != Position::Static || fixed,
            fixed,
        }
    }

    fn inset(&self) -> taffy::Rect<taffy::LengthPercentageAuto> {
        if self.style.geometry.position == Position::Static {
            return taffy::Rect::auto();
        }
        taffy::Rect {
            left: auto(&self.style.geometry.left),
            right: auto(&self.style.geometry.right),
            top: auto(&self.style.geometry.top),
            bottom: auto(&self.style.geometry.bottom),
        }
    }

    fn size(&self) -> taffy::Size<taffy::Dimension> {
        taffy::Size {
            width: dimension(&self.style.geometry.width),
            height: dimension(&self.style.geometry.height),
        }
    }

    fn min_size(&self) -> taffy::Size<taffy::LengthPercentageAuto> {
        taffy::Size {
            width: limit(&self.style.geometry.min_width),
            height: limit(&self.style.geometry.min_height),
        }
    }

    fn max_size(&self) -> taffy::Size<taffy::LengthPercentageAuto> {
        taffy::Size {
            width: limit(&self.style.geometry.max_width),
            height: limit(&self.style.geometry.max_height),
        }
    }

    fn aspect_ratio(&self) -> Option<f32> {
        self.style
            .geometry
            .aspect_ratio
            .ratio
            .filter(|(width, height)| *width > 0.0 && *height > 0.0)
            .map(|(width, height)| width / height)
    }

    fn margin(&self) -> taffy::Rect<taffy::LengthPercentageAuto> {
        taffy::Rect {
            left: auto(&self.style.margin.margin_left),
            right: auto(&self.style.margin.margin_right),
            top: auto(&self.style.margin.margin_top),
            bottom: auto(&self.style.margin.margin_bottom),
        }
    }

    fn padding(&self) -> taffy::Rect<taffy::LengthPercentage> {
        taffy::Rect {
            left: length_percentage(&self.style.padding.padding_left),
            right: length_percentage(&self.style.padding.padding_right),
            top: length_percentage(&self.style.padding.padding_top),
            bottom: length_percentage(&self.style.padding.padding_bottom),
        }
    }

    fn border(&self) -> taffy::Rect<taffy::LengthPercentage> {
        taffy::Rect {
            left: border(
                self.style.border.border_left_width,
                self.style.border.border_left_style,
            ),
            right: border(
                self.style.border.border_right_width,
                self.style.border.border_right_style,
            ),
            top: border(
                self.style.border.border_top_width,
                self.style.border.border_top_style,
            ),
            bottom: border(
                self.style.border.border_bottom_width,
                self.style.border.border_bottom_style,
            ),
        }
    }
}

impl taffy::BlockContainerStyle for TaffyStyle<'_> {
    fn text_align(&self) -> taffy::TextAlign {
        taffy::TextAlign::Auto
    }

    fn align_content(&self) -> taffy::AlignContent {
        let display = self.style.layout.display;
        let align_content = content_alignment(self.style.geometry.align_content, display);
        if align_content.keyword() == taffy::AlignContentKeyword::Normal
            && inside(display) == DisplayInside::TableCell
        {
            table_cell_vertical_align(self.style).unwrap_or(align_content)
        } else {
            align_content
        }
    }

    fn justify_items(&self) -> taffy::AlignItems {
        item_alignment(self.style.geometry.justify_items, self.is_rtl())
            .unwrap_or(taffy::AlignItems::NORMAL)
    }
}

impl taffy::BlockItemStyle for TaffyStyle<'_> {
    fn is_table(&self) -> bool {
        inside(self.style.layout.display) == DisplayInside::Table
    }

    fn align_self(&self) -> Option<taffy::AlignSelf> {
        self.block_item_alignment(self.style.geometry.align_self)
    }

    fn justify_self(&self) -> Option<taffy::AlignSelf> {
        oof_item_alignment(self.style.geometry.justify_self, true, self.is_rtl())
    }

    fn align_content(&self) -> taffy::AlignContent {
        taffy::BlockContainerStyle::align_content(self)
    }

    fn float(&self) -> taffy::Float {
        match self.style.layout.float {
            Float::Left | Float::InlineStart => taffy::Float::Left,
            Float::Right | Float::InlineEnd => taffy::Float::Right,
            Float::None => taffy::Float::None,
        }
    }

    fn clear(&self) -> taffy::Clear {
        match self.style.layout.clear {
            Clear::Left | Clear::InlineStart => taffy::Clear::Left,
            Clear::Right | Clear::InlineEnd => taffy::Clear::Right,
            Clear::Both => taffy::Clear::Both,
            Clear::None => taffy::Clear::None,
        }
    }
}

impl taffy::FlexboxContainerStyle for TaffyStyle<'_> {
    fn flex_direction(&self) -> taffy::FlexDirection {
        match self.style.geometry.flex_direction {
            FlexDirection::Row => taffy::FlexDirection::Row,
            FlexDirection::RowReverse => taffy::FlexDirection::RowReverse,
            FlexDirection::Column => taffy::FlexDirection::Column,
            FlexDirection::ColumnReverse => taffy::FlexDirection::ColumnReverse,
        }
    }

    fn flex_wrap(&self) -> taffy::FlexWrap {
        match self.style.geometry.flex_wrap {
            FlexWrap::NoWrap => taffy::FlexWrap::NoWrap,
            FlexWrap::Wrap => taffy::FlexWrap::Wrap,
            FlexWrap::WrapReverse => taffy::FlexWrap::WrapReverse,
        }
    }

    fn flex_line_count(&self) -> u16 {
        1
    }

    fn gap(&self) -> taffy::Size<taffy::LengthPercentage> {
        taffy::Size {
            width: gap(&self.style.geometry.column_gap),
            height: gap(&self.style.geometry.row_gap),
        }
    }

    fn align_content(&self) -> taffy::AlignContent {
        content_alignment(self.style.geometry.align_content, self.style.layout.display)
    }

    fn align_items(&self) -> taffy::AlignItems {
        item_alignment(self.style.geometry.align_items, false).unwrap_or(taffy::AlignItems::NORMAL)
    }

    fn justify_content(&self) -> taffy::JustifyContent {
        TaffyStyle::justify_content(self)
    }
}

impl taffy::FlexboxItemStyle for TaffyStyle<'_> {
    fn flex_basis(&self) -> taffy::Dimension {
        dimension(&self.style.geometry.flex_basis)
    }

    fn flex_grow(&self) -> f32 {
        self.style.geometry.flex_grow
    }

    fn flex_shrink(&self) -> f32 {
        self.style.geometry.flex_shrink
    }

    fn align_self(&self) -> Option<taffy::AlignSelf> {
        self.block_item_alignment(self.style.geometry.align_self)
    }
}

impl taffy::GridContainerStyle for TaffyStyle<'_> {
    type Repetition<'a>
        = RepetitionWrapper<'a>
    where
        Self: 'a;

    type TemplateTrackList<'a>
        = TemplateTracks<'a>
    where
        Self: 'a;

    type AutoTrackList<'a>
        = core::iter::Map<
        core::slice::Iter<'a, TrackSize>,
        fn(&TrackSize) -> taffy::TrackSizingFunction,
    >
    where
        Self: 'a;

    type TemplateLineNames<'a>
        = LineNames<'a>
    where
        Self: 'a;

    type GridTemplateAreas<'a>
        = Vec<taffy::GridTemplateArea<String>>
    where
        Self: 'a;

    fn grid_template_rows(&self) -> Option<Self::TemplateTrackList<'_>> {
        template_tracks(&self.style.geometry.grid_template_rows)
    }

    fn grid_template_columns(&self) -> Option<Self::TemplateTrackList<'_>> {
        template_tracks(&self.style.geometry.grid_template_columns)
    }

    fn grid_auto_rows(&self) -> Self::AutoTrackList<'_> {
        self.style.geometry.grid_auto_rows.iter().map(track_size)
    }

    fn grid_auto_columns(&self) -> Self::AutoTrackList<'_> {
        self.style.geometry.grid_auto_columns.iter().map(track_size)
    }

    fn grid_template_areas(&self) -> Option<Self::GridTemplateAreas<'_>> {
        self.style
            .geometry
            .grid_template_areas
            .as_ref()
            .map(|rows| grid_template_areas(rows))
    }

    fn grid_template_area_row_count(&self) -> u16 {
        self.style
            .geometry
            .grid_template_areas
            .as_ref()
            .map_or(0, |rows| rows.len() as u16)
    }

    fn grid_template_area_column_count(&self) -> u16 {
        self.style
            .geometry
            .grid_template_areas
            .as_ref()
            .map_or(0, |rows| {
                rows.first()
                    .map_or(0, |row| row.split_whitespace().count() as u16)
            })
    }

    fn grid_template_column_names(&self) -> Option<Self::TemplateLineNames<'_>> {
        template_names(&self.style.geometry.grid_template_columns)
    }

    fn grid_template_row_names(&self) -> Option<Self::TemplateLineNames<'_>> {
        template_names(&self.style.geometry.grid_template_rows)
    }

    fn grid_auto_flow(&self) -> taffy::GridAutoFlow {
        match (
            self.style.geometry.grid_auto_flow.is_column,
            self.style.geometry.grid_auto_flow.is_dense,
        ) {
            (false, false) => taffy::GridAutoFlow::Row,
            (false, true) => taffy::GridAutoFlow::RowDense,
            (true, false) => taffy::GridAutoFlow::Column,
            (true, true) => taffy::GridAutoFlow::ColumnDense,
        }
    }

    fn gap(&self) -> taffy::Size<taffy::LengthPercentage> {
        taffy::Size {
            width: gap(&self.style.geometry.column_gap),
            height: gap(&self.style.geometry.row_gap),
        }
    }

    fn align_content(&self) -> taffy::AlignContent {
        content_alignment(self.style.geometry.align_content, self.style.layout.display)
    }

    fn justify_content(&self) -> taffy::JustifyContent {
        TaffyStyle::justify_content(self)
    }

    fn align_items(&self) -> taffy::AlignItems {
        item_alignment(self.style.geometry.align_items, false).unwrap_or(taffy::AlignItems::NORMAL)
    }

    fn justify_items(&self) -> taffy::AlignItems {
        item_alignment(self.style.geometry.justify_items, self.is_rtl())
            .unwrap_or(taffy::AlignItems::NORMAL)
    }
}

impl taffy::GridItemStyle for TaffyStyle<'_> {
    fn grid_row(&self) -> taffy::Line<taffy::GridPlacement<String>> {
        self.grid_row_placement()
    }

    fn grid_column(&self) -> taffy::Line<taffy::GridPlacement<String>> {
        self.grid_column_placement()
    }

    fn align_self(&self) -> Option<taffy::AlignSelf> {
        self.block_item_alignment(self.style.geometry.align_self)
    }

    fn justify_self(&self) -> Option<taffy::AlignSelf> {
        item_alignment(self.style.geometry.justify_self, self.is_rtl())
    }
}

impl taffy::OofItemStyle for TaffyStyle<'_> {
    fn align_self(&self) -> Option<taffy::AlignSelf> {
        self.block_item_alignment(self.style.geometry.align_self)
    }

    fn justify_self(&self) -> Option<taffy::AlignSelf> {
        oof_item_alignment(self.style.geometry.justify_self, true, self.is_rtl())
    }

    fn is_table(&self) -> bool {
        inside(self.style.layout.display) == DisplayInside::Table
    }

    fn grid_row(&self) -> taffy::Line<taffy::GridPlacement<String>> {
        self.grid_row_placement()
    }

    fn grid_column(&self) -> taffy::Line<taffy::GridPlacement<String>> {
        self.grid_column_placement()
    }
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashMap;
    use taffy::{CoreStyle, GridContainerStyle, ResolveOrZero};

    use super::{TaffyStyle, resolve_calc_value};
    use crate::css::cascade::{Cascade, Rules};
    use crate::css::dom::Dom;
    use crate::css::properties::ComputedStyle;
    use crate::css::sheet::{Device, Origin, Sheet};

    fn cascaded(
        css: &str,
        build: impl FnOnce(&mut Dom, usize) -> Vec<usize>,
    ) -> Vec<ComputedStyle> {
        let mut dom = Dom::new();
        let root = dom.add_element(0, "html");
        let ids = build(&mut dom, root);
        let rules = Rules::new(vec![(
            Origin::Author,
            std::sync::Arc::new(Sheet::parse(css)),
        )]);
        let device = Device {
            width: 400.0,
            height: 300.0,
            scale: 2.0,
            dark: false,
        };
        let styled = Cascade::new(&rules, device, &FxHashMap::default()).style_dom(&dom);
        ids.iter()
            .map(|&id| (*styled[id].as_ref().unwrap().style).clone())
            .collect()
    }

    #[test]
    fn taffy_reads_the_computed_style_as_stylo_taffy_gives_it() {
        let styles = cascaded(
            concat!(
                "div { display: grid; grid-template-areas: \"a a b\" \"c . b\"; padding-left: calc(100% - 10px); }",
                "span { position: absolute; left: 25%; border-top: 2px none; }",
            ),
            |dom, root| {
                let div = dom.add_element(root, "div");
                let span = dom.add_element(div, "span");
                vec![div, span]
            },
        );
        let grid = TaffyStyle { style: &styles[0] };
        let padding = grid
            .padding()
            .left
            .resolve_or_zero(Some(200.0), resolve_calc_value);
        assert_eq!(padding, 190.0);
        let areas = grid.grid_template_areas().unwrap();
        let area = |name: &str| areas.iter().find(|area| area.name == name).unwrap();
        assert_eq!((area("a").column_start, area("a").column_end), (1, 3));
        assert_eq!((area("b").row_start, area("b").row_end), (1, 3));
        assert_eq!(grid.grid_template_area_column_count(), 3);

        let item = TaffyStyle { style: &styles[1] };
        assert!(item.is_containing_block().absolute);
        assert_eq!(
            item.inset()
                .left
                .resolve_or_zero(Some(80.0), resolve_calc_value),
            20.0
        );
        assert_eq!(
            item.border().top.resolve_or_zero(None, resolve_calc_value),
            0.0
        );
    }
}
