use std::fmt::Write;
use std::sync::Arc;

use cssparser::{ToCss, serialize_identifier, serialize_string};

use super::properties::{ComputedStyle, Property, Value};
use super::types::*;
use super::values::{Color, LengthPercentage, Rgba};

pub fn number(value: f32, out: &mut String) {
    let _ = value.to_css(out);
}

pub fn px(value: f32, out: &mut String) {
    number(value, out);
    out.push_str("px");
}

trait Css {
    fn write(&self, out: &mut String);
}

fn list<T: Css>(items: &[T], separator: &str, out: &mut String) {
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        item.write(out);
    }
}

impl Css for f32 {
    fn write(&self, out: &mut String) {
        number(*self, out);
    }
}

impl Css for i32 {
    fn write(&self, out: &mut String) {
        let _ = write!(out, "{self}");
    }
}

impl Css for &'static str {
    fn write(&self, out: &mut String) {
        out.push_str(self);
    }
}

impl Css for String {
    fn write(&self, out: &mut String) {
        let _ = serialize_string(self, out);
    }
}

impl Css for LengthPercentage {
    fn write(&self, out: &mut String) {
        match self.percentage {
            None => px(self.length, out),
            Some(percentage) if self.length == 0.0 => {
                number(percentage, out);
                out.push('%');
            }
            Some(percentage) => {
                out.push_str("calc(");
                number(percentage, out);
                out.push_str(if self.length < 0.0 { "% - " } else { "% + " });
                px(self.length.abs(), out);
                out.push(')');
            }
        }
    }
}

impl Css for Option<LengthPercentage> {
    fn write(&self, out: &mut String) {
        match self {
            Some(length) => length.write(out),
            None => out.push_str("normal"),
        }
    }
}

impl<A: Css, B: Css> Css for (A, B) {
    fn write(&self, out: &mut String) {
        let mut first = String::new();
        self.0.write(&mut first);
        let mut second = String::new();
        self.1.write(&mut second);
        out.push_str(&first);
        if first != second {
            out.push(' ');
            out.push_str(&second);
        }
    }
}

impl Css for (LengthPercentage, LengthPercentage, f32) {
    fn write(&self, out: &mut String) {
        self.0.write(out);
        out.push(' ');
        self.1.write(out);
        out.push(' ');
        px(self.2, out);
    }
}

fn significant(value: f32, out: &mut String) {
    let digits = 5 - value.abs().log10().floor().max(-6.0) as i32;
    let text = format!("{:.*}", digits.max(0) as usize, value);
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    out.push_str(if text == "-0" { "0" } else { text });
}

pub fn rgba(color: Rgba, out: &mut String) {
    if !color.is_legacy {
        out.push_str("color(srgb");
        for channel in [color.red, color.green, color.blue] {
            out.push(' ');
            significant(channel, out);
        }
        if color.alpha < 1.0 {
            out.push_str(" / ");
            significant(color.alpha, out);
        }
        out.push(')');
        return;
    }

    let byte = |channel: f32| (channel * 255.0).round().clamp(0.0, 255.0) as u8;
    let (red, green, blue) = (byte(color.red), byte(color.green), byte(color.blue));
    if color.alpha >= 1.0 {
        let _ = write!(out, "rgb({red}, {green}, {blue})");
        return;
    }
    let alpha = (color.alpha * 255.0).round().clamp(0.0, 255.0);
    let mut rounded = (alpha / 255.0 * 100.0).round() / 100.0;
    if (rounded * 255.0).round() != alpha {
        rounded = (alpha / 255.0 * 1000.0).round() / 1000.0;
    }
    let _ = write!(out, "rgba({red}, {green}, {blue}, ");
    number(rounded, out);
    out.push(')');
}

impl Css for Color {
    fn write(&self, out: &mut String) {
        match self {
            Color::CurrentColor => out.push_str("currentcolor"),
            color => rgba(color.resolve(Rgba::BLACK), out),
        }
    }
}

