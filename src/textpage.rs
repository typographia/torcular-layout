//! Text pages ordered like pdfium's `CPDF_TextPage`.
//!
//! `LayoutPage::group` builds paragraph blocks for layout and translation.
//! Text extraction needs a different contract: pdfium walks page objects in
//! content-stream order, groups objects whose boxes overlap vertically into
//! one line, and sorts the objects on a line by x.  This module builds that
//! order directly from runs, without constructing [`crate::Block`]s.

use crate::{
    axis_baseline, axis_orientation, build_runs, run_axis, run_bbox, Coord, LayoutPage, Point,
    Rect, TextDirection, TextRun,
};

/// One extracted text line in pdfium's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextLine {
    pub text: String,
    pub bbox: Rect,
    pub baseline: Coord,
    pub orientation: i32,
    /// Shared marked-content id when every run on the line has the same one.
    pub mcid: Option<u32>,
    /// Per-character boxes parallel to `text` (whitespace carries a zero
    /// box).  Feeds word extraction, bounded text and hit tests.
    pub char_boxes: Vec<Rect>,
    /// One box per show object on the line: consecutive glyphs of one object
    /// union their boxes (pdfium `GetRectArray`).
    pub object_rects: Vec<Rect>,
    /// Item-level fields, present when the page was built from `TextItem`
    /// lines (`--order item`): full text matrix in micro-points, first item's
    /// face, bidi direction and the EOL marker.
    pub transform: Option<[Coord; 6]>,
    pub font: Option<std::sync::Arc<str>>,
    pub dir: Option<TextDirection>,
    pub has_eol: bool,
    pub font_size: Coord,
}

/// A page of extracted text lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextPage {
    pub lines: Vec<TextLine>,
}

