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

/// One line while runs are being collected.  Entries carry the run index,
/// its box, and whether a generated space precedes the run — the space was
/// decided while processing (pdfium appends it to the temp buffer then), so
/// text assembly does not re-derive adjacency from line order.
struct PendingLine {
    runs: Vec<(usize, Rect, bool)>,
    /// Accumulated line rect: pdfium's `curline_rect_`, reset on a line
    /// break and unioned with every object that joins the line.
    line_rect: Rect,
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

/// Object collection and line processing, porting pdfium's two halves:
///
/// 1. `ProcessTextObject` collects text objects into a batch, flushing the
///    batch when an object's display-space y jumps more than twice the
///    transformed endpoint-glyph-width threshold; objects inside a batch are
///    inserted by increasing x (pdfium scans its collected objects backwards).
/// 2. `ProcessTransformedTextObjects` processes each batch in that sorted
///    order: `ProcessInsertObject` decides between a generated space, a line
///    break, and nothing against the previously *processed* object.
///
/// All decisions happen against text objects — show operators.  Our runs split
/// at TJ adjustments, so one unit covers every run of a show id.
fn order_runs(
    runs: &[TextRun],
    table: &crate::GlyphTable<'_>,
    page_mode: WritingMode,
) -> Vec<PendingLine> {
    let mut units: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    while start < runs.len() {
        let show = runs[start].show_object;
        let mut end = start + 1;
        while end < runs.len() && runs[end].show_object == show {
            end += 1;
        }
        units.push((start, end));
        start = end;
    }

    // pdfium's line decisions use `CPDF_TextObject::GetRect()`, the ink box;
    // `run_boxes` stays the looser box used for output geometry.
    let run_boxes: Vec<Rect> = runs.iter().map(|run| run_bbox(run, table)).collect();
    let unit_boxes: Vec<Rect> = units
        .iter()
        .map(|&(start, end)| unit_ink_boxes(&runs[start..end], table))
        .collect();

    // Phase 1 — collection (`ProcessTextObject`).
    let mut batches: Vec<Vec<usize>> = Vec::new();
    let mut batch: Vec<usize> = Vec::new();
    for (unit, &(start, _)) in units.iter().enumerate() {
        let first = &runs[start];
        if let Some(&previous) = batch.last() {
            let previous_unit = units[previous];
            let previous_first = &runs[previous_unit.0];
            let previous_last = &runs[previous_unit.1 - 1];
            if batch_row_jump(first, previous_first, previous_last, table) {
                batches.push(std::mem::take(&mut batch));
            }
        }
        let x = object_position(first, table).x;
        let position = batch
            .iter()
            .rposition(|&previous| object_position(&runs[units[previous].0], table).x <= x)
            .map_or(0, |position| position + 1);
        batch.insert(position, unit);
    }
    if !batch.is_empty() {
        batches.push(batch);
    }

    // Phase 2 — processing (`ProcessTransformedTextObjects`).  Decisions run
    // against the previously processed object, which within a batch is its
    // x-predecessor and across batches is the previous batch's last object.
    let mut lines: Vec<PendingLine> = Vec::new();
    let mut line: Option<PendingLine> = None;
    for batch in &batches {
        let front = batch[0];
        let back = batch[batch.len() - 1];
        for &unit in batch {
            let (start, end) = units[unit];
            let box_ = unit_boxes[unit];
            // A zero-width object is dropped unless it draws only spaces and
            // sits mid-batch: a space has no ink but separates words.
            let only_spaces = runs[start..end]
                .iter()
                .all(|run| run.text.chars().all(char::is_whitespace));
            if box_.width().abs() < SIZE_EPSILON && (!only_spaces || unit == front || unit == back)
            {
                continue;
            }
            match &mut line {
                None => {
                    line = Some(new_line(&run_boxes, start, end, box_));
                }
                Some(current) => {
                    let previous = last_unit_range(current, runs);
                    let decision = insert_decision(
                        &runs[start..end],
                        &runs[previous.0..previous.1],
                        current.line_rect,
                        table,
                        page_mode,
                    );
                    match decision {
                        GenerateChar::LineBreak => {
                            let finished =
                                std::mem::replace(current, new_line(&run_boxes, start, end, box_));
                            lines.push(finished);
                        }
                        other => {
                            let space = other == GenerateChar::Space;
                            for (index, &run_box) in
                                run_boxes.iter().enumerate().take(end).skip(start)
                            {
                                current.runs.push((index, run_box, space && index == start));
                            }
                            current.line_rect = current.line_rect.union(box_);
                        }
                    }
                }
            }
        }
    }
    if let Some(line) = line {
        lines.push(line);
    }
    lines
}

fn new_line(run_boxes: &[Rect], start: usize, end: usize, line_rect: Rect) -> PendingLine {
    PendingLine {
        runs: (start..end)
            .map(|index| (index, run_boxes[index], false))
            .collect(),
        line_rect,
    }
}

/// `GenerateCharacter`: what pdfium inserts between two text objects
/// (cpdf_textpage.h:157-162).  The hyphen variant never reaches the line
/// decision here — `join_hyphenated_lines` reproduces its stream effect.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GenerateChar {
    None,
    Space,
    LineBreak,
}