impl Css for Display {
    fn write(&self, out: &mut String) {
        out.push_str(match self {
            Display::None => "none",
            Display::Contents => "contents",
            Display::Block => "block",
            Display::Inline => "inline",
            Display::InlineBlock => "inline-block",
            Display::FlowRoot => "flow-root",
            Display::InlineFlowRoot => "inline flow-root",
            Display::ListItem => "list-item",
            Display::InlineListItem => "inline list-item",
            Display::Flex => "flex",
            Display::InlineFlex => "inline-flex",
            Display::Grid => "grid",
            Display::InlineGrid => "inline-grid",
            Display::Table => "table",
            Display::InlineTable => "inline-table",
            Display::TableRowGroup => "table-row-group",
            Display::TableHeaderGroup => "table-header-group",
            Display::TableFooterGroup => "table-footer-group",
            Display::TableRow => "table-row",
            Display::TableCell => "table-cell",
            Display::TableColumn => "table-column",
            Display::TableColumnGroup => "table-column-group",
            Display::TableCaption => "table-caption",
            Display::Ruby => "ruby",
            Display::RubyText => "ruby-text",
        });
    }
}

impl Css for Auto {
    fn write(&self, out: &mut String) {
        match self {
            Auto::Auto => out.push_str("auto"),
            Auto::Length(length) => length.write(out),
        }
    }
}

impl Css for Size {
    fn write(&self, out: &mut String) {
        match self {
            Size::Auto => out.push_str("auto"),
            Size::None => out.push_str("none"),
            Size::Length(length) => length.write(out),
            Size::MinContent => out.push_str("min-content"),
            Size::MaxContent => out.push_str("max-content"),
            Size::FitContent => out.push_str("fit-content"),
            Size::Content => out.push_str("content"),
        }
    }
}

impl Css for AspectRatio {
    fn write(&self, out: &mut String) {
        if self.is_auto {
            out.push_str("auto");
        }
        if let Some((width, height)) = self.ratio {
            if self.is_auto {
                out.push(' ');
            }
            number(width, out);
            out.push_str(" / ");
            number(height, out);
        }
    }
}

impl Css for Option<i32> {
    fn write(&self, out: &mut String) {
        match self {
            Some(value) => value.write(out),
            None => out.push_str("auto"),
        }
    }
}

macro_rules! keyword_css {
    ($($name:ident),*) => {
        $(impl Css for $name {
            fn write(&self, out: &mut String) {
                out.push_str(self.name());
            }
        })*
    };
}

keyword_css!(
    Position,
    Float,
    Clear,
    BoxSizing,
    Overflow,
    Visibility,
    BorderStyle,
    OutlineStyle,
    ObjectFit,
    ImageRendering,
    PointerEvents,
    UserSelect,
    FlexDirection,
    FlexWrap,
    BorderCollapse,
    TableLayout,
    TextAlign,
    TextTransform,
    WhiteSpaceCollapse,
    TextWrapMode,
    WordBreak,
    OverflowWrap,
    Hyphens,
    LineBreak,
    WritingMode,
    TextOrientation,
    ListStylePosition,
    TextDecorationStyle,
    TextCombineUpright,
    ContainerType,
    TextAlignLast,
    BreakInside,
    BreakAfter,
    Direction,
    BackgroundBox,
    Repeat
);

impl Css for Alignment {
    fn write(&self, out: &mut String) {
        out.push_str(match self {
            Alignment::Normal => "normal",
            Alignment::Auto => "auto",
            Alignment::Stretch => "stretch",
            Alignment::Start => "start",
            Alignment::End => "end",
            Alignment::FlexStart => "flex-start",
            Alignment::FlexEnd => "flex-end",
            Alignment::Center => "center",
            Alignment::Left => "left",
            Alignment::Right => "right",
            Alignment::SelfStart => "self-start",
            Alignment::SelfEnd => "self-end",
            Alignment::Baseline => "baseline",
            Alignment::LastBaseline => "last baseline",
            Alignment::SpaceBetween => "space-between",
            Alignment::SpaceAround => "space-around",
            Alignment::SpaceEvenly => "space-evenly",
        });
    }
}

impl Css for Shadow {
    fn write(&self, out: &mut String) {
        self.color.write(out);
        for length in [self.x, self.y, self.blur, self.spread] {
            out.push(' ');
            px(length, out);
        }
        if self.is_inset {
            out.push_str(" inset");
        }
    }
}

fn none_or_list<T: Css>(items: &[T], separator: &str, out: &mut String) {
    if items.is_empty() {
        out.push_str("none");
    } else {
        list(items, separator, out);
    }
}