/// A pdf.js-style `textContentItem`: a run with one font/transform, plus the
/// `hasEOL` flag the reference sets on the last item of a line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextChunk {
    pub text: String,
    pub bbox: Rect,
    pub baseline: Coord,
    pub orientation: i32,
    pub dir: TextDirection,
    pub font: std::sync::Arc<str>,
    pub font_size: Coord,
    pub width: Coord,
    pub height: Coord,
    pub has_eol: bool,
    /// Text rendering matrix `[a, b, c, d, e, f]` in user-space micro-points.
    pub transform: [Coord; 6],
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
        let mut runs = build_runs(&table, &self.fonts, false, true, true, false);
        // pdfium computes the page's writing direction from every text object
        // before duplicate suppression, so do the same before filtering runs.
        let page_mode = page_textline_direction(&runs, &table, &self.page_box);
        drop_same_text_objects(&mut runs, &table);
        let lines = order_runs(&runs, &table, page_mode);
        let mut lines: Vec<TextLine> = lines
            .into_iter()
            .filter_map(|line| finish_line(&runs, &table, line))
            .collect();
        join_hyphenated_lines(&mut lines);
        TextPage { lines }
    }

    /// Build the text page from the item layer instead of pdfium's run
    /// grouping.  EOL comes from text-positioning operators, so two columns
    /// on one baseline are separate lines when the PDF ends the line; the
    /// gap fallback is only for items without an EOL marker.
    pub fn build_item_text_page(&self) -> TextPage {
        if self.glyphs.is_empty() {
            return TextPage::default();
        }
        let items = self.text_items();
        let item_lines = self.text_item_lines_from(&items, f64::INFINITY);
        let mut lines = Vec::new();
        for line in item_lines {
            if line.items.is_empty() {
                continue;
            }
            let angle = line.angle_deg.to_radians();
            let (ux, uy) = (angle.cos(), angle.sin());
            let (nx, ny) = (-uy, ux);
            let mut left = f64::INFINITY;
            let mut bottom = f64::INFINITY;
            let mut right = f64::NEG_INFINITY;
            let mut top = f64::NEG_INFINITY;
            let mut mcid = None;
            let mut same_mcid = true;
            for id in &line.items {
                let item = &items[*id as usize];
                let half = item.font_size.max(0.0) * 0.5;
                for (x, y) in [
                    (item.origin[0], item.origin[1]),
                    (
                        item.origin[0] + item.advance[0],
                        item.origin[1] + item.advance[1],
                    ),
                ] {
                    for sign in [-1.0, 1.0] {
                        let px = x + nx * half * sign;
                        let py = y + ny * half * sign;
                        left = left.min(px);
                        right = right.max(px);
                        bottom = bottom.min(py);
                        top = top.max(py);
                    }
                }
                match mcid {
                    None => mcid = item.mcid,
                    Some(previous) if Some(previous) != item.mcid => same_mcid = false,
                    _ => {}
                }
            }
            let first = &items[line.items[0] as usize];
            let baseline = axis_baseline(
                Point::new(
                    (first.origin[0] * 1_000_000.0).round() as Coord,
                    (first.origin[1] * 1_000_000.0).round() as Coord,
                ),
                (ux, uy),
            );
            let orientation = if line.vertical {
                90
            } else {
                ((line.angle_deg / 90.0).round() as i32 * 90).rem_euclid(360)
            };
            lines.push(TextLine {
                text: line.text,
                bbox: Rect::new(
                    (left * 1_000_000.0).round() as Coord,
                    (bottom * 1_000_000.0).round() as Coord,
                    (right * 1_000_000.0).round() as Coord,
                    (top * 1_000_000.0).round() as Coord,
                ),
                baseline,
                orientation,
                mcid: same_mcid.then_some(mcid).flatten(),
                transform: Some([
                    (first.matrix[0] * 1_000_000.0).round() as Coord,
                    (first.matrix[1] * 1_000_000.0).round() as Coord,
                    (first.matrix[2] * 1_000_000.0).round() as Coord,
                    (first.matrix[3] * 1_000_000.0).round() as Coord,
                    (first.matrix[4] * 1_000_000.0).round() as Coord,
                    (first.matrix[5] * 1_000_000.0).round() as Coord,
                ]),
                font: Some(first.font.clone().into()),
                dir: Some(first.dir),
                has_eol: items[*line.items.last().unwrap() as usize].eol,
                font_size: (first.font_size * 1_000_000.0).round() as Coord,
                char_boxes: Vec::new(),
                object_rects: Vec::new(),
            });
        }
        TextPage { lines }
    }

    /// pdf.js-style text chunks (`getTextContent().items`): runs merged across
    /// show operators while the font/transform stays the same, split by line,
    /// with `has_eol` on the last chunk of each line.
    pub fn build_pdfjs_chunks(&self) -> Vec<TextChunk> {
        if self.glyphs.is_empty() {
            return Vec::new();
        }
        let table = self.table();
        let runs = build_runs(&table, &self.fonts, false, false, true, false);
        let mut chunks: Vec<TextChunk> = Vec::new();
        let mut previous: Option<usize> = None;
        for (index, run) in runs.iter().enumerate() {
            if run.text.trim().is_empty() || run.glyph_count() == 0 {
                continue;
            }
            let style = table.style(run.glyph_at(0));
            let trm = style.trm;
            let transform = [trm[0], trm[1], trm[2], trm[3], run.origin.x, run.origin.y];
            let mut line_break = false;
            let mut whitespace = None;
            if let Some(previous_index) = previous {
                let previous = &runs[previous_index];
                let size = previous.font_size.abs().max(run.font_size.abs()).max(1);
                let dy = run.origin.y - previous.origin.y;
                let dx = run.origin.x as i64 - (previous.origin.x + previous.advance.x) as i64;
                if dy.abs() > size / 4 {
                    line_break = true;
                } else if !run.vertical && dx > size * 6 / 10 {
                    let x = previous.origin.x + previous.advance.x;
                    whitespace = Some(TextChunk {
                        text: " ".to_string(),
                        bbox: Rect::new(x, previous.origin.y, x + dx, previous.origin.y),
                        baseline: previous.origin.y,
                        orientation: previous.orientation,
                        dir: TextDirection::Ltr,
                        font: previous.font.clone(),
                        font_size: previous.font_size,
                        width: dx,
                        height: 0,
                        has_eol: false,
                        transform: [
                            previous.font_size,
                            0,
                            0,
                            previous.font_size,
                            x,
                            previous.origin.y,
                        ],
                    });
                }
            }
            if line_break {
                let needs_empty = match chunks.last_mut() {
                    Some(last) if !last.has_eol => {
                        last.has_eol = true;
                        false
                    }
                    _ => true,
                };
                if needs_empty {
                    chunks.push(TextChunk {
                        text: String::new(),
                        bbox: Rect::ZERO,
                        baseline: run.origin.y,
                        orientation: run.orientation,
                        dir: TextDirection::Ltr,
                        font: run.font.clone(),
                        font_size: run.font_size,
                        width: 0,
                        height: 0,
                        has_eol: true,
                        transform,
                    });
                }
            } else if let Some(whitespace) = whitespace {
                chunks.push(whitespace);
            }
            let advance = run.advance;
            chunks.push(TextChunk {
                text: crate::pdfjs_bidi::reorder(&run.text),
                bbox: run_bbox(run, &table),
                baseline: axis_baseline(run.origin, run_axis(run)),
                orientation: run.orientation,
                dir: if crate::pdfjs_bidi::is_rtl(&run.text) {
                    TextDirection::Rtl
                } else {
                    TextDirection::Ltr
                },
                font: run.font.clone(),
                font_size: run.font_size,
                width: ((advance.x as f64).hypot(advance.y as f64)).round() as Coord,
                height: run.font_size.abs(),
                has_eol: false,
                transform,
            });
            previous = Some(index);
        }
        chunks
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
        build_runs(&table, &self.fonts, false, true, true, false)
    }

    /// Build the page's lines in pdfcraft's Flow reading order: segments,
    /// blocks, then columns.  This is an optional third order; `--order
    /// pdfium` remains the default.
    pub fn build_pdfcraft_text_page(&self) -> TextPage {
        if self.glyphs.is_empty() {
            return TextPage::default();
        }
        let table = self.table();
        let mut glyphs = Vec::with_capacity(table.len());
        for index in 0..table.len() {
            let style = table.style(index);
            let axis = style.axis();
            let orientation = axis_orientation(axis);
            let view_rect = crate::flow::view_rect(table.bbox_tight(index));
            let (u, quarter) = if style.vertical {
                // A vertical font advances along negative glyph y and keeps
                // the glyph upright; pdfium's text direction is -c, -d.
                let ux = -(style.trm[2] as f32);
                let uy = style.trm[3] as f32;
                let length = ux.hypot(uy).max(f32::MIN_POSITIVE);
                let direction = [ux / length, uy / length];
                let quarter = if direction[1] >= 0.0 { 1 } else { 3 };
                (direction, quarter)
            } else {
                let quarter = match orientation {
                    90 => 3,
                    180 => 2,
                    -90 | 270 => 1,
                    _ => 0,
                };
                ([axis.0 as f32, -axis.1 as f32], quarter)
            };
            let v = [-u[1], u[0]];
            let origin = table.origin(index);
            let advance = table.advance(index);
            let width = ((advance.x as f64).hypot(advance.y as f64) / 1_000_000.0) as f32;
            let bottom = style.band_bottom as f32 / 1_000_000.0;
            let top = style.band_top as f32 / 1_000_000.0;
            let quad = if style.vertical {
                [
                    [view_rect[0], view_rect[1]],
                    [view_rect[2], view_rect[1]],
                    [view_rect[2], view_rect[3]],
                    [view_rect[0], view_rect[3]],
                ]
            } else if width > 0.0 && top > bottom {
                let origin = [
                    origin.x as f32 / 1_000_000.0,
                    -(origin.y as f32) / 1_000_000.0,
                ];
                let p0 = [origin[0] + v[0] * bottom, origin[1] + v[1] * bottom];
                let p1 = [p0[0] + u[0] * width, p0[1] + u[1] * width];
                let p3 = [p0[0] + v[0] * (top - bottom), p0[1] + v[1] * (top - bottom)];
                let p2 = [p1[0] + v[0] * (top - bottom), p1[1] + v[1] * (top - bottom)];
                [p0, p1, p2, p3]
            } else {
                [
                    [view_rect[0], view_rect[1]],
                    [view_rect[2], view_rect[1]],
                    [view_rect[2], view_rect[3]],
                    [view_rect[0], view_rect[3]],
                ]
            };
            glyphs.push(crate::flow::FlowGlyph {
                text: self.text(table.text(index)),
                rect: view_rect,
                quad,
                run: style.show_object,
                quarter,
                direction: u,
            });
        }
        let width = self.page_box.crop.width() as f32 / 1_000_000.0;
        let height = self.page_box.crop.height() as f32 / 1_000_000.0;
        let mut lines = Vec::new();
        for flow_line in crate::flow::arrange_flows(&glyphs, width, height) {
            let mut text = String::new();
            let mut bbox = Rect::ZERO;
            let mut first = true;
            let mut baseline = 0;
            let mut orientation = 0;
            let mut mcid = None;
            let mut mcid_shared = true;
            for (position, &index) in flow_line.glyphs.iter().enumerate() {
                let glyph_text = &glyphs[index].text;
                if flow_line
                    .space_before
                    .get(position)
                    .copied()
                    .unwrap_or(false)
                    && !text.is_empty()
                    && !text.ends_with(' ')
                    && !glyph_text.starts_with(char::is_whitespace)
                {
                    text.push(' ');
                }
                text.push_str(glyph_text);
                let style = table.style(index);
                let glyph_box = table.bbox_tight(index);
                if first {
                    bbox = glyph_box;
                    baseline = axis_baseline(table.origin(index), style.axis());
                    orientation = axis_orientation(style.axis());
                    mcid = style.mcid();
                    first = false;
                } else {
                    bbox = bbox.union(glyph_box);
                    if style.mcid() != mcid {
                        mcid_shared = false;
                    }
                }
            }
            lines.push(TextLine {
                text,
                bbox,
                baseline,
                orientation,
                mcid: if mcid_shared { mcid } else { None },
                transform: None,
                font: None,
                dir: None,
                has_eol: false,
                font_size: 0,
                char_boxes: Vec::new(),
                object_rects: Vec::new(),
            });
        }
        TextPage { lines }
    }

    /// Order a selected run set like pdfium, using this page's glyph table for
    /// boxes.  Used by structure-order extraction per marked-content item.
    pub fn text_lines_for_runs(&self, runs: &[TextRun]) -> TextPage {
        let table = self.table();
        let page_mode = page_textline_direction(runs, &table, &self.page_box);
        let lines = order_runs(runs, &table, page_mode);
        let mut lines: Vec<TextLine> = lines
            .into_iter()
            .filter_map(|line| finish_line(runs, &table, line))
            .collect();
        join_hyphenated_lines(&mut lines);
        TextPage { lines }
    }
}

