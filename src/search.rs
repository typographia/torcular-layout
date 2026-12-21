//! One search implementation for every front end.
//!
//! Matching runs over each line's logical Unicode scalar sequence, not over
//! bytes: case folding uses `char::to_lowercase` (diacritics are kept), and
//! `whole_word` tests the surrounding characters with `char::is_alphanumeric`
//! (plus `_`).  There is no regular-expression layer.
//!
//! Matching is **line-scoped**: a query never spans two entries of
//! [`SearchPage::lines`].  A caller that wants a hyphenated pair searched as
//! one word must join the lines first, as `build_pdfium_text_page` does.
//!
//! `char_indices` are char offsets into the page's logical character stream,
//! defined as the concatenation of every line's text.

use crate::{Rect, TextPage};

/// How a query is matched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchPolicy {
    /// Compare the logical characters exactly instead of folding case.
    pub match_case: bool,
    /// Reject a hit that starts or ends inside a word.
    pub whole_word: bool,
    /// Inclusive 1-based page range; `None` searches every supplied page.
    pub page_range: Option<(u32, u32)>,
    /// Stop after this many hits.
    pub max_hits: Option<usize>,
}

/// One line of searchable text, in whatever coordinate space the adapter uses.
pub struct SearchLine<'a> {
    pub text: &'a str,
    pub rect: Rect,
    /// Per-character boxes parallel to `text`; empty when the line has no
    /// exact mapping.  [`Rect::ZERO`] marks a character with no painted box.
    pub char_boxes: &'a [Rect],
}

/// The lines of one page, numbered for [`SearchHit::page`].
pub struct SearchPage<'a> {
    pub index: u32,
    pub lines: &'a [SearchLine<'a>],
}

/// A character-level hit.  `rect` is the union of the matched character boxes
/// when they exist, otherwise the line rect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub page: u32,
    /// Index into [`SearchPage::lines`].
    pub line: u32,
    pub line_text: String,
    pub match_start: usize,
    pub match_length: usize,
    /// Char offsets into the page's logical character stream.
    pub char_indices: Vec<u32>,
    pub rect: Rect,
    pub line_rect: Rect,
}

/// Search one page.  The scan allocates one folded copy of the line and of the
/// query; it never builds a `String` per character.
pub fn search_page(page: &SearchPage<'_>, query: &str, policy: &SearchPolicy) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    if query.is_empty() {
        return hits;
    }
    if let Some((first, last)) = policy.page_range {
        if page.index < first || page.index > last {
            return hits;
        }
    }
    let needle: Vec<char> = if policy.match_case {
        query.chars().collect()
    } else {
        query.chars().flat_map(char::to_lowercase).collect()
    };
    let limit = policy.max_hits.unwrap_or(usize::MAX);
    let mut page_offset = 0usize;
    for (line_index, line) in page.lines.iter().enumerate() {
        let orig: Vec<char> = line.text.chars().collect();
        let units: Vec<(char, usize)> = if policy.match_case {
            orig.iter()
                .copied()
                .enumerate()
                .map(|(i, c)| (c, i))
                .collect()
        } else {
            let mut units = Vec::with_capacity(orig.len());
            for (index, ch) in orig.iter().enumerate() {
                for folded in ch.to_lowercase() {
                    units.push((folded, index));
                }
            }
            units
        };
        let mut position = 0usize;
        while position + needle.len() <= units.len() {
            let matched = units[position..position + needle.len()]
                .iter()
                .zip(&needle)
                .all(|(unit, want)| unit.0 == *want);
            if !matched {
                position += 1;
                continue;
            }
            let start = units[position].1;
            let end = units[position + needle.len() - 1].1 + 1;
            if policy.whole_word && !is_word_bounded(&orig, start, end) {
                position += 1;
                continue;
            }
            let line_rect = line.rect;
            let rect = span_rect(line.char_boxes, start, end).unwrap_or(line_rect);
            hits.push(SearchHit {
                page: page.index,
                line: line_index as u32,
                line_text: line.text.to_string(),
                match_start: start,
                match_length: end - start,
                char_indices: (page_offset + start..page_offset + end)
                    .map(|index| index as u32)
                    .collect(),
                rect,
                line_rect,
            });
            if hits.len() >= limit {
                return hits;
            }
            position += needle.len();
        }
        page_offset += orig.len();
    }
    hits
}

