use super::{Mode, han, internal_punctuation, klreq};
use crate::font::{FaceId, Fonts};
use crate::shape::is_mark;
use crate::style::Orientation;
use crate::tree::{Ruby, Span};
use rustc_hash::FxHashMap;

impl Mode {
    pub(crate) fn substitutions(
        self,
        fonts: &mut Fonts,
        text: &str,
        spans: &[Span],
        rubies: &[Ruby],
        vertical: bool,
    ) -> FxHashMap<u32, (char, FaceId)> {
        let mut forms = FxHashMap::default();
        let Some(first) = spans.first() else {
            return forms;
        };
        let start = first.text.start;
        let end = spans.last().unwrap().text.end;
        let text = &text[start as usize..end as usize];
        let mut index = 0;
        let mut face = |at: u32, ch: char| {
            while spans[index].text.end <= at {
                index += 1;
            }
            let span = &spans[index];
            if span.atom != 0 || vertical && span.tcy != 0 {
                return None;
            }
            if ch == '-' {
                let i = rubies.partition_point(|ruby| ruby.base.end <= at);
                if rubies.get(i).is_some_and(|ruby| ruby.base.contains(&at)) {
                    return None;
                }
            } else if span.style.orientation == Orientation::Sideways
                || text[(at - start) as usize..]
                    .chars()
                    .nth(1)
                    .is_some_and(is_mark)
            {
                return None;
            }
            let stack = fonts.stack_for(&span.style);
            let face = fonts.face_for(stack, ch, false, span.style.locale.as_deref());
            fonts.covers(face, ch).then_some((ch, face))
        };

        if vertical
            && (self == Self::Korean
                || matches!(self, Self::Chinese(..)) && text.contains(['“', '‘']))
        {
            self.vertical_forms(text, start, face)
        } else {
            for (i, _) in text.match_indices('\u{ad}') {
                let at = start + i as u32;
                if let Some(hyphen) = face(at, '-') {
                    forms.insert(at, hyphen);
                }
            }
            forms
        }
    }

    pub(super) fn vertical_forms(
        self,
        text: &str,
        start: u32,
        mut resolve: impl FnMut(u32, char) -> Option<(char, FaceId)>,
    ) -> FxHashMap<u32, (char, FaceId)> {
        let mut forms = FxHashMap::default();
        let mut opens = Vec::new();
        let mut last_local = None;
        let mut local_run = false;
        let mut previous = None;
        let mut chars = text.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            let at = start + i as u32;
            let before = previous.replace(ch);
            if han(ch) || self == Self::Korean && klreq::hangul(ch) {
                last_local = Some(at);
                local_run = true;
                continue;
            }
            if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}' | '“' | '‘')
                || ch.is_ascii_alphabetic()
            {
                local_run = false;
            }
            match ch {
                '\u{ad}' => {
                    if let Some(hyphen) = resolve(at, '-') {
                        forms.insert(at, hyphen);
                    }
                }
                '“' | '‘' => {
                    let (closing, form) = if ch == '“' {
                        ('”', '『')
                    } else {
                        ('’', '「')
                    };
                    opens.push((closing, at, resolve(at, form)));
                }
                '”' | '’' => {
                    if ch == '’'
                        && before
                            .zip(chars.peek().copied())
                            .is_some_and(|(a, (_, b))| internal_punctuation(a, ch, b))
                    {
                        continue;
                    }
                    let Some((_, open, opening)) =
                        opens.pop_if(|&mut (expected, _, _)| ch == expected)
                    else {
                        continue;
                    };
                    let closing = if ch == '”' { '』' } else { '」' };
                    if let Some(opening) = opening
                        && last_local.is_some_and(|pos| pos > open)
                        && let Some(closing) = resolve(at, closing)
                    {
                        forms.insert(open, opening);
                        forms.insert(at, closing);
                    }
                }
                '.' | ',' | '．' | '，' if self == Self::Korean => {
                    if let Some(before) = before
                        && let Some(stop) = klreq::vertical_stop(
                            ch,
                            before,
                            chars.peek().map(|&(_, c)| c),
                            local_run,
                        )
                        && let Some(stop) = resolve(at, stop)
                    {
                        forms.insert(at, stop);
                    }
                }
                _ => (),
            }
        }
        forms
    }
}
