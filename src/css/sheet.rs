use std::ops::Range;
use std::sync::Arc;

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, Delimiter, ParseError, Parser, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, Token,
    match_ignore_ascii_case, parse_important,
};
use rustc_hash::FxHashMap;
use selectors::attr::{AttrSelectorOperator, ParsedCaseSensitivity};
use selectors::parser::{Component, ParseRelative, Selector, SelectorList, SelectorParseErrorKind};

use super::properties::{Declaration, is_property, parse_declaration};
#[cfg(feature = "tools")]
use super::selectors::PseudoElement;
use super::selectors::{Impl, SelectorParser};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Origin {
    UserAgent,
    Author,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Device {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub dark: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Comparison {
    Less,
    LessOrEqual,
    Equal,
    GreaterOrEqual,
    Greater,
}

impl Comparison {
    fn flipped(self) -> Comparison {
        match self {
            Comparison::Less => Comparison::Greater,
            Comparison::LessOrEqual => Comparison::GreaterOrEqual,
            Comparison::Equal => Comparison::Equal,
            Comparison::GreaterOrEqual => Comparison::LessOrEqual,
            Comparison::Greater => Comparison::Less,
        }
    }

    fn holds(self, value: f32, limit: f32) -> bool {
        match self {
            Comparison::Less => value < limit,
            Comparison::LessOrEqual => value <= limit,
            Comparison::Equal => value == limit,
            Comparison::GreaterOrEqual => value >= limit,
            Comparison::Greater => value > limit,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Limit {
    value: f32,
    em: f32,
}

impl Limit {
    fn resolve(self, font_size: f32) -> f32 {
        self.value + self.em * font_size
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Feature {
    Width(Comparison, Limit),
    Height(Comparison, Limit),
    AspectRatio(Comparison, Limit),
    ColorScheme(bool),
    Orientation(bool),
    Hover(bool),
    Pointer(bool),
    ForcedColors(bool),
    ReducedMotion(bool),
    Unknown,
}

impl Feature {
    fn matches(&self, device: &Device, font_size: f32) -> bool {
        match *self {
            Feature::Width(comparison, limit) => {
                comparison.holds(device.width, limit.resolve(font_size))
            }
            Feature::Height(comparison, limit) => {
                comparison.holds(device.height, limit.resolve(font_size))
            }
            Feature::AspectRatio(comparison, limit) => {
                comparison.holds(device.width / device.height, limit.resolve(font_size))
            }
            Feature::ColorScheme(dark) => dark == device.dark,
            Feature::Orientation(portrait) => portrait == (device.height >= device.width),
            Feature::Hover(hover) => !hover,
            Feature::Pointer(fine) => !fine,
            Feature::ForcedColors(active) => !active,
            Feature::ReducedMotion(reduce) => !reduce,
            Feature::Unknown => false,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Condition {
    Feature(Feature),
    Not(Box<Condition>),
    And(Vec<Condition>),
    Or(Vec<Condition>),
}

impl Condition {
    fn matches(&self, device: &Device, font_size: f32) -> bool {
        match self {
            Condition::Feature(feature) => feature.matches(device, font_size),
            Condition::Not(condition) => !condition.matches(device, font_size),
            Condition::And(conditions) => conditions
                .iter()
                .all(|condition| condition.matches(device, font_size)),
            Condition::Or(conditions) => conditions
                .iter()
                .any(|condition| condition.matches(device, font_size)),
        }
    }

    fn parse(input: &mut Parser, allows_or: bool) -> Result<Condition, ParseError<()>> {
        if input
            .try_parse(|input| input.expect_ident_matching("not"))
            .is_ok()
        {
            return Ok(Condition::Not(Box::new(Condition::parse_in_parens(input)?)));
        }
        let first = Condition::parse_in_parens(input)?;
        let mut conditions = vec![first];
        let mut is_or = None;
        loop {
            let word = input.try_parse(|input| {
                let ident = input.expect_ident()?;
                match_ignore_ascii_case! { ident,
                    "and" => Ok(false),
                    "or" if allows_or => Ok(true),
                    _ => Err(ParseError::<()>::custom(())),
                }
            });
            let Ok(word) = word else { break };
            if is_or.is_some_and(|is_or| is_or != word) {
                return Err(ParseError::custom(()));
            }
            is_or = Some(word);
            conditions.push(Condition::parse_in_parens(input)?);
        }
        Ok(match (conditions.len(), is_or) {
            (1, _) => conditions.pop().unwrap(),
            (_, Some(true)) => Condition::Or(conditions),
            _ => Condition::And(conditions),
        })
    }

    fn parse_in_parens(input: &mut Parser) -> Result<Condition, ParseError<()>> {
        input.expect_parenthesis_block()?;
        input.parse_nested_block(|input| {
            if let Ok(condition) = input.try_parse(|input| Condition::parse(input, true)) {
                return Ok(condition);
            }
            if let Ok(condition) = input.try_parse(parse_range) {
                return Ok(condition);
            }
            Ok(Condition::Feature(
                input.try_parse(parse_feature).unwrap_or_else(|_| {
                    while input.next().is_ok() {}
                    Feature::Unknown
                }),
            ))
        })
    }
}

fn parse_media_length(input: &mut Parser) -> Result<Limit, ParseError<()>> {
    let px = |value| Limit { value, em: 0.0 };
    Ok(match input.next()?.clone() {
        Token::Dimension { value, unit, .. } => match_ignore_ascii_case! { &unit,
            "px" => px(value),
            "em" => Limit { value: 0.0, em: value },
            "rem" => px(value * 16.0),
            _ => return Err(ParseError::custom(())),
        },
        Token::Number { value: 0.0, .. } => px(0.0),
        Token::Number { value, .. } => {
            input.expect_delim('/')?;
            px(value / input.expect_number()?)
        }
        _ => return Err(ParseError::custom(())),
    })
}

fn parse_comparison(input: &mut Parser) -> Result<Comparison, ParseError<()>> {
    let first = match input.next()? {
        Token::Delim('<') => Comparison::Less,
        Token::Delim('>') => Comparison::Greater,
        Token::Delim('=') => return Ok(Comparison::Equal),
        _ => return Err(ParseError::custom(())),
    };
    let state = input.state();
    if matches!(input.next_including_whitespace(), Ok(Token::Delim('='))) {
        return Ok(match first {
            Comparison::Less => Comparison::LessOrEqual,
            _ => Comparison::GreaterOrEqual,
        });
    }
    input.reset(&state);
    Ok(first)
}

fn ranged(name: &str, comparison: Comparison, limit: Limit) -> Feature {
    match name {
        "width" => Feature::Width(comparison, limit),
        "height" => Feature::Height(comparison, limit),
        "aspect-ratio" => Feature::AspectRatio(comparison, limit),
        _ => Feature::Unknown,
    }
}

fn parse_range(input: &mut Parser) -> Result<Condition, ParseError<()>> {
    let limit = parse_media_length(input)?;
    let comparison = parse_comparison(input)?.flipped();
    let name = input.expect_ident()?.to_ascii_lowercase();
    let first = Condition::Feature(ranged(&name, comparison, limit));
    if input.is_exhausted() {
        return Ok(first);
    }
    let comparison = parse_comparison(input)?;
    let limit = parse_media_length(input)?;
    Ok(Condition::And(vec![
        first,
        Condition::Feature(ranged(&name, comparison, limit)),
    ]))
}

fn parse_feature(input: &mut Parser) -> Result<Feature, ParseError<()>> {
    let name = input.expect_ident()?.to_ascii_lowercase();
    if input.is_exhausted() {
        return Ok(match name.as_str() {
            "hover" | "any-hover" => Feature::Hover(true),
            "pointer" | "any-pointer" => Feature::Pointer(true),
            "color" => Feature::Width(
                Comparison::GreaterOrEqual,
                Limit {
                    value: 0.0,
                    em: 0.0,
                },
            ),
            _ => Feature::Unknown,
        });
    }
    if let Ok(comparison) = input.try_parse(parse_comparison) {
        return Ok(ranged(&name, comparison, parse_media_length(input)?));
    }
    input.expect_colon()?;
    let (prefix, base) = match name.split_once('-') {
        Some(("min" | "max", base)) => (Some(name.starts_with("min")), base),
        _ => (None, name.as_str()),
    };
    if matches!(base, "width" | "height" | "aspect-ratio") {
        let limit = parse_media_length(input)?;
        let comparison = match prefix {
            Some(true) => Comparison::GreaterOrEqual,
            Some(false) => Comparison::LessOrEqual,
            None => Comparison::Equal,
        };
        return Ok(ranged(base, comparison, limit));
    }
    let value = input.expect_ident()?.to_ascii_lowercase();
    Ok(match (name.as_str(), value.as_str()) {
        ("prefers-color-scheme", "dark") => Feature::ColorScheme(true),
        ("prefers-color-scheme", "light") => Feature::ColorScheme(false),
        ("orientation", "portrait") => Feature::Orientation(true),
        ("orientation", "landscape") => Feature::Orientation(false),
        ("hover" | "any-hover", "hover") => Feature::Hover(true),
        ("hover" | "any-hover", "none") => Feature::Hover(false),
        ("pointer" | "any-pointer", "fine") => Feature::Pointer(true),
        ("pointer" | "any-pointer", "coarse" | "none") => Feature::Pointer(false),
        ("forced-colors", "active") => Feature::ForcedColors(true),
        ("forced-colors", "none") => Feature::ForcedColors(false),
        ("prefers-reduced-motion", "reduce") => Feature::ReducedMotion(true),
        ("prefers-reduced-motion", "no-preference") => Feature::ReducedMotion(false),
        _ => Feature::Unknown,
    })
}

#[derive(Clone, PartialEq, Debug)]
pub struct MediaQuery {
    is_negated: bool,
    matches_type: bool,
    condition: Option<Condition>,
}

impl MediaQuery {
    fn parse(input: &mut Parser) -> Result<MediaQuery, ParseError<()>> {
        if let Ok(condition) = input.try_parse(|input| Condition::parse(input, true)) {
            return Ok(MediaQuery {
                is_negated: false,
                matches_type: true,
                condition: Some(condition),
            });
        }
        let is_negated = input
            .try_parse(|input| input.expect_ident_matching("not"))
            .is_ok();
        if !is_negated {
            let _ = input.try_parse(|input| input.expect_ident_matching("only"));
        }
        let media_type = input.expect_ident()?.to_ascii_lowercase();
        let matches_type = matches!(media_type.as_str(), "all" | "screen");
        let condition = match input.try_parse(|input| input.expect_ident_matching("and")) {
            Ok(()) => Some(Condition::parse(input, false)?),
            Err(_) => None,
        };
        Ok(MediaQuery {
            is_negated,
            matches_type,
            condition,
        })
    }

    fn matches(&self, device: &Device) -> bool {
        let matches = self.matches_type
            && self
                .condition
                .as_ref()
                .is_none_or(|condition| condition.matches(device, 16.0));
        matches != self.is_negated
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct MediaList(Vec<MediaQuery>);

impl MediaList {
    pub fn parse(text: &str) -> MediaList {
        let mut input = Parser::new(text);
        MediaList(input.parse_comma_separated_ignoring_errors(|input| {
            MediaQuery::parse(input).or_else(|_| {
                while input.next().is_ok() {}
                Ok::<_, ParseError<()>>(MediaQuery {
                    is_negated: false,
                    matches_type: false,
                    condition: None,
                })
            })
        }))
    }

    pub fn matches(&self, device: &Device) -> bool {
        self.0.is_empty() || self.0.iter().any(|query| query.matches(device))
    }
}

#[derive(Debug)]
pub struct ContainerQuery {
    name: Option<String>,
    condition: Condition,
}

impl ContainerQuery {
    fn parse(text: &str) -> Option<ContainerQuery> {
        let mut input = Parser::new(text);
        let name = input
            .try_parse(|input| {
                let name = input.expect_ident_cloned()?;
                match_ignore_ascii_case! { &name,
                    "not" | "and" | "or" | "none" => Err(ParseError::<()>::custom(())),
                    _ => Ok(name.to_string()),
                }
            })
            .ok();
        let condition = Condition::parse(&mut input, true).ok()?;
        input.expect_exhausted().ok()?;
        Some(ContainerQuery { name, condition })
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn matches(&self, (width, height): (f32, f32), font_size: f32, dark: bool) -> bool {
        let device = Device {
            width,
            height,
            scale: 1.0,
            dark,
        };
        self.condition.matches(&device, font_size)
    }
}

#[derive(Debug)]
pub struct Rule {
    pub selectors: SelectorList<Impl>,
    pub declarations: Vec<(Declaration, bool)>,
    pub media: Vec<Arc<MediaList>>,
    pub containers: Vec<Arc<ContainerQuery>>,
}

#[derive(Debug, Default)]
pub struct Sheet {
    pub rules: Vec<Rule>,
    pub imports: Vec<String>,
    pub font_faces: Vec<FontFace>,
}

pub struct SourceDeclaration<'a> {
    pub name: &'a str,
    pub value: &'a str,
    pub important: bool,
    pub parsed: Range<usize>,
}

pub struct RuleSource<'a> {
    pub selectors: &'a str,
    pub starts_line: bool,
    pub source: Vec<SourceDeclaration<'a>>,
    pub declarations: &'a mut Vec<(Declaration, bool)>,
}

impl Sheet {
    pub fn parse(text: &str) -> Sheet {
        Sheet::parse_with(text, None)
    }

    pub fn parse_with(text: &str, adjust: Option<&mut dyn FnMut(RuleSource)>) -> Sheet {
        let mut sheet = Sheet::default();
        let mut input = Parser::new(text);
        let mut parsed = ParsedDeclarations::default();
        let mut body = Body {
            text,
            rules: &mut sheet.rules,
            imports: &mut sheet.imports,
            font_faces: &mut sheet.font_faces,
            parsed: &mut parsed,
            adjust: adjust.map(|adjust| &mut *adjust as &mut dyn FnMut(RuleSource)),
            source: None,
            parent: None,
            media: Vec::new(),
            containers: Vec::new(),
            group: None,
        };
        for _ in StyleSheetParser::new(&mut input, &mut body) {}
        sheet
    }
}

pub fn parse_declarations(text: &str) -> Vec<(Declaration, bool)> {
    let mut rules = vec![Rule {
        selectors: SelectorList::parse(&SelectorParser, &mut Parser::new("*"), ParseRelative::No)
            .unwrap(),
        declarations: Vec::new(),
        media: Vec::new(),
        containers: Vec::new(),
    }];
    let mut input = Parser::new(text);
    let mut parsed = ParsedDeclarations::default();
    let (mut imports, mut font_faces) = (Vec::new(), Vec::new());
    let mut body = Body {
        text,
        rules: &mut rules,
        imports: &mut imports,
        font_faces: &mut font_faces,
        parsed: &mut parsed,
        adjust: None,
        source: None,
        parent: None,
        media: Vec::new(),
        containers: Vec::new(),
        group: Some(0),
    };
    for _ in RuleBodyParser::new(&mut input, &mut body) {}
    rules.swap_remove(0).declarations
}

type ParsedDeclarations = FxHashMap<Box<str>, FxHashMap<Box<str>, Option<Vec<Declaration>>>>;

type SourceRanges = Vec<(Range<usize>, Range<usize>, bool, Range<usize>)>;

struct Body<'a> {
    text: &'a str,
    rules: &'a mut Vec<Rule>,
    imports: &'a mut Vec<String>,
    font_faces: &'a mut Vec<FontFace>,
    parsed: &'a mut ParsedDeclarations,
    adjust: Option<&'a mut dyn FnMut(RuleSource)>,
    source: Option<&'a mut SourceRanges>,
    parent: Option<SelectorList<Impl>>,
    media: Vec<Arc<MediaList>>,
    containers: Vec<Arc<ContainerQuery>>,
    group: Option<usize>,
}

impl Body<'_> {
    fn is_top_level(&self) -> bool {
        self.parent.is_none() && self.media.is_empty() && self.containers.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_block(
        &mut self,
        input: &mut Parser,
        parent: Option<SelectorList<Impl>>,
        media: Vec<Arc<MediaList>>,
        containers: Vec<Arc<ContainerQuery>>,
        group: Option<usize>,
        source: Option<&mut SourceRanges>,
    ) {
        let mut body = Body {
            text: self.text,
            rules: self.rules,
            imports: self.imports,
            font_faces: self.font_faces,
            parsed: self.parsed,
            adjust: None,
            source,
            parent,
            media,
            containers,
            group,
        };
        for _ in RuleBodyParser::new(input, &mut body) {}
    }
}

pub enum Prelude {
    Media(Arc<MediaList>),
    Container(Arc<ContainerQuery>),
    Import(String),
    FontFace,
    Ignored,
}

impl<'i> AtRuleParser<'i> for Body<'_> {
    type Prelude = Prelude;
    type AtRule = ();
    type Error = ();

    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
    ) -> Result<Prelude, ParseError<()>> {
        if name.eq_ignore_ascii_case("import")
            && let Ok(url) =
                input.try_parse(|input| input.expect_url_or_string().map(|url| url.to_string()))
        {
            while input.next().is_ok() {}
            return Ok(Prelude::Import(url));
        }
        let start = input.position();
        while input.next().is_ok() {}
        let text = input.slice_from(start);
        Ok(if name.eq_ignore_ascii_case("font-face") {
            Prelude::FontFace
        } else if name.eq_ignore_ascii_case("media") {
            Prelude::Media(Arc::new(MediaList::parse(text)))
        } else if name.eq_ignore_ascii_case("container") {
            ContainerQuery::parse(text).map_or(Prelude::Ignored, |query| {
                Prelude::Container(Arc::new(query))
            })
        } else {
            Prelude::Ignored
        })
    }

    fn rule_without_block(&mut self, prelude: Prelude, _: &ParserState) -> Result<(), ()> {
        if let (Prelude::Import(url), true) = (prelude, self.is_top_level()) {
            self.imports.push(url);
        }
        Ok(())
    }

    fn parse_block(
        &mut self,
        prelude: Prelude,
        _: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<(), ParseError<()>> {
        let (mut media, mut containers) = (self.media.clone(), self.containers.clone());
        match prelude {
            Prelude::Media(query) => media.push(query),
            Prelude::Container(query) => containers.push(query),
            Prelude::FontFace => {
                if self.is_top_level() {
                    self.font_faces.extend(font_face(input));
                }
                return Ok(());
            }
            Prelude::Import(_) | Prelude::Ignored => return Ok(()),
        }
        self.group = None;
        self.parse_block(input, self.parent.clone(), media, containers, None, None);
        Ok(())
    }
}

impl<'i> QualifiedRuleParser<'i> for Body<'_> {
    type Prelude = SelectorList<Impl>;
    type QualifiedRule = ();
    type Error = ();

    fn parse_prelude(
        &mut self,
        input: &mut Parser<'i>,
    ) -> Result<SelectorList<Impl>, ParseError<()>> {
        let relative = if self.parent.is_some() {
            ParseRelative::ForNesting
        } else {
            ParseRelative::No
        };
        let selectors = SelectorList::parse(&SelectorParser, input, relative)
            .map_err(|_: ParseError<SelectorParseErrorKind>| ParseError::custom(()))?;
        Ok(match &self.parent {
            Some(parent) => selectors.replace_parent_selector(parent),
            None => selectors,
        })
    }

    fn parse_block(
        &mut self,
        selectors: SelectorList<Impl>,
        state: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<(), ParseError<()>> {
        self.group = None;
        let index = self.rules.len();
        self.rules.push(Rule {
            selectors: selectors.clone(),
            declarations: Vec::new(),
            media: self.media.clone(),
            containers: self.containers.clone(),
        });
        let adjusts = self.adjust.is_some() && self.is_top_level();
        let block = input.position().byte_index();
        let mut source = SourceRanges::new();
        self.parse_block(
            input,
            Some(selectors),
            self.media.clone(),
            self.containers.clone(),
            Some(index),
            adjusts.then_some(&mut source),
        );
        if let (true, Some(adjust)) = (adjusts, self.adjust.as_mut()) {
            let text = self.text;
            let start = state.position().byte_index();
            adjust(RuleSource {
                selectors: text[start..block.saturating_sub(1)].trim(),
                starts_line: starts_line(&text[..start]),
                source: source
                    .into_iter()
                    .map(|(name, value, important, parsed)| SourceDeclaration {
                        name: &text[name],
                        value: &text[value],
                        important,
                        parsed,
                    })
                    .collect(),
                declarations: &mut self.rules[index].declarations,
            });
        }
        Ok(())
    }
}

impl<'i> DeclarationParser<'i> for Body<'_> {
    type Declaration = ();
    type Error = ();

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        _: &ParserState,
    ) -> Result<(), ParseError<()>> {
        let by_text = match self.parsed.get_mut(&*name) {
            Some(by_text) => by_text,
            None if is_property(&name) => self.parsed.entry(Box::from(&*name)).or_default(),
            None => return Err(ParseError::custom(())),
        };
        let start = input.position();
        input.parse_until_before(Delimiter::Bang, |input| {
            while input.next().is_ok() {}
            Ok::<_, ParseError<()>>(())
        })?;
        let text = input.slice_from(start);
        let important = input.try_parse(parse_important).is_ok();
        input.expect_exhausted()?;

        if !by_text.contains_key(text) {
            by_text.insert(text.into(), parse_declaration(&name, text));
        }
        let declarations = &by_text[text];
        if let Some(source) = self.source.as_mut() {
            let value_start = start.byte_index();
            let name_end = self.text[..value_start]
                .rfind(':')
                .map_or(value_start, |colon| self.text[..colon].trim_end().len());
            let count = self
                .group
                .map_or(0, |group| self.rules[group].declarations.len());
            let added = declarations.as_ref().map_or(0, Vec::len);
            source.push((
                name_end.saturating_sub(name.len())..name_end,
                value_start..value_start + text.len(),
                important,
                count..count + added,
            ));
        }
        let declarations = declarations.as_ref().ok_or(ParseError::custom(()))?;
        let group = match self.group {
            Some(group) => group,
            None => {
                let selectors = self.parent.clone().ok_or(ParseError::custom(()))?;
                self.rules.push(Rule {
                    selectors,
                    declarations: Vec::new(),
                    media: self.media.clone(),
                    containers: self.containers.clone(),
                });
                self.group = Some(self.rules.len() - 1);
                self.rules.len() - 1
            }
        };
        self.rules[group].declarations.extend(
            declarations
                .iter()
                .map(|declaration| (declaration.clone(), important)),
        );
        Ok(())
    }
}

impl<'i> RuleBodyItemParser<'i, (), ()> for Body<'_> {
    fn parse_declarations(&self) -> bool {
        self.group.is_some() || self.parent.is_some()
    }

    fn parse_qualified(&self) -> bool {
        true
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Bucket {
    Id(String),
    Class(String),
    Value(String, String),
    Attribute(String),
    Tag(String),
    Universal,
}

impl Bucket {}

impl Bucket {
    pub fn matches(&self, element: &super::dom::Element) -> bool {
        match self {
            Bucket::Id(id) => element.attribute("id") == Some(id.as_str()),
            Bucket::Class(class) => element.classes().any(|own| own == class),
            Bucket::Value(name, value) => element.attribute(name).is_some_and(|own| {
                own == value || own.split_ascii_whitespace().any(|token| token == value)
            }),
            Bucket::Attribute(name) => element.attribute(name).is_some(),
            Bucket::Tag(tag) => (*element.name).eq_ignore_ascii_case(tag),
            Bucket::Universal => true,
        }
    }
}

pub fn compound_bucket<'a>(components: impl Iterator<Item = &'a Component<Impl>>) -> Bucket {
    let rank = |component: &Component<Impl>| match component {
        Component::ID(_) => 5,
        Component::Class(_) => 4,
        Component::AttributeInNoNamespace {
            operator: AttrSelectorOperator::Equal | AttrSelectorOperator::Includes,
            case_sensitivity:
                ParsedCaseSensitivity::CaseSensitive | ParsedCaseSensitivity::ExplicitCaseSensitive,
            ..
        } => 3,
        Component::AttributeInNoNamespaceExists { .. }
        | Component::AttributeInNoNamespace { .. } => 2,
        Component::LocalName(_) => 1,
        _ => 0,
    };
    let mut found: Option<&Component<Impl>> = None;
    for component in components {
        if rank(component) > found.map_or(0, rank) {
            found = Some(component);
        }
    }
    match found {
        Some(Component::ID(id)) => Bucket::Id(id.0.to_string()),
        Some(Component::Class(class)) => Bucket::Class(class.0.to_string()),
        Some(Component::AttributeInNoNamespace {
            local_name,
            value,
            operator: AttrSelectorOperator::Equal | AttrSelectorOperator::Includes,
            case_sensitivity:
                ParsedCaseSensitivity::CaseSensitive | ParsedCaseSensitivity::ExplicitCaseSensitive,
            ..
        }) => Bucket::Value(local_name.0.to_string(), value.0.to_string()),
        Some(
            Component::AttributeInNoNamespaceExists { local_name, .. }
            | Component::AttributeInNoNamespace { local_name, .. },
        ) => Bucket::Attribute(local_name.0.to_string()),
        Some(Component::LocalName(name)) => Bucket::Tag(name.lower_name.0.to_string()),
        _ => Bucket::Universal,
    }
}

pub fn bucket(selector: &Selector<Impl>) -> Bucket {
    let mut iter = selector.iter();
    if selector.pseudo_element().is_some() {
        for _ in iter.by_ref() {}
        iter.next_sequence();
    }
    compound_bucket(iter)
}

#[cfg(feature = "tools")]
pub fn pseudo_element(selector: &Selector<Impl>) -> Option<PseudoElement> {
    selector.pseudo_element().copied()
}

fn starts_line(before: &str) -> bool {
    let mut rest = before;
    loop {
        let trimmed = rest.trim_end();
        if rest[trimmed.len()..].contains('\n') {
            return true;
        }
        match trimmed.strip_suffix("*/") {
            Some(comment) => rest = comment.rfind("/*").map_or("", |open| &comment[..open]),
            None => return trimmed.is_empty(),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum FontSource {
    Local(Box<str>),
    Url(Box<str>),
}

#[derive(Debug, Default, PartialEq)]
pub struct FontFace {
    pub family: Box<str>,
    pub sources: Vec<FontSource>,
    pub weight: Option<(u16, u16)>,
    pub italic: bool,
}

fn absolute_weight(input: &mut Parser) -> Result<u16, ParseError<()>> {
    let context = super::values::Context::detached();
    let weight =
        super::types::parse_font_weight(input, &context).map_err(|_| ParseError::custom(()))?;
    if weight < 1.0 {
        return Err(ParseError::custom(()));
    }
    Ok(weight.round() as u16)
}

fn face_weight(input: &mut Parser) -> Result<Option<(u16, u16)>, ParseError<()>> {
    if input.try_parse(|p| p.expect_ident_matching("auto")).is_ok() {
        return Ok(None);
    }
    let first = absolute_weight(input)?;
    let last = if input.is_exhausted() {
        first
    } else {
        absolute_weight(input)?
    };
    Ok(Some((first.min(last), first.max(last))))
}

fn face_family(input: &mut Parser) -> Result<Box<str>, ParseError<()>> {
    let context = super::values::Context::detached();
    let families =
        super::types::parse_font_family(input, &context).map_err(|_| ParseError::custom(()))?;
    match &*families {
        [super::types::Family::Named(name)] => Ok(super::types::named_family(name)),
        _ => Err(ParseError::custom(())),
    }
}

fn font_name(input: &mut Parser) -> Result<Box<str>, ParseError<()>> {
    if let Ok(name) = input.try_parse(|input| input.expect_string().cloned()) {
        return Ok(name.as_ref().into());
    }
    let mut name = input.expect_ident()?.to_string();
    while !input.is_exhausted() {
        name.push(' ');
        name.push_str(input.expect_ident()?);
    }
    Ok(name.into())
}

fn font_source(input: &mut Parser) -> Result<FontSource, ParseError<()>> {
    if let Ok(url) = input.try_parse(Parser::expect_url) {
        while input.next().is_ok() {}
        return Ok(FontSource::Url(url.as_ref().into()));
    }
    input.expect_function_matching("local")?;
    input.parse_nested_block(font_name).map(FontSource::Local)
}

fn font_face(input: &mut Parser) -> Option<FontFace> {
    let mut face = FontFace::default();
    while !input.is_exhausted() {
        let _ = input.parse_until_after(Delimiter::Semicolon, |value| -> Result<(), ParseError<()>> {
            let key = value.expect_ident_cloned()?;
            value.expect_colon()?;
            match_ignore_ascii_case! { &key,
                "font-family" => face.family = value.parse_entirely(face_family)?,
                "src" => face.sources = value.parse_comma_separated_ignoring_errors(font_source),
                "font-weight" => face.weight = value.parse_entirely(face_weight)?,
                "font-style" => face.italic = !value.expect_ident()?.eq_ignore_ascii_case("normal"),
                _ => {}
            }
            Ok(())
        });
    }
    (!face.family.is_empty() && !face.sources.is_empty()).then_some(face)
}