/// pdfium skips a text object when one of the previous five text objects is
/// its duplicate (`IsSameAsPreTextObject` / `IsSameTextObject`).  The check
/// is on paint order and compares object rects, font size, char codes and
/// position; it runs before line grouping, so the surviving copy is the one
/// that takes part in the row.
fn drop_same_text_objects(runs: &mut Vec<TextRun>, table: &crate::GlyphTable<'_>) {
    if runs.len() < 2 {
        return;
    }
    let mut units: Vec<(usize, usize)> = Vec::new();
    let mut index = 0;
    while index < runs.len() {
        let show = runs[index].show_object;
        let mut end = index + 1;
        while end < runs.len() && runs[end].show_object == show {
            end += 1;
        }
        units.push((index, end));
        index = end;
    }
    if units.len() < 2 {
        return;
    }
    let boxes: Vec<Rect> = units
        .iter()
        .map(|&(start, end)| {
            runs[start..end]
                .iter()
                .map(|run| run_ink_rect(run, table))
                .reduce(Rect::union)
                .unwrap_or(Rect::ZERO)
        })
        .collect();
    let mut drop = vec![false; units.len()];
    for current in 0..units.len() {
        for previous in (current.saturating_sub(5)..current).rev() {
            let (ps, pe) = units[previous];
            let (cs, ce) = units[current];
            if same_text_unit(
                &runs[ps..pe],
                &runs[cs..ce],
                boxes[previous],
                boxes[current],
                table,
            ) {
                drop[current] = true;
                break;
            }
        }
    }
    if !drop.iter().any(|drop| *drop) {
        return;
    }
    let mut kept = std::mem::take(runs);
    for (unit, &(start, end)) in units.iter().enumerate().rev() {
        if drop[unit] {
            kept.drain(start..end);
        }
    }
    *runs = kept;
}