/// `kSizeEpsilon`: objects narrower than this carry no ink
/// (cpdf_textpage.cpp:43).
const SIZE_EPSILON: Coord = 10_000;

fn unit_ink_boxes(unit: &[TextRun], table: &crate::GlyphTable<'_>) -> Rect {
    unit.iter()
        .map(|run| run_ink_rect(run, table))
        .reduce(Rect::union)
        .unwrap_or(Rect::ZERO)
}

/// pdfium's object position (`CPDF_TextObject::GetPos`, the text matrix
/// translation).  Our glyph origins include the text rise and, for vertical
/// fonts, the `Item::origin_` shift, both of which pdfium's position excludes.
fn object_position(run: &TextRun, table: &crate::GlyphTable<'_>) -> Point {
    let glyph = run.glyph_at(0);
    let shift = if glyph < table.len() {
        table.shift(glyph)
    } else {
        Point::ZERO
    };
    Point::new(run.origin.x - shift.x, run.origin.y - shift.y - run.rise)
}

/// Range of the last appended show-unit in a pending line: runs are appended
/// per unit contiguously, so scan back over the trailing same-show block.
fn last_unit_range(line: &PendingLine, runs: &[TextRun]) -> (usize, usize) {
    let last = line.runs.last().expect("line is never empty").0;
    let show = runs[last].show_object;
    let mut start = last;
    while start > 0 && runs[start - 1].show_object == show {
        start -= 1;
    }
    (start, last + 1)
}

/// `ProcessTextObject`'s batch flush: the display-space y jump between the
/// new object's position and the batch's last object, against twice the
/// transformed endpoint-glyph-width threshold.
fn batch_row_jump(
    this: &TextRun,
    previous_object: &TextRun,
    previous_last: &TextRun,
    table: &crate::GlyphTable<'_>,
) -> bool {
    let previous_glyph = previous_last.glyph_at(previous_last.glyph_count().saturating_sub(1));
    let previous_width = transformed_glyph_width(previous_glyph, table);
    let this_width = transformed_glyph_width(this.glyph_at(0), table);
    let threshold = previous_width.max(this_width) / 4.0;
    let delta = (object_position(this, table).y - object_position(previous_object, table).y) as f64;
    delta.abs() > threshold * 2.0
}

/// Glyph advance length in page space — the display-space endpoint width
/// pdfium's `ProcessTextObject` threshold is built from.
fn transformed_glyph_width(glyph: usize, table: &crate::GlyphTable<'_>) -> f64 {
    if glyph >= table.len() {
        return 0.0;
    }
    let advance = table.advance(glyph);
    (advance.x as f64).hypot(advance.y as f64)
}

