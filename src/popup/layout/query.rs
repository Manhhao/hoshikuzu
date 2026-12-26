use rustc_hash::FxHashMap;

use crate::css::dom::Kind;
use crate::css::types::{PointerEvents, UserSelect, Visibility};
use crate::geom::Rect;
use crate::layout::query::Caret;
use crate::tree::{OBJECT_REPLACEMENT, Span};

use super::{ElementOrigin, LaidRun, Paint, PopupDocument, PopupLayout};

pub struct ElementHit {
    pub element: usize,
    pub text: Option<TextHit>,
}

pub struct TextHit {
    pub run: usize,
    pub node: usize,
    pub range: std::ops::Range<u32>,
    pub caret: u32,
}

pub struct SelectableText {
    pub text: String,
    parts: Vec<(usize, std::ops::Range<u32>, u32)>,
}

pub struct PopupScan {
    pub text: String,
    pub text_before: String,
    pub rect: Rect,
}

impl PopupLayout {
    pub fn height(&self) -> f32 {
        self.height
    }

    pub fn hit_at(&self, document: &PopupDocument, x: f32, y: f32) -> Option<ElementHit> {
        let mut inside_clips = vec![(true, x)];
        let mut found = None;
        for op in &self.paint {
            let (is_inside_clips, x) = *inside_clips.last().unwrap();

            match *op {
                Paint::Box(id, rect, _, _)
                    if is_inside_clips && rect.contains(x, y) && receives_events(document, id) =>
                {
                    found = Some(ElementHit {
                        element: id,
                        text: None,
                    })
                }
                Paint::Run(k) if is_inside_clips => {
                    found = self.run_hit_at(document, k, x, y).or(found)
                }
                Paint::Bullet(k) if is_inside_clips && self.bullets[k].1.contains(x, y) => {
                    found = Some(ElementHit {
                        element: self.bullets[k].0,
                        text: None,
                    })
                }
                Paint::PushLayer(..) => inside_clips.push((is_inside_clips, x)),
                Paint::PushClip(id, rect) => {
                    let offset = self.term_scroll_of(id).map_or(0.0, |scroll| scroll.offset);
                    inside_clips.push((is_inside_clips && rect.contains(x, y), x + offset))
                }
                Paint::Pop => {
                    inside_clips.pop();
                }
                _ => {}
            }
        }

        found
    }

    fn run_hit_at(
        &self,
        document: &PopupDocument,
        run: usize,
        x: f32,
        y: f32,
    ) -> Option<ElementHit> {
        let laid_run = &self.runs[run].1;
        let (x0, y0) = self.run_origin(run);
        let found = laid_run
            .origins
            .iter()
            .rev()
            .find_map(|origin| match *origin {
                ElementOrigin::Node(id)
                    if matches!(document.dom.nodes[id].kind, Kind::Text(_))
                        && self.text_lines[id].iter().any(|rect| rect.contains(x, y)) =>
                {
                    Some(id)
                }
                _ => None,
            });

        if let Some(node) = found {
            let parent = document.dom.nodes[node].parent?;
            let caret = laid_run
                .index()
                .caret_at(0, x - x0, y - y0)
                .map(|c| c.offset);
            let spans: Vec<_> = laid_run
                .tree
                .paragraphs
                .iter()
                .flat_map(|p| &p.spans)
                .filter(|s| {
                    matches!(laid_run.origins[s.element as usize], ElementOrigin::Node(id) if id == node)
                })
                .collect();
            let text = spans
                .iter()
                .find(|s| caret.is_some_and(|c| s.text.start <= c && c <= s.text.end))
                .or(spans.first())
                .map(|span| {
                    let caret = caret
                        .unwrap_or(span.text.start)
                        .clamp(span.text.start, span.text.end);
                    let range = laid_run
                        .index()
                        .hit_at(0, x - x0, y - y0)
                        .map(|hit| hit.range)
                        .filter(|range| span.text.contains(&range.start))
                        .unwrap_or(caret..caret);
                    TextHit {
                        run,
                        node,
                        caret,
                        range,
                    }
                });

            return receives_events(document, parent).then_some(ElementHit {
                element: parent,
                text,
            });
        }

        None
    }

    fn run_origin(&self, run: usize) -> (f32, f32) {
        let (rect, laid_run) = &self.runs[run];
        (
            rect.x,
            rect.y + laid_run.layout.pages[0] - laid_run.layout.origin,
        )
    }

    fn scrolled_run_origin(&self, run: usize) -> (f32, f32) {
        let (x, y) = self.run_origin(run);
        (x - self.run_scroll_offset(run), y)
    }

