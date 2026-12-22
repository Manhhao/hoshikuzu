use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use cssparser::{ParseError, Parser, Token};
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use selectors::attr::{AttrSelectorOperator, ParsedCaseSensitivity};
use selectors::bloom::BloomFilter;
use selectors::matching::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode,
    SelectorCaches, matches_selector,
};
use selectors::parser::{AncestorHashes, Combinator, Component, Selector};

use super::dom::{Dom, Node};
use super::properties::{
    ComputedStyle, Declaration, Keyword, Property, Value, flow_relative, has_variable, parse_values,
};
use super::restyle::{Change, Dependencies, Reach};
use super::selectors::{DomElement, Impl, PseudoElement};
use super::sheet::{
    Bucket, ContainerQuery, Device, Origin, Rule, Sheet, bucket, parse_declarations,
};
use super::types::{
    BorderStyle, ContainerType, Direction, Display, DisplayInside, EmphasisShape, Float, Overflow,
    Position, TextAlign, TextEmphasisStyle, WritingMode, relative_font_weight,
};
use super::values::{Color, Context, Rgba};

struct Entry {
    selector: Selector<Impl>,
    hashes: AncestorHashes,
    sheet: usize,
    rule: usize,
    needs_revalidation: bool,
}

#[derive(Default)]
pub struct Matching {
    caches: SelectorCaches,
    candidates: Vec<usize>,
}

pub struct Matched<'a> {
    pub origin: Origin,
    pub specificity: u32,
    pub order: (usize, usize),
    pub declarations: &'a [(Declaration, bool)],
}

#[derive(Default)]
struct Buckets {
    ids: FxHashMap<String, Vec<usize>>,
    classes: FxHashMap<String, Vec<usize>>,
    values: FxHashMap<String, FxHashMap<String, Vec<usize>>>,
    attributes: FxHashMap<String, Vec<usize>>,
    tags: FxHashMap<String, Vec<usize>>,
    universal: Vec<usize>,
}

impl Buckets {
    fn add(&mut self, bucket: Bucket, index: usize) {
        let list = match bucket {
            Bucket::Id(id) => self.ids.entry(id).or_default(),
            Bucket::Class(class) => self.classes.entry(class).or_default(),
            Bucket::Value(name, value) => self
                .values
                .entry(name)
                .or_default()
                .entry(value)
                .or_default(),
            Bucket::Attribute(name) => self.attributes.entry(name).or_default(),
            Bucket::Tag(tag) => self.tags.entry(tag).or_default(),
            Bucket::Universal => &mut self.universal,
        };
        list.push(index);
    }

    fn is_empty(&self) -> bool {
        self.universal.is_empty()
            && self.tags.is_empty()
            && self.ids.is_empty()
            && self.classes.is_empty()
            && self.values.is_empty()
            && self.attributes.is_empty()
    }

    fn candidates(&self, node: &Node, out: &mut Vec<usize>) {
        let element = node.element().unwrap();
        out.extend(&self.universal);
        if !self.tags.is_empty()
            && let Some(rules) = self.tags.get(&*element.name)
        {
            out.extend(rules);
        }
        if !self.ids.is_empty()
            && let Some(id) = element.attribute("id")
            && let Some(rules) = self.ids.get(id)
        {
            out.extend(rules);
        }
        if !self.classes.is_empty() {
            for class in element.classes() {
                if let Some(rules) = self.classes.get(class) {
                    out.extend(rules);
                }
            }
        }
        if !self.values.is_empty() {
            for (name, value) in &element.attributes {
                let Some(by_value) = self.values.get(&**name) else {
                    continue;
                };
                if let Some(rules) = by_value.get(&**value) {
                    out.extend(rules);
                }
                for token in value.split_ascii_whitespace() {
                    if let Some(rules) = by_value.get(token) {
                        out.extend(rules);
                    }
                }
            }
        }
        if !self.attributes.is_empty() {
            for (name, _) in &element.attributes {
                if let Some(rules) = self.attributes.get(&**name) {
                    out.extend(rules);
                }
            }
        }
    }
}

type CustomsKey = (usize, Vec<(usize, usize)>);
type ResolvedCustoms = (Customs, Vec<(Arc<str>, Arc<str>)>, Customs);

const CACHES_LIMIT: usize = 8192;

pub struct Rules {
    sheets: Vec<(Origin, Arc<Sheet>)>,
    entries: Vec<Entry>,
    buckets: [Buckets; 5],
    scoped_buckets: Vec<[Buckets; 5]>,
    revalidation: Buckets,
    scoped_revalidation: Vec<Buckets>,
    scopes: FxHashMap<String, FxHashMap<String, usize>>,
    dependencies: Dependencies,
    initial_customs: Customs,
    caches: Mutex<Option<(Device, Caches)>>,
}

fn ancestor_scope(selector: &Selector<Impl>) -> Option<(&str, &str)> {
    extract_scope(selector, false)
}

fn extract_scope(selector: &Selector<Impl>, mut on_ancestor: bool) -> Option<(&str, &str)> {
    let mut found = None;
    for component in selector.iter_raw_match_order() {
        match component {
            Component::Combinator(Combinator::Child | Combinator::Descendant) => {
                on_ancestor = true;
            }
            Component::Combinator(Combinator::NextSibling | Combinator::LaterSibling) => {
                on_ancestor = false;
            }
            Component::Combinator(_) => {}
            Component::AttributeInNoNamespace {
                local_name,
                operator: AttrSelectorOperator::Equal,
                value,
                case_sensitivity: ParsedCaseSensitivity::CaseSensitive,
                ..
            } if on_ancestor => {
                found = Some((&*local_name.0, &*value.0));
            }
            Component::Is(list) | Component::Where(list) => {
                if let Some((first, rest)) = list.slice().split_first()
                    && let Some(scope) = extract_scope(first, on_ancestor)
                    && rest
                        .iter()
                        .all(|other| extract_scope(other, on_ancestor) == Some(scope))
                {
                    found = Some(scope);
                }
            }
            _ => {}
        }
    }
    found
}

fn bucket_index(pseudo: Option<PseudoElement>) -> usize {
    match pseudo {
        None => 0,
        Some(PseudoElement::Before) => 1,
        Some(PseudoElement::After) => 2,
        Some(PseudoElement::Marker) => 3,
        Some(PseudoElement::FirstLetter) => 4,
    }
}