/// `ProcessInsertObject`: what pdfium inserts between the previously
/// processed object and this one.
fn insert_decision(
    unit: &[TextRun],
    previous: &[TextRun],
    curline_rect: Rect,
    table: &crate::GlyphTable<'_>,
    page_mode: WritingMode,
) -> GenerateChar {
    let this_rect = unit_ink_boxes(unit, table);
    let prev_rect = unit_ink_boxes(previous, table);
    let mut mode = object_writing_mode(unit, table, page_mode);
    if mode == WritingMode::Unknown {
        mode = object_writing_mode(previous, table, page_mode);
    }
    match mode {
        WritingMode::Horizontal => {
            if end_horizontal_line(this_rect, prev_rect) {
                return GenerateChar::LineBreak;
            }
        }
        WritingMode::Vertical => {
            let this = &unit[0];
            let prev = &previous[0];
            if end_vertical_line(
                this_rect,
                prev_rect,
                curline_rect,
                raw_font_size(this),
                raw_font_size(prev),
            ) {
                return GenerateChar::LineBreak;
            }
        }
        WritingMode::Unknown => {}
    }
    let geometry = LocalGeometry::new(unit, previous, table);
    if mode == WritingMode::Horizontal {
        // The mid-line newline heuristic (cpdf_textpage.cpp:1456-1479): a
        // tall empty rect on the previous object, or a perpendicular offset
        // beyond the +2T/-3T window with a real vertical component.  A raised
        // object whose *position* (rise excluded) still sits inside the
        // previous rect's y-band stays on the line — superscripts drawn via
        // Td offsets keep their line this way.
        let rect_height = prev_rect.height();
        let mut is_newline = (prev_rect.is_empty() && rect_height > 5_000_000)
            || ((geometry.pos.1 > geometry.threshold * 2.0
                || geometry.pos.1 < geometry.threshold * -3.0)
                && (geometry.pos.1.abs() >= 1_000_000.0
                    || geometry.pos.1.abs() > geometry.pos.0.abs()));
        if is_newline {
            // The same-row correction: more than one item on the previous
            // object, reading left-to-right, and either position contained
            // in the other object's y-band.
            let prev_glyphs: usize = previous.iter().map(TextRun::glyph_count).sum();
            let prev_first_origin = table.origin(previous[0].glyph_at(0));
            let prev_last = previous.last().expect("unit is never empty");
            let prev_last_glyph = prev_last.glyph_at(prev_last.glyph_count().saturating_sub(1));
            let prev_last_origin = table.origin(prev_last_glyph);
            if prev_glyphs > 1 && prev_last_origin.x > prev_first_origin.x {
                let this_pos = object_position(&unit[0], table);
                let prev_pos = object_position(&previous[0], table);
                let within = |y: Coord, rect: Rect| y >= rect.bottom && y <= rect.top;
                if within(this_pos.y, prev_rect) || within(prev_pos.y, this_rect) {
                    is_newline = false;
                }
            }
        }
        if is_newline {
            return GenerateChar::LineBreak;
        }
    }
    // A literal space at either joint already carries the break.
    if first_char_is_space(unit) || last_char_is_space(previous) {
        return GenerateChar::None;
    }
    if geometry.generate_space() {
        GenerateChar::Space
    } else {
        GenerateChar::None
    }
}

/// `EndHorizontalLine`: either box shorter than 4.5 points never breaks;
/// otherwise a break happens when the two object rects stop overlapping
/// vertically (cpdf_textpage.cpp:251-260).
fn end_horizontal_line(this_rect: Rect, prev_rect: Rect) -> bool {
    if this_rect.height().abs() <= 4_500_000 || prev_rect.height().abs() <= 4_500_000 {
        return false;
    }
    let top = this_rect.top.min(prev_rect.top);
    let bottom = this_rect.bottom.max(prev_rect.bottom);
    bottom >= top
}

/// `EndVerticalLine`: a column ends when the new object stops overlapping
/// the accumulated line rect horizontally; rects narrower than a tenth of the
/// font size never trigger it (cpdf_textpage.cpp:262-275).
fn end_vertical_line(
    this_rect: Rect,
    prev_rect: Rect,
    curline_rect: Rect,
    this_size: f64,
    prev_size: f64,
) -> bool {
    if (this_rect.width().abs() as f64) <= this_size / 10.0
        || (prev_rect.width().abs() as f64) <= prev_size / 10.0
    {
        return false;
    }
    let left = this_rect.left.max(curline_rect.left);
    let right = this_rect.right.min(curline_rect.right);
    right <= left
}

fn first_char_is_space(unit: &[TextRun]) -> bool {
    unit[0].text.chars().next().is_some_and(char::is_whitespace)
}

fn last_char_is_space(unit: &[TextRun]) -> bool {
    unit[unit.len() - 1]
        .text
        .chars()
        .next_back()
        .is_some_and(char::is_whitespace)
}

/// pdfium's `GetFontSize`: the raw `Tf` size, not the effective size with the
/// text matrix scale folded in.
fn raw_font_size(run: &TextRun) -> f64 {
    let tfs = run.tfs.abs() as f64;
    if tfs > 0.0 {
        tfs
    } else {
        run.font_size.abs() as f64
    }
}