    pub fn scan(&self, hit: &TextHit) -> PopupScan {
        let laid_run = &self.runs[hit.run].1;
        let (dx, dy) = self.scrolled_run_origin(hit.run);
        let first = laid_run.index().rects(hit.range.clone()).into_iter().next();
        let rect = first.map_or(Rect::default(), |(_, rect)| Rect {
            x: rect.x + dx,
            y: rect.y + dy,
            width: rect.width,
            height: rect.height,
        });
        let before = laid_run
            .index()
            .text_before(&laid_run.tree, hit.range.start);

        PopupScan {
            text: laid_run.index().text_from(&laid_run.tree, hit.range.start),
            text_before: before,
            rect,
        }
    }

    #[cfg(feature = "tools")]
    pub fn text(&self, run: usize, range: std::ops::Range<u32>) -> String {
        let laid_run = &self.runs[run].1;
        laid_run.index().text(&laid_run.tree, range)
    }

    pub fn rects(&self, run: usize, range: std::ops::Range<u32>) -> Vec<Rect> {
        let (dx, dy) = self.scrolled_run_origin(run);
        self.runs[run]
            .1
            .index()
            .rects(range)
            .into_iter()
            .map(|(_, rect)| Rect {
                x: rect.x + dx,
                y: rect.y + dy,
                width: rect.width,
                height: rect.height,
            })
            .collect()
    }

    fn text_pieces(&self) -> Vec<(usize, std::ops::Range<u32>, bool)> {
        let mut inner_runs: FxHashMap<(usize, usize), Vec<usize>> = FxHashMap::default();
        for (run, &atom) in self.nested_in.iter().enumerate() {
            if let Some(atom) = atom {
                inner_runs.entry(atom).or_default().push(run);
            }
        }

        let mut pieces = Vec::new();
        for run in (0..self.runs.len()).filter(|&k| self.nested_in[k].is_none()) {
            self.add_text_pieces(run, false, &inner_runs, &mut pieces);
        }
        pieces
    }

    #[cfg(feature = "tools")]
    pub fn content_width(&self) -> f32 {
        self.text_lines
            .iter()
            .flatten()
            .chain(self.inline_pieces.iter().map(|(_, r, _)| r))
            .map(|r| r.x + r.width)
            .fold(0.0, f32::max)
    }

    #[cfg(feature = "tools")]
    pub fn text_ends(&self) -> Option<((usize, u32), (usize, u32))> {
        let pieces = self.text_pieces();
        let (first, last) = (pieces.first()?, pieces.last()?);
        Some(((first.0, first.1.start), (last.0, last.1.end)))
    }

    #[cfg(feature = "tools")]
    pub fn selection(&self, from: (usize, u32), to: (usize, u32)) -> (String, Vec<Rect>) {
        let pieces = self.text_pieces();
        let piece_at = |(run, caret): (usize, u32)| {
            (
                pieces
                    .iter()
                    .position(|p| p.0 == run && p.1.start <= caret && caret <= p.1.end)
                    .unwrap(),
                caret,
            )
        };
        let (start, end) = (
            piece_at(from).min(piece_at(to)),
            piece_at(from).max(piece_at(to)),
        );
        let mut text = String::new();
        let mut rects = Vec::new();
        for (k, (run, range, joined)) in pieces.iter().enumerate().take(end.0 + 1).skip(start.0) {
            let range = if k == start.0 { start.1 } else { range.start }..if k == end.0 {
                end.1
            } else {
                range.end
            };
            let part = self.text(*run, range.clone());

            if !text.is_empty() && !part.is_empty() && !joined {
                text.push('\n');
            }

            text.push_str(&part);
            rects.extend(self.rects(*run, range));
        }

        (text, rects)
    }

    pub fn selectable(&self, document: &PopupDocument) -> SelectableText {
        let mut spans = Vec::new();
        for (run, range, joined) in self.text_pieces() {
            self.add_selectable_spans(document, run, range, joined, &mut spans);
        }

        let mut selectable = SelectableText {
            text: String::new(),
            parts: Vec::new(),
        };
        for (run, range, joined) in spans {
            if !joined && !selectable.text.is_empty() {
                selectable.text.push('\n');
            }

            let text = &self.runs[run].1.tree.text[range.start as usize..range.end as usize];
            selectable
                .parts
                .push((run, range, selectable.text.len() as u32));
            selectable.text.push_str(text);
        }

        selectable
    }

