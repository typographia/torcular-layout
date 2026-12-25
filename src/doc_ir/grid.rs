use super::*;

/// One table cell rectangle, in page micro-points.  Produced by an external
/// table-structure model (SLANet-plus via `tools/slanet-cells.py`); the
/// engine never runs the model itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CellBox {
    pub left: Coord,
    pub bottom: Coord,
    pub right: Coord,
    pub top: Coord,
}

impl CellBox {
    fn contains_y(&self, y: Coord) -> bool {
        y >= self.bottom && y <= self.top
    }

    fn as_rect(&self) -> Rect {
        Rect {
            left: self.left,
            bottom: self.bottom,
            right: self.right,
            top: self.top,
        }
    }
}

/// Derives a deterministic cell grid for a region from the page's vector
/// rules: cluster horizontal and vertical rules that cross the region into
/// distinct lines, then cell = rectangle between consecutive lines.  Returns
/// `None` unless the region carries at least a 2x2 grid of ≥4 cells — a
/// single rule is decoration, not a table.
pub fn grid_from_rules(region: Rect, rules: &PageRules) -> Option<TableGrid> {
    const PT: Coord = MICRO_POINTS_PER_POINT;
    let tol: Coord = PT / 2;
    let width = region.right - region.left;
    let height = region.top - region.bottom;
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut xs: Vec<Coord> = Vec::new();
    let mut ys: Vec<Coord> = Vec::new();
    for &(x0, x1, y) in &rules.horizontal {
        if y < region.bottom - tol || y > region.top + tol {
            continue;
        }
        let overlap = x1.min(region.right) - x0.max(region.left);
        if overlap * 5 < width * 2 {
            continue;
        }
        ys.push(y);
    }
    for &(y0, y1, x) in &rules.vertical {
        if x < region.left - tol || x > region.right + tol {
            continue;
        }
        let overlap = y1.min(region.top) - y0.max(region.bottom);
        if overlap * 5 < height * 2 {
            continue;
        }
        xs.push(x);
    }
    if xs.len() < 2 || ys.len() < 2 {
        return None;
    }
    // Cluster near-duplicate lines (double-drawn rules, 2-px borders).
    let cluster = |values: &mut Vec<Coord>| -> Vec<Coord> {
        values.sort_unstable();
        let mut out: Vec<Coord> = Vec::new();
        for value in values.iter().copied() {
            match out.last_mut() {
                Some(last) if value - *last <= PT => {
                    *last = (*last + value) / 2;
                }
                _ => out.push(value),
            }
        }
        out
    };
    let xs = cluster(&mut xs);
    let ys = cluster(&mut ys);
    if xs.len() < 2 || ys.len() < 2 {
        return None;
    }
    let min_band: Coord = PT; // 1 pt
    let mut cells: Vec<CellBox> = Vec::new();
    for pair in xs.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if right - left < min_band {
            continue;
        }
        for row in ys.windows(2) {
            let (bottom, top) = (row[0], row[1]);
            if top - bottom < min_band {
                continue;
            }
            cells.push(CellBox {
                left,
                bottom,
                right,
                top,
            });
        }
    }
    if cells.len() < 4 {
        return None;
    }
    Some(TableGrid {
        region: Rect {
            left: xs[0],
            bottom: ys[0],
            right: *xs.last().expect("non-empty"),
            top: *ys.last().expect("non-empty"),
        },
        cells,
    })
}