/// Positions and widths in the previous object's text frame — pdfium's
/// `pos` / `last_pos` / endpoint widths in `ProcessInsertObject`.
///
/// The frame is the text matrix with the font size divided out, so a rotated
/// matrix maps positions into the rotated axis and `pos.y` measures the true
/// perpendicular offset.  Distances stay in micro-points.
struct LocalGeometry {
    /// This object's position in the previous frame.
    pos: (f64, f64),
    /// Previous object's last glyph origin x in the same frame.
    last_pos: f64,
    /// Endpoint glyph advances: font units and page points.
    n_last_width: f64,
    n_this_width: f64,
    last_width: f64,
    this_width: f64,
    /// `max(last_width, this_width) / 4`, inverse-scaled when this font is
    /// the bigger one (pdfium's row window).
    threshold: f64,
    prev_fs: f64,
    this_fs: f64,
    this_scale: f64,
    prev_scale: f64,
}

impl LocalGeometry {
    fn new(unit: &[TextRun], previous: &[TextRun], table: &crate::GlyphTable<'_>) -> Self {
        let prev = &previous[0];
        let prev_last_run = previous.last().expect("unit is never empty");
        let this = &unit[0];
        let prev_style = table.style(prev.glyph_at(0));
        let this_style = table.style(this.glyph_at(0));
        // pdfium's `GetFontSize` is the raw `Tf` size: our run carries the
        // text-state size in `tfs` and the effective size (text matrix scale
        // folded in) in `font_size`/`size_h`.
        let prev_fs = raw_font_size(prev);
        let this_fs = raw_font_size(this);
        // The text matrix with the font size divided out: its column length
        // is the extra scale a caller applied on top of the font size.
        let prev_scale = if prev_fs > 0.0 {
            prev_style.size_h() / prev_fs
        } else {
            1.0
        };
        let this_scale = if this_fs > 0.0 {
            this_style.size_h() / this_fs
        } else {
            1.0
        };
        let axis = prev_style.text_axis();
        let normal = prev_style.text_normal();
        let prev_pos = object_position(prev, table);
        let this_pos = object_position(this, table);
        let dx = (this_pos.x - prev_pos.x) as f64;
        let dy = (this_pos.y - prev_pos.y) as f64;
        let pos = (
            (dx * axis.0 + dy * axis.1) / prev_scale,
            (dx * normal.0 + dy * normal.1) / prev_scale,
        );
        // The last item keeps its vertical-metrics shift: pdfium's `last_pos`
        // is the item origin in the previous object's text space, while `pos`
        // is the new object's unshifted position.
        let last_glyph = prev_last_run.glyph_at(prev_last_run.glyph_count().saturating_sub(1));
        let last_origin = table.origin(last_glyph);
        let lx = (last_origin.x - prev_pos.x) as f64;
        let ly = (last_origin.y - prev_pos.y) as f64;
        let last_pos = (lx * axis.0 + ly * axis.1) / prev_scale;
        let prev_advance = table.advance(last_glyph);
        let this_advance = table.advance(this.glyph_at(0));
        // Widths stay in each object's own text space, as pdfium's
        // `GetCharWidth * GetFontSize / 1000` does: the caller's matrix
        // scale is divided out per object, not borrowed from the previous
        // one.  A vertical glyph's advance is the vertical width, which is
        // the same `W2/1000` scale and equal in the common full-width case.
        let width = |advance: (Coord, Coord), vertical: bool, scale: f64| -> f64 {
            let page = if vertical {
                (advance.0 as f64).hypot(advance.1 as f64)
            } else {
                (advance.0 as f64 * axis.0 + advance.1 as f64 * axis.1).abs()
            };
            if scale > 0.0 {
                page / scale
            } else {
                page
            }
        };
        let last_width = width(
            (prev_advance.x, prev_advance.y),
            prev_style.vertical,
            prev_scale,
        );
        let this_width = width(
            (this_advance.x, this_advance.y),
            this_style.vertical,
            this_scale,
        );
        // Font-unit widths, as pdfium's `GetCharWidth` returns them.
        let n_last_width = if prev_fs > 0.0 {
            last_width * 1000.0 / prev_fs
        } else {
            0.0
        };
        let n_this_width = if this_fs > 0.0 {
            this_width * 1000.0 / this_fs
        } else {
            0.0
        };
        let mut threshold = last_width.max(this_width) / 4.0;
        if last_width < this_width {
            // `prev_matrix_inverse.TransformDistance`: one page unit in the
            // previous object's unscaled text space.
            threshold /= prev_scale;
        }
        Self {
            pos,
            last_pos,
            n_last_width,
            n_this_width,
            last_width,
            this_width,
            threshold,
            prev_fs,
            this_fs,
            this_scale,
            prev_scale,
        }
    }