impl Rules {
    pub fn new(sheets: Vec<(Origin, Arc<Sheet>)>) -> Rules {
        let mut entries = Vec::new();
        let mut buckets: [Buckets; 5] = Default::default();
        let mut scoped_buckets: Vec<[Buckets; 5]> = Vec::new();
        let mut revalidation = Buckets::default();
        let mut scoped_revalidation: Vec<Buckets> = Vec::new();
        let mut scopes: FxHashMap<String, FxHashMap<String, usize>> = FxHashMap::default();
        let mut dependencies = Dependencies::default();
        for (sheet_index, (_, sheet)) in sheets.iter().enumerate() {
            for (rule_index, rule) in sheet.rules.iter().enumerate() {
                if rule.declarations.is_empty() {
                    continue;
                }
                for selector in rule.selectors.slice() {
                    dependencies.add_selector(selector, Reach::Element);
                    let pseudo = selector.pseudo_element().copied();
                    let index = entries.len();
                    let target_bucket = bucket(selector);
                    let needs_revalidation =
                        needs_revalidation(selector) || !rule.containers.is_empty();
                    if let Some((name, value)) = ancestor_scope(selector) {
                        let scope = *scopes
                            .entry(name.to_string())
                            .or_default()
                            .entry(value.to_string())
                            .or_insert_with(|| {
                                let id = scoped_buckets.len();
                                scoped_buckets.push(Default::default());
                                scoped_revalidation.push(Buckets::default());
                                id
                            });
                        if needs_revalidation {
                            scoped_revalidation[scope].add(bucket(selector), index);
                        }
                        scoped_buckets[scope][bucket_index(pseudo)].add(target_bucket, index);
                    } else {
                        if needs_revalidation {
                            revalidation.add(bucket(selector), index);
                        }
                        buckets[bucket_index(pseudo)].add(target_bucket, index);
                    }
                    entries.push(Entry {
                        selector: selector.clone(),
                        hashes: AncestorHashes::new(selector, QuirksMode::NoQuirks),
                        sheet: sheet_index,
                        rule: rule_index,
                        needs_revalidation,
                    });
                }
            }
        }
        Rules {
            sheets,
            entries,
            buckets,
            scoped_buckets,
            revalidation,
            scoped_revalidation,
            scopes,
            dependencies,
            initial_customs: Customs::default(),
            caches: Mutex::default(),
        }
    }

    pub fn clear_caches(&self) {
        *self.caches.lock().unwrap() = None;
    }

    pub fn media_changes(&self, previous: &Device, device: &Device) -> bool {
        self.sheets
            .iter()
            .flat_map(|(_, sheet)| &sheet.rules)
            .any(|rule| {
                rule.media
                    .iter()
                    .any(|media| media.matches(previous) != media.matches(device))
            })
    }

    pub fn uses_viewport_units(&self) -> bool {
        self.sheets
            .iter()
            .flat_map(|(_, sheet)| &sheet.rules)
            .flat_map(|rule| &rule.declarations)
            .any(|(declaration, _)| uses_viewport_units(declaration))
    }

    fn rule(&self, entry: &Entry) -> &Rule {
        &self.sheets[entry.sheet].1.rules[entry.rule]
    }

    fn revalidated(
        &self,
        id: usize,
        device: &Device,
        ancestors: Option<&BloomFilter>,
        active_scopes: &[usize],
        matching: &mut Matching,
        containers: &Containers,
    ) -> Vec<usize> {
        let node = &containers.dom.nodes[id];
        let candidates = &mut matching.candidates;
        candidates.clear();
        self.revalidation.candidates(node, candidates);
        for &scope in active_scopes {
            self.scoped_revalidation[scope].candidates(node, candidates);
        }
        if candidates.is_empty() {
            return Vec::new();
        }
        if candidates.len() > 1 {
            candidates.sort_unstable();
            candidates.dedup();
        }

        let mut matched = Vec::new();
        for &index in matching.candidates.iter() {
            let entry = &self.entries[index];
            let rule = self.rule(entry);
            let pseudo = entry.selector.pseudo_element().copied();
            let mode = if pseudo.is_some() {
                MatchingMode::ForStatelessPseudoElement
            } else {
                MatchingMode::Normal
            };
            let mut context = MatchingContext::new(
                mode,
                ancestors,
                &mut matching.caches,
                QuirksMode::NoQuirks,
                NeedsSelectorFlags::No,
                MatchingForInvalidation::No,
            );
            let target = DomElement { node, pseudo };
            let from = if pseudo.is_some() {
                Some(id)
            } else {
                node.parent
            };
            if rule.media.iter().all(|media| media.matches(device))
                && matches_selector(
                    &entry.selector,
                    0,
                    Some(&entry.hashes),
                    &target,
                    &mut context,
                )
                && rule
                    .containers
                    .iter()
                    .all(|query| containers.matches(from, query))
            {
                matched.push(index);
            }
        }
        matched
    }

