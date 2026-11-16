//! Text pages ordered like pdfium's `CPDF_TextPage`.
//!
//! `LayoutPage::group` builds paragraph blocks for layout and translation.
//! Text extraction needs a different contract: pdfium walks page objects in
//! content-stream order, groups objects whose boxes overlap vertically into
//! one line, and sorts the objects on a line by x.  This module builds that
//! order directly from runs, without constructing [`crate::Block`]s.

use crate::{axis_baseline, build_runs, run_axis, run_bbox, Coord, LayoutPage, Rect, TextRun};

/// One extracted text line in pdfium's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextLine {
    pub text: String,
    pub bbox: Rect,
    pub baseline: Coord,
    pub orientation: i32,
    /// Shared marked-content id when every run on the line has the same one.
    pub mcid: Option<u32>,
}

/// A page of extracted text lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextPage {
    pub lines: Vec<TextLine>,
}

/// One line while runs are being collected.  Keeping `(run, bbox)` avoids
/// recomputing every box on each insertion.
struct PendingLine {
    runs: Vec<(usize, Rect)>,
    orientation: i32,
    /// A suppressed row break keeps this line in paint order.
    paint_order: bool,
    /// Run positions where a paint-order append starts a new show unit.
    paint_breaks: Vec<u32>,
}

impl LayoutPage {
    /// Build the page's runs without grouping them into lines or blocks, then
    /// order those runs like pdfium's `CPDF_TextPage`.
    pub fn build_pdfium_text_page(&self) -> TextPage {
        if self.glyphs.is_empty() {
            return TextPage::default();
        }
        let table = self.table();
        let runs = build_runs(&table, &self.fonts, false);
        let lines = order_runs(&runs, &table);
        let mut lines: Vec<TextLine> = lines
            .into_iter()
            .filter_map(|line| finish_line(&runs, line))
            .collect();
        join_hyphenated_lines(&mut lines);
        TextPage { lines }
    }

    /// Runs for one page in paint order, without page-level line grouping.
    ///
    /// Structure-order extraction calls this once, groups runs by MCID, and
    /// orders each element's runs with [`LayoutPage::text_lines_for_runs`].
    pub fn build_text_runs(&self) -> Vec<TextRun> {
        if self.glyphs.is_empty() {
            return Vec::new();
        }
        let table = self.table();
        build_runs(&table, &self.fonts, false)
    }

    /// Order a selected run set like pdfium, using this page's glyph table for
    /// boxes.  Used by structure-order extraction per marked-content item.
    pub fn text_lines_for_runs(&self, runs: &[TextRun]) -> TextPage {
        let table = self.table();
        let lines = order_runs(runs, &table);
        let mut lines: Vec<TextLine> = lines
            .into_iter()
            .filter_map(|line| finish_line(runs, line))
            .collect();
        join_hyphenated_lines(&mut lines);
        TextPage { lines }
    }
}

