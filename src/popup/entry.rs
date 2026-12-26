use super::commands::Command;
use super::layout::{self, ElementHit, PopupLayout, PopupScan, SelectableText, TextHit};
use super::{ButtonSlot, KanjiResult, LookupResult, Popup, PopupLink};
use crate::shape::Shaper;

use super::{Dom, FxHashMap, Styled};
use crate::geom::Rect;
use crate::layout::query::Caret;
use std::ops::Range;

pub struct PopupDocument {
    pub(crate) dom: Dom<'static>,
    pub(crate) width: f32,
    pub(super) toggled: Vec<usize>,
    pub(super) styles: Vec<Option<Styled>>,
    pub(super) container_sizes: FxHashMap<usize, (f32, f32)>,
    pub(super) asks_containers: bool,
    pub(super) layout_end: Option<usize>,
}

pub enum PopupAction {
    Kanji(char),
    Toggle(usize),
    Description(String),
    Link(PopupLink),
    Text(TextHit),
    None,
}

pub struct MiningButton {
    pub duplicate: bool,
    pub failed: bool,
    pub enabled: bool,
    pub show_note: bool,
}

pub struct PopupEntry {
    pub(crate) document: PopupDocument,
    layout: PopupLayout,
    selectable: SelectableText,
}

impl PopupEntry {
    pub fn open(
        popup: &Popup,
        shaper: &mut Shaper,
        result: &LookupResult,
        index: usize,
        width: f32,
    ) -> Self {
        Self::new(popup, shaper, popup.styled_entry(result, index, width))
    }

    pub fn open_first_dictionary(
        popup: &Popup,
        shaper: &mut Shaper,
        result: &LookupResult,
        index: usize,
        width: f32,
    ) -> Self {
        let mut document = popup.styled_entry(result, index, width);
        document.layout_end = document.after_first_open_dictionary();
        Self::new(popup, shaper, document)
    }

    pub fn lay_out_rest(&mut self, popup: &Popup, shaper: &mut Shaper) -> bool {
        self.update(popup, shaper, |document, _| {
            document.layout_end.take().is_some()
        })
    }

    pub fn open_kanji(
        popup: &Popup,
        shaper: &mut Shaper,
        result: &KanjiResult,
        width: f32,
    ) -> Self {
        Self::new(popup, shaper, popup.styled_kanji(result, width))
    }

    pub fn open_snippet(
        popup: &Popup,
        shaper: &mut Shaper,
        content: &serde_json::Value,
        width: f32,
    ) -> Self {
        Self::new(popup, shaper, popup.styled_snippet(content, width))
    }

    fn new(popup: &Popup, shaper: &mut Shaper, mut document: PopupDocument) -> Self {
        let layout = layout::lay_out(&mut document, popup, shaper);
        Self {
            selectable: layout.selectable(&document),
            document,
            layout,
        }
    }

    pub(crate) fn update(
        &mut self,
        popup: &Popup,
        shaper: &mut Shaper,
        change: impl FnOnce(&mut PopupDocument, &Popup) -> bool,
    ) -> bool {
        let changed = change(&mut self.document, popup);
        if changed {
            self.layout =
                layout::lay_out_again(&mut self.document, popup, shaper, &mut self.layout);
            self.selectable = self.layout.selectable(&self.document);
        }
        changed
    }

    pub fn set_width(
        &mut self,
        popup: &Popup,
        shaper: &mut Shaper,
        width: f32,
        needs_restyle: bool,
    ) {
        self.update(popup, shaper, |document, popup| {
            document.set_width(width);
            if needs_restyle {
                document.set_theme(popup);
                document.restyle(popup);
            }
            true
        });
    }

    pub fn set_dark(&mut self, popup: &mut Popup, shaper: &mut Shaper, dark: bool) {
        popup.set_dark(dark);
        self.set_width(popup, shaper, self.document.width(), true);
    }

    pub fn toggle(&mut self, popup: &Popup, shaper: &mut Shaper, elements: &[usize]) {
        self.update(popup, shaper, |document, popup| {
            document.layout_end = None;
            for &element in elements {
                document.toggle(popup, element);
            }
            true
        });
    }

    pub fn hover(&mut self, popup: &Popup, shaper: &mut Shaper, element: Option<usize>) -> bool {
        self.update(popup, shaper, |document, popup| {
            document.set_hover(popup, element)
        })
    }

    pub fn toggled(&self) -> &[usize] {
        self.document.toggled()
    }

    pub fn link(&self, element: usize) -> Option<PopupLink> {
        self.document.link(element)
    }

    pub fn scroll_term(&mut self, offset: f32) {
        self.layout.scroll_term(offset);
    }

    pub fn height(&self) -> f32 {
        self.layout.height()
    }

    pub fn hit_at(&self, x: f32, y: f32) -> Option<ElementHit> {
        self.layout.hit_at(&self.document, x, y)
    }