impl Css for Filter {
    fn write(&self, out: &mut String) {
        let (name, amount) = match self {
            Filter::Blur(radius) => {
                out.push_str("blur(");
                px(*radius, out);
                out.push(')');
                return;
            }
            Filter::HueRotate(angle) => {
                out.push_str("hue-rotate(");
                number(*angle, out);
                out.push_str("deg)");
                return;
            }
            Filter::DropShadow(shadow) => {
                out.push_str("drop-shadow(");
                shadow.write(out);
                out.push(')');
                return;
            }
            Filter::Url(url) => {
                out.push_str("url(");
                let _ = serialize_string(url, out);
                out.push(')');
                return;
            }
            Filter::Brightness(amount) => ("brightness", amount),
            Filter::Contrast(amount) => ("contrast", amount),
            Filter::Grayscale(amount) => ("grayscale", amount),
            Filter::Invert(amount) => ("invert", amount),
            Filter::Opacity(amount) => ("opacity", amount),
            Filter::Saturate(amount) => ("saturate", amount),
            Filter::Sepia(amount) => ("sepia", amount),
        };
        out.push_str(name);
        out.push('(');
        number(*amount, out);
        out.push(')');
    }
}

impl Css for Transform {
    fn write(&self, out: &mut String) {
        match self {
            Transform::Translate(x, y) => {
                out.push_str("translate(");
                x.write(out);
                out.push_str(", ");
                y.write(out);
            }
            Transform::Scale(x, y) => {
                out.push_str("scale(");
                number(*x, out);
                out.push_str(", ");
                number(*y, out);
            }
            Transform::Rotate(angle) => {
                out.push_str("rotate(");
                number(*angle, out);
                out.push_str("deg");
            }
            Transform::Skew(x, y) => {
                out.push_str("skew(");
                number(*x, out);
                out.push_str("deg, ");
                number(*y, out);
                out.push_str("deg");
            }
            Transform::Matrix(values) => {
                out.push_str("matrix(");
                list(values, ", ", out);
            }
        }
        out.push(')');
    }
}

const CENTER: Point = (
    LengthPercentage {
        length: 0.0,
        percentage: Some(50.0),
    },
    LengthPercentage {
        length: 0.0,
        percentage: Some(50.0),
    },
);

fn url(text: &str, out: &mut String) {
    out.push_str("url(");
    let _ = serialize_string(text, out);
    out.push(')');
}

impl Css for Image {
    fn write(&self, out: &mut String) {
        match self {
            Image::None => out.push_str("none"),
            Image::Url(text) => url(text, out),
            Image::Gradient(gradient) => gradient.write(out),
        }
    }
}

impl Css for Gradient {
    fn write(&self, out: &mut String) {
        if self.is_repeating {
            out.push_str("repeating-");
        }
        match &self.shape {
            GradientShape::Linear(direction) => {
                out.push_str("linear-gradient(");
                match direction {
                    GradientDirection::Angle(angle) if *angle == 180.0 => {}
                    GradientDirection::Angle(angle) => {
                        number(*angle, out);
                        out.push_str("deg, ");
                    }
                    GradientDirection::Corner(x, y) => {
                        out.push_str("to ");
                        out.push_str(if *y < 0 { "top " } else { "bottom " });
                        out.push_str(if *x < 0 { "left, " } else { "right, " });
                    }
                }
            }
            GradientShape::Radial {
                is_circle: false,
                size: RadialSize::FarthestCorner,
                center,
            } if *center == CENTER => out.push_str("radial-gradient("),
            GradientShape::Radial {
                is_circle,
                size,
                center,
            } => {
                out.push_str("radial-gradient(");
                out.push_str(if *is_circle { "circle " } else { "ellipse " });
                match size {
                    RadialSize::ClosestSide => out.push_str("closest-side"),
                    RadialSize::FarthestSide => out.push_str("farthest-side"),
                    RadialSize::ClosestCorner => out.push_str("closest-corner"),
                    RadialSize::FarthestCorner => out.push_str("farthest-corner"),
                    RadialSize::Explicit(width, height) => (*width, *height).write(out),
                }
                out.push_str(" at ");
                center.write(out);
                out.push_str(", ");
            }
        }
        for (index, (color, position)) in self.stops.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            color.write(out);
            if let Some(position) = position {
                out.push(' ');
                position.write(out);
            }
        }
        out.push(')');
    }
}

