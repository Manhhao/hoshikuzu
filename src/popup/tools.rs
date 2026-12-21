use cssparser::ToCss;
use rustc_hash::FxHashSet;

use crate::css::cascade::Matching;
use crate::css::selectors::PseudoElement;
use crate::geom::Rect;
use crate::stats::Stats;

pub use super::content::inline_declarations;
pub use crate::css::dom::{Dom, Element, ElementState, Kind, Node};

use super::layout::{LaidRun, PopupLayout};
use super::{KanjiResult, LookupResult, Popup, PopupDocument};

impl Popup {
    pub fn set_lays_out_skipped_content(&mut self, lays_out_skipped_content: bool) {
        self.lays_out_skipped_content = lays_out_skipped_content;
    }

    pub fn dictionary_count(&self) -> usize {
        self.dictionaries.len()
    }

    pub fn dictionary_rules(&self, name: &str) -> Option<(usize, Vec<(usize, String)>)> {
        let index = self
            .dictionaries
            .iter()
            .position(|dictionary| dictionary == name)?;
        let selectors = self.dictionary_sheets[index]
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| !rule.declarations.is_empty())
            .map(|(index, rule)| (index, rule.selectors.to_css_string()))
            .collect();

        Some((self.base_sheets.len() + index, selectors))
    }

    pub fn unstyled_entry_document(
        &self,
        entry: &LookupResult,
        index: usize,
        width: f32,
    ) -> PopupDocument {
        self.build_entry_document(entry, index, width)
    }

    pub fn unstyled_kanji_document(&self, kanji: &KanjiResult, width: f32) -> PopupDocument {
        self.build_document(width, |builder, root_attributes| {
            builder.kanji(kanji, root_attributes)
        })
    }
}

impl PopupDocument {
    pub fn dom(&self) -> &Dom<'static> {
        &self.dom
    }

    pub fn compute_styles(&mut self, popup: &Popup) {
        self.restyle(popup);
    }

    pub fn matched_rules(&self, popup: &Popup) -> FxHashSet<(usize, usize)> {
        let pseudos = [
            None,
            Some(PseudoElement::Before),
            Some(PseudoElement::After),
            Some(PseudoElement::Marker),
            Some(PseudoElement::FirstLetter),
        ];
        let mut matching = Matching::default();
        let mut found = FxHashSet::default();
        for node in self
            .dom
            .nodes
            .iter()
            .filter(|node| node.element().is_some())
        {
            for pseudo in pseudos {
                let matched = popup.rules.matched(
                    node,
                    pseudo,
                    &popup.device,
                    None,
                    &mut matching,
                    &|_| true,
                    None,
                );
                found.extend(matched.iter().map(|matched| matched.order));
            }
        }

        found
    }
}

impl PopupLayout {
    pub fn node_rects(&self) -> &[Option<Rect>] {
        &self.node_rects
    }

    pub fn text_lines(&self) -> &[Vec<Rect>] {
        &self.text_lines
    }

    pub fn element_boxes(&self) -> &[(usize, Rect)] {
        &self.element_boxes
    }

    pub fn inline_pieces(&self) -> &[(usize, Rect, [bool; 2])] {
        &self.inline_pieces
    }

    pub fn runs(&self) -> &[(Rect, LaidRun)] {
        &self.runs
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }
}