fn same_text_unit(
    previous: &[TextRun],
    current: &[TextRun],
    previous_box: Rect,
    current_box: Rect,
    table: &crate::GlyphTable<'_>,
) -> bool {
    let Some(previous_first) = previous.first() else {
        return false;
    };
    let Some(current_first) = current.first() else {
        return false;
    };
    if previous_first.font_size != current_first.font_size {
        return false;
    }
    let previous_glyphs: usize = previous.iter().map(TextRun::glyph_count).sum();
    let current_glyphs: usize = current.iter().map(TextRun::glyph_count).sum();
    if previous_glyphs != current_glyphs {
        return false;
    }
    if !previous
        .iter()
        .flat_map(|run| run.text.chars())
        .eq(current.iter().flat_map(|run| run.text.chars()))
    {
        return false;
    }
    // Empty rects are space-only objects; pdfium has a separate char-list
    // test there, but those objects do not contribute visible text.
    if previous_box.is_empty() && current_box.is_empty() {
        return false;
    }
    if !previous_box.is_empty() || !current_box.is_empty() {
        let left = previous_box.left.max(current_box.left);
        let bottom = previous_box.bottom.max(current_box.bottom);
        let right = previous_box.right.min(current_box.right);
        let top = previous_box.top.min(current_box.top);
        if right <= left || top <= bottom {
            return false;
        }
        let intersection_width = right - left;
        let previous_width = previous_box.width().abs();
        if previous_width > 0 && (intersection_width - previous_width).abs() > previous_width / 2 {
            return false;
        }
    }
    let current_last = current.last().expect("checked above");
    let last_glyph = current_last.glyph_at(current_last.glyph_count().saturating_sub(1));
    let last_advance = table.advance(last_glyph);
    let last_width = last_advance.x.abs().max(last_advance.y.abs());
    let max_pre_size = current_box
        .width()
        .abs()
        .max(current_box.height().abs())
        .max(current_first.font_size.abs());
    let dx = (previous_first.origin.x - current_first.origin.x).abs();
    let dy = (previous_first.origin.y - current_first.origin.y).abs();
    dx as f64 <= 0.9 * last_width as f64 && dy as f64 <= max_pre_size as f64 / 8.0
}

/// pdfium's `TextOrientation`: the page-level textline direction, one text
/// object's writing mode, or an object whose chars do not move
/// (`kUnknown`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WritingMode {
    Horizontal,
    Vertical,
    Unknown,
}

fn mask_percent_filled(mask: &[bool], start: i32, end: i32) -> f64 {
    if start >= end {
        return 0.0;
    }
    let filled = mask[start as usize..end as usize]
        .iter()
        .filter(|value| **value)
        .count();
    filled as f64 / (end - start) as f64
}

/// pdfium's text-object rect: the glyph's `GetCharBBox` box placed at the
/// item origin (`CalcPositionDataInternal`), i.e. the ink box, not the
/// ascent/descent box.  Falls back to the tight box when the font has no
/// program metric.
fn glyph_ink_rect(index: usize, table: &crate::GlyphTable<'_>) -> Rect {
    let style = table.style(index);
    if style.ink == [0, 0, 0, 0] {
        return table.bbox_tight(index);
    }
    let origin = table.origin(index);
    Rect::new(
        origin.x + style.ink[0],
        origin.y + style.ink[1],
        origin.x + style.ink[2],
        origin.y + style.ink[3],
    )
}

fn run_ink_rect(run: &TextRun, table: &crate::GlyphTable<'_>) -> Rect {
    let mut rect: Option<Rect> = None;
    for index in 0..run.glyph_count() {
        let glyph = glyph_ink_rect(run.glyph_at(index), table);
        rect = Some(rect.map_or(glyph, |current: Rect| current.union(glyph)));
    }
    rect.unwrap_or_else(|| run_bbox(run, table))
}

fn text_object_rect(unit: &[TextRun], table: &crate::GlyphTable<'_>) -> Rect {
    let mut rect: Option<Rect> = None;
    for run in unit {
        let run_rect = run_ink_rect(run, table);
        rect = Some(rect.map_or(run_rect, |current: Rect| current.union(run_rect)));
    }
    rect.unwrap_or(Rect::ZERO)
}

/// pdfium's `FindTextlineFlowOrientation`: decide the page's dominant
/// writing direction from every text object's rect.  Horizontal and vertical
/// extents are measured on integer point masks; a page whose text is shorter
/// than two line heights in one axis is that axis's direction, otherwise the
/// fill ratio decides.
fn page_textline_direction(
    runs: &[TextRun],
    table: &crate::GlyphTable<'_>,
    page_box: &crate::PageBox,
) -> WritingMode {
    let micro = crate::MICRO_POINTS_PER_POINT as f64;
    let page_width = (page_box.crop.width().abs() as f64 / micro) as i32;
    let page_height = (page_box.crop.height().abs() as f64 / micro) as i32;
    if page_width <= 0 || page_height <= 0 {
        return WritingMode::Unknown;
    }
    let mut horizontal_mask = vec![false; page_width as usize];
    let mut vertical_mask = vec![false; page_height as usize];
    let mut line_height = 0.0f64;
    let mut start_h = page_width;
    let mut end_h = 0;
    let mut start_v = page_height;
    let mut end_v = 0;
    let mut index = 0usize;
    while index < runs.len() {
        let show = runs[index].show_object;
        let start = index;
        index += 1;
        while index < runs.len() && runs[index].show_object == show {
            index += 1;
        }
        let bbox = text_object_rect(&runs[start..index], table);
        let left = bbox.left as f64 / micro;
        let right = bbox.right as f64 / micro;
        let bottom = bbox.bottom as f64 / micro;
        let top = bbox.top as f64 / micro;
        if !(left.is_finite() && right.is_finite() && bottom.is_finite() && top.is_finite()) {
            continue;
        }
        let min_h = left.clamp(0.0, page_width as f64) as i32;
        let max_h = right.clamp(0.0, page_width as f64) as i32;
        let min_v = bottom.clamp(0.0, page_height as f64) as i32;
        let max_v = top.clamp(0.0, page_height as f64) as i32;
        if min_h >= max_h || min_v >= max_v {
            continue;
        }
        for value in &mut horizontal_mask[min_h as usize..max_h as usize] {
            *value = true;
        }
        for value in &mut vertical_mask[min_v as usize..max_v as usize] {
            *value = true;
        }
        start_h = start_h.min(min_h);
        end_h = end_h.max(max_h);
        start_v = start_v.min(min_v);
        end_v = end_v.max(max_v);
        if line_height <= 0.0 {
            line_height = (top - bottom).abs();
        }
    }
    let double_line_height = 2.0 * line_height;
    if ((end_v - start_v) as f64) < double_line_height {
        return WritingMode::Horizontal;
    }
    if ((end_h - start_h) as f64) < double_line_height {
        return WritingMode::Vertical;
    }
    let sum_h = mask_percent_filled(&horizontal_mask, start_h, end_h);
    if sum_h > 0.8 {
        return WritingMode::Horizontal;
    }
    let sum_v = mask_percent_filled(&vertical_mask, start_v, end_v);
    if sum_h > sum_v {
        WritingMode::Horizontal
    } else if sum_h < sum_v {
        WritingMode::Vertical
    } else {
        WritingMode::Unknown
    }
}

