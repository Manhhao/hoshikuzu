use std::borrow::Cow;
use std::hash::Hasher;

use rustc_hash::FxHasher;
use web_atoms::LocalName;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct ElementState(u8);

impl ElementState {
    pub const HOVER: ElementState = ElementState(1);
    pub const ACTIVE: ElementState = ElementState(2);
    pub const FOCUS: ElementState = ElementState(4);
    pub const FOCUS_WITHIN: ElementState = ElementState(8);
    pub const FOCUSRING: ElementState = ElementState(16);

    pub fn empty() -> ElementState {
        ElementState(0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn contains(self, other: ElementState) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn intersects(self, other: ElementState) -> bool {
        self.0 & other.0 != 0
    }

    pub fn toggle(&mut self, other: ElementState) {
        self.0 ^= other.0;
    }

    pub fn bits(self) -> u8 {
        self.0
    }

    pub fn from_bits(bits: u8) -> ElementState {
        ElementState(bits)
    }
}

impl std::ops::BitOr for ElementState {
    type Output = ElementState;

    fn bitor(self, other: ElementState) -> ElementState {
        ElementState(self.0 | other.0)
    }
}

impl std::ops::BitXor for ElementState {
    type Output = ElementState;

    fn bitxor(self, other: ElementState) -> ElementState {
        ElementState(self.0 ^ other.0)
    }
}

impl std::ops::BitAnd for ElementState {
    type Output = ElementState;

    fn bitand(self, other: ElementState) -> ElementState {
        ElementState(self.0 & other.0)
    }
}

pub enum Kind<'a> {
    Document,
    Element(Element<'a>),
    Text(Cow<'a, str>),
}

pub fn name_hash(name: &str) -> u32 {
    let mut hasher = FxHasher::default();
    hasher.write(name.as_bytes());
    let hash = hasher.finish();
    (hash ^ hash >> 32) as u32
}

pub struct Element<'a> {
    pub name: LocalName,
    pub attributes: Vec<(LocalName, Cow<'a, str>)>,
    pub state: ElementState,
}

impl Element<'_> {
    pub fn classes(&self) -> impl Iterator<Item = &str> {
        self.attribute("class")
            .unwrap_or("")
            .split_ascii_whitespace()
    }

    pub fn hashes(&self) -> impl Iterator<Item = u32> {
        [&*self.name]
            .into_iter()
            .chain(self.attribute("id"))
            .chain(self.classes())
            .map(name_hash)
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(attribute_name, _)| &**attribute_name == name)
            .map(|(_, value)| &**value)
    }
}

pub struct Node<'a> {
    pub nodes: *const Vec<Node<'a>>,
    pub id: usize,
    pub parent: Option<usize>,
    pub first_child: Option<usize>,
    pub last_child: Option<usize>,
    pub previous_sibling: Option<usize>,
    pub next_sibling: Option<usize>,
    pub kind: Kind<'a>,
}

unsafe impl Send for Node<'_> {}
unsafe impl Sync for Node<'_> {}

impl<'a> Node<'a> {
    pub fn node_at(&self, id: usize) -> &Node<'a> {
        unsafe { &(&*self.nodes)[id] }
    }

    pub fn element(&self) -> Option<&Element<'a>> {
        match &self.kind {
            Kind::Element(element) => Some(element),
            _ => None,
        }
    }

    pub fn is_element(&self) -> bool {
        matches!(self.kind, Kind::Element(_))
    }

    pub fn children(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.first_child, |&child| self.node_at(child).next_sibling)
    }

    pub fn sibling(&self, step: isize) -> Option<&Node<'a>> {
        let mut node = self;
        for _ in 0..step.unsigned_abs() {
            let id = if step < 0 {
                node.previous_sibling
            } else {
                node.next_sibling
            }?;
            node = self.node_at(id);
        }
        Some(node)
    }
}

pub struct Dom<'a> {
    #[allow(clippy::box_collection)]
    pub nodes: Box<Vec<Node<'a>>>,
}

impl Default for Dom<'_> {
    fn default() -> Self {
        Dom::new()
    }
}

impl<'a> Dom<'a> {
    pub fn new() -> Self {
        Dom::with_capacity(0)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let mut dom = Dom {
            nodes: Box::new(Vec::with_capacity(capacity)),
        };
        dom.add_node(None, Kind::Document);

        dom
    }

    fn add_node(&mut self, parent: Option<usize>, kind: Kind<'a>) -> usize {
        let id = self.nodes.len();
        let nodes: *const Vec<Node<'a>> = &*self.nodes;

        let previous_sibling = parent.and_then(|parent| self.nodes[parent].last_child);
        self.nodes.push(Node {
            nodes,
            id,
            parent,
            first_child: None,
            last_child: None,
            previous_sibling,
            next_sibling: None,
            kind,
        });

        if let Some(parent) = parent {
            match previous_sibling {
                Some(previous) => self.nodes[previous].next_sibling = Some(id),
                None => self.nodes[parent].first_child = Some(id),
            }
            self.nodes[parent].last_child = Some(id);
        }

        id
    }

    pub fn add_element(&mut self, parent: usize, name: &str) -> usize {
        let element = Element {
            name: LocalName::from(name),
            attributes: Vec::new(),
            state: ElementState::empty(),
        };
        self.add_node(Some(parent), Kind::Element(element))
    }

    pub fn add_text(&mut self, parent: usize, text: impl Into<Cow<'a, str>>) -> usize {
        self.add_node(Some(parent), Kind::Text(text.into()))
    }

    pub fn element_mut(&mut self, id: usize) -> &mut Element<'a> {
        match &mut self.nodes[id].kind {
            Kind::Element(element) => element,
            _ => panic!("not an element"),
        }
    }

    pub fn set_attribute(&mut self, id: usize, name: &str, value: impl Into<Cow<'a, str>>) {
        let value = value.into();
        let element = self.element_mut(id);
        match element
            .attributes
            .iter_mut()
            .find(|(attribute_name, _)| &**attribute_name == name)
        {
            Some(attribute) => attribute.1 = value,
            None => element.attributes.push((LocalName::from(name), value)),
        }
    }

    pub fn remove_attribute(&mut self, id: usize, name: &str) {
        self.element_mut(id)
            .attributes
            .retain(|(attribute_name, _)| &**attribute_name != name);
    }

    pub fn has_attribute(&self, id: usize, name: &str) -> bool {
        self.nodes[id]
            .element()
            .is_some_and(|element| element.attribute(name).is_some())
    }

    pub fn tag(&self, id: usize) -> &str {
        self.nodes[id].element().map_or("", |element| &element.name)
    }

    pub fn root(&self) -> &Node<'a> {
        &self.nodes[self.nodes[0].first_child.unwrap()]
    }
}