impl Css for ShapeRadius {
    fn write(&self, out: &mut String) {
        match self {
            ShapeRadius::ClosestSide => out.push_str("closest-side"),
            ShapeRadius::FarthestSide => out.push_str("farthest-side"),
            ShapeRadius::Length(length) => length.write(out),
        }
    }
}

impl Css for ClipPath {
    fn write(&self, out: &mut String) {
        match self {
            ClipPath::None => out.push_str("none"),
            ClipPath::Url(text) => url(text, out),
            ClipPath::Inset(sides) => {
                out.push_str("inset(");
                list(sides, " ", out);
                out.push(')');
            }
            ClipPath::Circle(ShapeRadius::ClosestSide, center) if *center == CENTER => {
                out.push_str("circle()")
            }
            ClipPath::Circle(radius, center) => {
                out.push_str("circle(");
                radius.write(out);
                out.push_str(" at ");
                center.write(out);
                out.push(')');
            }
            ClipPath::Ellipse(x, y, center) => {
                out.push_str("ellipse(");
                x.write(out);
                out.push(' ');
                y.write(out);
                out.push_str(" at ");
                center.write(out);
                out.push(')');
            }
            ClipPath::Polygon(points) => {
                out.push_str("polygon(");
                list(points, ", ", out);
                out.push(')');
            }
        }
    }
}

impl Css for BackgroundSize {
    fn write(&self, out: &mut String) {
        let one = |length: &Option<LengthPercentage>, out: &mut String| match length {
            Some(length) => length.write(out),
            None => out.push_str("auto"),
        };
        match self {
            BackgroundSize::Cover => out.push_str("cover"),
            BackgroundSize::Contain => out.push_str("contain"),
            BackgroundSize::Explicit(width, height) => {
                one(width, out);
                if height.is_some() {
                    out.push(' ');
                    one(height, out);
                }
            }
        }
    }
}

impl Css for TrackBreadth {
    fn write(&self, out: &mut String) {
        match self {
            TrackBreadth::Length(length) => length.write(out),
            TrackBreadth::Fraction(fraction) => {
                number(*fraction, out);
                out.push_str("fr");
            }
            TrackBreadth::Auto => out.push_str("auto"),
            TrackBreadth::MinContent => out.push_str("min-content"),
            TrackBreadth::MaxContent => out.push_str("max-content"),
        }
    }
}

impl Css for TrackSize {
    fn write(&self, out: &mut String) {
        match self {
            TrackSize::Breadth(breadth) => breadth.write(out),
            TrackSize::MinMax(minimum, maximum) => {
                out.push_str("minmax(");
                minimum.write(out);
                out.push_str(", ");
                maximum.write(out);
                out.push(')');
            }
            TrackSize::FitContent(limit) => {
                out.push_str("fit-content(");
                limit.write(out);
                out.push(')');
            }
        }
    }
}

fn line_names(names: &[String], out: &mut String) {
    if names.is_empty() {
        return;
    }
    out.push('[');
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let _ = serialize_identifier(name, out);
    }
    out.push_str("] ");
}

fn tracks(sizes: &[TrackSize], names: &[Vec<String>], out: &mut String) {
    for (index, size) in sizes.iter().enumerate() {
        line_names(&names[index], out);
        size.write(out);
        out.push(' ');
    }
    if let Some(last) = names.get(sizes.len()) {
        line_names(last, out);
    }
}

impl Css for GridTemplate {
    fn write(&self, out: &mut String) {
        match self {
            GridTemplate::None => out.push_str("none"),
            GridTemplate::Masonry => out.push_str("masonry"),
            GridTemplate::Tracks(list) => {
                let start = out.len();
                for (index, track) in list.tracks.iter().enumerate() {
                    line_names(&list.names[index], out);
                    match track {
                        Track::Size(size) => size.write(out),
                        Track::Repeat(repeat) => {
                            out.push_str("repeat(");
                            match repeat.count {
                                RepeatCount::Count(count) => {
                                    let _ = write!(out, "{count}");
                                }
                                RepeatCount::AutoFill => out.push_str("auto-fill"),
                                RepeatCount::AutoFit => out.push_str("auto-fit"),
                            }
                            out.push_str(", ");
                            tracks(&repeat.sizes, &repeat.names, out);
                            out.truncate(out.trim_end().len());
                            out.push(')');
                        }
                    }
                    out.push(' ');
                }
                if let Some(last) = list.names.last() {
                    line_names(last, out);
                }
                let end = out[start..].trim_end().len() + start;
                out.truncate(end);
            }
        }
    }
}