/// Deterministic grid for a table region: vector rules first; when the
/// table is horizontal-rule-only (booktabs), column boundaries come from
/// the text geometry — a vertical boundary exists where a ≥3 pt gap
/// between runs appears in most rows.  No structure model involved.
pub fn grid_from_rules_and_text(
    region: Rect,
    rules: &PageRules,
    lines: &[SourceLine],
) -> Option<TableGrid> {
    if let Some(grid) = grid_from_rules(region, rules) {
        return Some(grid);
    }
    const PT: Coord = MICRO_POINTS_PER_POINT;
    let tol = PT / 2;
    let width = region.right - region.left;
    if width <= 0 {
        return None;
    }
    let mut ys: Vec<Coord> = Vec::new();
    let mut left = Coord::MAX;
    let mut right = Coord::MIN;
    for &(x0, x1, y) in &rules.horizontal {
        if y < region.bottom - tol || y > region.top + tol {
            continue;
        }
        let overlap = x1.min(region.right) - x0.max(region.left);
        if overlap * 5 < width * 2 {
            continue;
        }
        ys.push(y);
        left = left.min(x0);
        right = right.max(x1);
    }
    ys.sort_unstable();
    let mut merged: Vec<Coord> = Vec::new();
    for value in ys {
        match merged.last_mut() {
            Some(last) if value - *last <= PT => *last = (*last + value) / 2,
            _ => merged.push(value),
        }
    }
    if merged.len() < 2 || right - left < 2 * PT {
        return None;
    }
    let ys = merged;
    let top = *ys.last().expect("non-empty");
    let bottom = ys[0];
    // Text rows inside the ruled band, as run intervals.
    let rows: Vec<Vec<(Coord, Coord)>> = lines
        .iter()
        .filter_map(|line| {
            let baseline = (line.baseline_pt * PT as f64) as Coord;
            if baseline < bottom - PT || baseline > top + PT {
                return None;
            }
            let mut intervals: Vec<(Coord, Coord)> = line
                .runs_typography
                .iter()
                .filter(|run| !run.text.trim().is_empty())
                .map(|run| {
                    let x0 = (run.x_pt * PT as f64) as Coord;
                    (x0, x0 + (run.advance_pt * PT as f64) as Coord)
                })
                .collect();
            intervals.sort_unstable();
            (!intervals.is_empty()).then_some(intervals)
        })
        .collect();
    if rows.len() < 2 {
        return None;
    }
    let row_gaps = |intervals: &[(Coord, Coord)]| -> Vec<(Coord, Coord)> {
        intervals
            .windows(2)
            .filter_map(|pair| {
                let gap = pair[1].0 - pair[0].1;
                (gap >= 3 * PT).then_some((pair[0].1, pair[1].0))
            })
            .collect()
    };
    let mut midpoints: Vec<Coord> = rows
        .iter()
        .flat_map(|row| row_gaps(row))
        .map(|(x0, x1)| (x0 + x1) / 2)
        .collect();
    if midpoints.is_empty() {
        return None;
    }
    midpoints.sort_unstable();
    let mut centers: Vec<Coord> = Vec::new();
    for value in midpoints {
        match centers.last_mut() {
            Some(last) if value - *last <= 3 * PT => *last = (*last + value) / 2,
            _ => centers.push(value),
        }
    }
    // Keep only boundaries most rows agree on (cell padding exists in every
    // row; a one-off wide word gap does not).
    let support_floor = (rows.len() * 6 + 9) / 10; // ceil(0.6 * rows)
    let mut separators: Vec<Coord> = Vec::new();
    for center in centers {
        let support = rows
            .iter()
            .filter(|row| {
                row_gaps(row)
                    .iter()
                    .any(|(x0, x1)| center - tol >= *x0 && center + tol <= *x1)
            })
            .count();
        if support >= support_floor.max(2)
            && center > left + 3 * PT
            && center < right - 3 * PT
            && separators
                .last()
                .is_none_or(|last| center - *last >= 3 * PT)
        {
            separators.push(center);
        }
    }
    if separators.is_empty() || ys.len() < 2 {
        return None;
    }
    let mut xs: Vec<Coord> = Vec::with_capacity(separators.len() + 2);
    xs.push(left);
    xs.extend(separators);
    xs.push(right);
    let mut cells: Vec<CellBox> = Vec::new();
    for pair in xs.windows(2) {
        if pair[1] - pair[0] < PT {
            continue;
        }
        for row in ys.windows(2) {
            if row[1] - row[0] < PT {
                continue;
            }
            cells.push(CellBox {
                left: pair[0],
                bottom: row[0],
                right: pair[1],
                top: row[1],
            });
        }
    }
    if cells.len() < 4 {
        return None;
    }
    Some(TableGrid {
        region: Rect {
            left,
            bottom,
            right,
            top,
        },
        cells,
    })
}

/// One detected table: the region the structure model saw plus its cells,
/// in page micro-points.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TableGrid {
    pub region: Rect,
    pub cells: Vec<CellBox>,
}

/// Fraction of the paragraph region covered by the grid region.
fn overlap_fraction(inner: &Rect, outer: &Rect) -> f64 {
    let left = inner.left.max(outer.left);
    let right = inner.right.min(outer.right);
    let bottom = inner.bottom.max(outer.bottom);
    let top = inner.top.min(outer.top);
    if right <= left || top <= bottom {
        return 0.0;
    }
    let area = (inner.right - inner.left).max(1) as f64 * (inner.top - inner.bottom).max(1) as f64;
    ((right - left) as f64 * (top - bottom) as f64) / area
}