    #[allow(clippy::too_many_arguments)]
    pub fn matched<'a>(
        &'a self,
        node: &Node,
        pseudo: Option<PseudoElement>,
        device: &Device,
        ancestors: Option<&BloomFilter>,
        matching: &mut Matching,
        matches_container: &dyn Fn(&ContainerQuery) -> bool,
        revalidated: Option<&[usize]>,
    ) -> Vec<Matched<'a>> {
        self.matched_in_scopes(
            node,
            pseudo,
            device,
            ancestors,
            None,
            matching,
            matches_container,
            revalidated,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn matched_in_scopes<'a>(
        &'a self,
        node: &Node,
        pseudo: Option<PseudoElement>,
        device: &Device,
        ancestors: Option<&BloomFilter>,
        active_scopes: Option<&[usize]>,
        matching: &mut Matching,
        matches_container: &dyn Fn(&ContainerQuery) -> bool,
        revalidated: Option<&[usize]>,
    ) -> Vec<Matched<'a>> {
        let slot = bucket_index(pseudo);
        let candidates = &mut matching.candidates;
        candidates.clear();
        if !self.buckets[slot].is_empty() {
            self.buckets[slot].candidates(node, candidates);
        }
        match active_scopes {
            Some(scopes) => {
                for &scope in scopes {
                    let scoped = &self.scoped_buckets[scope][slot];
                    if !scoped.is_empty() {
                        scoped.candidates(node, candidates);
                    }
                }
            }
            None => {
                for scoped in &self.scoped_buckets {
                    if !scoped[slot].is_empty() {
                        scoped[slot].candidates(node, candidates);
                    }
                }
            }
        }
        if candidates.is_empty() {
            return Vec::new();
        }
        if candidates.len() > 1 {
            candidates.sort_unstable();
            candidates.dedup();
        }

        let mode = if pseudo.is_some() {
            MatchingMode::ForStatelessPseudoElement
        } else {
            MatchingMode::Normal
        };
        let mut context = MatchingContext::new(
            mode,
            ancestors,
            &mut matching.caches,
            QuirksMode::NoQuirks,
            NeedsSelectorFlags::No,
            MatchingForInvalidation::No,
        );
        let target = DomElement { node, pseudo };

        let mut result: Vec<Matched<'a>> = Vec::new();
        for &index in matching.candidates.iter() {
            let entry = &self.entries[index];
            let rule = self.rule(entry);
            let matches = match revalidated.filter(|_| entry.needs_revalidation) {
                Some(revalidated) => revalidated.binary_search(&index).is_ok(),
                None => {
                    rule.media.iter().all(|media| media.matches(device))
                        && matches_selector(
                            &entry.selector,
                            0,
                            Some(&entry.hashes),
                            &target,
                            &mut context,
                        )
                        && rule.containers.iter().all(|query| matches_container(query))
                }
            };
            if !matches {
                continue;
            }
            let specificity = entry.selector.specificity();
            match result.last_mut() {
                Some(last) if last.order == (entry.sheet, entry.rule) => {
                    last.specificity = last.specificity.max(specificity);
                }
                _ => result.push(Matched {
                    origin: self.sheets[entry.sheet].0,
                    specificity,
                    order: (entry.sheet, entry.rule),
                    declarations: &self.rule(entry).declarations,
                }),
            }
        }
        result.sort_by_key(|matched| (matched.origin, matched.specificity));
        result
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    UserAgent,
    Author,
    Attribute,
    AuthorImportant,
    AttributeImportant,
    UserAgentImportant,
}

fn level(origin: Origin, important: bool) -> Level {
    match (origin, important) {
        (Origin::UserAgent, false) => Level::UserAgent,
        (Origin::Author, false) => Level::Author,
        (Origin::Author, true) => Level::AuthorImportant,
        (Origin::UserAgent, true) => Level::UserAgentImportant,
    }
}

pub type Customs = Arc<FxHashMap<Arc<str>, Arc<str>>>;

#[derive(Clone)]
pub struct Styled {
    pub style: Arc<ComputedStyle>,
    pub customs: Customs,
    pub pseudos: Vec<(PseudoElement, Arc<ComputedStyle>)>,
    pub box_display: Display,
    pub original_display: Display,
}

impl Styled {
    pub fn pseudo(&self, pseudo: PseudoElement) -> Option<&Arc<ComputedStyle>> {
        self.pseudos
            .iter()
            .find(|(own, _)| *own == pseudo)
            .map(|(_, style)| style)
    }

    fn is_same(&self, other: &Styled) -> bool {
        let is_same = |a: &Arc<ComputedStyle>, b: &Arc<ComputedStyle>| Arc::ptr_eq(a, b) || a == b;
        is_same(&self.style, &other.style)
            && self.pseudos.len() == other.pseudos.len()
            && self
                .pseudos
                .iter()
                .zip(&other.pseudos)
                .all(|((own, a), (other, b))| own == other && is_same(a, b))
    }
}

type ValuesKey = (Arc<str>, Arc<str>, u32, u32);
type Substituted = (Customs, Arc<str>, Option<Arc<str>>);
type Parsed = (Arc<str>, Option<Arc<Vec<Value>>>);

#[derive(PartialEq, Eq, Hash)]
struct SharingKey {
    parent: Option<(usize, usize)>,
    rules: Vec<((usize, usize), u32)>,
    attribute: Option<usize>,
    lang: Option<Arc<str>>,
    pseudo: Option<PseudoElement>,
    root_font_size: u32,
    is_root: bool,
}

#[derive(Default)]
struct Caches {
    shared: FxHashMap<SharingKey, (Option<Styled>, Styled)>,
    attributes: FxHashMap<String, Arc<Vec<(Declaration, bool)>>>,
    relative: FxHashMap<ValuesKey, Arc<Vec<Value>>>,
    substituted: FxHashMap<(usize, usize), Substituted>,
    parsed: FxHashMap<(Arc<str>, usize, u32, u32), Parsed>,
    customs: FxHashMap<CustomsKey, ResolvedCustoms>,
    langs: FxHashSet<Arc<str>>,
}

impl Caches {
    fn len(&self) -> usize {
        self.shared.len()
            + self.attributes.len()
            + self.relative.len()
            + self.substituted.len()
            + self.parsed.len()
            + self.customs.len()
            + self.langs.len()
    }
}

pub struct Containers<'a> {
    pub dom: &'a Dom<'a>,
    pub styles: &'a [Option<Styled>],
    pub sizes: &'a FxHashMap<usize, (f32, f32)>,
    pub dark: bool,
    pub is_asked: Cell<bool>,
}

impl Containers<'_> {
    pub fn matches(&self, from: Option<usize>, query: &ContainerQuery) -> bool {
        self.is_asked.set(true);
        let mut node = from;
        while let Some(id) = node {
            if let Some(styled) = &self.styles[id] {
                let style = &styled.style;
                let is_named = query
                    .name()
                    .is_none_or(|name| style.layout.container_name.iter().any(|own| own == name));
                if style.layout.container_type != ContainerType::Normal && is_named {
                    return self
                        .sizes
                        .get(&id)
                        .is_some_and(|&size| query.matches(size, style.font.font_size, self.dark));
                }
            }
            node = self.dom.nodes[id].parent;
        }
        false
    }
}

