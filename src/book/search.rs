use std::ops::Range;

use crate::book::Book;
use crate::book::count::{Counts, is_counted};
use crate::font::Fonts;
use crate::sentence::{BRACKETS, SENTENCE_ENDS, TRAILING};
use crate::tree::Tree;

pub struct SearchResult {
    pub spine: usize,
    pub character: usize,
    pub prefix: String,
    pub matched: String,
    pub suffix: String,
    pub length: usize,
}

impl Book {
    pub fn search(&mut self, query: &str, limit: usize, fonts: &mut Fonts) -> Vec<SearchResult> {
        let mut results = Vec::new();
        if query.is_empty() {
            return results;
        }

        for spine in 0..self.spine.len() {
            if let Some(loaded) = self.load_spine_item(spine, fonts) {
                search_tree(
                    &loaded.tree,
                    &loaded.counts,
                    spine,
                    query,
                    limit,
                    &mut results,
                );
            }
            if results.len() >= limit {
                break;
            }
        }

        results
    }
}

fn search_tree(
    tree: &Tree,
    counts: &Counts,
    spine: usize,
    query: &str,
    limit: usize,
    results: &mut Vec<SearchResult>,
) {
    let query: Vec<char> = query.chars().map(fold).collect();

    for paragraph in tree.outer_paragraphs() {
        let start = paragraph.text.start as usize;
        let line = &tree.text[start..paragraph.text.end as usize];
        let mut from = 0;

        while let Some(found) = find_ignoring_case(line, &query, from) {
            let bounds = sentence_around(line, found.clone());
            results.push(SearchResult {
                spine,
                character: counts.count_before((start + found.start) as u32),
                prefix: without_placeholders(&line[bounds.start..found.start]),
                matched: without_placeholders(&line[found.clone()]),
                suffix: without_placeholders(&line[found.end..bounds.end]),
                length: line[found.clone()]
                    .chars()
                    .filter(|&ch| is_counted(ch))
                    .count(),
            });

            if results.len() >= limit {
                return;
            }
            from = found.end;
        }
    }
}

fn without_placeholders(text: &str) -> String {
    text.replace('\u{FFFC}', "")
}

fn fold(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

fn find_ignoring_case(line: &str, query: &[char], from: usize) -> Option<Range<usize>> {
    line[from..].char_indices().find_map(|(at, _)| {
        let start = from + at;
        let mut chars = line[start..].char_indices();
        for &wanted in query {
            let (_, ch) = chars.next()?;
            if fold(ch) != wanted {
                return None;
            }
        }
        let end = chars.next().map_or(line.len(), |(at, _)| start + at);

        Some(start..end)
    })
}

fn sentence_around(line: &str, range: Range<usize>) -> Range<usize> {
    let mut start = line[..range.start]
        .char_indices()
        .rev()
        .find(|&(_, ch)| SENTENCE_ENDS.contains(ch))
        .map_or(0, |(at, ch)| at + ch.len_utf8());
    let mut end = line[range.end..]
        .char_indices()
        .find(|&(_, ch)| SENTENCE_ENDS.contains(ch))
        .map_or(line.len(), |(at, ch)| range.end + at + ch.len_utf8());

    while let Some(ch) = line[end..]
        .chars()
        .next()
        .filter(|&ch| TRAILING.contains(ch))
    {
        end += ch.len_utf8();
    }

    start += line[start..range.start].len() - line[start..range.start].trim_start().len();
    end -= line[range.end..end].len() - line[range.end..end].trim_end().len();

    let mut stack = Vec::new();
    let mut unmatched = Vec::new();
    for ch in line[start..end].chars() {
        if BRACKETS.iter().any(|&(open, _)| open == ch) {
            stack.push(ch);
        } else if BRACKETS.iter().any(|&(_, close)| close == ch) {
            match stack
                .last()
                .is_some_and(|&open| BRACKETS.contains(&(open, ch)))
            {
                true => _ = stack.pop(),
                false => unmatched.push(ch),
            }
        }
    }

    while let Some(&open) = stack.first() {
        if start >= range.start || !line[start..].starts_with(open) {
            break;
        }
        stack.remove(0);
        start += open.len_utf8();
    }

    let mut cursor = end;
    while let Some(&close) = unmatched.last() {
        if cursor <= range.end {
            break;
        }

        let ch = line[..cursor].chars().next_back().unwrap();
        let previous = cursor - ch.len_utf8();
        if ch == close {
            unmatched.pop();
            end = previous;
        } else if !SENTENCE_ENDS.contains(ch) {
            break;
        }
        cursor = previous;
    }

    start += line[start..range.start].len() - line[start..range.start].trim_start().len();
    end -= line[range.end..end].len() - line[range.end..end].trim_end().len();

    start..end
}
