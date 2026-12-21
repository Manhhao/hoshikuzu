use std::cell::Cell;

use cssparser::color::{parse_hash_color, parse_named_color};
use cssparser::{ParseError, Parser, Token, match_ignore_ascii_case};

pub type Error = ParseError<()>;

pub fn invalid() -> Error {
    ParseError::custom(())
}

pub struct Context {
    font_size: f32,
    root_font_size: f32,
    viewport: (f32, f32),
    dark: bool,
    is_read: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CssUnit {
    Number,
    Percent,
    Px,
    Em,
    Rem,
    Ex,
    Ch,
    Cap,
    Ic,
    Vw,
    Vh,
    Vmin,
    Vmax,
    Cm,
    Mm,
    Q,
    In,
    Pt,
    Pc,
    Deg,
    Rad,
    Grad,
    Turn,
}

impl CssUnit {
    fn parse(name: &str) -> Option<CssUnit> {
        Some(match_ignore_ascii_case! { name,
            "px" => CssUnit::Px,
            "em" => CssUnit::Em,
            "rem" => CssUnit::Rem,
            "ex" => CssUnit::Ex,
            "ch" => CssUnit::Ch,
            "cap" => CssUnit::Cap,
            "ic" => CssUnit::Ic,
            "vw" | "svw" | "lvw" | "dvw" => CssUnit::Vw,
            "vh" | "svh" | "lvh" | "dvh" => CssUnit::Vh,
            "vmin" => CssUnit::Vmin,
            "vmax" => CssUnit::Vmax,
            "cm" => CssUnit::Cm,
            "mm" => CssUnit::Mm,
            "q" => CssUnit::Q,
            "in" => CssUnit::In,
            "pt" => CssUnit::Pt,
            "pc" => CssUnit::Pc,
            "deg" => CssUnit::Deg,
            "rad" => CssUnit::Rad,
            "grad" => CssUnit::Grad,
            "turn" => CssUnit::Turn,
            _ => return None,
        })
    }

    fn is_angle(self) -> bool {
        matches!(
            self,
            CssUnit::Deg | CssUnit::Rad | CssUnit::Grad | CssUnit::Turn
        )
    }

