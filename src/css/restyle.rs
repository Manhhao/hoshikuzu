use rustc_hash::FxHashMap;
use selectors::parser::{Combinator, Component, Selector};

use super::dom::{Element, ElementState};
use super::selectors::{Impl, PseudoClass};
use super::sheet::{Bucket, compound_bucket};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Reach {
    Element,
    Children,
    Subtree,
    Siblings,
    Document,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    Class(String),
    Attribute(String),
    State(ElementState),
    ContainerSize,
}

#[derive(Default)]
pub struct Dependencies {
    classes: FxHashMap<String, Reach>,
    attributes: FxHashMap<String, Reach>,
    states: Vec<(ElementState, Reach, Bucket)>,
}

fn widen(map: &mut FxHashMap<String, Reach>, name: &str, reach: Reach) {
    match map.get_mut(name) {
        Some(entry) => *entry = (*entry).max(reach),
        None => _ = map.insert(name.to_string(), reach),
    }
}

impl Dependencies {
    pub fn add_selector(&mut self, selector: &Selector<Impl>, base: Reach) {
        let mut reach = base;
        let components: Vec<&Component<Impl>> = selector.iter_raw_match_order().collect();
        for compound in components.split_inclusive(|component| component.is_combinator()) {
            for component in compound {
                self.add_component(component, reach, compound);
            }
            match compound.last() {
                Some(Component::Combinator(Combinator::NextSibling | Combinator::LaterSibling)) => {
                    reach = reach.max(Reach::Siblings);
                }
                Some(Component::Combinator(Combinator::Child)) => {
                    reach = if reach == Reach::Element {
                        Reach::Children
                    } else {
                        reach.max(Reach::Subtree)
                    };
                }
                Some(Component::Combinator(Combinator::Descendant)) => {
                    reach = reach.max(Reach::Subtree);
                }
                _ => {}
            }
        }
    }

    fn add_component(
        &mut self,
        component: &Component<Impl>,
        reach: Reach,
        compound: &[&Component<Impl>],
    ) {
        match component {
            Component::Class(name) => widen(&mut self.classes, &name.0, reach),
            Component::ID(_) => widen(&mut self.attributes, "id", reach),
            Component::AttributeInNoNamespaceExists { local_name, .. }
            | Component::AttributeInNoNamespace { local_name, .. } => {
                widen(&mut self.attributes, &local_name.0, reach)
            }
            Component::AttributeOther(attribute) => {
                widen(&mut self.attributes, &attribute.local_name.0, reach)
            }
            Component::NonTSPseudoClass(class) => self.add_pseudo_class(class, reach, compound),
            Component::Negation(list) | Component::Is(list) | Component::Where(list) => {
                for selector in list.slice() {
                    self.add_selector(selector, reach);
                }
            }
            Component::NthOf(data) => {
                for selector in data.selectors() {
                    self.add_selector(selector, reach.max(Reach::Siblings));
                }
            }
            Component::Has(relatives) => {
                for relative in relatives.iter() {
                    self.add_selector(&relative.selector, Reach::Document);
                }
            }
            _ => {}
        }
    }

    fn add_pseudo_class(
        &mut self,
        class: &PseudoClass,
        reach: Reach,
        compound: &[&Component<Impl>],
    ) {
        let state = match class {
            PseudoClass::Hover => ElementState::HOVER,
            PseudoClass::Active => ElementState::ACTIVE,
            PseudoClass::Focus => ElementState::FOCUS,
            PseudoClass::FocusWithin => ElementState::FOCUS_WITHIN,
            PseudoClass::FocusVisible => ElementState::FOCUSRING,
            PseudoClass::Link | PseudoClass::AnyLink => {
                return widen(&mut self.attributes, "href", reach);
            }
            PseudoClass::Open => return widen(&mut self.attributes, "open", reach),
            PseudoClass::Lang(_) => return widen(&mut self.attributes, "lang", reach),
            PseudoClass::Visited => return,
        };
        let key = compound_bucket(compound.iter().copied());
        match self
            .states
            .iter_mut()
            .find(|(own, _, own_key)| *own == state && *own_key == key)
        {
            Some((_, own, _)) => *own = (*own).max(reach),
            None => self.states.push((state, reach, key)),
        }
    }

    pub fn reach(&self, change: &Change, element: &Element) -> Option<Reach> {
        match change {
            Change::Class(name) => self.classes.get(name).copied(),
            Change::Attribute(name) if name == "style" || name == "lang" => Some(
                self.attributes
                    .get(name.as_str())
                    .copied()
                    .map_or(Reach::Element, |reach| reach.max(Reach::Element)),
            ),
            Change::Attribute(name) => self.attributes.get(name.as_str()).copied(),
            Change::State(state) => self
                .states
                .iter()
                .filter(|(own, _, key)| state.intersects(*own) && key.matches(element))
                .map(|(_, reach, _)| *reach)
                .max(),
            Change::ContainerSize => Some(Reach::Subtree),
        }
    }
}