pub struct Cascade<'a> {
    rules: &'a Rules,
    device: Device,
    container_sizes: &'a FxHashMap<usize, (f32, f32)>,
    asks_containers: bool,
    has_changed_styles: bool,
    pub computes_pseudos: bool,
    ancestors: Box<BloomFilter>,
    active_scopes: Vec<usize>,
    matching: Matching,
    twins: FxHashMap<u64, Twin>,
    identities: Vec<Option<usize>>,
    sharing_rules: Vec<((usize, usize), u32)>,
    initial: Styled,
    caches: Caches,
}

impl<'a> Cascade<'a> {
    pub fn new(
        rules: &'a Rules,
        device: Device,
        container_sizes: &'a FxHashMap<usize, (f32, f32)>,
    ) -> Cascade<'a> {
        Cascade {
            rules,
            device,
            container_sizes,
            asks_containers: false,
            has_changed_styles: false,
            computes_pseudos: true,
            ancestors: Box::default(),
            active_scopes: Vec::new(),
            matching: Matching::default(),
            twins: FxHashMap::default(),
            identities: Vec::new(),
            sharing_rules: Vec::new(),
            initial: Styled {
                style: ComputedStyle::initial(),
                customs: rules.initial_customs.clone(),
                pseudos: Vec::new(),
                box_display: Display::Inline,
                original_display: Display::Inline,
            },
            caches: rules
                .caches
                .lock()
                .unwrap()
                .take()
                .filter(|(kept_for, _)| *kept_for == device)
                .map(|(_, caches)| caches)
                .unwrap_or_default(),
        }
    }

    pub fn asks_containers(&self) -> bool {
        self.asks_containers
    }

    pub fn style_dom(&mut self, dom: &Dom) -> Vec<Option<Styled>> {
        self.matching.caches = SelectorCaches::default();
        self.twins.clear();
        self.identities.clear();
        self.identities.resize(dom.nodes.len(), None);
        let mut styles: Vec<Option<Styled>> = (0..dom.nodes.len()).map(|_| None).collect();
        let walk = Walk {
            marks: &[],
            is_on_path: &[],
        };
        self.walk(
            dom,
            &mut styles,
            dom.nodes[0].first_child.unwrap(),
            &walk,
            true,
            16.0,
        );
        self.twins = FxHashMap::default();
        styles
    }

    pub fn restyle(
        &mut self,
        dom: &Dom,
        styles: &mut [Option<Styled>],
        changes: &[(usize, Change)],
    ) -> bool {
        self.has_changed_styles = false;
        self.matching.caches = SelectorCaches::default();
        self.twins.clear();
        self.identities.clear();
        self.identities.resize(dom.nodes.len(), None);
        let root = dom.nodes[0].first_child.unwrap();
        let mut marks: Vec<Option<Reach>> = vec![None; dom.nodes.len()];
        for (id, change) in changes {
            let element = dom.nodes[*id].element().unwrap();
            let Some(reach) = self.rules.dependencies.reach(change, element) else {
                continue;
            };
            let (target, reach) = match reach {
                Reach::Element | Reach::Children | Reach::Subtree => (*id, reach),
                Reach::Siblings => (
                    dom.nodes[*id]
                        .parent
                        .filter(|&parent| parent != 0)
                        .unwrap_or(*id),
                    Reach::Subtree,
                ),
                Reach::Document => (root, Reach::Subtree),
            };
            marks[target] = Some(marks[target].map_or(reach, |mark| mark.max(reach)));
        }

        let mut is_on_path = vec![false; dom.nodes.len()];
        for id in (0..dom.nodes.len()).filter(|&id| marks[id].is_some()) {
            let mut node = Some(id);
            while let Some(current) = node.filter(|&current| !is_on_path[current]) {
                is_on_path[current] = true;
                node = dom.nodes[current].parent;
            }
        }
        if is_on_path[root] {
            let walk = Walk {
                marks: &marks,
                is_on_path: &is_on_path,
            };
            self.walk(dom, styles, root, &walk, false, 16.0);
        }
        self.has_changed_styles
    }

    fn walk(
        &mut self,
        dom: &Dom,
        styles: &mut [Option<Styled>],
        id: usize,
        walk: &Walk,
        is_forced: bool,
        root_font_size: f32,
    ) {
        let node = &dom.nodes[id];
        if !node.is_element() {
            return;
        }
        let mark = walk.marks.get(id).copied().flatten();
        let is_root = node.parent == Some(0);
        let mut has_new_style = false;
        if is_forced || mark.is_some() || styles[id].is_none() {
            let parent = node.parent.and_then(|parent| styles[parent].as_ref());
            let containers = Containers {
                dom,
                styles,
                sizes: self.container_sizes,
                dark: self.device.dark,
                is_asked: Cell::new(false),
            };
            let parent_identity = if is_root {
                Some(None)
            } else {
                node.parent
                    .and_then(|parent| self.identities[parent])
                    .map(Some)
            };
            let twin = parent_identity.map(|parent_identity| {
                let revalidated = self.rules.revalidated(
                    id,
                    &self.device,
                    Some(&self.ancestors),
                    &self.active_scopes,
                    &mut self.matching,
                    &containers,
                );
                let key = twin_key(parent_identity, node, &revalidated);
                (parent_identity, revalidated, key)
            });
            let shared = twin
                .as_ref()
                .and_then(|(parent_identity, revalidated, key)| {
                    self.twins
                        .get(key)
                        .filter(|twin| {
                            twin.parent == *parent_identity
                                && twin.revalidated == *revalidated
                                && is_same_element(&dom.nodes[twin.node], node)
                        })
                        .map(|twin| (twin.identity, twin.styled.clone()))
                });
            if let Some((identity, styled)) = shared {
                self.identities[id] = Some(identity);
                self.asks_containers |= containers.is_asked.get();
                has_new_style = styles[id]
                    .as_ref()
                    .is_none_or(|old| *old.style != *styled.style || old.customs != styled.customs);
                self.has_changed_styles |=
                    styles[id].as_ref().is_none_or(|old| !old.is_same(&styled));
                styles[id] = Some(styled);
            } else {
                let matched = self.rules.matched_in_scopes(
                    node,
                    None,
                    &self.device,
                    Some(&self.ancestors),
                    Some(&self.active_scopes),
                    &mut self.matching,
                    &|query| containers.matches(node.parent, query),
                    twin.as_ref().map(|(_, revalidated, _)| &revalidated[..]),
                );
                let mut styled =
                    self.style_element(node, &matched, None, parent, root_font_size, is_root);
                if self.computes_pseudos && styled.style.layout.display != Display::None {
                    let own_root_font_size = if is_root {
                        styled.style.font.font_size
                    } else {
                        root_font_size
                    };
                    styled.pseudos =
                        self.style_pseudos(node, &styled, own_root_font_size, &|query| {
                            containers.matches(Some(id), query)
                        });
                }
                self.asks_containers |= containers.is_asked.get();
                has_new_style = styles[id]
                    .as_ref()
                    .is_none_or(|old| *old.style != *styled.style || old.customs != styled.customs);
                self.has_changed_styles |=
                    styles[id].as_ref().is_none_or(|old| !old.is_same(&styled));
                if let Some((parent_identity, revalidated, key)) = twin {
                    let identity = id;
                    self.identities[id] = Some(identity);
                    self.twins.insert(
                        key,
                        Twin {
                            identity,
                            parent: parent_identity,
                            node: id,
                            revalidated,
                            styled: styled.clone(),
                        },
                    );
                }
                styles[id] = Some(styled);
            }
        }

        let style = styles[id].as_ref().unwrap().style.clone();
        if style.layout.display == Display::None {
            self.has_changed_styles |= clear_descendants(dom, styles, id);
            return;
        }
        let root_font_size = if is_root {
            style.font.font_size
        } else {
            root_font_size
        };
        let is_deep = walk.marks.is_empty() || mark == Some(Reach::Subtree);
        let forces_children = is_deep || mark == Some(Reach::Children) || has_new_style;
        let element = node.element().unwrap();
        for hash in element.hashes() {
            self.ancestors.insert_hash(hash);
        }
        let scopes_before = self.active_scopes.len();
        if !self.rules.scopes.is_empty() {
            for (name, value) in &element.attributes {
                if let Some(&scope) = self
                    .rules
                    .scopes
                    .get(&**name)
                    .and_then(|values| values.get(&**value))
                    && !self.active_scopes.contains(&scope)
                {
                    self.active_scopes.push(scope);
                }
            }
        }
        for child in node.children() {
            let is_on_path = walk.is_on_path.get(child).copied().unwrap_or(false);
            if forces_children || is_on_path || styles[child].is_none() {
                let walk = if mark == Some(Reach::Subtree) {
                    &Walk {
                        marks: &[],
                        is_on_path: &[],
                    }
                } else {
                    walk
                };
                self.walk(dom, styles, child, walk, forces_children, root_font_size);
            }
        }
        self.active_scopes.truncate(scopes_before);
        for hash in element.hashes() {
            self.ancestors.remove_hash(hash);
        }
    }

    fn style_pseudos(
        &mut self,
        node: &Node,
        styled: &Styled,
        root_font_size: f32,
        matches_container: &dyn Fn(&ContainerQuery) -> bool,
    ) -> Vec<(PseudoElement, Arc<ComputedStyle>)> {
        let mut pseudos = Vec::new();
        for pseudo in [
            PseudoElement::Before,
            PseudoElement::After,
            PseudoElement::Marker,
            PseudoElement::FirstLetter,
        ] {
            let is_marker = pseudo == PseudoElement::Marker;
            if is_marker && !styled.style.layout.display.is_list_item() {
                continue;
            }
            let matched = self.rules.matched_in_scopes(
                node,
                Some(pseudo),
                &self.device,
                Some(&self.ancestors),
                Some(&self.active_scopes),
                &mut self.matching,
                matches_container,
                None,
            );
            if !is_marker && matched.is_empty() {
                continue;
            }
            let style = self.style_element(
                node,
                &matched,
                Some(pseudo),
                Some(styled),
                root_font_size,
                false,
            );
            pseudos.push((pseudo, style.style));
        }
        pseudos
    }

    fn attribute_declarations(&mut self, node: &Node) -> Option<Arc<Vec<(Declaration, bool)>>> {
        let text = node.element()?.attribute("style")?;
        if let Some(declarations) = self.caches.attributes.get(text) {
            return Some(declarations.clone());
        }

        let declarations = Arc::new(parse_declarations(text));
        self.caches
            .attributes
            .insert(text.to_string(), declarations.clone());
        Some(declarations)
    }

    fn intern_lang(&mut self, lang: &str) -> Arc<str> {
        if let Some(lang) = self.caches.langs.get(lang) {
            return lang.clone();
        }

        let lang: Arc<str> = Arc::from(lang);
        self.caches.langs.insert(lang.clone());
        lang
    }

    pub fn style_element(
        &mut self,
        node: &Node,
        matched: &[Matched],
        pseudo: Option<PseudoElement>,
        parent: Option<&Styled>,
        root_font_size: f32,
        is_root: bool,
    ) -> Styled {
        let attribute = pseudo
            .is_none()
            .then(|| self.attribute_declarations(node))
            .flatten();
        let lang = pseudo
            .is_none()
            .then(|| node.element()?.attribute("lang"))
            .flatten()
            .map(|lang| self.intern_lang(lang));
        let mut rules = std::mem::take(&mut self.sharing_rules);
        rules.clear();
        rules.extend(
            matched
                .iter()
                .map(|matched| (matched.order, matched.specificity)),
        );
        let key = SharingKey {
            parent: parent.map(|parent| {
                (
                    Arc::as_ptr(&parent.style) as usize,
                    Arc::as_ptr(&parent.customs) as usize,
                )
            }),
            rules,
            attribute: attribute
                .as_ref()
                .map(|declarations| Arc::as_ptr(declarations) as usize),
            lang: lang.clone(),
            pseudo,
            root_font_size: root_font_size.to_bits(),
            is_root,
        };
        if let Some((_, styled)) = self.caches.shared.get(&key) {
            let styled = styled.clone();
            self.sharing_rules = key.rules;
            return styled;
        }

        let styled = self.cascade_element(
            matched,
            attribute.as_deref().map(Vec::as_slice).as_slice(),
            lang,
            parent,
            root_font_size,
            is_root,
        );
        self.caches
            .shared
            .insert(key, (parent.cloned(), styled.clone()));
        styled
    }

    fn cascade_element(
        &mut self,
        matched: &[Matched],
        attribute: &[&[(Declaration, bool)]],
        lang: Option<Arc<str>>,
        parent: Option<&Styled>,
        root_font_size: f32,
        is_root: bool,
    ) -> Styled {
        let initial = self.initial.clone();
        let parent = parent.unwrap_or(&initial);

        let mut declared: Vec<(Level, &Declaration)> = Vec::new();
        for matched in matched {
            for (declaration, important) in matched.declarations {
                declared.push((level(matched.origin, *important), declaration));
            }
        }
        for (declaration, important) in attribute.iter().copied().flatten() {
            let level = if *important {
                Level::AttributeImportant
            } else {
                Level::Attribute
            };
            declared.push((level, declaration));
        }
        declared.sort_by_key(|(level, _)| *level);

        let mut own_customs: Vec<(&Arc<str>, &Arc<str>)> = Vec::new();
        let mut writing_mode = None;
        for &(_, declaration) in declared.iter().rev() {
            if let Declaration::Custom(name, text) = declaration {
                if !own_customs.iter().any(|(own, _)| *own == name) {
                    own_customs.push((name, text));
                }
            } else if declaration.property() == Some(Property::WritingMode) {
                writing_mode.get_or_insert(declaration);
            }
        }

        let customs = if own_customs.is_empty() {
            parent.customs.clone()
        } else {
            self.resolve_customs(&parent.customs, &own_customs)
        };

        let writing_mode = writing_mode
            .and_then(|declaration| {
                self.value(
                    declaration,
                    Property::WritingMode,
                    parent,
                    &customs,
                    parent.style.font.font_size,
                    root_font_size,
                )
            })
            .map_or(
                parent.style.inherited_box.writing_mode,
                |value| match value {
                    Value::WritingMode(writing_mode) => writing_mode,
                    _ => parent.style.inherited_box.writing_mode,
                },
            );
        let mut is_won = [0u64; Property::ALL.len().div_ceil(64)];
        let mut winners: Vec<(Property, &Declaration)> = Vec::new();
        for &(_, declaration) in declared.iter().rev() {
            let Some(property) = declaration.property() else {
                continue;
            };
            let property = match declaration {
                Declaration::Logical(_) => flow_relative(property, writing_mode),
                _ => property,
            };
            let (word, bit) = (property as usize / 64, 1 << (property as usize % 64));
            if is_won[word] & bit == 0 {
                is_won[word] |= bit;
                winners.push((property, declaration));
            }
        }

        let mut style = ComputedStyle::inherited(&parent.style, &self.initial.style);
        if let Some(&(_, declaration)) = winners
            .iter()
            .find(|(property, _)| *property == Property::FontSize)
            && let Some(value) = self.value(
                declaration,
                Property::FontSize,
                parent,
                &customs,
                parent.style.font.font_size,
                root_font_size,
            )
        {
            style.set(value);
        }
        for &(property, declaration) in &winners {
            if property == Property::FontSize {
                continue;
            }
            if let Some(value) = self.value(
                declaration,
                property,
                parent,
                &customs,
                style.font.font_size,
                root_font_size,
            ) {
                style.set(value);
            }
        }

        let has_locale = winners
            .iter()
            .any(|(property, _)| *property == Property::Locale);
        if !has_locale && lang.is_some() && style.font.locale != lang {
            style.font.locale = lang;
        }
        let original_display = style.layout.display;
        fix_up(
            &mut style,
            &parent.style,
            parent.box_display,
            is_root,
            self.device.scale,
        );
        let box_display = match style.layout.display {
            Display::Contents => parent.box_display,
            display => display,
        };
        Styled {
            style: Arc::new(style),
            customs,
            pseudos: Vec::new(),
            box_display,
            original_display,
        }
    }

    fn resolve_customs(&mut self, inherited: &Customs, own: &[(&Arc<str>, &Arc<str>)]) -> Customs {
        let key = (
            Arc::as_ptr(inherited) as usize,
            own.iter()
                .map(|(name, text)| {
                    (
                        Arc::as_ptr(name) as *const u8 as usize,
                        Arc::as_ptr(text) as *const u8 as usize,
                    )
                })
                .collect(),
        );
        if let Some((.., customs)) = self.caches.customs.get(&key) {
            return customs.clone();
        }

        let customs = Arc::new(resolve_customs(inherited, own));
        let declarations = own
            .iter()
            .map(|(name, text)| (Arc::clone(name), Arc::clone(text)))
            .collect();
        self.caches
            .customs
            .insert(key, (inherited.clone(), declarations, customs.clone()));
        customs
    }

    fn unset(&self, property: Property, parent: &Styled) -> Value {
        if property.is_inherited() {
            parent.style.get(property)
        } else {
            self.initial.style.get(property)
        }
    }

    fn value(
        &mut self,
        declaration: &Declaration,
        target: Property,
        parent: &Styled,
        customs: &Customs,
        font_size: f32,
        root_font_size: f32,
    ) -> Option<Value> {
        let context = Context::new(
            font_size,
            root_font_size,
            (self.device.width, self.device.height),
            self.device.dark,
        );
        match declaration {
            Declaration::Value(value) => Some(value.clone()),
            Declaration::Keyword(_, keyword) => Some(match keyword {
                Keyword::Initial => self.initial.style.get(target),
                Keyword::Inherit => parent.style.get(target),
                Keyword::Unset | Keyword::Revert => self.unset(target, parent),
            }),
            Declaration::Logical(declaration) => {
                let property = match declaration.as_ref() {
                    Declaration::Keyword(..) => target,
                    declaration => declaration.property()?,
                };
                let value = self.value(
                    declaration,
                    property,
                    parent,
                    customs,
                    font_size,
                    root_font_size,
                )?;
                Some(value.moved(target))
            }
            Declaration::Relative(property, name, text) => {
                let key = (
                    name.clone(),
                    text.clone(),
                    font_size.to_bits(),
                    root_font_size.to_bits(),
                );
                let values = self
                    .caches
                    .relative
                    .entry(key)
                    .or_insert_with(|| {
                        Arc::new(
                            parse_values(name, &mut Parser::new(text), &context)
                                .unwrap_or_default(),
                        )
                    })
                    .clone();
                values
                    .iter()
                    .find(|value| value.property() == *property)
                    .cloned()
            }
            Declaration::Variable(property, name, text) => {
                let key = (
                    Arc::as_ptr(text) as *const u8 as usize,
                    Arc::as_ptr(customs) as usize,
                );
                let substituted = self
                    .caches
                    .substituted
                    .entry(key)
                    .or_insert_with(|| {
                        let substituted = substitute(text, customs).map(Arc::from);
                        (customs.clone(), text.clone(), substituted)
                    })
                    .2
                    .clone();
                let values = substituted.and_then(|substituted| {
                    let key = (
                        substituted,
                        Arc::as_ptr(name) as *const u8 as usize,
                        font_size.to_bits(),
                        root_font_size.to_bits(),
                    );
                    self.caches
                        .parsed
                        .entry(key)
                        .or_insert_with_key(|(text, ..)| {
                            let values = parse_values(name, &mut Parser::new(text), &context);
                            (name.clone(), values.ok().map(Arc::new))
                        })
                        .1
                        .clone()
                });
                Some(
                    values
                        .and_then(|values| {
                            values
                                .iter()
                                .find(|value| value.property() == *property)
                                .cloned()
                        })
                        .unwrap_or_else(|| self.unset(*property, parent)),
                )
            }
            Declaration::Custom(..) => None,
        }
    }
}