    /// `GenerateSpace` (cpdf_textpage.cpp:231-249) with the threshold
    /// construction from `ProcessInsertObject` (1494-1516).
    fn generate_space(&self) -> bool {
        if self.prev_fs <= 0.0 || self.this_fs <= 0.0 {
            return false;
        }
        let mut threshold = self.n_last_width.max(self.n_this_width);
        threshold = normalize_space_threshold(threshold);
        if self.n_last_width >= self.n_this_width {
            threshold *= self.prev_fs;
        } else {
            threshold *= self.this_fs;
            threshold = threshold * self.this_scale / self.prev_scale;
        }
        threshold /= 1000.0;
        // pdfium's historical endpoint tweak (cpdf_textpage.cpp:1513-1516).
        if (threshold < 1.4881 && threshold > 1.4879)
            || (threshold < 1.39001 && threshold > 1.38999)
        {
            threshold *= 1.5;
        }
        let pos_x = self.pos.0;
        if (self.last_pos + self.last_width - pos_x).abs() <= threshold {
            return false;
        }
        let threshold_pos = threshold + self.last_width;
        let difference = pos_x - self.last_pos;
        if difference.abs() > threshold_pos {
            return true;
        }
        if pos_x < 0.0 && -threshold_pos > difference {
            return true;
        }
        difference > self.this_width + self.last_width
    }
}

/// `IsHyphenCode`: the hyphens pdfium dehyphenates on.
const HYPHEN_CODES: [char; 2] = ['-', '\u{ad}'];
/// Text-page code of a rewritten hyphen (`ProcessGenerateCharacter` sets
/// unicode 0x2 / char type kHyphen; the buffer slot holds U+FFFE, which
/// `IsControlChar` suppresses, so GetText carries `\x02`).
const DEHYPHEN_MARKER: char = '\u{2}';

/// pdfium's `AddCharInfo` normalizes the Latin ligature range U+FB00–U+FB06
/// into their letter sequences (each sequence becomes separate kPiece
/// characters in the text page).  These are the NFKC decompositions.
fn ligature_expansion(ch: char) -> Option<&'static str> {
    match ch {
        '\u{fb00}' => Some("ff"),
        '\u{fb01}' => Some("fi"),
        '\u{fb02}' => Some("fl"),
        '\u{fb03}' => Some("ffi"),
        '\u{fb04}' => Some("ffl"),
        '\u{fb05}' | '\u{fb06}' => Some("st"),
        _ => None,
    }
}

/// pdfium treats a line break at a hyphen as a soft hyphen: the previous
/// line's hyphen is rewritten to a kHyphen character (text-page code `\x02`,
/// U+FFFE in the character stream) and the following alphanumeric text
/// continues the same line with no `\r\n` separator
/// (`ProcessGenerateCharacter` -> `kHyphen`).  Join those lines after order
/// construction so the text page matches the pdfium character stream.
fn join_hyphenated_lines(lines: &mut Vec<TextLine>) {
    let mut index = 0;
    while index + 1 < lines.len() {
        let current = lines[index].text.trim_end();
        let next = lines[index + 1].text.trim_start();
        let Some(body) = HYPHEN_CODES
            .iter()
            .find_map(|hyphen| current.strip_suffix(*hyphen))
        else {
            index += 1;
            continue;
        };
        let previous_char = body.chars().next_back();
        let next_char = next.chars().next();
        if !previous_char.is_some_and(|ch| ch.is_alphabetic())
            || !next_char.is_some_and(|ch| ch.is_alphanumeric())
        {
            index += 1;
            continue;
        }
        let previous_len = lines[index].text.chars().count();
        let mut text = String::with_capacity(body.len() + next.len() + 1);
        text.push_str(body);
        // pdfium rewrites the hyphen's text-page slot with U+0002 and flags
        // the character kHyphen; U+FFFE never reaches GetText.
        text.push(DEHYPHEN_MARKER);
        text.push_str(next);
        lines[index].text = text;
        lines[index].bbox = lines[index].bbox.union(lines[index + 1].bbox);
        // The marker occupies the hyphen's character slot, so the
        // per-character boxes concatenate; pad to the invariant (one box per
        // character) if a previous merge broke it.
        let mut char_boxes = std::mem::take(&mut lines[index].char_boxes);
        char_boxes.resize(previous_len, Rect::ZERO);
        let next_len = lines[index + 1].text.chars().count();
        let next_boxes = std::mem::take(&mut lines[index + 1].char_boxes);
        char_boxes.extend(next_boxes);
        char_boxes.resize(previous_len + next_len, Rect::ZERO);
        lines[index].char_boxes = char_boxes;
        let mut object_rects = std::mem::take(&mut lines[index].object_rects);
        object_rects.extend(lines[index + 1].object_rects.iter().copied());
        lines[index].object_rects = object_rects;
        lines.remove(index + 1);
        // Keep scanning from the same line: a word may be hyphenated more
        // than once across consecutive lines.
    }
}