/// pdfium's `GetTextObjectWritingMode`: a one-character object inherits the
/// page direction; longer objects use the direction between their first and
/// last item, with the 0.0872 normalized-component threshold.
fn object_writing_mode(
    unit: &[TextRun],
    table: &crate::GlyphTable<'_>,
    page_mode: WritingMode,
) -> WritingMode {
    let glyph_count: usize = unit.iter().map(TextRun::glyph_count).sum();
    if glyph_count <= 1 {
        return page_mode;
    }
    let Some(last_run) = unit.last() else {
        return page_mode;
    };
    let first = table.origin(unit[0].glyph_at(0));
    let last_index = last_run.glyph_count().saturating_sub(1);
    let last = table.origin(last_run.glyph_at(last_index));
    // pdfium compares transformed item origins with a 1e-4 pt epsilon.
    const EPSILON: f64 = 100.0;
    let dx = (last.x - first.x).abs() as f64;
    let dy = (last.y - first.y).abs() as f64;
    // 1e-4 pt, in micro-points.
    if dx <= EPSILON && dy <= EPSILON {
        return WritingMode::Unknown;
    }
    let length = dx.hypot(dy);
    let (vx, vy) = (dx / length, dy / length);
    const THRESHOLD: f64 = 0.0872;
    let under_threshold = vx <= THRESHOLD;
    if vy <= THRESHOLD {
        if under_threshold {
            page_mode
        } else {
            WritingMode::Horizontal
        }
    } else if under_threshold {
        WritingMode::Vertical
    } else {
        page_mode
    }
}

fn order_runs(
    runs: &[TextRun],
    table: &crate::GlyphTable<'_>,
    page_mode: WritingMode,
) -> Vec<PendingLine> {
    let run_boxes: Vec<Rect> = runs.iter().map(|run| run_bbox(run, table)).collect();
    // pdfium's line decisions use `CPDF_TextObject::GetRect()`, the ink box;
    // `run_boxes` stays the looser box used for output geometry.
    let ink_boxes: Vec<Rect> = runs.iter().map(|run| run_ink_rect(run, table)).collect();
    let mut lines: Vec<PendingLine> = Vec::new();
    let mut current: Option<PendingLine> = None;

    let mut start = 0usize;
    // pdfium falls back to the previous object's mode when this object has no
    // measurable direction.
    let mut previous_mode = page_mode;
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
        let mode = match object_writing_mode(unit, table, page_mode) {
            WritingMode::Unknown => previous_mode,
            mode => mode,
        };
        previous_mode = mode;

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
                // pdfium decides a vertical break against the previous object
                // in x/y reading order and the accumulated line rect, not the
                // last painted object.
                let vertical_position = (mode == WritingMode::Vertical)
                    .then(|| insertion_position(first, &line.runs, runs));
                let last_index = vertical_position
                    .and_then(|position| position.checked_sub(1))
                    .map_or_else(
                        || line.runs.last().expect("line is never empty").0,
                        |position| line.runs[position].0,
                    );
                let last = &runs[last_index];
                let line_bbox = line
                    .runs
                    .iter()
                    .map(|&(index, _)| ink_boxes[index])
                    .reduce(Rect::union)
                    .unwrap_or(ink_boxes[last_index]);
                let first_width = first_glyph_width(first, table);
                let last_width = last_glyph_width(last, table);
                let normal = table.style(last.glyph_at(0)).text_normal();
                let decision = line_decision(
                    first,
                    last,
                    first_width,
                    last_width,
                    ink_boxes[start],
                    ink_boxes[last_index],
                    line_bbox,
                    mode,
                    normal,
                );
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
    run_box: Rect,
    last_box: Rect,
    line_box: Rect,
    mode: WritingMode,
    normal: (f64, f64),
) -> LineDecision {
    if mode == WritingMode::Vertical {
        // pdfium `EndVerticalLine`: a column ends when the new object no
        // longer overlaps the current line's accumulated rect horizontally.
        // Rects narrower than a tenth of the font size do not trigger it.
        if run_box.width().abs() <= run.font_size.abs() / 10
            || last_box.width().abs() <= last.font_size.abs() / 10
        {
            return LineDecision::SameRow;
        }
        let left = run_box.left.max(line_box.left);
        let right = run_box.right.min(line_box.right);
        return if right <= left {
            LineDecision::NewLine
        } else {
            LineDecision::SameRow
        };
    }
    if mode == WritingMode::Unknown {
        // Neither `EndHorizontalLine` nor `EndVerticalLine` runs; pdfium only
        // adds spaces and leaves the object in the page-order list.
        return LineDecision::SameRow;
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
    // pdfium compares the new object's position in the previous object's
    // text matrix, so a rotated text matrix turns a page-x offset into the
    // baseline jump.  Project on the text-space y axis instead of page y.
    let delta = ((run.origin.x - last.origin.x) as f64 * normal.0
        + (run.origin.y - last.origin.y) as f64 * normal.1) as Coord;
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
        // pdfium's GetCharWidth is the horizontal width; for a vertical glyph
        // the advance magnitude is the matching W2 scalar and does not depend
        // on how the text matrix rotates it in page space.
        advance.x.abs().max(advance.y.abs()).max(1_000)
    } else {
        advance.x.abs().max(1_000)
    }
}