/// Replaces table paragraphs covered by `grids` with one paragraph per
/// cell: the cell's source runs across all its visual lines become one
/// translatable text and the cell box becomes the reflow region — a
/// multi-line cell is translated as a unit and wrapped inside its own
/// cell instead of being re-anchored line by line (which breaks as soon
/// as the translation changes length).
///
/// The rewrite is all-or-nothing per paragraph: when any run of the
/// paragraph falls outside every cell (a structure-model miss, or text
/// that belongs to the table's surroundings), the paragraph keeps its
/// original per-line treatment so no content can be dropped.
pub fn apply_cell_grids(
    grids: &[TableGrid],
    paragraphs: Vec<Paragraph>,
    source_lines: Vec<Vec<SourceLine>>,
    next_placeholder_id: &mut u32,
) -> (Vec<Paragraph>, Vec<Vec<SourceLine>>) {
    const PT: f64 = MICRO_POINTS_PER_POINT as f64;
    if grids.is_empty() {
        return (paragraphs, source_lines);
    }
    let mut next_id = paragraphs
        .iter()
        .map(|paragraph| paragraph.id)
        .max()
        .map_or(0, |id| id + 1);
    use std::io::Write as _;
    let debug_enabled = std::env::var_os("TORCULAR_DEBUG_CELLS").is_some();
    let stderr = std::io::stderr();
    let mut debug_cells = debug_enabled.then(|| stderr.lock());
    let mut out_paragraphs: Vec<Paragraph> = Vec::with_capacity(paragraphs.len());
    let mut out_lines: Vec<Vec<SourceLine>> = Vec::with_capacity(source_lines.len());
    for (paragraph, lines) in paragraphs.into_iter().zip(source_lines) {
        let Some(grid) = grids
            .iter()
            .find(|grid| overlap_fraction(&paragraph.region, &grid.region) >= 0.5)
        else {
            out_paragraphs.push(paragraph);
            out_lines.push(lines);
            continue;
        };
        // Cell assignment for every run; any run outside all cells aborts
        // the rewrite for this paragraph.
        let mut cell_runs: Vec<Vec<(f64, SourceRun)>> = vec![Vec::new(); grid.cells.len()];
        let mut unassigned_runs: Vec<(f64, SourceRun)> = Vec::new();
        let mut total_runs = 0usize;
        for line in &lines {
            for run in &line.runs_typography {
                if run.text.trim().is_empty() {
                    continue;
                }
                total_runs += 1;
                // A formula's sub/superscript run sits off the line
                // baseline; the row it belongs to is its own baseline's row.
                let baseline = if run.baseline_pt > 0.0 {
                    (run.baseline_pt * PT) as Coord
                } else {
                    (line.baseline_pt * PT) as Coord
                };
                let x = (run.x_pt * PT) as Coord;
                // Nearest cell in the run's row, not strict containment:
                // structure-model boxes approximate the ruled cells and a
                // run can start a few 1/100 pt outside its cell's left
                // edge.  A run farther than 60% of the cell width from
                // every cell of its row means the grid does not describe
                // this paragraph, and the rewrite aborts (content safety).
                let row: Vec<usize> = grid
                    .cells
                    .iter()
                    .enumerate()
                    .filter(|(_, cell)| {
                        cell.contains_y(baseline)
                            || (baseline >= cell.bottom - 1_000 && baseline <= cell.top + 1_000)
                    })
                    .map(|(index, _)| index)
                    .collect();
                let target = row
                    .into_iter()
                    .map(|index| {
                        let cell = &grid.cells[index];
                        let distance = if x < cell.left {
                            cell.left - x
                        } else if x > cell.right {
                            x - cell.right
                        } else {
                            0
                        };
                        (index, distance, (cell.right - cell.left).max(1))
                    })
                    .min_by_key(|(_, distance, _)| *distance)
                    .filter(|(_, distance, width)| *distance * 5 <= *width * 3)
                    .map(|(index, _, _)| index);
                let run_baseline = if run.baseline_pt > 0.0 {
                    run.baseline_pt
                } else {
                    line.baseline_pt
                };
                match target {
                    Some(index) => cell_runs[index].push((run_baseline, run.clone())),
                    None => unassigned_runs.push((run_baseline, run.clone())),
                }
            }
        }
        if let Some(out) = debug_cells.as_mut() {
            let _ = writeln!(
                out,
                "cells: paragraph {:?} region {:?} lines {} runs {} unassigned {} occupied {}",
                paragraph.id,
                (
                    paragraph.region.left,
                    paragraph.region.bottom,
                    paragraph.region.right,
                    paragraph.region.top
                ),
                lines.len(),
                total_runs,
                unassigned_runs.len(),
                cell_runs.iter().filter(|runs| !runs.is_empty()).count()
            );
        }
        // A paragraph whose runs all fall into ONE cell gains nothing from
        // the rewrite (it would re-flow inside a box the line anchoring
        // already reproduces); chart tick labels inside a plot-derived
        // grid hit this case and stay untouched.
        let occupied = cell_runs.iter().filter(|runs| !runs.is_empty()).count();
        if occupied < 2 || total_runs == 0 {
            out_paragraphs.push(paragraph);
            out_lines.push(lines);
            continue;
        }
        // Only MULTI-LINE cells become cell paragraphs: their content must
        // be translated as one unit.  A single-line cell keeps the original
        // per-line segment emission, whose source anchors reproduce the
        // cell exactly (a re-flow would only add error).
        let mut multi_line: Vec<bool> = vec![false; grid.cells.len()];
        for (index, runs) in cell_runs.iter().enumerate() {
            let mut baselines: Vec<f64> = runs.iter().map(|(baseline, _)| *baseline).collect();
            baselines.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            baselines.dedup_by(|a, b| (*a - *b).abs() < 0.01);
            multi_line[index] = baselines.len() >= 2;
        }
        if !multi_line.iter().any(|multi| *multi) {
            out_paragraphs.push(paragraph);
            out_lines.push(lines);
            continue;
        }
        // Everything not belonging to a multi-line cell stays in the
        // residual paragraph: the single-line cells keep their in-row
        // segment anchors, grid misses keep their own lines.
        let mut residual_runs: Vec<(f64, SourceRun)> = unassigned_runs;
        for (index, runs) in cell_runs.iter().enumerate() {
            if !multi_line[index] {
                residual_runs.extend(runs.iter().cloned());
            }
        }
        let mut cell_indexes: Vec<usize> = (0..grid.cells.len()).collect();
        // Reading order: row-major by cell top, then left.
        cell_indexes.sort_by(|a, b| {
            let (a, b) = (&grid.cells[*a], &grid.cells[*b]);
            b.top.cmp(&a.top).then_with(|| a.left.cmp(&b.left))
        });
        let mut replaced = false;
        for index in cell_indexes {
            if !multi_line[index] {
                continue;
            }
            let runs = std::mem::take(&mut cell_runs[index]);
            if runs.is_empty() {
                continue;
            }
            let cell = grid.cells[index];
            // Rebuild the cell's visual lines: group runs by source
            // baseline (descending), preserving the source x order.
            let mut rows: Vec<(f64, Vec<SourceRun>)> = Vec::new();
            for (baseline, run) in &runs {
                match rows
                    .iter_mut()
                    .find(|(existing, _)| (*existing - baseline).abs() < 0.01)
                {
                    Some((_, row)) => row.push(run.clone()),
                    None => rows.push((*baseline, vec![run.clone()])),
                }
            }
            rows.sort_by(|(a, _), (b, _)| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
            let mut cell_lines: Vec<SourceLine> = Vec::new();
            let mut merged_text = String::new();
            for (baseline, mut row) in rows {
                row.sort_by(|a, b| {
                    a.x_pt
                        .partial_cmp(&b.x_pt)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                let mut text = String::new();
                for run in &row {
                    let piece = run.text.trim_end();
                    if piece.is_empty() {
                        continue;
                    }
                    if !text.is_empty() && !text.ends_with(' ') && !piece.starts_with(' ') {
                        text.push(' ');
                    }
                    text.push_str(piece);
                }
                if text.is_empty() {
                    continue;
                }
                if !merged_text.is_empty() {
                    merged_text.push(' ');
                }
                merged_text.push_str(&text);
                let first_font = row.first().expect("non-empty row").font.clone();
                let first_x = row.first().expect("non-empty row").x_pt;
                let source_line = lines
                    .iter()
                    .find(|line| (line.baseline_pt - baseline).abs() < 0.01);
                let run_size = row
                    .first()
                    .map(|run| run.size_pt)
                    .filter(|size| *size > 0.0)
                    .or_else(|| source_line.map(|line| line.size_pt))
                    .unwrap_or(paragraph.size_pt);
                cell_lines.push(SourceLine {
                    text: text.clone(),
                    x_pt: first_x,
                    baseline_pt: baseline,
                    width_pt: (cell.right - cell.left) as f64 / PT,
                    segments: Vec::new(),
                    fill_rgb: source_line.map(|line| line.fill_rgb).unwrap_or([0, 0, 0]),
                    runs_typography: row,
                    font: first_font,
                    span_text: String::new(),
                    style_spans: Vec::new(),
                    words: Vec::new(),
                    orientation_deg: source_line.map(|line| line.orientation_deg).unwrap_or(0),
                    italic_angle_deg: source_line.map(|line| line.italic_angle_deg).unwrap_or(0.0),
                    size_pt: run_size,
                });
            }
            if cell_lines.is_empty() {
                continue;
            }
            // Horizontal padding keeps text off the rules; the vertical
            // inset stays tiny — the inter-rule space IS the cell height.
            let inset_x = 2.0 * PT;
            let inset_y = 0.5 * PT;
            let region = Rect {
                left: cell.left + inset_x as Coord,
                bottom: cell.bottom + inset_y as Coord,
                right: (cell.right - inset_x as Coord).max(cell.left + 1),
                top: (cell.top - inset_y as Coord).max(cell.bottom + 1),
            };
            // One seed with the rows joined by a space: the cell is ONE
            // translation unit, so its text must read as one sentence
            // ("Header First", not "HeaderFirst").
            let seed = [SourceLineSeed {
                text: merged_text.as_str(),
                font: cell_lines
                    .first()
                    .map(|line| line.font.as_str())
                    .unwrap_or(""),
            }];
            out_paragraphs.push(Paragraph {
                id: next_id,
                src_page: paragraph.src_page,
                blocks: paragraph.blocks.clone(),
                region,
                size_pt: paragraph.size_pt,
                style_id: paragraph.style_id,
                class: SemClass::Table,
                text: SegText::from_source_lines(&seed, next_placeholder_id),
                translation: None,
                fit: None,
                status: ParagraphStatus::Pending,
                line_anchored: false,
                has_vertical_line: false,
                cell: true,
                merged: false,
            });
            next_id += 1;
            out_lines.push(cell_lines);
            replaced = true;
        }
        // Runs outside multi-line cells (single-line cells, grid misses)
        // stay in a residual paragraph with the ORIGINAL treatment: the
        // source lines keep their per-cell segments, so the line-anchored
        // emission reproduces them at their own anchors.
        if !residual_runs.is_empty() {
            let mut residual_rows: Vec<(f64, Vec<SourceRun>)> = Vec::new();
            for (baseline, run) in &residual_runs {
                match residual_rows
                    .iter_mut()
                    .find(|(existing, _)| (*existing - baseline).abs() < 0.01)
                {
                    Some((_, row)) => row.push(run.clone()),
                    None => residual_rows.push((*baseline, vec![run.clone()])),
                }
            }
            residual_rows
                .sort_by(|(a, _), (b, _)| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
            let mut residual_lines: Vec<SourceLine> = Vec::new();
            let mut left = Coord::MAX;
            let mut right = Coord::MIN;
            let mut bottom = Coord::MAX;
            let mut top = Coord::MIN;
            let line_size = lines
                .first()
                .map(|line| line.size_pt)
                .unwrap_or(paragraph.size_pt)
                .max(1.0);
            let two_em = line_size * 2.0;
            let space_em = line_size * 0.2;
            for (baseline, mut row) in residual_rows {
                row.sort_by(|a, b| {
                    a.x_pt
                        .partial_cmp(&b.x_pt)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                // Rebuild the row's cell segments with the same 2 em split
                // the page builder uses, now with real run advances.
                let mut segments: Vec<SourceSeg> = Vec::new();
                for run in &row {
                    match segments.last_mut() {
                        Some(segment) if run.x_pt - (segment.x_pt + segment.width_pt) < two_em => {
                            if run.x_pt - (segment.x_pt + segment.width_pt) >= space_em
                                && !segment.text.ends_with(' ')
                            {
                                segment.text.push(' ');
                            }
                            segment.text.push_str(&run.text);
                            segment.width_pt = run.x_pt + run.advance_pt - segment.x_pt;
                        }
                        _ => segments.push(SourceSeg {
                            text: run.text.clone(),
                            x_pt: run.x_pt,
                            width_pt: run.advance_pt.max(0.0),
                        }),
                    }
                }
                if segments.len() < 2 {
                    segments.clear();
                }
                let mut text = String::new();
                for segment in &segments {
                    text.push_str(&segment.text);
                }
                if text.is_empty() {
                    for run in &row {
                        if !text.is_empty() && !text.ends_with(' ') && !run.text.starts_with(' ') {
                            text.push(' ');
                        }
                        text.push_str(run.text.trim_end());
                    }
                }
                if text.is_empty() {
                    continue;
                }
                let first = row.first().expect("non-empty row").clone();
                let last_x = row
                    .iter()
                    .map(|run| run.x_pt + run.advance_pt)
                    .fold(first.x_pt, f64::max);
                left = left.min((first.x_pt * PT) as Coord);
                right = right.max((last_x * PT) as Coord);
                bottom = bottom.min(((baseline - line_size * 0.25) * PT) as Coord);
                top = top.max(((baseline + line_size * 0.9) * PT) as Coord);
                let source_line = lines
                    .iter()
                    .find(|line| (line.baseline_pt - baseline).abs() < 0.01);
                let run_size = row
                    .first()
                    .map(|run| run.size_pt)
                    .filter(|size| *size > 0.0)
                    .or_else(|| source_line.map(|line| line.size_pt))
                    .unwrap_or(line_size);
                residual_lines.push(SourceLine {
                    text,
                    x_pt: first.x_pt,
                    baseline_pt: baseline,
                    width_pt: last_x - first.x_pt,
                    segments,
                    fill_rgb: source_line.map(|line| line.fill_rgb).unwrap_or([0, 0, 0]),
                    runs_typography: row,
                    font: first.font.clone(),
                    span_text: String::new(),
                    style_spans: Vec::new(),
                    words: Vec::new(),
                    orientation_deg: source_line.map(|line| line.orientation_deg).unwrap_or(0),
                    italic_angle_deg: source_line.map(|line| line.italic_angle_deg).unwrap_or(0.0),
                    size_pt: run_size,
                });
            }
            if !residual_lines.is_empty() {
                let residual_text = residual_lines
                    .iter()
                    .map(|line| line.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let seed = [SourceLineSeed {
                    text: residual_text.as_str(),
                    font: residual_lines
                        .first()
                        .map(|line| line.font.as_str())
                        .unwrap_or(""),
                }];
                out_paragraphs.push(Paragraph {
                    id: next_id,
                    src_page: paragraph.src_page,
                    blocks: paragraph.blocks.clone(),
                    region: Rect {
                        left: left.min(right - 1),
                        bottom: bottom.min(top - 1),
                        right,
                        top,
                    },
                    size_pt: paragraph.size_pt,
                    style_id: paragraph.style_id,
                    class: paragraph.class,
                    text: SegText::from_source_lines(&seed, next_placeholder_id),
                    translation: None,
                    fit: None,
                    status: ParagraphStatus::Pending,
                    line_anchored: true,
                    has_vertical_line: false,
                    cell: false,
                    merged: false,
                });
                next_id += 1;
                out_lines.push(residual_lines);
                replaced = true;
            }
        }
        if !replaced {
            out_paragraphs.push(paragraph);
            out_lines.push(lines);
        }
    }
    (out_paragraphs, out_lines)
}

/// [`build_paragraphs_full`] plus the cell-grid rewrite: table paragraphs
/// covered by `grids` become one paragraph per cell (see
/// [`apply_cell_grids`]).
pub fn build_paragraphs_full_with_grids(
    page: &LayoutPage,
    page_height_pt: f64,
    grids: &[TableGrid],
) -> (Vec<Paragraph>, Vec<SegStyle>, Vec<Vec<SourceLine>>) {
    let (paragraphs, styles, source_lines) = build_paragraphs_full(page, page_height_pt);
    if grids.is_empty() {
        return (paragraphs, styles, source_lines);
    }
    let mut next_placeholder_id = 0;
    let (paragraphs, source_lines) =
        apply_cell_grids(grids, paragraphs, source_lines, &mut next_placeholder_id);
    (paragraphs, styles, source_lines)
}

/// The v1 entry point: paragraphs only, styles internal.
pub fn build_paragraphs(page: &LayoutPage, page_height_pt: f64) -> Vec<Paragraph> {
    build_paragraphs_with_styles(page, page_height_pt).0
}