/// Search a [`TextPage`] as one page.  `char_boxes` from the text page feed the
/// exact match rectangle; pages built without them fall back to the line box.
pub fn search_text_page(
    page: &TextPage,
    page_index: u32,
    query: &str,
    policy: &SearchPolicy,
) -> Vec<SearchHit> {
    let lines: Vec<SearchLine<'_>> = page
        .lines
        .iter()
        .map(|line| SearchLine {
            text: &line.text,
            rect: line.bbox,
            char_boxes: &line.char_boxes,
        })
        .collect();
    search_page(
        &SearchPage {
            index: page_index,
            lines: &lines,
        },
        query,
        policy,
    )
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn is_word_bounded(chars: &[char], start: usize, end: usize) -> bool {
    let before = start
        .checked_sub(1)
        .is_none_or(|index| !is_word_char(chars[index]));
    let after = chars.get(end).is_none_or(|ch| !is_word_char(*ch));
    before && after
}

fn span_rect(boxes: &[Rect], start: usize, end: usize) -> Option<Rect> {
    if boxes.len() < end {
        return None;
    }
    let mut union: Option<Rect> = None;
    for glyph in &boxes[start..end] {
        if *glyph == Rect::ZERO {
            continue;
        }
        union = Some(union.map_or(*glyph, |current| current.union(*glyph)));
    }
    union
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line<'a>(text: &'a str, rect: Rect, boxes: &'a [Rect]) -> SearchLine<'a> {
        SearchLine {
            text,
            rect,
            char_boxes: boxes,
        }
    }

    fn run(lines: &[SearchLine<'_>], query: &str, policy: SearchPolicy) -> Vec<SearchHit> {
        search_page(&SearchPage { index: 1, lines }, query, &policy)
    }

    #[test]
    fn match_case_changes_hello() {
        let text = "Hello hello";
        let lines = [line(text, Rect::new(0, 0, 100, 10), &[])];
        let exact = run(
            &lines,
            "Hello",
            SearchPolicy {
                match_case: true,
                ..Default::default()
            },
        );
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].match_start, 0);
        let lower = run(
            &lines,
            "hello",
            SearchPolicy {
                match_case: true,
                ..Default::default()
            },
        );
        assert_eq!(lower.len(), 1);
        assert_eq!(lower[0].match_start, 6);

        let folded = run(&lines, "HELLO", SearchPolicy::default());
        assert_eq!(folded.len(), 2);
        assert_eq!(folded[0].match_start, 0);
        assert_eq!(folded[1].match_start, 6);
    }

    #[test]
    fn whole_word_rejects_a_hit_inside_another_word() {
        let text = "concatenate cat scatter";
        let lines = [line(text, Rect::new(0, 0, 200, 10), &[])];
        let loose = run(&lines, "cat", SearchPolicy::default());
        assert_eq!(
            loose.iter().map(|hit| hit.match_start).collect::<Vec<_>>(),
            [3, 12, 17]
        );

        let strict = run(
            &lines,
            "cat",
            SearchPolicy {
                whole_word: true,
                ..Default::default()
            },
        );
        assert_eq!(strict.len(), 1);
        assert_eq!(strict[0].match_start, 12);
    }

    #[test]
    fn multiple_hits_report_the_right_offsets() {
        let text = "abc abc abc";
        let lines = [line(text, Rect::new(0, 0, 100, 10), &[])];
        let hits = run(&lines, "abc", SearchPolicy::default());
        assert_eq!(hits.len(), 3);
        assert_eq!(
            hits.iter().map(|hit| hit.match_start).collect::<Vec<_>>(),
            [0, 4, 8]
        );
        assert_eq!(hits[0].char_indices, [0, 1, 2]);
        assert_eq!(hits[1].char_indices, [4, 5, 6]);
        assert!(hits.iter().all(|hit| hit.match_length == 3));
    }

    #[test]
    fn a_hit_does_not_span_a_line_break() {
        let lines = [
            line("hel", Rect::new(0, 0, 40, 10), &[]),
            line("lo", Rect::new(0, 20, 40, 30), &[]),
        ];
        assert!(run(&lines, "hello", SearchPolicy::default()).is_empty());
    }

    #[test]
    fn char_indices_follow_the_page_character_stream() {
        let lines = [
            line("abc", Rect::new(0, 0, 40, 10), &[]),
            line("abc", Rect::new(0, 20, 40, 30), &[]),
        ];
        let hits = run(&lines, "abc", SearchPolicy::default());
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, 0);
        assert_eq!(hits[0].char_indices, [0, 1, 2]);
        assert_eq!(hits[1].line, 1);
        assert_eq!(hits[1].char_indices, [3, 4, 5]);
    }

    #[test]
    fn match_rect_unions_the_character_boxes() {
        let text = "abc";
        let boxes = [
            Rect::new(0, 0, 10, 10),
            Rect::new(10, 0, 20, 10),
            Rect::new(20, 0, 30, 10),
        ];
        let lines = [line(text, Rect::new(0, 0, 30, 10), &boxes)];
        let hits = run(&lines, "bc", SearchPolicy::default());
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rect, Rect::new(10, 0, 30, 10));
    }
}