impl Drop for Cascade<'_> {
    fn drop(&mut self) {
        if self.caches.len() < CACHES_LIMIT {
            let caches = std::mem::take(&mut self.caches);
            *self.rules.caches.lock().unwrap() = Some((self.device, caches));
        }
    }
}

struct Twin {
    identity: usize,
    parent: Option<usize>,
    node: usize,
    revalidated: Vec<usize>,
    styled: Styled,
}

fn twin_key(parent: Option<usize>, node: &Node, revalidated: &[usize]) -> u64 {
    let element = node.element().unwrap();
    let mut hasher = FxHasher::default();
    parent.hash(&mut hasher);
    element.name.hash(&mut hasher);
    for (name, value) in &element.attributes {
        name.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    element.state.bits().hash(&mut hasher);
    revalidated.hash(&mut hasher);
    hasher.finish()
}

fn is_same_element(twin: &Node, node: &Node) -> bool {
    let (twin, element) = (twin.element().unwrap(), node.element().unwrap());
    twin.name == element.name
        && twin.attributes == element.attributes
        && twin.state == element.state
}

pub(crate) fn needs_revalidation(selector: &Selector<Impl>) -> bool {
    selector
        .iter_raw_match_order()
        .any(|component| match component {
            Component::Combinator(Combinator::NextSibling | Combinator::LaterSibling)
            | Component::Nth(_)
            | Component::NthOf(_)
            | Component::Empty
            | Component::Has(_) => true,
            Component::Is(list) | Component::Where(list) | Component::Negation(list) => {
                list.slice().iter().any(needs_revalidation)
            }
            _ => false,
        })
}

fn uses_viewport_units(declaration: &Declaration) -> bool {
    let has_unit = |text: &str| {
        ["vw", "vh", "vmin", "vmax"]
            .iter()
            .any(|unit| text.contains(unit))
    };
    match declaration {
        Declaration::Relative(_, _, text)
        | Declaration::Variable(_, _, text)
        | Declaration::Custom(_, text) => has_unit(text),
        Declaration::Logical(declaration) => uses_viewport_units(declaration),
        _ => false,
    }
}

struct Walk<'a> {
    marks: &'a [Option<Reach>],
    is_on_path: &'a [bool],
}

