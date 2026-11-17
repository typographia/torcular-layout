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
    /// A backward jump that only the loose same-row box accepts switches the
    /// line to pdfium's paint-order path.
    paint_order: bool,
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
        let mut unit_box = run_boxes[start];
        for bbox in &run_boxes[start + 1..end] {
            unit_box = unit_box.union(*bbox);
        }
        let first = &unit[0];
        let first_box = line_decision_box(first, unit_box);

        match &mut current {
            None => {
                current = Some(PendingLine {
                    runs: (start..end)
                        .map(|index| (index, run_boxes[index]))
                        .collect(),
                    orientation: first.orientation,
                    paint_order: false,
                });
            }
            Some(line) => {
                let last_index = line.runs.last().expect("line is never empty").0;
                let last = &runs[last_index];
                let last_box = line.runs.last().expect("line is never empty").1;
                if !same_line(first, first_box, last, line_decision_box(last, last_box)) {
                    lines.push(current.take().expect("checked above"));
                    current = Some(PendingLine {
                        runs: (start..end)
                            .map(|index| (index, run_boxes[index]))
                            .collect(),
                        orientation: first.orientation,
                        paint_order: false,
                    });
                } else {
                    let gap = (first.origin.y - last.origin.y).abs();
                    let normal =
                        (first.font_size.abs().max(last.font_size.abs()) as f64 * 0.3) as Coord;
                    let special = first.origin.x < last.origin.x && gap > normal;
                    if line.paint_order || special {
                        line.paint_order = true;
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
        }
        start = end;
    }
    if let Some(line) = current {
        lines.push(line);
    }
    lines
}

/// Box used for line decisions.  pdfium compares `CPDF_TextObject::GetRect`,
/// a loose font-metric box, not the tight ink box.  Formula sub/superscripts
/// and mixed-font runs overlap in that box even when their ink does not.
fn line_decision_box(run: &TextRun, tight: Rect) -> Rect {
    let size = run.font_size.abs() as Coord;
    let half = (size as f64 * 0.6) as Coord;
    if run.vertical {
        Rect::new(
            tight.left.min(run.origin.x) - half,
            tight.bottom,
            tight.right.max(run.origin.x) + half,
            tight.top,
        )
    } else if (run.orientation % 180) == 0 {
        let baseline = run.origin.y;
        Rect::new(tight.left, baseline - half, tight.right, baseline + half)
    } else {
        Rect::new(
            tight.left - half,
            tight.bottom - half,
            tight.right + half,
            tight.top + half,
        )
    }
}

/// pdfium `EndHorizontalLine`/`EndVerticalLine` plus the baseline threshold
/// from `ProcessInsertObject`: text objects whose boxes overlap vertically
/// share a line unless the baseline jump exceeds about half a character.
fn same_line(run: &TextRun, bbox: Rect, last: &TextRun, last_bbox: Rect) -> bool {
    if run.orientation != last.orientation {
        return false;
    }
    if run.vertical {
        let left = bbox.left.max(last_bbox.left);
        let right = bbox.right.min(last_bbox.right);
        return right > left;
    }
    if (run.orientation % 180) != 0 {
        let top = bbox.top.min(last_bbox.top);
        let bottom = bbox.bottom.max(last_bbox.bottom);
        let gap = (run.origin.y - last.origin.y).abs();
        return bottom < top && gap <= 2_000_000;
    }
    let top = bbox.top.min(last_bbox.top);
    let bottom = bbox.bottom.max(last_bbox.bottom);
    if bottom < top {
        // Boxes overlap; a normal leading jump still starts a new line.
        let gap = (run.origin.y - last.origin.y).abs();
        let threshold =
            (run.font_size.abs().max(last.font_size.abs()) as f64 * 0.75).max(2_000_000.0) as Coord;
        return gap <= threshold;
    }
    false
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
            if previous.show_object != run.show_object && gap_wants_space(previous, run) {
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
            fill_rgb: [0, 0, 0],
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
    fn a_superscript_stays_on_its_line() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut base = glyph('A', 10 * m, 100 * m, 10);
        base.text_object = 1;
        let mut superscript = glyph('2', 35 * m, 104 * m, 5);
        superscript.text_object = 2;
        page.set_glyphs(vec![base, superscript]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "A2");
    }
}