impl Css for Option<Arc<[String]>> {
    fn write(&self, out: &mut String) {
        match self {
            Some(rows) => list(rows, " ", out),
            None => out.push_str("none"),
        }
    }
}

impl Css for GridAutoFlow {
    fn write(&self, out: &mut String) {
        out.push_str(if self.is_column { "column" } else { "row" });
        if self.is_dense {
            out.push_str(" dense");
        }
    }
}

impl Css for GridLine {
    fn write(&self, out: &mut String) {
        let name = |name: &Option<String>, out: &mut String| {
            if let Some(name) = name {
                out.push(' ');
                let _ = serialize_identifier(name, out);
            }
        };
        match self {
            GridLine::Auto => out.push_str("auto"),
            GridLine::Line(line, line_name) => {
                let _ = write!(out, "{line}");
                name(line_name, out);
            }
            GridLine::Span(span, line_name) => {
                let _ = write!(out, "span {span}");
                name(line_name, out);
            }
            GridLine::Name(line_name) => {
                let _ = serialize_identifier(line_name, out);
            }
        }
    }
}

impl Css for Family {
    fn write(&self, out: &mut String) {
        match self {
            Family::Named(name) => {
                let _ = serialize_string(name, out);
            }
            Family::Generic(name) => out.push_str(name),
        }
    }
}

impl Css for FontVariantNumeric {
    fn write(&self, out: &mut String) {
        match *self {
            FontVariantNumeric::NORMAL => out.push_str("normal"),
            numeric => out.push_str(&numeric.keywords().collect::<Vec<_>>().join(" ")),
        }
    }
}

impl Css for FontStyle {
    fn write(&self, out: &mut String) {
        match self {
            FontStyle::Normal => out.push_str("normal"),
            FontStyle::Italic => out.push_str("italic"),
            FontStyle::Oblique(angle) if *angle == 14.0 => out.push_str("oblique"),
            FontStyle::Oblique(angle) => {
                out.push_str("oblique ");
                number(*angle, out);
                out.push_str("deg");
            }
        }
    }
}

impl Css for LineHeight {
    fn write(&self, out: &mut String) {
        match self {
            LineHeight::Normal => out.push_str("normal"),
            LineHeight::Number(value) => number(*value, out),
            LineHeight::Length(length) => px(*length, out),
        }
    }
}

impl Css for TextDecorationLine {
    fn write(&self, out: &mut String) {
        let lines: Vec<&str> = [
            (self.underline, "underline"),
            (self.overline, "overline"),
            (self.line_through, "line-through"),
            (self.blink, "blink"),
        ]
        .into_iter()
        .filter_map(|(is_set, name)| is_set.then_some(name))
        .collect();
        out.push_str(if lines.is_empty() { "none" } else { "" });
        out.push_str(&lines.join(" "));
    }
}

impl Css for DecorationLength {
    fn write(&self, out: &mut String) {
        match self {
            DecorationLength::Auto => out.push_str("auto"),
            DecorationLength::FromFont => out.push_str("from-font"),
            DecorationLength::Length(length) => length.write(out),
        }
    }
}

impl Css for VerticalAlign {
    fn write(&self, out: &mut String) {
        out.push_str(match self {
            VerticalAlign::Baseline => "baseline",
            VerticalAlign::Sub => "sub",
            VerticalAlign::Super => "super",
            VerticalAlign::Top => "top",
            VerticalAlign::TextTop => "text-top",
            VerticalAlign::Middle => "middle",
            VerticalAlign::Bottom => "bottom",
            VerticalAlign::TextBottom => "text-bottom",
            VerticalAlign::Length(length) => return length.write(out),
        });
    }
}

impl Css for ListStyleType {
    fn write(&self, out: &mut String) {
        match self {
            ListStyleType::None => out.push_str("none"),
            ListStyleType::Name(name) => out.push_str(name),
            ListStyleType::String(text) => {
                let _ = serialize_string(text, out);
            }
        }
    }
}

impl Css for TextEmphasisPosition {
    fn write(&self, out: &mut String) {
        out.push_str(if self.under { "under" } else { "over" });
        out.push_str(if self.left { " left" } else { " right" });
    }
}