    fn add_selectable_spans(
        &self,
        document: &PopupDocument,
        run: usize,
        range: std::ops::Range<u32>,
        mut joined: bool,
        out: &mut Vec<(usize, std::ops::Range<u32>, bool)>,
    ) {
        let laid_run = &self.runs[run].1;
        let paragraphs = laid_run
            .tree
            .paragraphs
            .iter()
            .filter(|p| p.text.end > range.start && p.text.start < range.end);

        for paragraph in paragraphs {
            for span in paragraph
                .spans
                .iter()
                .filter(|s| is_span_selectable(document, laid_run, s))
            {
                let part = span.text.start.max(range.start)..span.text.end.min(range.end);
                if part.is_empty() {
                    continue;
                }

                match out.last_mut() {
                    Some((last, text, _)) if joined && *last == run && text.end == part.start => {
                        text.end = part.end
                    }
                    _ => out.push((run, part, joined)),
                }
                joined = true;
            }
            joined = false;
        }
    }

    pub fn caret_at(&self, selectable: &SelectableText, x: f32, y: f32) -> Option<Caret> {
        let distance = |r: &Rect| {
            let dx = (r.x - x).max(x - r.x - r.width).max(0.0);
            let dy = (r.y - y).max(y - r.y - r.height).max(0.0);
            (dy, dx)
        };
        let distances = selectable.parts.iter().flat_map(|part| {
            self.rects(part.0, part.1.clone())
                .into_iter()
                .map(move |line| (distance(&line), part))
        });
        let (_, (run, range, start)) =
            distances.min_by(|(a, _), (b, _)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))?;

        let (x0, y0) = self.scrolled_run_origin(*run);
        let caret = self.runs[*run].1.index().caret_at(0, x - x0, y - y0)?;
        let offset = caret.offset.clamp(range.start, range.end);

        Some(Caret {
            offset: start + offset - range.start,
            is_line_end: caret.is_line_end && offset == caret.offset || caret.offset > range.end,
        })
    }

    pub fn text_rects(
        &self,
        selectable: &SelectableText,
        range: std::ops::Range<u32>,
    ) -> Vec<Rect> {
        selectable
            .parts
            .iter()
            .filter(|(_, part, start)| {
                range.start < start + part.len() as u32 && *start < range.end
            })
            .flat_map(|(run, part, start)| {
                let from = range.start.max(*start) - start + part.start;
                let to = range.end.min(start + part.len() as u32) - start + part.start;
                self.rects(*run, from..to)
            })
            .collect()
    }

    pub fn is_selectable_at(&self, document: &PopupDocument, x: f32, y: f32) -> bool {
        self.hit_at(document, x, y)
            .and_then(|hit| hit.text)
            .is_some_and(|text| is_user_selectable(document, text.node))
    }

    fn add_text_pieces(
        &self,
        run: usize,
        mut joined: bool,
        inner_runs: &FxHashMap<(usize, usize), Vec<usize>>,
        out: &mut Vec<(usize, std::ops::Range<u32>, bool)>,
    ) {
        let text = &self.runs[run].1.tree.text;
        let mut start = 0;

        for (n, (at, _)) in text.match_indices(OBJECT_REPLACEMENT).enumerate() {
            out.push((run, start as u32..at as u32, joined));
            joined |= start < at;

            for &inner in inner_runs.get(&(run, n)).into_iter().flatten() {
                self.add_text_pieces(inner, joined, inner_runs, out);
                joined = false;
            }

            joined = true;
            start = at + OBJECT_REPLACEMENT.len_utf8();
        }

        out.push((run, start as u32..text.len() as u32, joined));
    }
}

fn is_span_selectable(document: &PopupDocument, laid_run: &LaidRun, span: &Span) -> bool {
    match laid_run.origins[span.element as usize] {
        ElementOrigin::Node(id) => is_user_selectable(document, id),
        _ => false,
    }
}

fn is_user_selectable(document: &PopupDocument, id: usize) -> bool {
    let mut node = Some(id);
    while let Some(id) = node {
        match document.computed_style(id).map(|s| s.layout.user_select) {
            Some(UserSelect::None) => return false,
            Some(UserSelect::Auto) | None => node = document.dom.nodes[id].parent,
            Some(_) => return true,
        }
    }

    true
}

fn receives_events(document: &PopupDocument, id: usize) -> bool {
    document.computed_style(id).is_some_and(|s| {
        let has_pointer_events = s.inherited_box.pointer_events != PointerEvents::None;
        has_pointer_events && s.inherited_box.visibility == Visibility::Visible
    })
}