/// `CFX_BidiChar::Direction` from a Unicode bidi class
/// (fx_bidi.cpp:18-49).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BidiDirection {
    Left,
    LeftWeak,
    Right,
    Neutral,
}

fn bidi_direction(ch: char) -> BidiDirection {
    use unicode_bidi::BidiClass as Class;
    match unicode_bidi::bidi_class(ch) {
        Class::L => BidiDirection::Left,
        Class::AN | Class::EN | Class::NSM | Class::CS | Class::ES | Class::ET | Class::BN => {
            BidiDirection::LeftWeak
        }
        Class::R | Class::AL => BidiDirection::Right,
        _ => BidiDirection::Neutral,
    }
}

/// `CPDF_TextPage::CloseTempLine` (cpdf_textpage.cpp:990-1048): wrap the line
/// text in CFX_BidiString's segmentation and emit it in pdfium's GetText
/// order.  Right-direction segments (and neutral segments while the current
/// direction is right) are emitted in reverse order with mirrored
/// characters; `kLeftWeak` does not flip the current direction.
///
/// Returns the emitted text and the source char index for each output char,
/// so per-character boxes can follow the reorder.
fn bidi_close_line(text: &str) -> (String, Vec<usize>) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return (String::new(), Vec::new());
    }
    // CFX_BidiChar: consecutive same-direction characters form segments.
    let mut segments: Vec<(BidiDirection, std::ops::Range<usize>)> = Vec::new();
    for (index, &ch) in chars.iter().enumerate() {
        let direction = bidi_direction(ch);
        match segments.last_mut() {
            Some((segment_direction, range)) if *segment_direction == direction => {
                range.end = index + 1;
            }
            _ => segments.push((direction, index..index + 1)),
        }
    }
    // CFX_BidiString with auto_order: more right segments than left ones
    // reverses the segment order and the overall direction.
    let right_count = segments
        .iter()
        .filter(|&&(direction, _)| direction == BidiDirection::Right)
        .count();
    let left_count = segments
        .iter()
        .filter(|&&(direction, _)| direction == BidiDirection::Left)
        .count();
    let mut overall_right = false;
    if right_count > left_count {
        segments.reverse();
        overall_right = true;
    }
    let mut output = String::with_capacity(text.len());
    let mut order: Vec<usize> = Vec::with_capacity(chars.len());
    let mut current_direction = if overall_right {
        BidiDirection::Right
    } else {
        BidiDirection::Left
    };
    for (direction, range) in &segments {
        if *direction == BidiDirection::Right
            || (*direction == BidiDirection::Neutral && current_direction == BidiDirection::Right)
        {
            current_direction = BidiDirection::Right;
            for &index in range.clone().collect::<Vec<_>>().iter().rev() {
                output.push(crate::bidi_mirror::mirror_char(chars[index]));
                order.push(index);
            }
        } else {
            if *direction != BidiDirection::LeftWeak {
                current_direction = BidiDirection::Left;
            }
            for index in range.clone() {
                output.push(chars[index]);
                order.push(index);
            }
        }
    }
    (output, order)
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