    pub fn action_at(&self, x: f32, y: f32) -> Option<PopupAction> {
        let hit = self.hit_at(x, y)?;
        let document = &self.document;
        let element = hit.element;

        let action = if document.closest_with_class(element, "kanji-char").is_some() {
            hit.text
                .as_ref()
                .and_then(|text| self.scan(text).text.chars().next())
                .map_or(PopupAction::None, PopupAction::Kanji)
        } else if let Some(details) = document
            .closest_with_tag(element, "summary")
            .and_then(|label| document.parent(label))
        {
            PopupAction::Toggle(details)
        } else if let Some(row) = document.closest_with_class(element, "frequency-toggle") {
            PopupAction::Toggle(row)
        } else if let Some(tag) = document.closest_with_class(element, "deinflection-tag") {
            PopupAction::Description(
                document
                    .attribute(tag, "data-description")
                    .unwrap_or_default()
                    .into(),
            )
        } else if let Some(image) = document.closest_with_class(element, "gloss-image-link")
            && document.is_collapsed_image(image)
        {
            PopupAction::Toggle(image)
        } else if let Some(link) = self.link(element) {
            PopupAction::Link(link)
        } else if let Some(text) = hit.text
            && (document
                .closest_with_class(element, "glossary-content")
                .is_some()
                || document.closest_with_class(element, "expr-tag").is_some())
        {
            PopupAction::Text(text)
        } else {
            PopupAction::None
        };
        Some(action)
    }

    fn selected_summary(&self) -> Option<usize> {
        self.document
            .elements_with_class("selected")
            .find(|&id| self.document.tag(id) == "summary")
    }

    fn dictionary(&self, label: usize) -> Option<&str> {
        self.document
            .attribute(self.document.parent(label)?, "data-dictionary")
    }

    pub fn selected_dictionary(&self) -> Option<&str> {
        self.dictionary(self.selected_summary()?)
    }

    pub fn select_dictionary(
        &mut self,
        popup: &Popup,
        shaper: &mut Shaper,
        x: f32,
        y: f32,
    ) -> bool {
        let Some(label) = self
            .hit_at(x, y)
            .and_then(|hit| self.document.closest_with_tag(hit.element, "summary"))
        else {
            return false;
        };
        let previous = self.selected_summary();
        let select = previous != Some(label) && self.dictionary(label).is_some();
        self.select_summary(popup, shaper, previous, select.then_some(label))
    }

    pub fn set_selected_dictionary(
        &mut self,
        popup: &Popup,
        shaper: &mut Shaper,
        name: Option<&str>,
    ) -> bool {
        let label = name.and_then(|name| {
            (0..self.document.dom.nodes.len())
                .find(|&id| self.document.tag(id) == "summary" && self.dictionary(id) == Some(name))
        });
        self.select_summary(popup, shaper, self.selected_summary(), label)
    }

    fn select_summary(
        &mut self,
        popup: &Popup,
        shaper: &mut Shaper,
        previous: Option<usize>,
        label: Option<usize>,
    ) -> bool {
        if label == previous {
            return false;
        }
        self.update(popup, shaper, |document, popup| {
            if let Some(previous) = previous {
                document.set_class(popup, previous, "selected", false);
            }
            if let Some(label) = label {
                document.set_class(popup, label, "selected", true);
            }
            true
        })
    }

    pub fn scan(&self, hit: &TextHit) -> PopupScan {
        self.layout.scan(hit)
    }

    pub fn selectable_text(&self) -> &str {
        &self.selectable.text
    }

    pub fn caret_at(&self, x: f32, y: f32) -> Option<Caret> {
        self.layout.caret_at(&self.selectable, x, y)
    }

    pub fn text_rects(&self, range: Range<u32>) -> Vec<Rect> {
        self.layout.text_rects(&self.selectable, range)
    }

    pub fn rects(&self, run: usize, range: Range<u32>) -> Vec<Rect> {
        self.layout.rects(run, range)
    }

    pub fn is_selectable_at(&self, x: f32, y: f32) -> bool {
        self.layout.is_selectable_at(&self.document, x, y)
    }

    pub fn set_mining_buttons(
        &mut self,
        popup: &Popup,
        shaper: &mut Shaper,
        buttons: &[MiningButton],
    ) -> bool {
        self.update(popup, shaper, |document, popup| {
            let slots: Vec<_> = document
                .elements_with_class("button-slot")
                .filter_map(|id| {
                    let index: usize = document.attribute(id, "data-slot-index")?.parse().ok()?;
                    let note = document.attribute(id, "data-kind")? == "note";
                    Some((id, note, buttons.get(index)?))
                })
                .collect();

            let mut changed = false;
            for (id, note, button) in slots {
                let mut set = |name, value| {
                    if document.attribute(id, name) != value {
                        changed |= document.set_attribute(popup, id, name, value) || note;
                    }
                };
                if note {
                    set("hidden", (!button.show_note).then_some(""));
                } else {
                    let state = if button.failed {
                        "error"
                    } else if button.duplicate {
                        "duplicate"
                    } else {
                        "default"
                    };
                    set("data-state", Some(state));
                    set(
                        "data-enabled",
                        Some(if button.enabled { "true" } else { "false" }),
                    );
                }
            }
            changed
        })
    }

    pub fn button_slots(&self) -> Vec<ButtonSlot> {
        self.document.button_slots(&self.layout)
    }

    pub fn draw_commands(&self, popup: &Popup, origin: (f32, f32)) -> Vec<Command> {
        self.layout.draw_commands(&self.document, popup, origin)
    }

    pub fn draw_commands_within(
        &self,
        popup: &Popup,
        origin: (f32, f32),
        visible: (f32, f32),
    ) -> Vec<Command> {
        self.layout
            .draw_commands_within(&self.document, popup, origin, visible)
    }
}