/// pdfium inserts text objects into the current line by increasing x (it
/// walks the collected objects backwards and inserts before the first one
/// whose x is greater).  Vertical lines advance by decreasing y.
fn insertion_position(run: &TextRun, line: &[(usize, Rect)], runs: &[TextRun]) -> usize {
    // pdfium's pre-pass inserts every text object into its y-row by x,
    // regardless of writing mode; a vertical column therefore keeps paint
    // order when the objects share an x.
    line.iter()
        .position(|(index, _)| runs[*index].origin.x > run.origin.x)
        .unwrap_or(line.len())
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

/// pdfium's `GenerateSpace` between two text objects, in the previous text
/// object's coordinate frame.  `CPDF_TextPage::ProcessInsertObject` compares
/// the gap against a threshold derived from the endpoint glyph widths; the
/// same rule decides whether a word space enters the text page.
fn gap_wants_space(previous: &TextRun, run: &TextRun, table: &crate::GlyphTable<'_>) -> bool {
    if previous.glyph_count() == 0 || run.glyph_count() == 0 {
        return false;
    }
    // `ProcessInsertObject` returns kNone when the current char or the last
    // character of the previous object is a space; the literal space is
    // already in the text stream.
    if previous
        .text
        .chars()
        .next_back()
        .is_some_and(char::is_whitespace)
        || run.text.chars().next().is_some_and(char::is_whitespace)
    {
        return false;
    }
    let previous_last = previous.glyph_at(previous.glyph_count() - 1);
    let run_first = run.glyph_at(0);
    let previous_style = table.style(previous_last);
    let run_style = table.style(run_first);
    let previous_size = previous.font_size.abs() as f64;
    let run_size = run.font_size.abs() as f64;
    if previous_size <= 0.0 || run_size <= 0.0 {
        return false;
    }
    let previous_scale = previous_style.size_h() / previous_size;
    let run_scale = run_style.size_h() / run_size;
    if !previous_scale.is_finite()
        || previous_scale <= 0.0
        || !run_scale.is_finite()
        || run_scale <= 0.0
    {
        return false;
    }
    // The text-object axis maps text-space x to page space.  pdfium's `pos` is
    // the new object's position in the previous object's text matrix, measured
    // from the object position rather than the first item's shifted glyph
    // origin (vertical metrics offset every item by `Item::origin_`).
    let axis = previous_style.text_axis();
    let project =
        |x: i64, y: i64| -> f64 { (x as f64 * axis.0 + y as f64 * axis.1) / previous_scale };
    let object_origin = |index: usize| {
        let origin = table.origin(index);
        let shift = table.shift(index);
        (origin.x - shift.x, origin.y - shift.y)
    };
    let previous_object = object_origin(previous.glyph_at(0));
    let run_object = object_origin(run_first);
    let pos_x = project(
        run_object.0 - previous_object.0,
        run_object.1 - previous_object.1,
    );
    // The last item keeps its vertical-metrics shift: pdfium's `last_pos` is
    // the item origin in the previous object's text space, while `pos` is the
    // new object's unshifted position.
    let last_origin = table.origin(previous_last);
    let last_pos = project(
        last_origin.x - previous_object.0,
        last_origin.y - previous_object.1,
    );
    let last_advance = table.advance(previous_last);
    let run_advance = table.advance(run_first);
    // pdfium's `GenerateSpace` uses the horizontal char width for both
    // writing modes; a vertical glyph's advance is the vertical width, which
    // is the same `W2/1000` scale and equal in the common full-width case.
    let width = |advance: (Coord, Coord), vertical: bool| -> f64 {
        if vertical {
            (advance.0 as f64).hypot(advance.1 as f64) / previous_scale
        } else {
            project(advance.0, advance.1).abs()
        }
    };
    let last_width = width((last_advance.x, last_advance.y), previous_style.vertical);
    let this_width = width((run_advance.x, run_advance.y), run_style.vertical);
    // Font-unit widths, as pdfium's `GetCharWidth` returns them.
    let n_last_width = last_width * 1000.0 / previous_size;
    let n_this_width = this_width * 1000.0 / previous_size;
    let mut threshold = normalize_space_threshold(n_last_width.max(n_this_width));
    if n_last_width >= n_this_width {
        threshold *= previous_size;
    } else {
        threshold *= run_size;
        threshold = threshold * run_scale / previous_scale;
    }
    threshold /= 1000.0;
    // pdfium's historical endpoint tweak (cpdf_textpage.cpp:1513-1516).
    if (threshold < 1.4881 && threshold > 1.4879) || (threshold < 1.39001 && threshold > 1.38999) {
        threshold *= 1.5;
    }
    if (last_pos + last_width - pos_x).abs() <= threshold {
        return false;
    }
    let threshold_pos = threshold + last_width;
    let pos_difference = pos_x - last_pos;
    if pos_difference.abs() > threshold_pos {
        return true;
    }
    if pos_x < 0.0 && -threshold_pos > pos_difference {
        return true;
    }
    pos_difference > this_width + last_width
}

fn normalize_space_threshold(width: f64) -> f64 {
    if width < 400.0 {
        width / 2.0
    } else if width < 700.0 {
        width / 4.0
    } else if width < 800.0 {
        width / 5.0
    } else {
        width / 6.0
    }
}

fn finish_line(
    runs: &[TextRun],
    table: &crate::GlyphTable<'_>,
    line: PendingLine,
) -> Option<TextLine> {
    if line.runs.is_empty() {
        return None;
    }
    let mut text = String::new();
    let mut pending_space = false;
    let mut bbox = line.runs[0].1;
    // Per-character boxes and per-show-object boxes for the v2 map, word
    // extraction and hit tests.  Synthetic spaces carry a zero box.
    let mut char_boxes: Vec<Rect> = Vec::new();
    let mut object_rects: Vec<Rect> = Vec::new();
    let mut object_key: Option<u32> = None;
    let first_mcid = runs[line.runs[0].0].mcid;
    let mut mcid_shared = true;

    for (position, &(index, run_box)) in line.runs.iter().enumerate() {
        let run = &runs[index];
        if position > 0 {
            let previous = &runs[line.runs[position - 1].0];
            if (previous.show_object != run.show_object && gap_wants_space(previous, run, table))
                || line.paint_breaks.binary_search(&(position as u32)).is_ok()
            {
                pending_space = !text.is_empty();
            }
        }
        bbox = bbox.union(run_box);
        if run.mcid != first_mcid {
            mcid_shared = false;
        }
        if object_key != Some(run.show_object) {
            object_key = Some(run.show_object);
            object_rects.push(Rect::ZERO);
        }
        let chars: Vec<char> = run.text.chars().collect();
        let per_glyph = chars.len() == run.glyph_len as usize;
        for (offset, ch) in chars.iter().enumerate() {
            let glyph_box = if per_glyph {
                table.bbox_tight(run.glyph_start as usize + offset)
            } else {
                run_box
            };
            if ch.is_whitespace() {
                if !text.is_empty() {
                    pending_space = true;
                }
                char_boxes.push(Rect::ZERO);
            } else {
                if pending_space {
                    text.push(' ');
                    char_boxes.push(Rect::ZERO);
                    pending_space = false;
                }
                text.push(*ch);
                char_boxes.push(glyph_box);
            }
            if let Some(last) = object_rects.last_mut() {
                *last = last.union(glyph_box);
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
        transform: None,
        font: None,
        dir: None,
        has_eol: false,
        font_size: 0,
        char_boxes,
        object_rects,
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
            marked: 0,
            font: 0,
            font_size: size * m,
            tfs: size * m,
            origin: Point::new(x, y),
            advance: Point::new(advance, 0),
            pen: Point::new(advance, 0),
            shift: Point::ZERO,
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
        // pdfium's GenerateSpace inserts a word space between the two text
        // objects even at this distance; the point of the test is x order.
        assert_eq!(text.lines[0].text, "L R");
    }

    #[test]
    fn single_char_objects_inherit_the_page_direction() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        // The text only spans 5pt horizontally, so
        // FindTextlineFlowOrientation returns vertical for the page.  A
        // one-character object inherits that direction, and EndVerticalLine
        // sees two objects in the same column: no line break.
        let mut first = glyph('A', 10 * m, 100 * m, 10);
        first.text_object = 1;
        let mut second = glyph('B', 10 * m, 80 * m, 10);
        second.text_object = 2;
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "AB");
    }

    #[test]
    fn rows_split_on_a_normal_leading_jump() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        // Two-character objects measure their own direction (horizontal) and
        // the 20pt baseline jump clears EndHorizontalLine.
        let mut glyphs = vec![
            glyph('A', 10 * m, 100 * m, 10),
            glyph('A', 15 * m, 100 * m, 10),
        ];
        glyphs[0].text_object = 1;
        glyphs[1].text_object = 1;
        let mut second = vec![
            glyph('B', 10 * m, 80 * m, 10),
            glyph('B', 15 * m, 80 * m, 10),
        ];
        second[0].text_object = 2;
        second[1].text_object = 2;
        glyphs.extend(second);
        page.set_glyphs(glyphs);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 2);
        assert_eq!(text.lines[0].text, "AA");
        assert_eq!(text.lines[1].text, "BB");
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

    fn row_of(text: [char; 4], x: i64, y: i64, size: i64, object: u32) -> Vec<Glyph> {
        let m = MICRO_POINTS_PER_POINT;
        text.into_iter()
            .enumerate()
            .map(|(index, ch)| {
                let mut glyph = glyph(ch, x + index as i64 * 5 * m, y, size);
                glyph.text_object = object;
                glyph
            })
            .collect()
    }

    #[test]
    fn generated_word_space_matches_pdfium_generate_space() {
        let m = MICRO_POINTS_PER_POINT;
        for (gap, expected) in [(m + m / 5, "AAAABBBB"), (m + 2 * m / 5, "AAAA BBBB")] {
            let mut page = LayoutPage::new(1, PageBox::default());
            let mut glyphs = row_of(['A'; 4], 10 * m, 100 * m, 12, 1);
            glyphs.extend(row_of(['B'; 4], 30 * m + gap, 100 * m, 12, 2));
            page.set_glyphs(glyphs);
            let text = page.build_pdfium_text_page();
            assert_eq!(text.lines.len(), 1);
            assert_eq!(text.lines[0].text, expected, "gap={gap}");
        }
    }

    #[test]
    fn pdfium_mode_does_not_fake_a_space_inside_one_show_object() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut first = glyph('A', 10 * m, 100 * m, 12);
        first.text_object = 1;
        // 0.2 em beyond the advance: pdf.js would add a fake space inside the
        // text chunk; pdfium keeps one CPDF_TextObject's items contiguous.
        let mut second = glyph('B', 10 * m + 5 * m + 2 * m, 100 * m, 12);
        second.text_object = 1;
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "AB");
    }

    #[test]
    fn pdfium_mode_keeps_a_generated_tj_space() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut first = glyph('A', 10 * m, 100 * m, 12);
        first.text_object = 1;
        let mut second = glyph('B', 17 * m, 100 * m, 12);
        second.text_object = 1;
        second.flags.set_synthetic_space_before(true);
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "A B");
    }

    #[test]
    fn pdfjs_chunks_merge_show_objects_and_split_on_style() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut glyphs = row_of(['A'; 4], 10 * m, 100 * m, 12, 1);
        glyphs.extend(row_of(['B'; 4], 30 * m, 100 * m, 12, 2));
        glyphs.extend(row_of(['C'; 4], 50 * m, 100 * m, 12, 3));
        // A size change splits the chunk even on one line.
        for glyph in &mut glyphs[8..] {
            glyph.font_size = 10 * m;
            glyph.tfs = 10 * m;
        }
        page.set_glyphs(glyphs);
        let chunks = page.build_pdfjs_chunks();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].text, "AAAABBBB");
        assert!(!chunks[0].has_eol);
        assert_eq!(chunks[1].text, "CCCC");
        assert!(!chunks[1].has_eol);
    }

    #[test]
    fn pdfjs_chunks_apply_bidi_direction_and_order() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(row_of(['ם', 'ו', 'ל', 'ש'], 10 * m, 100 * m, 12, 1));
        let chunks = page.build_pdfjs_chunks();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "שלום");
        assert_eq!(chunks[0].dir, TextDirection::Rtl);
    }

    #[test]
    fn pdfcraft_flow_reads_columns_left_then_right() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut glyphs = row_of(['A'; 4], 10 * m, 100 * m, 12, 1);
        glyphs.extend(row_of(['B'; 4], 300 * m, 100 * m, 12, 2));
        glyphs.extend(row_of(['C'; 4], 10 * m, 86 * m, 12, 3));
        glyphs.extend(row_of(['D'; 4], 300 * m, 86 * m, 12, 4));
        page.set_glyphs(glyphs);
        let text = page.build_pdfcraft_text_page();
        let lines: Vec<&str> = text.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(lines, ["AAAA", "CCCC", "BBBB", "DDDD"]);
    }

    #[test]
    fn duplicate_text_objects_are_dropped_like_pdfium() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut glyphs = row_of(['A'; 4], 10 * m, 100 * m, 12, 1);
        glyphs.extend(row_of(['A'; 4], 10 * m, 100 * m, 12, 2));
        page.set_glyphs(glyphs);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "AAAA");
    }

    #[test]
    fn distinct_text_objects_are_kept() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut glyphs = row_of(['A'; 4], 10 * m, 100 * m, 12, 1);
        glyphs.extend(row_of(['B'; 4], 10 * m, 100 * m, 12, 2));
        page.set_glyphs(glyphs);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "AAAA BBBB");
    }

    fn vertical_glyph(text: char, x: i64, y: i64, size: i64, left: i64, right: i64) -> Glyph {
        let m = MICRO_POINTS_PER_POINT;
        Glyph {
            text: GlyphText::char(text),
            text_object: 1,
            mcid: crate::NO_MCID,
            marked: 0,
            font: 0,
            font_size: size * m,
            tfs: size * m,
            origin: Point::new(x * m, y * m),
            advance: Point::new(0, -size * m),
            pen: Point::new(0, -size * m),
            shift: Point::ZERO,
            trm: [0, size * m, size * m, 0],
            bbox_tight: Rect::new(left * m, (y - size) * m, right * m, y * m),
            dir: TextDirection::Ltr,
            vertical: true,
            fill_rgb: [0, 0, 0],
            rise: 0,
            flags: GlyphFlags::default(),
        }
    }

    #[test]
    fn vertical_columns_use_the_accumulated_line_rect() {
        let mut page = LayoutPage::new(1, PageBox::default());
        // One narrow column: two stacked objects overlap in x.
        let mut first = vertical_glyph('A', 10, 100, 12, 0, 12);
        first.text_object = 1;
        let mut second = vertical_glyph('B', 10, 88, 12, 0, 12);
        second.text_object = 2;
        // A second column to the right is disjoint from the accumulated rect.
        let mut third = vertical_glyph('C', 40, 100, 12, 30, 42);
        third.text_object = 3;
        page.set_glyphs(vec![first, second, third]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 2);
        assert_eq!(text.lines[0].text, "AB");
        assert_eq!(text.lines[1].text, "C");
    }

    /// A vertical font shown with a horizontal text matrix, as the ch_7
    /// Identity-V fixtures do: the glyph advances down page y while the text
    /// matrix axis stays page x.
    fn horizontal_matrix_vertical_glyph(text: char, x: i64, y: i64, size: i64) -> Glyph {
        let m = MICRO_POINTS_PER_POINT;
        Glyph {
            text: GlyphText::char(text),
            text_object: 1,
            mcid: crate::NO_MCID,
            marked: 0,
            font: 0,
            font_size: size * m,
            fill_rgb: [0, 0, 0],
            tfs: size * m,
            origin: Point::new(x * m, y * m),
            advance: Point::new(0, -size * m),
            pen: Point::new(0, -size * m),
            shift: Point::ZERO,
            trm: [size * m, 0, 0, size * m],
            bbox_tight: Rect::new(x * m, (y - size) * m, (x + size) * m, y * m),
            dir: TextDirection::Ltr,
            vertical: true,
            rise: 0,
            flags: GlyphFlags::default(),
        }
    }

    #[test]
    fn vertical_font_with_horizontal_matrix_spaces_after_an_x_gap() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut first = horizontal_matrix_vertical_glyph('A', 10, 100, 10);
        first.text_object = 1;
        let mut second = horizontal_matrix_vertical_glyph('B', 30, 100, 10);
        second.text_object = 2;
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "A B");
    }

    #[test]
    fn vertical_font_with_horizontal_matrix_keeps_the_column() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut first = horizontal_matrix_vertical_glyph('A', 10, 100, 10);
        first.text_object = 1;
        let mut second = horizontal_matrix_vertical_glyph('B', 10, 80, 10);
        second.text_object = 2;
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "AB");
    }

    #[test]
    fn vertical_shift_keeps_the_pdfium_space_boundary() {
        let m = MICRO_POINTS_PER_POINT;
        // Identity-V with a 10pt em: `Item::origin_.x` sits half an em left
        // of the text position, so the space threshold falls at 0.9 em, not
        // at 1 em as the unshifted glyph positions alone would suggest.
        let mut first = horizontal_matrix_vertical_glyph('A', 10, 100, 10);
        first.shift = Point::new(-5 * m, 0);
        first.text_object = 1;
        let mut second = horizontal_matrix_vertical_glyph('B', 19, 100, 10);
        second.shift = Point::new(-5 * m, 0);
        second.text_object = 2;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "A B");

        let mut first = horizontal_matrix_vertical_glyph('A', 10, 100, 10);
        first.shift = Point::new(-5 * m, 0);
        first.text_object = 1;
        let mut second = horizontal_matrix_vertical_glyph('B', 15, 100, 10);
        second.shift = Point::new(-5 * m, 0);
        second.text_object = 2;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines[0].text, "AB");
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