impl Css for TextEmphasisStyle {
    fn write(&self, out: &mut String) {
        match self {
            TextEmphasisStyle::None => out.push_str("none"),
            TextEmphasisStyle::Shape { is_open, shape } => {
                let fill = if *is_open { "open" } else { "filled" };
                match shape {
                    Some(shape) if *is_open => {
                        let _ = write!(out, "{fill} {}", shape.name());
                    }
                    Some(shape) => out.push_str(shape.name()),
                    None => out.push_str(fill),
                }
            }
            TextEmphasisStyle::Text(text) => {
                let _ = serialize_string(text, out);
            }
        }
    }
}

impl Css for Quotes {
    fn write(&self, out: &mut String) {
        match self {
            Quotes::Auto => out.push_str("auto"),
            Quotes::None => out.push_str("none"),
            Quotes::Pairs(pairs) => list(pairs, " ", out),
        }
    }
}

impl Css for ContentItem {
    fn write(&self, out: &mut String) {
        match self {
            ContentItem::String(text) => {
                let _ = serialize_string(text, out);
            }
            ContentItem::Attribute(name) => {
                out.push_str("attr(");
                let _ = serialize_identifier(name, out);
                out.push(')');
            }
            ContentItem::Counter(name, style) => {
                out.push_str("counter(");
                let _ = serialize_identifier(name, out);
                if *style != ListStyleType::Name("decimal".into()) {
                    out.push_str(", ");
                    style.write(out);
                }
                out.push(')');
            }
            ContentItem::Counters(name, separator, style) => {
                out.push_str("counters(");
                let _ = serialize_identifier(name, out);
                out.push_str(", ");
                let _ = serialize_string(separator, out);
                if *style != ListStyleType::Name("decimal".into()) {
                    out.push_str(", ");
                    style.write(out);
                }
                out.push(')');
            }
            ContentItem::OpenQuote => out.push_str("open-quote"),
            ContentItem::CloseQuote => out.push_str("close-quote"),
            ContentItem::NoOpenQuote => out.push_str("no-open-quote"),
            ContentItem::NoCloseQuote => out.push_str("no-close-quote"),
            ContentItem::Url(text) => url(text, out),
        }
    }
}

impl Css for Content {
    fn write(&self, out: &mut String) {
        match self {
            Content::Normal => out.push_str("normal"),
            Content::None => out.push_str("none"),
            Content::Items(items) => list(items, " ", out),
        }
    }
}

impl<T: Css> Css for Arc<[T]> {
    fn write(&self, out: &mut String) {
        list(self, ", ", out);
    }
}

fn repeat(repeat: &(Repeat, Repeat), out: &mut String) {
    match repeat {
        (Repeat::Repeat, Repeat::NoRepeat) => out.push_str("repeat-x"),
        (Repeat::NoRepeat, Repeat::Repeat) => out.push_str("repeat-y"),
        pair => pair.write(out),
    }
}

fn write_value(value: &Value, current: Rgba, font_size: f32, out: &mut String) {
    use Value::*;
    match value {
        BorderTopColor(color)
        | BorderRightColor(color)
        | BorderBottomColor(color)
        | BorderLeftColor(color)
        | OutlineColor(color)
        | TextDecorationColor(color)
        | TextEmphasisColor(color)
        | BackgroundColor(color)
        | Color(color) => rgba(color.resolve(current), out),
        LineHeight(super::types::LineHeight::Number(number)) => px(number * font_size, out),
        BackgroundRepeat(repeats) => {
            for (index, pair) in repeats.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                repeat(pair, out);
            }
        }
        BorderTopWidth(width)
        | BorderRightWidth(width)
        | BorderBottomWidth(width)
        | BorderLeftWidth(width)
        | OutlineWidth(width)
        | OutlineOffset(width)
        | FontSize(width)
        | WordSpacing(width) => px(*width, out),
        LetterSpacing(spacing) if *spacing == 0.0 => out.push_str("normal"),
        LetterSpacing(spacing) => px(*spacing, out),
        TextUnderlineOffset(None) => out.push_str("auto"),
        TextUnderlineOffset(Some(offset)) => offset.write(out),
        Transform(transforms) => none_or_list(transforms, " ", out),
        Filter(filters) => none_or_list(filters, " ", out),
        BoxShadow(shadows) | TextShadow(shadows) => none_or_list(shadows, ", ", out),
        CounterReset(counters) | CounterIncrement(counters) | CounterSet(counters)
            if counters.is_empty() =>
        {
            out.push_str("none")
        }
        CounterReset(counters) | CounterIncrement(counters) | CounterSet(counters) => {
            for (index, (name, value)) in counters.iter().enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                let _ = serialize_identifier(name, out);
                if *value != i32::MIN {
                    let _ = write!(out, " {value}");
                }
            }
        }
        GridAutoRows(sizes) | GridAutoColumns(sizes) if sizes.is_empty() => out.push_str("auto"),
        GridAutoRows(sizes) | GridAutoColumns(sizes) => list(sizes, " ", out),
        Cursor(name) => out.push_str(name),
        LineBoxContain(true) => out.push_str("block glyphs replaced"),
        LineBoxContain(false) => out.push_str("block inline replaced"),
        Locale(None) => out.push_str("auto"),
        Locale(Some(locale)) => {
            let _ = serialize_string(locale, out);
        }
        ContainerName(names) if names.is_empty() => out.push_str("none"),
        ContainerName(names) => {
            for (index, name) in names.iter().enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                let _ = serialize_identifier(name, out);
            }
        }
        Order(order) => order.write(out),
        BorderSpacing(spacing) => {
            px(spacing.0, out);
            if spacing.1 != spacing.0 {
                out.push(' ');
                px(spacing.1, out);
            }
        }
        value => value.write_generic(out),
    }
}