    fn to_px(self, value: f32, context: &Context) -> f32 {
        value
            * match self {
                CssUnit::Px => 1.0,
                CssUnit::Em => context.font_size(),
                CssUnit::Rem => context.root_font_size(),
                CssUnit::Ex | CssUnit::Ch => context.font_size() * 0.5,
                CssUnit::Cap => context.font_size() * 0.7,
                CssUnit::Ic => context.font_size(),
                CssUnit::Vw => context.viewport().0 / 100.0,
                CssUnit::Vh => context.viewport().1 / 100.0,
                CssUnit::Vmin => context.viewport().0.min(context.viewport().1) / 100.0,
                CssUnit::Vmax => context.viewport().0.max(context.viewport().1) / 100.0,
                CssUnit::Cm => 96.0 / 2.54,
                CssUnit::Mm => 96.0 / 25.4,
                CssUnit::Q => 96.0 / 101.6,
                CssUnit::In => 96.0,
                CssUnit::Pt => 4.0 / 3.0,
                CssUnit::Pc => 16.0,
                CssUnit::Deg => 1.0,
                CssUnit::Rad => 180.0 / std::f32::consts::PI,
                CssUnit::Grad => 0.9,
                CssUnit::Turn => 360.0,
                CssUnit::Number | CssUnit::Percent => 1.0,
            }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CalcKind {
    Number,
    Length,
    Percentage,
    LengthPercentage,
    Angle,
}

impl CalcKind {
    fn combined(self, other: CalcKind) -> Option<CalcKind> {
        use CalcKind::*;
        Some(match (self, other) {
            (a, b) if a == b => a,
            (Length | Percentage | LengthPercentage, Length | Percentage | LengthPercentage) => {
                LengthPercentage
            }
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Rounding {
    Nearest,
    Up,
    Down,
    ToZero,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Calc {
    Value(f32, CssUnit),
    Sum(Vec<Calc>),
    Product(Vec<Calc>),
    Invert(Box<Calc>),
    Min(Vec<Calc>),
    Max(Vec<Calc>),
    Clamp(Box<[Calc; 3]>),
    Round(Rounding, Box<[Calc; 2]>),
    Abs(Box<Calc>),
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Sum {
    pub number: f32,
    pub length: f32,
    pub percentage: f32,
    pub angle: f32,
    pub has_percentage: bool,
}

impl Sum {
    fn is_number(&self) -> bool {
        self.length == 0.0 && self.angle == 0.0 && !self.has_percentage
    }

    fn scalar(&self) -> f32 {
        self.number + self.length + self.percentage + self.angle
    }

    fn scaled(self, factor: f32) -> Sum {
        Sum {
            number: self.number * factor,
            length: self.length * factor,
            percentage: self.percentage * factor,
            angle: self.angle * factor,
            ..self
        }
    }

    fn of(kind: CalcKind, value: f32) -> Sum {
        match kind {
            CalcKind::Number => Sum {
                number: value,
                ..Sum::default()
            },
            CalcKind::Angle => Sum {
                angle: value,
                ..Sum::default()
            },
            CalcKind::Percentage => Sum {
                percentage: value,
                has_percentage: true,
                ..Sum::default()
            },
            CalcKind::Length | CalcKind::LengthPercentage => Sum {
                length: value,
                ..Sum::default()
            },
        }
    }
}

impl Calc {
    pub fn parse<'i>(input: &mut Parser<'i>) -> Result<Calc, Error> {
        match input.next()?.clone() {
            Token::Number { value, .. } => Ok(Calc::Value(value, CssUnit::Number)),
            Token::Percentage { unit_value, .. } => {
                Ok(Calc::Value(unit_value * 100.0, CssUnit::Percent))
            }
            Token::Dimension { value, unit, .. } => CssUnit::parse(&unit)
                .map(|unit| Calc::Value(value, unit))
                .ok_or_else(invalid),
            Token::Function(name) if is_math_function(&name) => {
                input.parse_nested_block(|input| Calc::parse_function(&name, input))
            }
            _ => Err(invalid()),
        }
    }

    fn parse_function<'i>(name: &str, input: &mut Parser<'i>) -> Result<Calc, Error> {
        let arguments = |input: &mut Parser<'i>| input.parse_comma_separated(Calc::parse_sum);
        Ok(match_ignore_ascii_case! { name,
            "calc" | "-webkit-calc" => Calc::parse_sum(input)?,
            "min" => Calc::Min(arguments(input)?),
            "max" => Calc::Max(arguments(input)?),
            "clamp" => {
                let [low, value, high]: [Calc; 3] =
                    arguments(input)?.try_into().map_err(|_| invalid())?;
                Calc::Clamp(Box::new([low, value, high]))
            },
            "round" => {
                let rounding = input
                    .try_parse(|input| {
                        let rounding = match_ignore_ascii_case! { input.expect_ident()?,
                            "nearest" => Rounding::Nearest,
                            "up" => Rounding::Up,
                            "down" => Rounding::Down,
                            "to-zero" => Rounding::ToZero,
                            _ => return Err(invalid()),
                        };
                        input.expect_comma()?;
                        Ok::<_, Error>(rounding)
                    })
                    .unwrap_or(Rounding::Nearest);
                let mut values = arguments(input)?;
                let step = if values.len() == 2 { values.pop().unwrap() } else { Calc::Value(1.0, CssUnit::Number) };
                let value = values.pop().filter(|_| values.is_empty()).ok_or_else(invalid)?;
                Calc::Round(rounding, Box::new([value, step]))
            },
            "abs" => Calc::Abs(Box::new(Calc::parse_sum(input)?)),
            _ => return Err(invalid()),
        })
    }

    fn parse_sum<'i>(input: &mut Parser<'i>) -> Result<Calc, Error> {
        let mut terms = vec![Calc::parse_product(input)?];

        while !input.is_exhausted() {
            if !matches!(input.next_including_whitespace()?, Token::WhiteSpace(_)) {
                return Err(invalid());
            }
            if input.is_exhausted() {
                break;
            }
            let negate = match input.next()? {
                Token::Delim('+') => false,
                Token::Delim('-') => true,
                _ => return Err(invalid()),
            };
            input.expect_whitespace()?;

            let term = Calc::parse_product(input)?;
            terms.push(if negate {
                Calc::Product(vec![Calc::Value(-1.0, CssUnit::Number), term])
            } else {
                term
            });
        }

        Ok(if terms.len() == 1 {
            terms.pop().unwrap()
        } else {
            Calc::Sum(terms)
        })
    }

    fn parse_product<'i>(input: &mut Parser<'i>) -> Result<Calc, Error> {
        let mut factors = vec![Calc::parse_factor(input)?];

        loop {
            let state = input.state();
            match input.next() {
                Ok(Token::Delim('*')) => factors.push(Calc::parse_factor(input)?),
                Ok(Token::Delim('/')) => {
                    factors.push(Calc::Invert(Box::new(Calc::parse_factor(input)?)))
                }
                _ => {
                    input.reset(&state);
                    break;
                }
            }
        }

        Ok(if factors.len() == 1 {
            factors.pop().unwrap()
        } else {
            Calc::Product(factors)
        })
    }

    fn parse_factor<'i>(input: &mut Parser<'i>) -> Result<Calc, Error> {
        if input
            .try_parse(|input| input.expect_parenthesis_block())
            .is_ok()
        {
            return input.parse_nested_block(Calc::parse_sum);
        }

        let state = input.state();
        if let Ok(Token::Ident(name)) = input.next() {
            let value = match_ignore_ascii_case! { name,
                "pi" => Some(std::f32::consts::PI),
                "e" => Some(std::f32::consts::E),
                "infinity" => Some(f32::INFINITY),
                "-infinity" => Some(f32::NEG_INFINITY),
                _ => None,
            };
            if let Some(value) = value {
                return Ok(Calc::Value(value, CssUnit::Number));
            }
        }
        input.reset(&state);

        Calc::parse(input)
    }

    pub fn resolve(&self, context: &Context) -> Option<Sum> {
        Some(match self {
            Calc::Value(value, unit) => match unit {
                CssUnit::Number => Sum {
                    number: *value,
                    ..Sum::default()
                },
                CssUnit::Percent => Sum {
                    percentage: *value,
                    has_percentage: true,
                    ..Sum::default()
                },
                unit if unit.is_angle() => Sum {
                    angle: unit.to_px(*value, context),
                    ..Sum::default()
                },
                unit => Sum {
                    length: unit.to_px(*value, context),
                    ..Sum::default()
                },
            },
            Calc::Sum(terms) => {
                let mut sum = Sum::default();
                for term in terms {
                    let term = term.resolve(context)?;
                    sum.number += term.number;
                    sum.length += term.length;
                    sum.percentage += term.percentage;
                    sum.angle += term.angle;
                    sum.has_percentage |= term.has_percentage;
                }
                sum
            }
            Calc::Product(factors) => {
                let mut product = Sum {
                    number: 1.0,
                    ..Sum::default()
                };
                for factor in factors {
                    let factor = factor.resolve(context)?;
                    product = match (factor.is_number(), product.is_number()) {
                        (true, _) => product.scaled(factor.number),
                        (false, true) => factor.scaled(product.number),
                        (false, false) => return None,
                    };
                }
                product
            }
            Calc::Invert(value) => {
                let value = value.resolve(context)?;
                if !value.is_number() {
                    return None;
                }
                Sum {
                    number: 1.0 / value.number,
                    ..Sum::default()
                }
            }
            Calc::Min(values) | Calc::Max(values) => {
                let resolved: Vec<Sum> = values
                    .iter()
                    .map(|value| value.resolve(context))
                    .collect::<Option<_>>()?;
                if resolved.iter().any(|value| value.has_percentage) {
                    return None;
                }
                let pick = if matches!(self, Calc::Min(_)) {
                    f32::min
                } else {
                    f32::max
                };
                let value = resolved.iter().map(Sum::scalar).reduce(pick)?;
                Sum::of(self.kind()?, value)
            }
            Calc::Clamp(values) => {
                let [low, value, high] =
                    [&values[0], &values[1], &values[2]].map(|value| value.resolve(context));
                let (low, value, high) = (low?, value?, high?);
                if low.has_percentage || value.has_percentage || high.has_percentage {
                    return None;
                }
                Sum::of(
                    self.kind()?,
                    value.scalar().min(high.scalar()).max(low.scalar()),
                )
            }
            Calc::Round(rounding, values) => {
                let value = values[0].resolve(context)?;
                let step = values[1].resolve(context)?.scalar();
                if value.has_percentage {
                    return None;
                }
                let steps = value.scalar() / step;
                let rounded = match rounding {
                    Rounding::Nearest => (steps + 0.5).floor(),
                    Rounding::Up => steps.ceil(),
                    Rounding::Down => steps.floor(),
                    Rounding::ToZero => steps.trunc(),
                };
                Sum::of(self.kind()?, rounded * step)
            }
            Calc::Abs(value) => {
                let value = value.resolve(context)?;
                if value.has_percentage {
                    return None;
                }
                Sum::of(self.kind()?, value.scalar().abs())
            }
        })
    }

    pub fn kind(&self) -> Option<CalcKind> {
        match self {
            Calc::Value(_, CssUnit::Number) => Some(CalcKind::Number),
            Calc::Value(_, CssUnit::Percent) => Some(CalcKind::Percentage),
            Calc::Value(_, unit) if unit.is_angle() => Some(CalcKind::Angle),
            Calc::Value(..) => Some(CalcKind::Length),
            Calc::Sum(terms) | Calc::Min(terms) | Calc::Max(terms) => Calc::combined(terms.iter()),
            Calc::Clamp(values) => Calc::combined(values.iter()),
            Calc::Round(_, values) => Calc::combined(values.iter()),
            Calc::Product(factors) => {
                let mut kind = CalcKind::Number;
                for factor in factors {
                    match (factor.kind()?, kind) {
                        (CalcKind::Number, _) => {}
                        (other, CalcKind::Number) => kind = other,
                        _ => return None,
                    }
                }
                Some(kind)
            }
            Calc::Invert(value) => (value.kind()? == CalcKind::Number).then_some(CalcKind::Number),
            Calc::Abs(value) => value.kind(),
        }
    }

    fn combined<'a>(mut calcs: impl Iterator<Item = &'a Calc>) -> Option<CalcKind> {
        let first = calcs.next()?.kind()?;
        calcs.try_fold(first, |kind, calc| kind.combined(calc.kind()?))
    }

    pub fn is_length_percentage(&self, percent: bool) -> bool {
        match self {
            Calc::Value(value, CssUnit::Number) => *value == 0.0,
            _ => match self.kind() {
                Some(CalcKind::Length) => true,
                Some(CalcKind::Percentage | CalcKind::LengthPercentage) => percent,
                _ => false,
            },
        }
    }

    pub fn is_number(&self) -> bool {
        self.kind() == Some(CalcKind::Number)
    }

    pub fn is_angle(&self) -> bool {
        match self {
            Calc::Value(value, CssUnit::Number) => *value == 0.0,
            _ => self.kind() == Some(CalcKind::Angle),
        }
    }

    pub fn is_negative(&self) -> bool {
        matches!(self, Calc::Value(value, _) if *value < 0.0)
    }
}

fn is_math_function(name: &str) -> bool {
    [
        "calc",
        "min",
        "max",
        "clamp",
        "round",
        "abs",
        "-webkit-calc",
    ]
    .iter()
    .any(|function| name.eq_ignore_ascii_case(function))
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
#[repr(align(8))]
pub struct LengthPercentage {
    pub length: f32,
    pub percentage: Option<f32>,
}

impl LengthPercentage {
    pub const ZERO: LengthPercentage = LengthPercentage {
        length: 0.0,
        percentage: None,
    };

    pub fn px(length: f32) -> LengthPercentage {
        LengthPercentage {
            length,
            percentage: None,
        }
    }

    pub fn percent(percentage: f32) -> LengthPercentage {
        LengthPercentage {
            length: 0.0,
            percentage: Some(percentage),
        }
    }

    pub fn resolve(&self, basis: f32) -> f32 {
        self.length + self.percentage.map_or(0.0, |p| p * basis / 100.0)
    }

    pub fn compute(calc: &Calc, context: &Context) -> LengthPercentage {
        let sum = calc.resolve(context).unwrap_or_default();
        LengthPercentage {
            length: sum.length,
            percentage: sum.has_percentage.then_some(sum.percentage),
        }
    }
}

pub fn parse_length_percentage<'i>(
    input: &mut Parser<'i>,
    percent: bool,
    negative: bool,
) -> Result<Calc, Error> {
    let calc = Calc::parse(input)?;
    if !calc.is_length_percentage(percent) || (!negative && calc.is_negative()) {
        return Err(invalid());
    }
    Ok(calc)
}

pub fn parse_number<'i>(input: &mut Parser<'i>, negative: bool) -> Result<Calc, Error> {
    let calc = Calc::parse(input)?;
    if !calc.is_number() || (!negative && calc.is_negative()) {
        return Err(invalid());
    }
    Ok(calc)
}

pub fn parse_number_or_percentage<'i>(input: &mut Parser<'i>) -> Result<f32, Error> {
    let calc = Calc::parse(input)?;
    let context = Context::detached();
    let sum = calc.resolve(&context).ok_or_else(invalid)?;
    if sum.length != 0.0 || sum.angle != 0.0 {
        return Err(invalid());
    }
    Ok(if sum.has_percentage {
        sum.percentage / 100.0
    } else {
        sum.number
    })
}

pub fn parse_angle<'i>(input: &mut Parser<'i>) -> Result<f32, Error> {
    let calc = Calc::parse(input)?;
    if !calc.is_angle() {
        return Err(invalid());
    }
    Ok(calc
        .resolve(&Context::detached())
        .map_or(0.0, |sum| sum.angle))
}