fn clear_descendants(dom: &Dom, styles: &mut [Option<Styled>], id: usize) -> bool {
    let mut has_cleared = false;
    for child in dom.nodes[id].children() {
        if styles[child].take().is_some() {
            clear_descendants(dom, styles, child);
            has_cleared = true;
        }
    }
    has_cleared
}

fn snap_border(width: f32, scale: f32) -> f32 {
    if width > 0.0 && width < 1.0 / scale {
        1.0 / scale
    } else {
        (width * scale).floor() / scale
    }
}

fn fix_up(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    box_parent: Display,
    is_root: bool,
    scale: f32,
) {
    let parent_color = match &parent.inherited_text.color {
        Color::Rgba(rgba) => *rgba,
        _ => Rgba::BLACK,
    };
    let color = Color::Rgba(style.inherited_text.color.resolve(parent_color));
    if style.inherited_text.color != color {
        style.inherited_text.color = color;
    }
    let font_weight = relative_font_weight(style.font.font_weight, parent.font.font_weight);
    if style.font.font_weight != font_weight {
        style.font.font_weight = font_weight;
    }
    if style.inherited_text.text_align == TextAlign::CenterOrInherit {
        style.inherited_text.text_align = match parent.inherited_text.text_align {
            TextAlign::Start => TextAlign::Center,
            align => align,
        };
    }
    if style.inherited_text.text_align == TextAlign::MatchParent {
        let is_rtl = parent.inherited_box.direction == Direction::Rtl;
        style.inherited_text.text_align = match parent.inherited_text.text_align {
            TextAlign::Start if is_rtl => TextAlign::Right,
            TextAlign::Start | TextAlign::MatchParent => TextAlign::Left,
            TextAlign::End if is_rtl => TextAlign::Left,
            TextAlign::End => TextAlign::Right,
            align => align,
        };
    }

    let shape = if style.inherited_box.writing_mode == WritingMode::HorizontalTb {
        EmphasisShape::Circle
    } else {
        EmphasisShape::Sesame
    };
    if let TextEmphasisStyle::Shape {
        shape: None,
        is_open,
    } = style.inherited_text.text_emphasis_style
    {
        style.inherited_text.text_emphasis_style = TextEmphasisStyle::Shape {
            shape: Some(shape),
            is_open,
        };
    }

    let is_out_of_flow = matches!(
        style.geometry.position,
        Position::Absolute | Position::Fixed
    );
    if is_out_of_flow && style.layout.float != Float::None {
        style.layout.float = Float::None;
    }
    let is_item = matches!(
        box_parent,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    );
    let is_in_ruby = matches!(box_parent, Display::Ruby | Display::RubyText);
    let display = if is_root || is_out_of_flow || style.layout.float != Float::None || is_item {
        style.layout.display.blockified()
    } else if is_in_ruby {
        style.layout.display.inlinified()
    } else {
        style.layout.display
    };
    if style.layout.display != display {
        style.layout.display = display;
    }
    if style.layout.display == Display::Inline
        && style.inherited_box.writing_mode != parent.inherited_box.writing_mode
    {
        style.layout.display = Display::InlineBlock;
    }

    let border = &style.border;
    let widths = [
        border.border_top_width,
        border.border_right_width,
        border.border_bottom_width,
        border.border_left_width,
    ];
    let styles = [
        border.border_top_style,
        border.border_right_style,
        border.border_bottom_style,
        border.border_left_style,
    ];
    let snapped = std::array::from_fn(|side| {
        if matches!(styles[side], BorderStyle::None | BorderStyle::Hidden) {
            0.0
        } else {
            snap_border(widths[side], scale)
        }
    });
    if snapped != widths {
        let border = &mut *style.border;
        [
            border.border_top_width,
            border.border_right_width,
            border.border_bottom_width,
            border.border_left_width,
        ] = snapped;
    }
    let outline_width = snap_border(style.outline.outline_width, scale);
    if style.outline.outline_width != outline_width {
        style.outline.outline_width = outline_width;
    }

    let scrolls = |overflow: Overflow| !matches!(overflow, Overflow::Visible | Overflow::Clip);
    let inside = style.layout.display.inside();
    if inside == DisplayInside::TableRow {
        style.layout.overflow_x = Overflow::Visible;
        style.layout.overflow_y = Overflow::Visible;
    } else if inside == DisplayInside::Table
        && (scrolls(style.layout.overflow_x) || scrolls(style.layout.overflow_y))
    {
        let hidden_or_visible = |overflow: Overflow| match overflow {
            Overflow::Hidden => Overflow::Hidden,
            _ => Overflow::Visible,
        };
        let (x, y) = (
            hidden_or_visible(style.layout.overflow_x),
            hidden_or_visible(style.layout.overflow_y),
        );
        let both = if x == y { x } else { Overflow::Visible };
        style.layout.overflow_x = both;
        style.layout.overflow_y = both;
    } else if scrolls(style.layout.overflow_x) != scrolls(style.layout.overflow_y) {
        let fixed = |overflow: Overflow| match overflow {
            Overflow::Visible => Overflow::Auto,
            Overflow::Clip => Overflow::Hidden,
            overflow => overflow,
        };
        style.layout.overflow_x = fixed(style.layout.overflow_x);
        style.layout.overflow_y = fixed(style.layout.overflow_y);
    }
}