macro_rules! generic_write {
    ($($variant:ident),*) => {
        impl Value {
            fn write_generic(&self, out: &mut String) {
                match self {
                    $(Value::$variant(value) => value.write(out),)*
                    _ => unreachable!(),
                }
            }
        }
    };
}

generic_write!(
    Display,
    Position,
    Float,
    Clear,
    BoxSizing,
    Top,
    Right,
    Bottom,
    Left,
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    AspectRatio,
    OverflowX,
    OverflowY,
    Visibility,
    ZIndex,
    TransformOrigin,
    Direction,
    Opacity,
    ClipPath,
    MaskImage,
    ObjectFit,
    ImageRendering,
    PointerEvents,
    UserSelect,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    BorderTopStyle,
    BorderRightStyle,
    BorderBottomStyle,
    BorderLeftStyle,
    BorderTopColor,
    BorderRightColor,
    BorderBottomColor,
    BorderLeftColor,
    BorderTopLeftRadius,
    BorderTopRightRadius,
    BorderBottomRightRadius,
    BorderBottomLeftRadius,
    OutlineStyle,
    OutlineColor,
    BackgroundColor,
    BackgroundImage,
    BackgroundPositionX,
    BackgroundPositionY,
    BackgroundSize,
    BackgroundRepeat,
    BackgroundClip,
    BackgroundOrigin,
    FlexDirection,
    FlexWrap,
    FlexGrow,
    FlexShrink,
    FlexBasis,
    AlignItems,
    AlignSelf,
    AlignContent,
    JustifyItems,
    JustifySelf,
    JustifyContent,
    RowGap,
    ColumnGap,
    GridTemplateRows,
    GridTemplateColumns,
    GridTemplateAreas,
    GridAutoFlow,
    GridRowStart,
    GridRowEnd,
    GridColumnStart,
    GridColumnEnd,
    BorderCollapse,
    TableLayout,
    Color,
    FontFamily,
    FontWeight,
    FontStyle,
    FontVariantNumeric,
    LineHeight,
    TextAlign,
    TextIndent,
    TextTransform,
    WhiteSpaceCollapse,
    TextWrapMode,
    WordBreak,
    OverflowWrap,
    Hyphens,
    LineBreak,
    WritingMode,
    TextOrientation,
    ListStyleType,
    ListStylePosition,
    ListStyleImage,
    Quotes,
    TextDecorationLine,
    TextDecorationStyle,
    TextDecorationColor,
    TextDecorationThickness,
    TextCombineUpright,
    TextEmphasisStyle,
    TextEmphasisPosition,
    ContainerType,
    TextAlignLast,
    BreakInside,
    BreakBefore,
    BreakAfter,
    VerticalAlign,
    Content
);

pub fn computed_value(style: &ComputedStyle, property: Property) -> String {
    let mut out = String::new();
    let current = style.inherited_text.color.resolve(Rgba::BLACK);
    write_value(
        &style.get(property),
        current,
        style.font.font_size,
        &mut out,
    );
    out
}
