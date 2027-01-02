use super::{Break, Item, LineRules, expand_words, neighbors};

pub(super) struct English;

impl LineRules for English {
    fn prepare(&self, items: &mut [Item]) {
        for i in 1..items.len() {
            let (left, right) = neighbors(items, i);
            if matches!(left.last, '“' | '‘' | '(' | '[' | '{')
                || matches!(
                    right.first,
                    '”' | '’' | ')' | ']' | '}' | ',' | '.' | ':' | ';' | '?' | '!'
                )
            {
                right.before = Break::Prohibited;
            }
        }
    }

    fn expand(&self, items: &mut [Item], extra: f32) {
        expand_words(items, extra);
    }
}