fn resolve_customs(
    inherited: &FxHashMap<Arc<str>, Arc<str>>,
    own: &[(&Arc<str>, &Arc<str>)],
) -> FxHashMap<Arc<str>, Arc<str>> {
    let mut customs = inherited.clone();
    let mut pending: FxHashMap<Arc<str>, Arc<str>> = FxHashMap::default();
    for (name, text) in own {
        if has_variable(text) {
            pending.insert((*name).clone(), (*text).clone());
        } else {
            customs.insert((*name).clone(), (*text).clone());
        }
    }

    fn resolve(
        name: &Arc<str>,
        customs: &mut FxHashMap<Arc<str>, Arc<str>>,
        pending: &mut FxHashMap<Arc<str>, Arc<str>>,
        visiting: &mut Vec<Arc<str>>,
    ) {
        let Some(text) = pending.remove(name) else {
            return;
        };
        if visiting.contains(name) {
            customs.remove(name);
            return;
        }
        visiting.push(name.clone());
        for reference in references(&text) {
            if pending.contains_key(reference.as_str()) {
                resolve(&Arc::from(reference.as_str()), customs, pending, visiting);
            }
        }
        visiting.pop();
        match substitute(&text, customs) {
            Some(value) => {
                customs.insert(name.clone(), value.into());
            }
            None => {
                customs.remove(name);
            }
        }
    }

    let names: Vec<Arc<str>> = pending.keys().cloned().collect();
    for name in names {
        resolve(&name, &mut customs, &mut pending, &mut Vec::new());
    }
    customs
}