/// (source char code, decoded char, font, page origin, advance) of a recent
/// real glyph, for pdfium's overlap-dedup window.
type RecentGlyph = (u32, char, crate::FontId, Point, (Coord, Coord));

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

    let mut previous_show: Option<u32> = None;
    // The last seven real glyphs of the line, for pdfium's overlap dedup
    // (ProcessTextObjectItems, cpdf_textpage.cpp:1631-1652): shadow text and
    // faux bold paint the same character twice within a 0.07-em window.
    let mut recent: Vec<RecentGlyph> = Vec::with_capacity(7);

    for &(index, run_box, space_before) in &line.runs {
        let run = &runs[index];
        let object_start = previous_show != Some(run.show_object);
        previous_show = Some(run.show_object);
        if space_before {
            pending_space = !text.is_empty();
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
            let glyph = run.glyph_start as usize + offset;
            let glyph_box = if per_glyph {
                table.bbox_tight(glyph)
            } else {
                run_box
            };
            if let Some(last) = object_rects.last_mut() {
                *last = last.union(glyph_box);
            }
            if ch.is_whitespace() {
                if !text.is_empty() {
                    pending_space = true;
                }
                char_boxes.push(Rect::ZERO);
                continue;
            }
            // A redraw repeats the same source char code in the same font
            // within 0.07 em (ProcessTextObjectItems, cpdf_textpage.cpp:
            // 1631-1652).  The window is the last seven characters of the
            // line.  Glyphs without a recorded code (tests, synthetic pages)
            // fall back to the decoded character.
            let glyph_info = per_glyph.then(|| {
                let style = table.style(glyph);
                let advance = table.advance(glyph);
                (
                    table.char_code(glyph),
                    style.font,
                    0.07 * style.size_h(),
                    table.origin(glyph),
                    (advance.x, advance.y),
                )
            });
            let duplicate = glyph_info.is_some_and(|(code, font, threshold, origin, advance)| {
                // A zero-width glyph has no advance of its own; pdfium's
                // origin window cannot tell two such items apart, and they
                // are usually pieces of one source glyph.
                (advance.0 != 0 || advance.1 != 0)
                    && recent.iter().any(
                        |&(
                            recent_code,
                            recent_char,
                            recent_font,
                            recent_origin,
                            recent_advance,
                        )| {
                            (if code != 0 && recent_code != 0 {
                                code == recent_code
                            } else {
                                recent_char == *ch
                            }) && recent_font == font
                                // Same char code implies the same width.
                                && recent_advance == advance
                                && ((recent_origin.x - origin.x).abs() as f64) < threshold
                                && ((recent_origin.y - origin.y).abs() as f64) < threshold
                        },
                    )
            });
            if duplicate {
                // pdfium's i == 0 branch: the object's first item is a
                // redraw, so the pending generated space belongs to nothing.
                if object_start && offset == 0 {
                    pending_space = false;
                }
                continue;
            }
            if pending_space {
                text.push(' ');
                char_boxes.push(Rect::ZERO);
                pending_space = false;
            }
            // pdfium's AddCharInfo expands the Latin ligature range into
            // kPiece characters, each keeping the ligature's box.
            match ligature_expansion(*ch) {
                Some(expansion) => {
                    for piece in expansion.chars() {
                        text.push(piece);
                        char_boxes.push(glyph_box);
                    }
                }
                None => {
                    text.push(*ch);
                    char_boxes.push(glyph_box);
                }
            }
            if let Some((code, font, _, origin, advance)) = glyph_info {
                recent.push((code, *ch, font, origin, advance));
                if recent.len() > 7 {
                    recent.remove(0);
                }
            }
        }
    }
    // pdfium emits each line through CloseTempLine: RTL (and trailing
    // neutral) segments are reversed and mirrored.  Reorder the parallel
    // character boxes with the same permutation.
    let (text, order) = bidi_close_line(&text);
    let char_boxes: Vec<Rect> = if order.len() == char_boxes.len() {
        order.iter().map(|&index| char_boxes[index]).collect()
    } else {
        char_boxes
    };
    let first = &runs[line.runs[0].0];
    let axis = run_axis(first);
    Some(TextLine {
        text,
        bbox,
        baseline: axis_baseline(first.origin, axis),
        orientation: first.orientation,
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

    #[test]
    fn scaled_text_matrix_measures_the_jump_in_text_space() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        // A short marker set with a 1pt Tf and a 4x text matrix, followed by
        // an 8x body line 2pt lower.  pdfium compares the jump in the
        // previous object's text space, so the 4x/8x matrix scales are
        // divided out before the -3T window; using the effective font sizes
        // instead would leave the jump inside it and merge the lines.
        let mut marker = glyph('a', 200 * m, 508 * m, 1);
        marker.trm = [4 * m, 0, 0, 4 * m];
        marker.font_size = 4 * m;
        marker.tfs = m;
        marker.advance = Point::new(2 * m, 0);
        marker.text_object = 1;
        let mut body = glyph('B', 200 * m, 506 * m, 1);
        body.trm = [8 * m, 0, 0, 8 * m];
        body.font_size = 8 * m;
        body.tfs = m;
        body.advance = Point::new(4 * m, 0);
        body.text_object = 2;
        page.set_glyphs(vec![marker, body]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 2);
        assert_eq!(text.lines[0].text, "a");
        assert_eq!(text.lines[1].text, "B");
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
    fn a_soft_hyphen_joins_the_next_line_with_the_pdfium_marker() {
        let mut lines = vec![
            TextLine {
                text: "PDF-".to_string(),
                char_boxes: vec![Rect::ZERO; 4],
                ..TextLine::default()
            },
            TextLine {
                text: "creation".to_string(),
                char_boxes: vec![Rect::ZERO; 8],
                ..TextLine::default()
            },
        ];
        join_hyphenated_lines(&mut lines);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "PDF\u{2}creation");
        // One box per character, with the marker in the hyphen's slot.
        assert_eq!(lines[0].char_boxes.len(), 12);
    }

    #[test]
    fn overlapping_same_glyph_is_deduped() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        // Faux bold paints the same character twice, half a point apart;
        // 0.07 em at 12pt is 0.84pt, so the second is a redraw.
        let mut first = glyph('A', 10 * m, 100 * m, 12);
        first.text_object = 1;
        let mut second = glyph('A', 10 * m + m / 2, 100 * m, 12);
        second.text_object = 1;
        page.set_glyphs(vec![first, second]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "A");
        assert_eq!(text.lines[0].char_boxes.len(), 1);
    }

    #[test]
    fn same_character_with_a_different_width_is_not_deduped() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        // A zero-width 'f' followed by a normal 'f' at the same origin: two
        // different char codes that decode to the same character, so pdfium's
        // char-code comparison keeps both.
        let mut zero = glyph('f', 10 * m, 100 * m, 12);
        zero.advance = Point::ZERO;
        zero.text_object = 1;
        let mut normal = glyph('f', 10 * m, 100 * m, 12);
        normal.text_object = 1;
        page.set_glyphs(vec![zero, normal]);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "ff");
    }

    #[test]
    fn glyphs_beyond_the_dedup_window_are_kept() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let text: Vec<char> = "ABCDEFGH".chars().collect();
        let mut glyphs: Vec<Glyph> = text
            .iter()
            .enumerate()
            .map(|(index, &ch)| {
                let mut glyph = glyph(ch, (10 + index as i64 * 5) * m, 100 * m, 12);
                glyph.text_object = 1;
                glyph
            })
            .collect();
        // A ninth character repeats the first, but its entry has already
        // left the seven-character look-back window.
        let mut repeated = glyph('A', 10 * m + m / 2, 100 * m, 12);
        repeated.text_object = 1;
        glyphs.push(repeated);
        page.set_glyphs(glyphs);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "ABCDEFGHA");
    }

    #[test]
    fn bidi_reverses_right_segments_and_mirrors_brackets() {
        let (text, order) = bidi_close_line("abc אבג def");
        assert_eq!(text, "abc גבא def");
        assert_eq!(order, vec![0, 1, 2, 3, 6, 5, 4, 7, 8, 9, 10]);
        // A right overall line reads right-to-left and mirrors its brackets.
        let (text, order) = bidi_close_line("(אבג)");
        assert_eq!(text, "(גבא)");
        assert_eq!(order, vec![4, 3, 2, 1, 0]);
    }

    #[test]
    fn pdfium_text_page_reverses_a_right_segment() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut glyphs = vec![
            glyph('א', 10 * m, 100 * m, 12),
            glyph('ב', 15 * m, 100 * m, 12),
            glyph('ג', 20 * m, 100 * m, 12),
        ];
        for (index, glyph) in glyphs.iter_mut().enumerate() {
            glyph.text_object = 1;
            glyph.advance = Point::new(5 * m, 0);
            if index > 0 {
                glyph.origin = Point::new((10 + index as i64 * 5) * m, 100 * m);
            }
        }
        page.set_glyphs(glyphs);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "גבא");
        assert_eq!(text.lines[0].char_boxes.len(), 3);
    }

    #[test]
    fn latin_ligatures_expand_into_pieces() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut glyphs = vec![
            glyph('\u{fb01}', 10 * m, 100 * m, 12),
            glyph('x', 17 * m, 100 * m, 12),
        ];
        glyphs[0].text_object = 1;
        glyphs[0].advance = Point::new(7 * m, 0);
        glyphs[1].text_object = 1;
        page.set_glyphs(glyphs);
        let text = page.build_pdfium_text_page();
        assert_eq!(text.lines.len(), 1);
        assert_eq!(text.lines[0].text, "fix");
        // Each piece keeps the ligature's box.
        assert_eq!(text.lines[0].char_boxes.len(), 3);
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
