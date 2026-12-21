use std::borrow::Borrow;
use std::fmt;
use std::ptr::NonNull;

use cssparser::{CowRcStr, ParseError, Parser as CssParser, ToCss, serialize_identifier};
use precomputed_hash::PrecomputedHash;
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::bloom::BloomFilter;
use selectors::matching::{ElementSelectorFlags, MatchingContext};
use selectors::parser::{
    NonTSPseudoClass, PseudoElement as SelectorsPseudoElement, SelectorParseErrorKind,
};
use selectors::{Element as SelectorsElement, OpaqueElement};
use web_atoms::LocalName;

use super::dom::{ElementState, Kind, Node, name_hash};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Name(pub LocalName);

impl<'a> From<&'a str> for Name {
    fn from(text: &'a str) -> Name {
        Name(LocalName::from(text))
    }
}

impl ToCss for Name {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        serialize_identifier(&self.0, dest)
    }
}

impl PrecomputedHash for Name {
    fn precomputed_hash(&self) -> u32 {
        name_hash(&self.0)
    }
}

impl AsRef<str> for Name {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for Name {
    fn borrow(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Impl;

impl selectors::parser::SelectorImpl for Impl {
    type ExtraMatchingData<'a> = ();
    type AttrValue = Name;
    type Identifier = Name;
    type LocalName = Name;
    type NamespaceUrl = Name;
    type NamespacePrefix = Name;
    type BorrowedNamespaceUrl = str;
    type BorrowedLocalName = str;
    type NonTSPseudoClass = PseudoClass;
    type PseudoElement = PseudoElement;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PseudoClass {
    Hover,
    Active,
    Focus,
    FocusWithin,
    FocusVisible,
    Link,
    AnyLink,
    Visited,
    Open,
    Lang(String),
}

impl ToCss for PseudoClass {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        dest.write_str(match self {
            PseudoClass::Hover => ":hover",
            PseudoClass::Active => ":active",
            PseudoClass::Focus => ":focus",
            PseudoClass::FocusWithin => ":focus-within",
            PseudoClass::FocusVisible => ":focus-visible",
            PseudoClass::Link => ":link",
            PseudoClass::AnyLink => ":any-link",
            PseudoClass::Visited => ":visited",
            PseudoClass::Open => ":open",
            PseudoClass::Lang(lang) => return write!(dest, ":lang({lang})"),
        })
    }
}

impl NonTSPseudoClass for PseudoClass {
    fn is_active_or_hover(&self) -> bool {
        matches!(self, PseudoClass::Active | PseudoClass::Hover)
    }

    fn is_user_action_state(&self) -> bool {
        matches!(
            self,
            PseudoClass::Active
                | PseudoClass::Hover
                | PseudoClass::Focus
                | PseudoClass::FocusWithin
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PseudoElement {
    Before,
    After,
    Marker,
    FirstLetter,
}

impl ToCss for PseudoElement {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        dest.write_str(match self {
            PseudoElement::Before => "::before",
            PseudoElement::After => "::after",
            PseudoElement::Marker => "::marker",
            PseudoElement::FirstLetter => "::first-letter",
        })
    }
}

impl SelectorsPseudoElement for PseudoElement {
    fn accepts_state_pseudo_classes(&self) -> bool {
        true
    }
}

pub struct SelectorParser;

impl<'i> selectors::parser::Parser<'i> for SelectorParser {
    type Impl = Impl;
    type Error = SelectorParseErrorKind;

    fn parse_nth_child_of(&self) -> bool {
        true
    }

    fn parse_is_and_where(&self) -> bool {
        true
    }

    fn parse_has(&self) -> bool {
        true
    }

    fn parse_parent_selector(&self) -> bool {
        true
    }

    fn parse_non_ts_pseudo_class(
        &self,
        name: CowRcStr<'i>,
    ) -> Result<PseudoClass, ParseError<SelectorParseErrorKind>> {
        Ok(cssparser::match_ignore_ascii_case! { &name,
            "hover" => PseudoClass::Hover,
            "active" => PseudoClass::Active,
            "focus" => PseudoClass::Focus,
            "focus-within" => PseudoClass::FocusWithin,
            "focus-visible" => PseudoClass::FocusVisible,
            "link" => PseudoClass::Link,
            "any-link" => PseudoClass::AnyLink,
            "visited" => PseudoClass::Visited,
            "open" => PseudoClass::Open,
            _ => return Err(ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement)),
        })
    }

    fn parse_non_ts_functional_pseudo_class(
        &self,
        name: CowRcStr<'i>,
        parser: &mut CssParser<'i>,
        _: bool,
    ) -> Result<PseudoClass, ParseError<SelectorParseErrorKind>> {
        if name.eq_ignore_ascii_case("lang") {
            return Ok(PseudoClass::Lang(
                parser.expect_ident_or_string()?.to_string(),
            ));
        }
        Err(ParseError::custom(
            SelectorParseErrorKind::UnsupportedPseudoClassOrElement,
        ))
    }

    fn parse_pseudo_element(
        &self,
        name: CowRcStr<'i>,
    ) -> Result<PseudoElement, ParseError<SelectorParseErrorKind>> {
        Ok(cssparser::match_ignore_ascii_case! { &name,
            "before" => PseudoElement::Before,
            "after" => PseudoElement::After,
            "marker" => PseudoElement::Marker,
            "first-letter" => PseudoElement::FirstLetter,
            _ => return Err(ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement)),
        })
    }
}

#[derive(Clone, Copy)]
pub struct DomElement<'a> {
    pub node: &'a Node<'a>,
    pub pseudo: Option<PseudoElement>,
}

impl fmt::Debug for DomElement<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "DomElement({})", self.node.id)
    }
}