fn references(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find("var(") {
        rest = &rest[index + 4..];
        let name: String = rest
            .trim_start()
            .chars()
            .take_while(|&c| c != ',' && c != ')' && !c.is_whitespace())
            .collect();
        names.push(name);
    }
    names
}

pub fn substitute(text: &str, customs: &FxHashMap<Arc<str>, Arc<str>>) -> Option<String> {
    let mut out = String::new();
    substitute_into(&mut Parser::new(text), customs, &mut out).then_some(out)
}

fn substitute_into(
    input: &mut Parser,
    customs: &FxHashMap<Arc<str>, Arc<str>>,
    out: &mut String,
) -> bool {
    loop {
        let start = input.position();
        let Ok(token) = input.next_including_whitespace_and_comments() else {
            return true;
        };
        let closing = match token {
            Token::Function(name) if name.eq_ignore_ascii_case("var") => {
                let substituted = input.parse_nested_block(|input| {
                    let name = input.expect_ident_cloned()?;
                    if let Some(value) = customs.get(&*name) {
                        while input.next().is_ok() {}
                        return Ok::<_, ParseError<()>>(Some(value.to_string()));
                    }
                    if input.expect_comma().is_err() {
                        return Ok(None);
                    }
                    let mut fallback = String::new();
                    Ok(substitute_into(input, customs, &mut fallback).then_some(fallback))
                });
                match substituted {
                    Ok(Some(value)) => {
                        out.push(' ');
                        out.push_str(value.trim());
                        out.push(' ');
                        continue;
                    }
                    _ => return false,
                }
            }
            Token::Function(_) | Token::ParenthesisBlock => ")",
            Token::SquareBracketBlock => "]",
            Token::CurlyBracketBlock => "}",
            _ => {
                out.push_str(input.slice_from(start));
                continue;
            }
        };
        out.push_str(input.slice_from(start));
        let is_valid = input
            .parse_nested_block(|input| {
                Ok::<_, ParseError<()>>(substitute_into(input, customs, out))
            })
            .unwrap_or(false);
        if !is_valid {
            return false;
        }
        out.push_str(closing);
    }
}