fn order_runs(runs: &[TextRun], table: &crate::GlyphTable<'_>) -> Vec<PendingLine> {
    let run_boxes: Vec<Rect> = runs.iter().map(|run| run_bbox(run, table)).collect();
    let mut lines: Vec<PendingLine> = Vec::new();
    let mut current: Option<PendingLine> = None;

    let mut start = 0usize;
    while start < runs.len() {
        // pdfium's line decisions compare CPDF_TextObjects, which are show
        // operators: all segments of one `TJ` array stay on one line even when
        // a TJ adjustment moves the pen.  Our runs split at those adjustments,
        // so make the same decision for the whole run of one show id.
        let show = runs[start].show_object;
        let mut end = start + 1;
        while end < runs.len() && runs[end].show_object == show {
            end += 1;
        }
        let unit = &runs[start..end];
        let first = &unit[0];

        match &mut current {
            None => {
                current = Some(PendingLine {
                    runs: (start..end)
                        .map(|index| (index, run_boxes[index]))
                        .collect(),
                    orientation: first.orientation,
                    paint_order: false,
                    paint_breaks: Vec::new(),
                });
            }
            Some(line) => {
                let last_index = line.runs.last().expect("line is never empty").0;
                let last = &runs[last_index];
                let first_width = first_glyph_width(first, table);
                let last_width = last_glyph_width(last, table);
                let decision = line_decision(first, last, first_width, last_width);
                if decision == LineDecision::NewLine {
                    lines.push(current.take().expect("checked above"));
                    current = Some(PendingLine {
                        runs: (start..end)
                            .map(|index| (index, run_boxes[index]))
                            .collect(),
                        orientation: first.orientation,
                        paint_order: false,
                        paint_breaks: Vec::new(),
                    });
                } else if line.paint_order || decision == LineDecision::PaintOrder {
                    line.paint_order = true;
                    if first.origin.x < last.origin.x {
                        line.paint_breaks.push(line.runs.len() as u32);
                    }
                    line.runs
                        .extend((start..end).map(|index| (index, run_boxes[index])));
                } else {
                    for (offset, run) in unit.iter().enumerate() {
                        let position = insertion_position(run, &line.runs, runs);
                        line.runs
                            .insert(position, (start + offset, run_boxes[start + offset]));
                    }
                }
            }
        }
        start = end;
    }
    if let Some(line) = current {
        lines.push(line);
    }
    lines
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineDecision {
    /// Same visual row: sort by x.
    SameRow,
    /// A row was flushed, but the new object stays inside the previous
    /// object's font band.  pdfium suppresses the line break and appends in
    /// paint order, so the row is not x-sorted.
    PaintOrder,
    NewLine,
}

/// pdfium's two-level line model:
///
/// 1. `ProcessTextObject` flushes a row when the baseline jump exceeds
///    `max(last_char_width, first_char_width) / 2` (its `threshold * 2`).
/// 2. `ProcessInsertObject` can still suppress the line break when the new
///    object's position lies inside the previous object's font-metric band.
///
/// The first case sorts objects by x; the second keeps paint order; a jump
/// beyond the band starts a new line.
fn line_decision(
    run: &TextRun,
    last: &TextRun,
    first_width: Coord,
    last_width: Coord,
) -> LineDecision {
    if run.orientation != last.orientation {
        return LineDecision::NewLine;
    }
    if run.vertical {
        // Vertical writing: the row advances along y, and pdfium uses
        // horizontal overlap to decide the next column.
        let run_left = run.origin.x;
        let last_left = last.origin.x;
        let run_right = run_left + run.font_size.abs();
        let last_right = last_left + last.font_size.abs();
        return if run_right.min(last_right) > run_left.max(last_left) {
            LineDecision::SameRow
        } else {
            LineDecision::NewLine
        };
    }
    // A horizontal line also ends when the two text-object rects no longer
    // overlap vertically (`EndHorizontalLine`, cpdf_textpage.cpp:251-260).
    // This is checked before the baseline thresholds, so a tall glyph on the
    // previous object ends the line even when the jump is inside the 3T
    // window.  Rects shorter than 4.5 points are ignored there.
    let last_top = last.origin.y + last.band_top;
    let last_bottom = last.origin.y + last.band_bottom;
    let run_top = run.origin.y + run.band_top;
    let run_bottom = run.origin.y + run.band_bottom;
    let last_height = (last_top - last_bottom).abs();
    let run_height = (run_top - run_bottom).abs();
    if last_height > 4_500 && run_height > 4_500 {
        let top = run_top.min(last_top);
        let bottom = run_bottom.max(last_bottom);
        if bottom >= top {
            return LineDecision::NewLine;
        }
    }
    let delta = run.origin.y - last.origin.y;
    let gap = delta.abs();
    let row_threshold = first_width.max(last_width) / 2;
    if gap <= row_threshold.max(1_000) {
        return LineDecision::SameRow;
    }
    // A line break is considered above +2T or below -3T, T = row_threshold/2.
    // The asymmetric window is pdfium's ProcessInsertObject condition.
    let t = row_threshold.max(1_000) / 2;
    let newline_candidate = if delta > 0 { true } else { gap >= 3 * t };
    if !newline_candidate {
        return LineDecision::PaintOrder;
    }
    // Suppress the break when either text-object rect contains the other
    // object's position: re.Contains(this_pos) or re2.Contains(prev_pos).
    let prev_contains = run.origin.y >= last_bottom && run.origin.y <= last_top;
    let this_contains = last.origin.y >= run_bottom && last.origin.y <= run_top;
    if last.glyph_count() > 1
        && last.dir == crate::TextDirection::Ltr
        && (prev_contains || this_contains)
    {
        LineDecision::PaintOrder
    } else {
        LineDecision::NewLine
    }
}

/// Advance of the first/last glyph, matching pdfium's `GetItemInfo(0)` and
/// `GetItemInfo(nItems - 1)` when it computes the row threshold.
fn first_glyph_width(run: &TextRun, table: &crate::GlyphTable<'_>) -> Coord {
    glyph_width(run.glyph_at(0), run.vertical, table)
}

fn last_glyph_width(run: &TextRun, table: &crate::GlyphTable<'_>) -> Coord {
    glyph_width(
        run.glyph_at(run.glyph_count().saturating_sub(1)),
        run.vertical,
        table,
    )
}

fn glyph_width(index: usize, vertical: bool, table: &crate::GlyphTable<'_>) -> Coord {
    if index >= table.len() {
        return 1_000;
    }
    let advance = table.advance(index);
    if vertical {
        advance.y.abs().max(1_000)
    } else {
        advance.x.abs().max(1_000)
    }
}

/// pdfium inserts text objects into the current line by increasing x (it
/// walks the collected objects backwards and inserts before the first one
/// whose x is greater).  Vertical lines advance by decreasing y.
fn insertion_position(run: &TextRun, line: &[(usize, Rect)], runs: &[TextRun]) -> usize {
    if run.vertical {
        line.iter()
            .position(|(index, _)| runs[*index].origin.y < run.origin.y)
            .unwrap_or(line.len())
    } else {
        line.iter()
            .position(|(index, _)| runs[*index].origin.x > run.origin.x)
            .unwrap_or(line.len())
    }
}

/// pdfium treats a line break at a hyphen as a soft hyphen: the hyphen is
/// dropped and the following alphanumeric text continues the same line
/// (`ProcessGenerateCharacter` -> `kHyphen`).  Join those lines after order
/// construction so the text page matches the pdfium character stream.
fn join_hyphenated_lines(lines: &mut Vec<TextLine>) {
    let mut index = 0;
    while index + 1 < lines.len() {
        let current = lines[index].text.trim_end();
        let next = lines[index + 1].text.trim_start();
        if current.ends_with('-') {
            let previous_char = current[..current.len() - 1].chars().next_back();
            let next_char = next.chars().next();
            if previous_char.is_some_and(|ch| ch.is_alphabetic())
                && next_char.is_some_and(|ch| ch.is_alphanumeric())
            {
                let mut text = String::with_capacity(current.len() + next.len());
                text.push_str(&current[..current.len() - 1]);
                text.push_str(next);
                lines[index].text = text;
                lines[index].bbox = lines[index].bbox.union(lines[index + 1].bbox);
                lines.remove(index + 1);
                // Keep scanning from the same line: a word may be hyphenated
                // more than once across consecutive lines.
                continue;
            }
        }
        index += 1;
    }
}

/// A normal word gap between two separately painted show operators.  pdfium's
/// `GenerateSpace` is matrix- and glyph-width based; this window covers the
/// common case and deliberately excludes both kerning-sized gaps and far-apart
/// objects such as a page number or a second column.
fn gap_wants_space(previous: &TextRun, run: &TextRun) -> bool {
    if previous.vertical || run.vertical {
        return false;
    }
    let previous_end = previous.origin.x + previous.advance.x;
    let gap = run.origin.x as f64 - previous_end as f64;
    let size = previous.font_size.abs().max(run.font_size.abs()) as f64;
    if (run.origin.y - previous.origin.y).abs() as f64 > size * 0.3 {
        // A raised/lowered run is a super/subscript, not a word gap.
        return false;
    }
    gap > size * 0.5 && gap < size * 10.0
}

fn finish_line(runs: &[TextRun], line: PendingLine) -> Option<TextLine> {
    if line.runs.is_empty() {
        return None;
    }
    let mut text = String::new();
    let mut pending_space = false;
    let mut bbox = line.runs[0].1;
    let first_mcid = runs[line.runs[0].0].mcid;
    let mut mcid_shared = true;

    for (position, &(index, run_box)) in line.runs.iter().enumerate() {
        let run = &runs[index];
        if position > 0 {
            let previous = &runs[line.runs[position - 1].0];
            if (previous.show_object != run.show_object && gap_wants_space(previous, run))
                || line.paint_breaks.binary_search(&(position as u32)).is_ok()
            {
                pending_space = !text.is_empty();
            }
        }
        bbox = bbox.union(run_box);
        if run.mcid != first_mcid {
            mcid_shared = false;
        }
        for ch in run.text.chars() {
            if ch.is_whitespace() {
                pending_space = !text.is_empty();
            } else {
                if pending_space {
                    text.push(' ');
                    pending_space = false;
                }
                text.push(ch);
            }
        }
    }
    let first = &runs[line.runs[0].0];
    let axis = run_axis(first);
    Some(TextLine {
        text,
        bbox,
        baseline: axis_baseline(first.origin, axis),
        orientation: line.orientation,
        mcid: if mcid_shared { first_mcid } else { None },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Glyph, GlyphFlags, GlyphText, PageBox, Point, TextDirection, MICRO_POINTS_PER_POINT,
    };

    fn glyph(text: char, x: i64, y: i64, size: i64) -> Glyph {
        let m = MICRO_POINTS_PER_POINT;
        let advance = 5 * m;
        Glyph {
            text: GlyphText::char(text),
            text_object: 1,
            mcid: crate::NO_MCID,
            font: 0,
            font_size: size * m,
            tfs: size * m,
            origin: Point::new(x, y),
            advance: Point::new(advance, 0),
            pen: Point::new(advance, 0),
            trm: [size * m, 0, 0, size * m],
            bbox_tight: Rect::new(x, y - 2 * m, x + advance, y + size * m),
            dir: TextDirection::Ltr,
            vertical: false,
            rise: 0,
            flags: GlyphFlags::default(),
        }
    }

    #[test]
    fn columns_sort_by_x_not_paint_order() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        // Right column painted first; pdfium still emits the left object first.
        let mut right = glyph('R', 300 * m, 100 * m, 10);
        right.text_object = 1;
        let mut left = glyph('L', 10 * m, 100 * m, 10);
        left.text_object = 2;
        page.set_glyphs(vec![right, left]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "LR");
    }

    #[test]
    fn rows_split_on_a_normal_leading_jump() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut first = glyph('A', 10 * m, 100 * m, 10);
        first.text_object = 1;
        let mut second = glyph('B', 10 * m, 80 * m, 10);
        second.text_object = 2;
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 2);
        assert_eq!(text.lines[0].text, "A");
        assert_eq!(text.lines[1].text, "B");
    }

    #[test]
    fn suppressed_row_break_keeps_paint_order() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        // pdfium's same-row correction requires more than one item in the
        // previous object, so use two glyphs per show object.
        let mut first = glyph('B', 300 * m, 100 * m, 12);
        first.text_object = 1;
        let mut first_tail = glyph('B', 305 * m, 100 * m, 12);
        first_tail.text_object = 1;
        let mut second = glyph('A', 100 * m, 105 * m, 12);
        second.text_object = 2;
        let mut second_tail = glyph('A', 105 * m, 105 * m, 12);
        second_tail.text_object = 2;
        page.set_glyphs(vec![first, first_tail, second, second_tail]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "BB AA");
    }

    #[test]
    fn a_jump_beyond_the_font_band_starts_a_new_line() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut first = glyph('B', 300 * m, 100 * m, 12);
        first.text_object = 1;
        let mut second = glyph('A', 100 * m, 109 * m, 12);
        second.text_object = 2;
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 2);
        assert_eq!(text.lines[0].text, "B");
        assert_eq!(text.lines[1].text, "A");
    }

    #[test]
    fn non_overlapping_object_rects_end_the_line() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        // A raised fullwidth punctuation object: short rect above the
        // baseline, wide advance.  The next object is 18pt lower, inside the
        // 3T window, but the two object rects do not overlap vertically, so
        // pdfium's EndHorizontalLine ends the line.
        let mut colon = glyph('\u{ff1a}', 100 * m, 100 * m, 6);
        colon.advance = Point::new(30 * m, 0);
        colon.bbox_tight = Rect::new(100 * m, 100 * m + m / 2, 130 * m, 100 * m + 11 * m / 2);
        colon.text_object = 1;
        let mut next = glyph('B', 100 * m, 82 * m, 6);
        next.text_object = 2;
        page.set_glyphs(vec![colon, next]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 2);
        assert_eq!(text.lines[0].text, "\u{ff1a}");
        assert_eq!(text.lines[1].text, "B");
    }

    #[test]
    fn a_soft_hyphen_joins_the_next_line() {
        let mut lines = vec![
            TextLine {
                text: "PDF-".to_string(),
                ..TextLine::default()
            },
            TextLine {
                text: "creation".to_string(),
                ..TextLine::default()
            },
        ];
        join_hyphenated_lines(&mut lines);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "PDFcreation");
    }

    #[test]
    fn a_superscript_stays_on_its_line() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut base = glyph('A', 10 * m, 100 * m, 10);
        base.text_object = 1;
        let mut base_tail = glyph('A', 15 * m, 100 * m, 10);
        base_tail.text_object = 1;
        let mut superscript = glyph('2', 20 * m, 104 * m, 5);
        superscript.text_object = 2;
        page.set_glyphs(vec![base, base_tail, superscript]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "AA2");
    }
}