impl<'a> DomElement<'a> {
    pub fn new(node: &'a Node) -> DomElement<'a> {
        DomElement { node, pseudo: None }
    }

    fn at(&self, id: usize) -> DomElement<'a> {
        DomElement::new(self.node.node_at(id))
    }

    fn element(&self) -> &'a super::dom::Element<'a> {
        self.node.element().unwrap()
    }

    fn sibling_element(&self, step: isize) -> Option<DomElement<'a>> {
        let mut node = self.node.sibling(step);
        while let Some(sibling) = node {
            if sibling.is_element() {
                return Some(DomElement::new(sibling));
            }
            node = sibling.sibling(step);
        }
        None
    }

    fn lang(&self) -> String {
        let mut node = Some(self.node);
        while let Some(current) = node {
            if let Some(lang) = current
                .element()
                .and_then(|element| element.attribute("lang"))
            {
                return lang.to_ascii_lowercase();
            }
            node = current.parent.map(|parent| current.node_at(parent));
        }
        String::new()
    }
}

impl<'a> SelectorsElement for DomElement<'a> {
    type Impl = Impl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::from_non_null_ptr(NonNull::new((self.node.id + 1) as *mut ()).unwrap())
    }

    fn parent_element(&self) -> Option<DomElement<'a>> {
        self.node
            .parent
            .map(|parent| self.at(parent))
            .filter(|parent| parent.node.is_element())
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }

    fn containing_shadow_host(&self) -> Option<DomElement<'a>> {
        None
    }

    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn prev_sibling_element(&self) -> Option<DomElement<'a>> {
        self.sibling_element(-1)
    }

    fn next_sibling_element(&self) -> Option<DomElement<'a>> {
        self.sibling_element(1)
    }

    fn first_element_child(&self) -> Option<DomElement<'a>> {
        self.node
            .children()
            .map(|child| self.at(child))
            .find(|child| child.node.is_element())
    }

    fn is_html_element_in_html_document(&self) -> bool {
        true
    }

    fn has_local_name(&self, name: &str) -> bool {
        *self.element().name == *name
    }

    fn has_namespace(&self, namespace: &str) -> bool {
        namespace.is_empty() || namespace == "http://www.w3.org/1999/xhtml"
    }

    fn is_same_type(&self, other: &DomElement<'a>) -> bool {
        self.element().name == other.element().name
    }

    fn attr_matches(
        &self,
        namespace: &NamespaceConstraint<&Name>,
        name: &Name,
        operation: &AttrSelectorOperation<&Name>,
    ) -> bool {
        let any_namespace = match namespace {
            NamespaceConstraint::Any => true,
            NamespaceConstraint::Specific(namespace) => namespace.0.is_empty(),
        };
        any_namespace
            && self
                .element()
                .attributes
                .iter()
                .any(|(attribute_name, value)| {
                    *attribute_name == name.0 && operation.eval_str(value)
                })
    }

    fn match_non_ts_pseudo_class(
        &self,
        class: &PseudoClass,
        _: &mut MatchingContext<Impl>,
    ) -> bool {
        let state = self.element().state;
        match class {
            PseudoClass::Link | PseudoClass::AnyLink => self.is_link(),
            PseudoClass::Visited => false,
            PseudoClass::Hover => state.contains(ElementState::HOVER),
            PseudoClass::Active => state.contains(ElementState::ACTIVE),
            PseudoClass::Focus => state.contains(ElementState::FOCUS),
            PseudoClass::FocusWithin => state.contains(ElementState::FOCUS_WITHIN),
            PseudoClass::FocusVisible => state.contains(ElementState::FOCUSRING),
            PseudoClass::Open => {
                &*self.element().name == "details" && self.element().attribute("open").is_some()
            }
            PseudoClass::Lang(wanted) => {
                let lang = self.lang();
                let wanted = wanted.to_ascii_lowercase();
                lang == wanted || lang.starts_with(&format!("{wanted}-"))
            }
        }
    }

    fn match_pseudo_element(&self, pseudo: &PseudoElement, _: &mut MatchingContext<Impl>) -> bool {
        self.pseudo == Some(*pseudo)
    }

    fn apply_selector_flags(&self, _: ElementSelectorFlags) {}

    fn is_link(&self) -> bool {
        &*self.element().name == "a" && self.element().attribute("href").is_some()
    }

    fn is_html_slot_element(&self) -> bool {
        false
    }

    fn has_id(&self, id: &Name, case: CaseSensitivity) -> bool {
        self.element()
            .attribute("id")
            .is_some_and(|own| case.eq(own.as_bytes(), id.0.as_bytes()))
    }

    fn has_class(&self, name: &Name, case: CaseSensitivity) -> bool {
        self.element()
            .classes()
            .any(|class| case.eq(class.as_bytes(), name.0.as_bytes()))
    }

    fn has_custom_state(&self, _: &Name) -> bool {
        false
    }

    fn imported_part(&self, _: &Name) -> Option<Name> {
        None
    }

    fn is_part(&self, _: &Name) -> bool {
        false
    }

    fn is_empty(&self) -> bool {
        self.node.children().all(
            |child| matches!(&self.node.node_at(child).kind, Kind::Text(text) if text.is_empty()),
        )
    }

    fn is_root(&self) -> bool {
        self.node.parent == Some(0)
    }

    fn add_element_unique_hashes(&self, _: &mut BloomFilter) -> bool {
        false
    }
}