impl Context {
    pub fn new(font_size: f32, root_font_size: f32, viewport: (f32, f32), dark: bool) -> Context {
        Context {
            font_size,
            root_font_size,
            viewport,
            dark,
            is_read: Cell::new(false),
        }
    }

    pub fn detached() -> Context {
        Context::new(16.0, 16.0, (0.0, 0.0), false)
    }

    pub fn font_size(&self) -> f32 {
        self.is_read.set(true);
        self.font_size
    }

    pub fn root_font_size(&self) -> f32 {
        self.is_read.set(true);
        self.root_font_size
    }

    pub fn viewport(&self) -> (f32, f32) {
        self.is_read.set(true);
        self.viewport
    }

    pub fn dark(&self) -> bool {
        self.is_read.set(true);
        self.dark
    }

    pub fn is_read(&self) -> bool {
        self.is_read.get()
    }

    pub fn number(&self, calc: &Calc) -> f32 {
        calc.resolve(self).map_or(0.0, |sum| sum.number)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rgba {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
    pub is_legacy: bool,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba::new(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Rgba = Rgba::new(0.0, 0.0, 0.0, 1.0);

    pub const fn new(red: f32, green: f32, blue: f32, alpha: f32) -> Rgba {
        Rgba {
            red,
            green,
            blue,
            alpha,
            is_legacy: true,
        }
    }

    const fn srgb(red: f32, green: f32, blue: f32, alpha: f32) -> Rgba {
        Rgba {
            is_legacy: false,
            ..Rgba::new(red, green, blue, alpha)
        }
    }

    fn from_bytes(red: u8, green: u8, blue: u8, alpha: f32) -> Rgba {
        Rgba::new(
            red as f32 / 255.0,
            green as f32 / 255.0,
            blue as f32 / 255.0,
            alpha,
        )
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Color {
    Rgba(Rgba),
    CurrentColor,
    LightDark(Box<[Color; 2]>),
    Mix(Box<[(Color, Option<f32>); 2]>),
}

impl Color {
    pub fn parse<'i>(input: &mut Parser<'i>) -> Result<Color, Error> {
        let failed = || invalid();
        match input.next()?.clone() {
            Token::Hash(value) | Token::IDHash(value) => parse_hash_color(value.as_bytes())
                .map(|(red, green, blue, alpha)| {
                    Color::Rgba(Rgba::from_bytes(red, green, blue, alpha))
                })
                .map_err(|_| failed()),
            Token::Ident(name) => {
                if name.eq_ignore_ascii_case("currentcolor") {
                    return Ok(Color::CurrentColor);
                }
                if name.eq_ignore_ascii_case("transparent") {
                    return Ok(Color::Rgba(Rgba::TRANSPARENT));
                }
                if let Some(rgba) = system_color(&name) {
                    return Ok(Color::Rgba(rgba));
                }
                parse_named_color(&name)
                    .map(|(red, green, blue)| Color::Rgba(Rgba::from_bytes(red, green, blue, 1.0)))
                    .map_err(|_| failed())
            }
            Token::Function(name) => {
                input.parse_nested_block(|input| parse_color_function(&name, input))
            }
            _ => Err(failed()),
        }
    }

    pub fn compute(&self, context: &Context) -> Color {
        match self {
            Color::LightDark(colors) => colors[context.dark() as usize].compute(context),
            Color::Mix(colors) => {
                let [(first, first_amount), (second, second_amount)] = &**colors;
                match (first.compute(context), second.compute(context)) {
                    (Color::Rgba(first), Color::Rgba(second)) => {
                        Color::Rgba(mix(first, *first_amount, second, *second_amount))
                    }
                    (first, second) => {
                        Color::Mix(Box::new([(first, *first_amount), (second, *second_amount)]))
                    }
                }
            }
            color => color.clone(),
        }
    }

    pub fn resolve(&self, current: Rgba) -> Rgba {
        match self {
            Color::Rgba(rgba) => *rgba,
            Color::CurrentColor => current,
            Color::LightDark(colors) => colors[0].resolve(current),
            Color::Mix(colors) => {
                let [(first, first_amount), (second, second_amount)] = &**colors;
                mix(
                    first.resolve(current),
                    *first_amount,
                    second.resolve(current),
                    *second_amount,
                )
            }
        }
    }
}

fn mix(first: Rgba, first_amount: Option<f32>, second: Rgba, second_amount: Option<f32>) -> Rgba {
    let (first_amount, second_amount) = match (first_amount, second_amount) {
        (None, None) => (0.5, 0.5),
        (Some(first), None) => (first, 1.0 - first),
        (None, Some(second)) => (1.0 - second, second),
        (Some(first), Some(second)) => (first, second),
    };
    let total = first_amount + second_amount;
    let scale = total.min(1.0);
    let (first_amount, second_amount) = (first_amount / total, second_amount / total);

    let alpha = first.alpha * first_amount + second.alpha * second_amount;
    let channel = |a: f32, b: f32| {
        if alpha == 0.0 {
            0.0
        } else {
            (a * first.alpha * first_amount + b * second.alpha * second_amount) / alpha
        }
    };

    Rgba::srgb(
        channel(first.red, second.red),
        channel(first.green, second.green),
        channel(first.blue, second.blue),
        alpha * scale,
    )
}

fn system_color(name: &str) -> Option<Rgba> {
    Some(match_ignore_ascii_case! { name,
        "canvas" | "window" => Rgba::new(1.0, 1.0, 1.0, 1.0),
        "canvastext" | "windowtext" | "buttontext" | "fieldtext" => Rgba::BLACK,
        "linktext" | "-webkit-link" => Rgba::from_bytes(0, 0, 238, 1.0),
        "-reader-text" => Rgba::from_bytes(255, 255, 255, 0.0),
        "graytext" => Rgba::from_bytes(109, 109, 109, 1.0),
        _ => return None,
    })
}

fn parse_alpha<'i>(input: &mut Parser<'i>, legacy: bool) -> Result<f32, Error> {
    if input.is_exhausted() {
        return Ok(1.0);
    }
    if legacy {
        input.expect_comma()?;
    } else {
        input.expect_delim('/')?;
    }
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(0.0);
    }
    Ok(parse_number_or_percentage(input)?.clamp(0.0, 1.0))
}

fn parse_component<'i>(input: &mut Parser<'i>, percent_scale: f32) -> Result<f32, Error> {
    if input
        .try_parse(|input| input.expect_ident_matching("none"))
        .is_ok()
    {
        return Ok(0.0);
    }
    let calc = Calc::parse(input)?;
    let sum = calc.resolve(&Context::detached()).ok_or_else(invalid)?;
    Ok(if sum.has_percentage {
        sum.percentage / 100.0 * percent_scale
    } else {
        sum.number + sum.angle
    })
}

fn parse_color_function<'i>(name: &str, input: &mut Parser<'i>) -> Result<Color, Error> {
    let rgba = match_ignore_ascii_case! { name,
        "rgb" | "rgba" => {
            let red = parse_component(input, 255.0)?;
            let legacy = input.try_parse(|input| input.expect_comma()).is_ok();
            let green = parse_component(input, 255.0)?;
            if legacy {
                input.expect_comma()?;
            }
            let blue = parse_component(input, 255.0)?;
            let alpha = parse_alpha(input, legacy)?;
            let byte = |value: f32| value.round().clamp(0.0, 255.0) / 255.0;
            Rgba::new(byte(red), byte(green), byte(blue), alpha)
        },
        "hsl" | "hsla" => {
            let hue = parse_component(input, 1.0)?;
            let legacy = input.try_parse(|input| input.expect_comma()).is_ok();
            let saturation = parse_component(input, 100.0)?;
            if legacy {
                input.expect_comma()?;
            }
            let lightness = parse_component(input, 100.0)?;
            let alpha = parse_alpha(input, legacy)?;
            hsl(hue, saturation / 100.0, lightness / 100.0, alpha)
        },
        "oklch" => {
            let lightness = parse_component(input, 1.0)?;
            let chroma = parse_component(input, 0.4)?;
            let hue = parse_component(input, 1.0)?.to_radians();
            let alpha = parse_alpha(input, false)?;
            oklab(lightness, chroma * hue.cos(), chroma * hue.sin(), alpha)
        },
        "oklab" => {
            let lightness = parse_component(input, 1.0)?;
            let a = parse_component(input, 0.4)?;
            let b = parse_component(input, 0.4)?;
            let alpha = parse_alpha(input, false)?;
            oklab(lightness, a, b, alpha)
        },
        "color" => {
            input.expect_ident_matching("srgb")?;
            let red = parse_component(input, 1.0)?;
            let green = parse_component(input, 1.0)?;
            let blue = parse_component(input, 1.0)?;
            Rgba::srgb(red, green, blue, parse_alpha(input, false)?)
        },
        "light-dark" => {
            let light = Color::parse(input)?;
            input.expect_comma()?;
            let dark = Color::parse(input)?;
            return Ok(Color::LightDark(Box::new([light, dark])));
        },
        "color-mix" => {
            input.expect_ident_matching("in")?;
            input.expect_ident_matching("srgb")?;
            input.expect_comma()?;
            let part = |input: &mut Parser<'i>| -> Result<(Color, Option<f32>), Error> {
                let amount = input.try_parse(|input| input.expect_percentage()).ok();
                let color = Color::parse(input)?;
                let amount = amount.or(input.try_parse(|input| input.expect_percentage()).ok());
                Ok((color, amount))
            };
            let first = part(input)?;
            input.expect_comma()?;
            let second = part(input)?;
            return Ok(Color::Mix(Box::new([first, second])));
        },
        _ => return Err(invalid()),
    };
    input.expect_exhausted()?;
    Ok(Color::Rgba(rgba))
}

fn hsl(hue: f32, saturation: f32, lightness: f32, alpha: f32) -> Rgba {
    let hue = hue.rem_euclid(360.0);
    let channel = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        let a = saturation.clamp(0.0, 1.0) * lightness.min(1.0 - lightness);
        lightness - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    Rgba::new(channel(0.0), channel(8.0), channel(4.0), alpha)
}

fn oklab(lightness: f32, a: f32, b: f32, alpha: f32) -> Rgba {
    let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);

    let gamma = |linear: f32| {
        if linear.abs() <= 0.003_130_8 {
            12.92 * linear
        } else {
            linear.signum() * (1.055 * linear.abs().powf(1.0 / 2.4) - 0.055)
        }
    };

    Rgba::new(
        gamma(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        gamma(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s),
        gamma(-0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s),
        alpha,
    )
}
