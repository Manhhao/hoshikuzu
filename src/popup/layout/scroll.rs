use crate::geom::Rect;

use super::{PopupDocument, PopupLayout};

#[derive(Clone, Copy)]
pub struct TermScroll {
    pub(super) element: usize,
    rect: Rect,
    pub offset: f32,
    pub max_offset: f32,
}

impl PopupLayout {
    pub(super) fn find_term_scroll(&self, document: &PopupDocument) -> Option<TermScroll> {
        let element = document.elements_with_class("expression-scroll").next()?;
        let term = document.dom.nodes[element].first_child?;
        let (rect, term) = (self.node_rects[element]?, self.node_rects[term]?);

        let max_offset = term.x + term.width - rect.x - rect.width;
        (max_offset >= 1.0).then_some(TermScroll {
            element,
            rect,
            offset: 0.0,
            max_offset,
        })
    }

    pub(crate) fn scroll_term(&mut self, offset: f32) {
        if let Some(scroll) = &mut self.term_scroll {
            scroll.offset = offset.clamp(0.0, scroll.max_offset);
        }
    }

    pub(crate) fn term_scroll_of(&self, element: usize) -> Option<TermScroll> {
        self.term_scroll.filter(|scroll| scroll.element == element)
    }

    pub(super) fn run_scroll_offset(&self, run: usize) -> f32 {
        let origin = self.runs[run].0;
        self.term_scroll
            .filter(|scroll| scroll.rect.contains(origin.x, origin.y))
            .map_or(0.0, |scroll| scroll.offset)
    }
}
