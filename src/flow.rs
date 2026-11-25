//! pdfcraft's Flow reading order: segments, blocks, then columns.
//!
//! pdfcraft is a **behavioural** reference, not a normative one.  It was
//! produced by an AI agent and may contain thresholds fitted to its own
//! fixtures, so the numeric windows below are compatibility values: they
//! reproduce pdfcraft's observable ordering, not rules derived from the PDF
//! specification or from pdfium/pdf.js.  The normative extraction modes stay
//! `--order pdfium` and the pdf.js chunk output; Flow is the third, optional
//! order.
//!
//! pdfcraft lays glyphs out in view space (y down); Torcular passes the same
//! boxes after converting its user-space tight bboxes to points.

use std::collections::HashMap;

/// One glyph in view space: `[left, top, right, bottom]` in points, y down.
#[derive(Clone, Debug)]
pub(crate) struct FlowGlyph {
    pub text: String,
    /// AABB of `quad` in view space, for broad-phase tests.
    pub rect: [f32; 4],
    /// The drawn glyph quad in view space (bottom-left, bottom-right,
    /// top-right, top-left).
    pub quad: [[f32; 2]; 4],
    /// Show-operator identity; glyphs of one run are placed as a unit when
    /// they collide with another run.
    pub run: u32,
    /// Nearest quarter turn in view space: 0 right, 1 down, 2 left, 3 up.
    pub quarter: u8,
    /// Text direction in view space (right, down, ...), used to group
    /// arbitrary-angle straight lines.
    pub direction: [f32; 2],
}

/// One emitted flow line: glyph indices into the input slice in reading order,
/// with a word space before the glyph at each true position.
#[derive(Clone, Debug, Default)]
pub(crate) struct FlowLine {
    pub glyphs: Vec<usize>,
    pub space_before: Vec<bool>,
}

struct Seg {
    glyphs: Vec<usize>,
    runs: Vec<Vec<usize>>,
    bbox: [f32; 4],
    h: f32,
}

impl Seg {
    fn new(glyph: usize, bbox: [f32; 4], h: f32) -> Self {
        Self {
            glyphs: vec![glyph],
            runs: vec![vec![glyph]],
            bbox,
            h,
        }
    }

    fn append(&mut self, glyph: usize, same_run: bool, bbox: &[f32; 4], h: f32) {
        if same_run {
            if let Some(run) = self.runs.last_mut() {
                run.push(glyph);
            }
        } else {
            self.runs.push(vec![glyph]);
        }
        self.glyphs.push(glyph);
        self.extend_box(bbox, h);
    }

    fn cy(&self) -> f32 {
        (self.bbox[1] + self.bbox[3]) / 2.0
    }

    fn extend_box(&mut self, bbox: &[f32; 4], h: f32) {
        if h > self.h * 1.15 || is_script_on(bbox, h, &self.bbox, self.h) {
            self.bbox[1] = bbox[1];
            self.bbox[3] = bbox[3];
        } else if !(self.h > h * 1.15 || is_script_on(&self.bbox, self.h, bbox, h)) {
            self.bbox[1] = self.bbox[1].min(bbox[1]);
            self.bbox[3] = self.bbox[3].max(bbox[3]);
        }
        self.bbox[0] = self.bbox[0].min(bbox[0]);
        self.bbox[2] = self.bbox[2].max(bbox[2]);
        self.h = self.h.max(h);
    }

    fn merge(&mut self, other: Seg) {
        self.extend_box(&other.bbox, other.h);
        self.glyphs.extend(other.glyphs);
        self.runs.extend(other.runs);
    }
}

/// Whether `(script_bbox, script_h)` is a superscript or subscript on
/// `(host_bbox, host_h)`.  Matches pdfcraft's script test; its thresholds are
/// compatibility values, not a normative rule.
fn is_script_on(host_bbox: &[f32; 4], host_h: f32, script_bbox: &[f32; 4], script_h: f32) -> bool {
    let host_cy = (host_bbox[1] + host_bbox[3]) / 2.0;
    let script_cy = (script_bbox[1] + script_bbox[3]) / 2.0;
    let script_w = script_bbox[2] - script_bbox[0];
    let host_w = host_bbox[2] - host_bbox[0];
    let smaller = script_h >= host_h * 0.45
        && script_w < host_h * 3.0
        && (script_h < host_h * 0.9 || (script_h <= host_h && host_w > script_w));
    if !smaller {
        return false;
    }
    if script_cy < host_cy {
        host_cy - script_cy >= host_h * 0.12
            && host_cy - script_cy < host_h * 0.7
            && host_bbox[3] - script_bbox[3] >= host_h * 0.15
            && script_bbox[3] > host_bbox[1] + host_h * 0.25
    } else {
        script_cy - host_cy >= host_h * 0.12
            && script_cy - host_cy < host_h * 0.5
            && script_bbox[3] > host_bbox[3]
            && host_bbox[3] > script_bbox[1] + script_h * 0.5
            && script_bbox[1] >= host_bbox[1] - script_h * 0.2
    }
}

fn union(a: &mut [f32; 4], b: &[f32; 4]) {
    a[0] = a[0].min(b[0]);
    a[1] = a[1].min(b[1]);
    a[2] = a[2].max(b[2]);
    a[3] = a[3].max(b[3]);
}

pub(crate) fn is_rtl(c: char) -> bool {
    matches!(
        c as u32,
        0x0590..=0x08FF
            | 0xFB1D..=0xFDFF
            | 0xFE70..=0xFEFF
            | 0x10800..=0x10FFF
            | 0x1E800..=0x1EFFF
    )
}

fn is_complex(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F | 0x0900..=0x0DFF | 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF
    )
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3134F
            | 0x1100..=0x11FF
    )
}

// The frame, curve-unroll and redraw passes below implement pdfcraft's
// behaviour for rotated and curved runs.  Their thresholds (the 0.15
// direction split, the 2/3/0.5 along-across windows, the 0.15 collinearity
// cut and the redraw tolerances) are compatibility constants, not normative
// rules; pdfium and pdf.js have no equivalent grouping step.
const REDRAW_CANDIDATES: usize = 32;
const REDRAW_POSITION_TOLERANCE: f32 = 0.2;
const REDRAW_PREFIX_GLYPHS: usize = 3;
const NONE: usize = usize::MAX;
const RUN_COLLISION: f32 = 0.25;
const RUN_OVERLAP_SPACE: f32 = 0.5;
const COLLIDE_PAIRS_PER_GLYPH: usize = 16;

fn fingerprint(glyphs: &[&FlowGlyph], seg: &Seg) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &index in &seg.glyphs {
        let text = &glyphs[index].text;
        for byte in (text.len() as u64)
            .to_le_bytes()
            .into_iter()
            .chain(text.bytes())
        {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn segment_redraws(previous: &Seg, current: &Seg, glyphs: &[&FlowGlyph]) -> bool {
    previous.glyphs.len() == current.glyphs.len()
        && previous.glyphs.iter().zip(&current.glyphs).all(|(&a, &b)| {
            let (a, b) = (glyphs[a], glyphs[b]);
            let tolerance = REDRAW_POSITION_TOLERANCE * (b.rect[3] - b.rect[1]).max(0.1);
            a.text == b.text
                && (a.rect[0] - b.rect[0]).abs() < tolerance
                && (a.rect[1] - b.rect[1]).abs() < tolerance
        })
}

fn within_position_tolerance(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs().partial_cmp(&tolerance) == Some(std::cmp::Ordering::Less)
}

fn restarts_run(glyphs: &[&FlowGlyph], start: usize, next: usize, progress: f32) -> bool {
    let (Some(first), Some(candidate)) = (glyphs.get(start), glyphs.get(next)) else {
        return false;
    };
    let tolerance = REDRAW_POSITION_TOLERANCE * (candidate.rect[3] - candidate.rect[1]).max(0.1);
    if first.text != candidate.text
        || !within_position_tolerance(first.rect[0], candidate.rect[0], tolerance)
        || !within_position_tolerance(first.rect[1], candidate.rect[1], tolerance)
    {
        return false;
    }
    let height = (first.rect[3] - first.rect[1]).max(0.1);
    if !progress.is_finite() || progress <= height {
        return false;
    }
    for offset in 1..REDRAW_PREFIX_GLYPHS {
        let (Some(a), Some(b)) = (
            start
                .checked_add(offset)
                .and_then(|index| glyphs.get(index)),
            next.checked_add(offset).and_then(|index| glyphs.get(index)),
        ) else {
            return false;
        };
        let tolerance = REDRAW_POSITION_TOLERANCE * (b.rect[3] - b.rect[1]).max(0.1);
        if a.text != b.text
            || !within_position_tolerance(a.rect[0], b.rect[0], tolerance)
            || !within_position_tolerance(a.rect[1], b.rect[1], tolerance)
        {
            return false;
        }
    }
    true
}

/// View-space box → the frame where text runs left to right, for text
/// running `quarter` × 90° clockwise from that.
fn to_upright(rect: [f32; 4], quarter: u8, width: f32, height: f32) -> [f32; 4] {
    let [x0, y0, x1, y1] = rect;
    match quarter {
        1 => [y0, width - x1, y1, width - x0],
        2 => [width - x1, height - y1, width - x0, height - y0],
        3 => [height - y1, x0, height - y0, x1],
        _ => rect,
    }
}

/// Lay out a page with text in several quarter-turn frames.  Each frame is
/// arranged upright, then the flows are emitted in their original top order.
pub(crate) fn arrange_flows(glyphs: &[FlowGlyph], width: f32, height: f32) -> Vec<FlowLine> {
    enum FrameKey {
        Quarter(u8),
        Straight([f32; 2]),
    }
    let mut in_curve = vec![false; glyphs.len()];
    let mut curves: Vec<Vec<usize>> = Vec::new();
    let mut start = 0;
    for end in 1..=glyphs.len() {
        if end < glyphs.len() && continues_glyph(&glyphs[end - 1], &glyphs[end]) {
            continue;
        }
        let run = &glyphs[start..end];
        let turned = run
            .iter()
            .any(|glyph| glyph.direction[0].abs().min(glyph.direction[1].abs()) > 0.15);
        let varies = run
            .iter()
            .any(|glyph| !compatible(run[0].direction, glyph.direction));
        if run.len() > 1 && turned && varies {
            in_curve[start..end].fill(true);
            curves.push((start..end).collect());
        }
        start = end;
    }
    let mut frames: Vec<(FrameKey, Vec<usize>)> = Vec::new();
    for (index, glyph) in glyphs.iter().enumerate() {
        if in_curve[index] {
            continue;
        }
        let u = glyph.direction;
        if u[0].abs().min(u[1].abs()) <= 0.15 {
            let quarter = glyph.quarter.min(3);
            if let Some((_, ids)) = frames
                .iter_mut()
                .find(|(key, _)| matches!(key, FrameKey::Quarter(value) if *value == quarter))
            {
                ids.push(index);
            } else {
                frames.push((FrameKey::Quarter(quarter), vec![index]));
            }
        } else if let Some((_, ids)) = frames
            .iter_mut()
            .find(|(key, _)| matches!(key, FrameKey::Straight(value) if compatible(*value, u)))
        {
            ids.push(index);
        } else {
            frames.push((FrameKey::Straight(u), vec![index]));
        }
    }
    let mut flows: Vec<(f32, Vec<FlowLine>)> = Vec::new();
    for (key, ids) in frames {
        if ids.is_empty() {
            continue;
        }
        let top = ids
            .iter()
            .map(|&index| glyphs[index].rect[1])
            .fold(f32::INFINITY, f32::min);
        let framed: Vec<FlowGlyph> = match key {
            FrameKey::Quarter(quarter) => ids
                .iter()
                .map(|&index| {
                    let glyph = &glyphs[index];
                    let quad = glyph
                        .quad
                        .map(|point| upright_point(point, quarter, width, height));
                    FlowGlyph {
                        text: glyph.text.clone(),
                        rect: rect_of_quad(quad),
                        quad,
                        run: glyph.run,
                        quarter: 0,
                        direction: glyph.direction,
                    }
                })
                .collect(),
            FrameKey::Straight([ux, uy]) => ids
                .iter()
                .map(|&index| {
                    let glyph = &glyphs[index];
                    let quad = glyph.quad.map(|[x, y]| [x * ux + y * uy, -x * uy + y * ux]);
                    FlowGlyph {
                        text: glyph.text.clone(),
                        rect: rect_of_quad(quad),
                        quad,
                        run: glyph.run,
                        quarter: 0,
                        direction: [ux, uy],
                    }
                })
                .collect(),
        };
        let mut lines = arrange(&framed);
        for line in &mut lines {
            for glyph in &mut line.glyphs {
                *glyph = ids[*glyph];
            }
        }
        flows.push((top, lines));
    }
    for ids in curves {
        let top = ids
            .iter()
            .map(|&index| glyphs[index].rect[1])
            .fold(f32::INFINITY, f32::min);
        let mut pen = [0.0f32, 0.0f32];
        let mut previous: Option<([f32; 2], [f32; 4])> = None;
        let framed: Vec<FlowGlyph> = ids
            .iter()
            .map(|&index| {
                let glyph = &glyphs[index];
                let u = glyph.direction;
                let b = along_quad(glyph.quad, u);
                if let Some((previous_u, previous_b)) = previous {
                    let at = along_quad(glyph.quad, previous_u);
                    pen[0] += at[0] - previous_b[0];
                    pen[1] += (at[1] + at[3] - previous_b[1] - previous_b[3]) / 2.0;
                }
                previous = Some((u, b));
                let half = (b[3] - b[1]) / 2.0;
                let rect = [pen[0], pen[1] - half, pen[0] + b[2] - b[0], pen[1] + half];
                FlowGlyph {
                    text: glyph.text.clone(),
                    rect,
                    quad: [
                        [rect[0], rect[1]],
                        [rect[2], rect[1]],
                        [rect[2], rect[3]],
                        [rect[0], rect[3]],
                    ],
                    run: glyph.run,
                    quarter: 0,
                    direction: u,
                }
            })
            .collect();
        let mut lines = arrange(&framed);
        for line in &mut lines {
            for glyph in &mut line.glyphs {
                *glyph = ids[*glyph];
            }
        }
        flows.push((top, lines));
    }
    flows.sort_by(|a, b| a.0.total_cmp(&b.0));
    flows.into_iter().flat_map(|(_, lines)| lines).collect()
}

fn continues_glyph(previous: &FlowGlyph, glyph: &FlowGlyph) -> bool {
    let height = (previous.rect[3] - previous.rect[1])
        .min(glyph.rect[3] - glyph.rect[1])
        .max(0.1);
    let (pcx, pcy) = (
        (previous.rect[0] + previous.rect[2]) / 2.0,
        (previous.rect[1] + previous.rect[3]) / 2.0,
    );
    let (gcx, gcy) = (
        (glyph.rect[0] + glyph.rect[2]) / 2.0,
        (glyph.rect[1] + glyph.rect[3]) / 2.0,
    );
    let (dx, dy) = (gcx - pcx, gcy - pcy);
    let [ux, uy] = previous.direction;
    let along = dx * ux + dy * uy;
    let across = -dx * uy + dy * ux;
    let dot = ux * glyph.direction[0] + uy * glyph.direction[1];
    dot > 0.0 && along > -height * 2.0 && along < height * 3.0 && across.abs() < height * 0.5
}

fn upright_point([x, y]: [f32; 2], quarter: u8, width: f32, height: f32) -> [f32; 2] {
    match quarter {
        1 => [y, width - x],
        2 => [width - x, height - y],
        3 => [height - y, x],
        _ => [x, y],
    }
}

fn rect_of_quad(quad: [[f32; 2]; 4]) -> [f32; 4] {
    [
        quad.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min),
        quad.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min),
        quad.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max),
        quad.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max),
    ]
}

fn along_quad(quad: [[f32; 2]; 4], u: [f32; 2]) -> [f32; 4] {
    let p = quad.map(|[x, y]| [x * u[0] + y * u[1], y * u[0] - x * u[1]]);
    let (a0, a1) = ((p[0][0] + p[3][0]) / 2.0, (p[1][0] + p[2][0]) / 2.0);
    let (c0, c1) = p
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), q| {
            (lo.min(q[1]), hi.max(q[1]))
        });
    [a0.min(a1), c0, a0.max(a1), c1]
}

fn along_rect(rect: [f32; 4], u: [f32; 2]) -> [f32; 4] {
    let project = |x: f32, y: f32| (x * u[0] + y * u[1], -x * u[1] + y * u[0]);
    let [x0, y0, x1, y1] = rect;
    let (s0, t0) = project(x0, y0);
    let (s1, t1) = project(x1, y0);
    let (s2, t2) = project(x1, y1);
    let (s3, t3) = project(x0, y1);
    [
        s0.min(s1).min(s2).min(s3),
        t0.min(t1).min(t2).min(t3),
        s0.max(s1).max(s2).max(s3),
        t0.max(t1).max(t2).max(t3),
    ]
}

fn compatible(a: [f32; 2], b: [f32; 2]) -> bool {
    a[0] * b[0] + a[1] * b[1] > 0.0 && (a[0] * b[1] - a[1] * b[0]).abs() <= 0.15
}

/// Lay out `glyphs` in pdfcraft's reading order.  Returned glyph indices are
/// positions in the input slice; each line is one segment.
pub(crate) fn arrange(glyphs: &[FlowGlyph]) -> Vec<FlowLine> {
    // Drop redrawn glyphs: the same character at (almost) the same place.
    let mut keep = vec![true; glyphs.len()];
    for i in 1..glyphs.len() {
        let g = &glyphs[i];
        let h = (g.rect[3] - g.rect[1]).max(0.1);
        let w = g.rect[2] - g.rect[0];
        let dx = if w > 0.0 {
            (h * 0.2).min(w * 0.5)
        } else {
            h * 0.2
        };
        for j in (i.saturating_sub(4)..i).rev() {
            let p = &glyphs[j];
            if keep[j]
                && p.text == g.text
                && (p.rect[0] - g.rect[0]).abs() < dx
                && (p.rect[1] - g.rect[1]).abs() < h * 0.2
            {
                keep[i] = false;
                break;
            }
        }
    }
    let kept: Vec<usize> = (0..glyphs.len()).filter(|index| keep[*index]).collect();
    if kept.is_empty() {
        return Vec::new();
    }
    let filtered: Vec<&FlowGlyph> = kept.iter().map(|&index| &glyphs[index]).collect();
    let glyph_at = |index: usize| filtered[index];
    let height = |index: usize| (glyph_at(index).rect[3] - glyph_at(index).rect[1]).max(0.1);
    let cy = |index: usize| (glyph_at(index).rect[1] + glyph_at(index).rect[3]) / 2.0;

    // 1. Segments in content order.
    let mut segs: Vec<Seg> = Vec::new();
    let mut run_start_x = 0.0f32;
    let mut furthest_progress = 0.0f32;
    for i in 0..kept.len() {
        let rect = glyph_at(i).rect;
        let hi = height(i);
        let cont = segs.last().is_some_and(|seg| {
            let Some(&p) = seg.glyphs.last() else {
                return false;
            };
            let ph = height(p).min(hi);
            let sh = seg.h.min(hi);
            let gap = rect[0] - glyph_at(p).rect[2];
            let centre_limit = if gap.abs() < ph {
                height(p).max(hi) * 0.5
            } else {
                ph * 0.5
            };
            let same_line = ((cy(i) - cy(p)).abs() < centre_limit && gap < ph * 3.0)
                || ((cy(i) - seg.cy()).abs() < sh * 0.3
                    && (seg.h / hi - 1.0).abs() < 0.35
                    && gap < sh * 3.0);
            let on_seg = gap < seg.h * 1.2
                && (is_script_on(&seg.bbox, seg.h, &rect, hi)
                    || is_script_on(&rect, hi, &seg.bbox, seg.h));
            (same_line || on_seg) && rect[0] > glyph_at(p).rect[0] - sh * 2.0
        });
        let reset = cont
            && segs.last().is_some_and(|seg| {
                seg.glyphs
                    .first()
                    .is_some_and(|&start| restarts_run(&filtered, start, i, furthest_progress))
            });
        let same_run = segs.last().is_some_and(|seg| {
            seg.glyphs
                .last()
                .is_some_and(|&previous| glyph_at(previous).run == glyph_at(i).run)
        });
        if cont && !reset {
            if let Some(seg) = segs.last_mut() {
                seg.append(i, same_run, &rect, hi);
                furthest_progress = furthest_progress
                    .max((rect[0] - run_start_x).abs())
                    .max((rect[2] - run_start_x).abs());
            }
        } else {
            segs.push(Seg::new(i, rect, hi));
            run_start_x = rect[0];
            furthest_progress = 0.0;
        }
    }

    // Drop a whole segment that redraws an earlier one at almost the same
    // place (doubled or shadowed text).  The glyph pass above only looks at
    // four neighbours; a repeated word is five or more glyphs long.
    let mut kept_segs: Vec<Seg> = Vec::with_capacity(segs.len());
    let mut latest: HashMap<(u64, i32, i32), usize> = HashMap::new();
    let mut older: Vec<usize> = Vec::new();
    for seg in segs {
        let mut twin = false;
        if seg.glyphs.len() >= 2 {
            let first = glyph_at(seg.glyphs[0]);
            let tolerance = 0.2 * seg.h.max(0.1);
            let cx = (first.rect[0] / tolerance).floor() as i32;
            let cy = (first.rect[1] / tolerance).floor() as i32;
            let print = fingerprint(&filtered, &seg);
            let mut checks = REDRAW_CANDIDATES;
            'cells: for dx in -1..=1 {
                for dy in -1..=1 {
                    let mut link = latest
                        .get(&(print, cx.saturating_add(dx), cy.saturating_add(dy)))
                        .copied();
                    while let Some(previous) = link {
                        if checks == 0 {
                            break 'cells;
                        }
                        checks -= 1;
                        if segment_redraws(&kept_segs[previous], &seg, &filtered) {
                            twin = true;
                            break 'cells;
                        }
                        link = (older[previous] != NONE).then_some(older[previous]);
                    }
                }
            }
            if twin {
                continue;
            }
            let index = kept_segs.len();
            older.push(NONE);
            older[index] = latest.insert((print, cx, cy), index).unwrap_or(NONE);
            kept_segs.push(seg);
        } else {
            older.push(NONE);
            kept_segs.push(seg);
        }
    }
    let mut segs = kept_segs;

    // 2. Merge same-baseline segments that nearly touch, then attach remaining
    // superscript/subscript segments to the closest host line.
    let mut merged = true;
    while merged {
        merged = false;
        'outer: for a in 0..segs.len() {
            for b in 0..segs.len() {
                if a == b {
                    continue;
                }
                let (sa, sb) = (&segs[a], &segs[b]);
                let h = sa.h.min(sb.h);
                let gap = (sb.bbox[0] - sa.bbox[2]).max(sa.bbox[0] - sb.bbox[2]);
                if (sa.cy() - sb.cy()).abs() < h * 0.3
                    && (sa.h / sb.h - 1.0).abs() < 0.35
                    && gap < h * 1.2
                {
                    let sb = segs.remove(b);
                    let a = if b < a { a - 1 } else { a };
                    segs[a].merge(sb);
                    merged = true;
                    break 'outer;
                }
            }
        }
        if !merged {
            let mut b = 0;
            while b < segs.len() {
                let sb = &segs[b];
                let best_host = (0..segs.len())
                    .filter(|&a| {
                        if a == b {
                            return false;
                        }
                        let sa = &segs[a];
                        let gap = (sb.bbox[0] - sa.bbox[2]).max(sa.bbox[0] - sb.bbox[2]);
                        sa.bbox[2] - sa.bbox[0] > sb.bbox[2] - sb.bbox[0]
                            && gap < sa.h * 1.2
                            && is_script_on(&sa.bbox, sa.h, &sb.bbox, sb.h)
                    })
                    .min_by(|&a1, &a2| {
                        (segs[a1].cy() - sb.cy())
                            .abs()
                            .total_cmp(&(segs[a2].cy() - sb.cy()).abs())
                    });
                if let Some(a) = best_host {
                    let sb = segs.remove(b);
                    let a = if b < a { a - 1 } else { a };
                    segs[a].merge(sb);
                    merged = true;
                } else {
                    b += 1;
                }
            }
        }
    }

    // 3. Blocks.
    let mut by_top: Vec<usize> = (0..segs.len()).collect();
    by_top.sort_by(|a, b| segs[*a].bbox[1].total_cmp(&segs[*b].bbox[1]));
    let mut blocks: Vec<(Vec<usize>, [f32; 4])> = Vec::new();
    for si in by_top {
        let s = &segs[si];
        let target = blocks.iter().position(|(members, bb)| {
            let Some(&m) = members.last() else {
                return false;
            };
            let last = &segs[m];
            let vgap = s.bbox[1] - last.bbox[3];
            let overlap = s.bbox[2].min(bb[2]) - s.bbox[0].max(bb[0]);
            let minw = (s.bbox[2] - s.bbox[0]).min(bb[2] - bb[0]).max(1.0);
            vgap > -last.h * 0.5
                && vgap < last.h.max(s.h) * 1.1
                && overlap > minw * 0.3
                && (last.h / s.h - 1.0).abs() < 0.6
        });
        match target {
            Some(b) => {
                blocks[b].0.push(si);
                let bb = s.bbox;
                union(&mut blocks[b].1, &bb);
            }
            None => blocks.push((vec![si], s.bbox)),
        }
    }

    // 4. Block order: columns read left to right, but a column continues past
    // paragraph gaps.
    let mut remaining: Vec<usize> = (0..blocks.len()).collect();
    let mut block_order: Vec<usize> = Vec::with_capacity(blocks.len());
    let beside_left = |cb: &[f32; 4], lb: &[f32; 4]| {
        let v = lb[3].min(cb[3]) - lb[1].max(cb[1]);
        lb[2] <= cb[0] + 1.0 && v > 0.5 * (lb[3] - lb[1]).min(cb[3] - cb[1])
    };
    let first_line = |b: usize| {
        blocks[b]
            .0
            .first()
            .and_then(|&s| segs.get(s))
            .map_or(blocks[b].1, |s| s.bbox)
    };
    while let Some(&top) = remaining
        .iter()
        .min_by(|a, b| blocks[**a].1[1].total_cmp(&blocks[**b].1[1]))
    {
        let next_in_column = block_order.last().and_then(|&prev| {
            let pb = blocks[prev].1;
            let pl = blocks[prev]
                .0
                .last()
                .and_then(|&s| segs.get(s))
                .map_or(pb, |s| s.bbox);
            let tol = (pl[3] - pl[1]).max(0.1) * 0.5;
            let c = remaining
                .iter()
                .copied()
                .filter(|&c| {
                    let cb = blocks[c].1;
                    let overlap = cb[2].min(pb[2]) - cb[0].max(pb[0]);
                    let minw = (cb[2] - cb[0]).min(pb[2] - pb[0]).max(1.0);
                    cb[1] >= pb[3] - tol && overlap > minw * 0.3
                })
                .min_by(|a, b| blocks[*a].1[1].total_cmp(&blocks[*b].1[1]))?;
            let cb = blocks[c].1;
            if cb[1] - pb[3] >= tol * 5.0 {
                return None;
            }
            let cl = first_line(c);
            let blocked = remaining.iter().any(|&r| {
                if r == c {
                    return false;
                }
                let rb = blocks[r].1;
                let rl = first_line(r);
                let shared = rl[3].min(cl[3]) - rl[1].max(cl[1]);
                let row = shared > 0.3 * (rl[3] - rl[1]).max(cl[3] - cl[1]);
                (rb[1] < cb[1] && rb[2].min(cb[2]) > rb[0].max(cb[0]))
                    || beside_left(&cb, &rb)
                    || row
            });
            (!blocked).then_some(c)
        });
        let pick = next_in_column.unwrap_or_else(|| {
            let tb = blocks[top].1;
            remaining
                .iter()
                .copied()
                .filter(|c| beside_left(&tb, &blocks[*c].1))
                .min_by(|a, b| blocks[*a].1[0].total_cmp(&blocks[*b].1[0]))
                .unwrap_or(top)
        });
        remaining.retain(|r| *r != pick);
        block_order.push(pick);
    }

    // 5. Emit each segment in block order.
    let mut lines = Vec::with_capacity(segs.len());
    for b in block_order {
        for &si in &blocks[b].0 {
            let seg = &segs[si];
            let (mut placed, breaks) = place_glyphs(seg, &filtered);
            let h = seg.h;
            let mut gaps: Vec<f32> = placed
                .windows(2)
                .enumerate()
                .filter_map(|(w, pair)| {
                    let &[p, c] = pair else {
                        return None;
                    };
                    let (p, c) = (glyph_at(p), glyph_at(c));
                    if p.text == c.text
                        && p.text
                            .chars()
                            .all(|ch| !ch.is_alphanumeric() && !ch.is_whitespace())
                    {
                        let before = placed[..w]
                            .iter()
                            .rev()
                            .take(3)
                            .take_while(|&&index| glyph_at(index).text == p.text)
                            .count();
                        let after = placed[w + 2..]
                            .iter()
                            .take(3)
                            .take_while(|&&index| glyph_at(index).text == p.text)
                            .count();
                        if before + after >= 3 {
                            return None;
                        }
                    }
                    Some(c.rect[0] - p.rect[2])
                })
                .collect();
            gaps.sort_by(f32::total_cmp);
            let typical = gaps.get(gaps.len() / 3).copied().unwrap_or(0.0).max(0.0);
            let threshold = (typical + h * 0.15).max(h * 0.15);
            let mut space_before = vec![false; placed.len()];
            for (w, pair) in placed.windows(2).enumerate() {
                let &[p, c] = pair else {
                    continue;
                };
                let (p, c) = (glyph_at(p), glyph_at(c));
                let gap = c.rect[0] - p.rect[2];
                let cjk = p.text.chars().any(is_cjk) && c.text.chars().any(is_cjk) && gap < h * 0.5;
                let tight_cluster = (p.text.chars().any(is_complex)
                    || c.text.chars().any(is_complex))
                    && gap < h * 0.6;
                let forced = breaks.binary_search(&placed[w + 1]).is_ok();
                space_before[w + 1] = (gap > threshold || forced)
                    && !cjk
                    && !tight_cluster
                    && !p.text.trim().is_empty()
                    && !c.text.trim().is_empty();
            }
            // Right-to-left runs are reversed to logical order with
            // pdfcraft's simplified bidi level pass; word gaps travel with
            // the glyph to their right.
            if placed
                .iter()
                .any(|&index| glyph_at(index).text.chars().any(is_rtl))
            {
                reverse_rtl(&filtered, &mut placed, &mut space_before);
            }
            lines.push(FlowLine {
                glyphs: placed.iter().map(|&index| kept[index]).collect(),
                space_before,
            });
        }
    }
    lines
}

/// Place one segment's glyphs in visual order, keeping colliding runs whole.
/// This mirrors pdfcraft's `place_glyphs` / `collide` with the same sweep budget
/// and collision tolerance.
fn place_glyphs(seg: &Seg, glyphs: &[&FlowGlyph]) -> (Vec<usize>, Vec<usize>) {
    let height = |index: usize| (glyphs[index].rect[3] - glyphs[index].rect[1]).max(0.1);
    let zero_width =
        |index: usize| glyphs[index].rect[2] - glyphs[index].rect[0] <= 0.05 * height(index);
    let mut text_runs: Vec<&Vec<usize>> = Vec::new();
    let mut marks: Vec<usize> = Vec::new();
    for run in &seg.runs {
        if run.iter().all(|&index| zero_width(index)) {
            marks.extend(run.iter().copied());
        } else {
            text_runs.push(run);
        }
    }
    let mut placed = Vec::with_capacity(seg.glyphs.len());
    let mut breaks = Vec::new();
    if text_runs.len() <= 1 {
        for run in &text_runs {
            placed.extend(run.iter().copied());
        }
        placed.sort_by(|a, b| {
            glyphs[*a].rect[0]
                .total_cmp(&glyphs[*b].rect[0])
                .then_with(|| a.cmp(b))
        });
    } else {
        collide(glyphs, &text_runs, seg.h, &mut placed, &mut breaks);
    }
    // A zero-width mark goes next to the glyph it starts at.
    marks.sort_by(|a, b| glyphs[*a].rect[0].total_cmp(&glyphs[*b].rect[0]));
    if !marks.is_empty() {
        let mut merged = Vec::with_capacity(placed.len() + marks.len());
        let mut next = 0;
        for mark in marks {
            while next < placed.len() && glyphs[placed[next]].rect[0] <= glyphs[mark].rect[0] {
                merged.push(placed[next]);
                next += 1;
            }
            merged.push(mark);
        }
        merged.extend_from_slice(&placed[next..]);
        placed = merged;
    }
    (placed, breaks)
}

fn union_find(parent: &mut [usize], mut index: usize) -> usize {
    while parent[index] != index {
        parent[index] = parent[parent[index]];
        index = parent[index];
    }
    index
}

fn collide(
    glyphs: &[&FlowGlyph],
    runs: &[&Vec<usize>],
    h: f32,
    placed: &mut Vec<usize>,
    breaks: &mut Vec<usize>,
) {
    let height = |index: usize| (glyphs[index].rect[3] - glyphs[index].rect[1]).max(0.1);
    let mut owner: Vec<(usize, usize)> =
        Vec::with_capacity(runs.iter().map(|run| run.len()).sum::<usize>());
    for (run_index, run) in runs.iter().enumerate() {
        owner.extend(run.iter().map(|&glyph| (glyph, run_index)));
    }
    owner.sort_by(|a, b| {
        glyphs[a.0].rect[0]
            .total_cmp(&glyphs[b.0].rect[0])
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut parent: Vec<usize> = (0..runs.len()).collect();
    let mut budget = COLLIDE_PAIRS_PER_GLYPH.saturating_mul(owner.len());
    let mut collided = false;
    let mut dense = false;
    'sweep: for a in 0..owner.len() {
        let (i, ri) = owner[a];
        let right = glyphs[i].rect[2];
        let hi = height(i);
        for b in a + 1..owner.len() {
            let (j, rj) = owner[b];
            if glyphs[j].rect[0] >= right {
                break;
            }
            if budget == 0 {
                dense = true;
                break 'sweep;
            }
            budget -= 1;
            let ra = union_find(&mut parent, ri);
            let rb = union_find(&mut parent, rj);
            let hj = height(j);
            let script = is_script_on(&glyphs[i].rect, hi, &glyphs[j].rect, hj)
                || is_script_on(&glyphs[j].rect, hj, &glyphs[i].rect, hi);
            let overlap = right.min(glyphs[j].rect[2]) - glyphs[j].rect[0];
            if ra != rb && !script && overlap > RUN_COLLISION * hi.min(hj) {
                parent[ra] = rb;
                collided = true;
            }
        }
    }
    if dense {
        parent.iter_mut().for_each(|root| *root = 0);
        collided = true;
    }
    if !collided {
        placed.extend(owner.iter().map(|&(glyph, _)| glyph));
        return;
    }
    let mut head = vec![NONE; runs.len()];
    let mut next = vec![NONE; runs.len()];
    for run in 0..runs.len() {
        let root = union_find(&mut parent, run);
        next[run] = head[root];
        head[root] = run;
    }
    struct Unit {
        left: f32,
        first: usize,
        glyphs: Vec<usize>,
    }
    let mut units: Vec<Unit> = Vec::new();
    for root in 0..runs.len() {
        if union_find(&mut parent, root) != root {
            continue;
        }
        let head_run = head[root];
        if next[head_run] == NONE {
            for &glyph in runs[head_run] {
                units.push(Unit {
                    left: glyphs[glyph].rect[0],
                    first: glyph,
                    glyphs: vec![glyph],
                });
            }
            continue;
        }
        let mut rows: Vec<(f32, f32, usize, usize, Vec<usize>)> = Vec::new();
        let mut member = head_run;
        while member != NONE {
            let run = runs[member];
            let mut group = run.clone();
            group.sort_by(|a, b| {
                glyphs[*a].rect[0]
                    .total_cmp(&glyphs[*b].rect[0])
                    .then_with(|| a.cmp(b))
            });
            let left = group
                .iter()
                .map(|&index| glyphs[index].rect[0])
                .fold(f32::INFINITY, f32::min);
            let right = group
                .iter()
                .map(|&index| glyphs[index].rect[2])
                .fold(f32::NEG_INFINITY, f32::max);
            rows.push((left, right, run[0], group[0], group));
            member = next[member];
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        let mut flat = Vec::new();
        let mut reach = f32::NEG_INFINITY;
        for row in &rows {
            if row.0 < reach - h * RUN_OVERLAP_SPACE {
                breaks.push(row.3);
            }
            reach = reach.max(row.1);
            flat.extend_from_slice(&row.4);
        }
        units.push(Unit {
            left: rows.iter().map(|row| row.0).fold(f32::INFINITY, f32::min),
            first: rows.iter().map(|row| row.2).min().unwrap_or(0),
            glyphs: flat,
        });
    }
    units.sort_by(|a, b| {
        a.left
            .total_cmp(&b.left)
            .then_with(|| a.first.cmp(&b.first))
    });
    for unit in units {
        placed.extend(unit.glyphs);
    }
    breaks.sort_unstable();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bidi {
    L,
    R,
    Num,
    N,
}

fn bidi_class(text: &str) -> Bidi {
    if text.chars().any(|c| is_rtl(c) && !c.is_numeric()) {
        Bidi::R
    } else if text.chars().any(char::is_numeric) {
        Bidi::Num
    } else if text.chars().any(char::is_alphabetic) {
        Bidi::L
    } else {
        Bidi::N
    }
}

/// pdfcraft's visual-to-logical pass for a right-to-left line
/// (`order.rs:reverse_rtl`).  `spaces[w]` is a word gap left of `idx[w]`.
fn reverse_rtl(glyphs: &[&FlowGlyph], idx: &mut [usize], spaces: &mut [bool]) {
    let mut items: Vec<(Option<usize>, Bidi)> = Vec::with_capacity(idx.len() * 2);
    for (w, &i) in idx.iter().enumerate() {
        if w > 0 && spaces.get(w).copied().unwrap_or(false) {
            items.push((None, Bidi::N));
        }
        items.push((Some(i), bidi_class(&glyphs[i].text)));
    }
    let texts: Vec<&str> = items
        .iter()
        .map(|item| item.0.map_or("", |i| glyphs[i].text.as_str()))
        .collect();
    let text = |k: usize| texts.get(k).copied().unwrap_or("");
    let count = |b: Bidi| items.iter().filter(|item| item.1 == b).count();
    let para = if count(Bidi::R) > count(Bidi::L) {
        Bidi::R
    } else {
        Bidi::L
    };
    let n = items.len();
    // W4: a single separator between two digits belongs to the number.
    for k in 1..n.saturating_sub(1) {
        let sep = matches!(
            text(k),
            "." | "," | ":" | "/" | "+" | "-" | "\u{066B}" | "\u{066C}"
        );
        if sep && items[k - 1].1 == Bidi::Num && items[k + 1].1 == Bidi::Num {
            items[k].1 = Bidi::Num;
        }
    }
    // W5: terminators (percent, currency) next to a number belong to it.
    let term = |s: &str| {
        !s.is_empty()
            && s.chars().all(|c| {
                matches!(
                    c,
                    '%' | '‰'
                        | '#'
                        | '$'
                        | '¢'..='¥'
                        | '°'
                        | '\u{066A}'
                        | '\u{20A0}'..='\u{20CF}'
                )
            })
    };
    for k in 1..n {
        if items[k].1 == Bidi::N && items[k - 1].1 == Bidi::Num && term(text(k)) {
            items[k].1 = Bidi::Num;
        }
    }
    for k in (0..n.saturating_sub(1)).rev() {
        if items[k].1 == Bidi::N && items[k + 1].1 == Bidi::Num && term(text(k)) {
            items[k].1 = Bidi::Num;
        }
    }
    // W7: a number after left-to-right text is left-to-right.
    let mut strong = para;
    for item in &mut items {
        match item.1 {
            Bidi::L | Bidi::R => strong = item.1,
            Bidi::Num if strong == Bidi::L => item.1 = Bidi::L,
            _ => {}
        }
    }
    // N1/N2: neutrals between same-direction text take it, else the paragraph's.
    let dir = |b: Bidi| if b == Bidi::L { Bidi::L } else { Bidi::R };
    let mut k = 0;
    while k < n {
        if items[k].1 != Bidi::N {
            k += 1;
            continue;
        }
        let mut e = k;
        while e < n && items[e].1 == Bidi::N {
            e += 1;
        }
        let before = if k == 0 { para } else { dir(items[k - 1].1) };
        let after = if e == n { para } else { dir(items[e].1) };
        let resolved = if before == after { before } else { para };
        for item in &mut items[k..e] {
            item.1 = resolved;
        }
        k = e;
    }
    // Levels (I1/I2), then L2: reverse every run at or above each level.
    let rtl_para = para == Bidi::R;
    let levels: Vec<u8> = items
        .iter()
        .map(|item| match item.1 {
            Bidi::R => 1,
            Bidi::Num => 2,
            _ if rtl_para => 2,
            _ => 0,
        })
        .collect();
    let mut order: Vec<usize> = (0..n).collect();
    for level in (1..=levels.iter().copied().max().unwrap_or(0)).rev() {
        let mut k = 0;
        while k < n {
            if levels[order[k]] < level {
                k += 1;
                continue;
            }
            let mut e = k;
            while e < n && levels[order[e]] >= level {
                e += 1;
            }
            order[k..e].reverse();
            k = e;
        }
    }
    let mut j = 0;
    let mut gap = false;
    for &o in &order {
        match items[o].0 {
            None => gap = true,
            Some(i) => {
                if let (Some(slot), Some(space)) = (idx.get_mut(j), spaces.get_mut(j)) {
                    *slot = i;
                    *space = gap && j > 0;
                }
                gap = false;
                j += 1;
            }
        }
    }
}

/// Convert a Torcular user-space bbox to pdfcraft's view-space points.
pub(crate) fn view_rect(rect: crate::Rect) -> [f32; 4] {
    const SCALE: f64 = 1.0 / 1_000_000.0;
    [
        (rect.left as f64 * SCALE) as f32,
        -(rect.top as f64 * SCALE) as f32,
        (rect.right as f64 * SCALE) as f32,
        -(rect.bottom as f64 * SCALE) as f32,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn em_box(text: &str, x0: f32, y0: f32, x1: f32, y1: f32) -> FlowGlyph {
        FlowGlyph {
            text: text.into(),
            rect: [x0, y0, x1, y1],
            quad: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
            run: 0,
            quarter: 0,
            direction: [1.0, 0.0],
        }
    }

    fn word(glyphs: &mut Vec<FlowGlyph>, text: &str, x: f32, y: f32, advance: f32) {
        for (index, ch) in text.chars().enumerate() {
            let x0 = x + index as f32 * advance;
            glyphs.push(em_box(&ch.to_string(), x0, y, x0 + 6.0, y + 10.0));
        }
    }

    fn join_lines(lines: &[FlowLine], glyphs: &[FlowGlyph]) -> String {
        let mut out = String::new();
        for (line_index, line) in lines.iter().enumerate() {
            if line_index > 0 {
                out.push('\n');
            }
            for (position, &glyph) in line.glyphs.iter().enumerate() {
                if line.space_before.get(position).copied().unwrap_or(false) {
                    out.push(' ');
                }
                out.push_str(&glyphs[glyph].text);
            }
        }
        out
    }

    fn plain(glyphs: &[FlowGlyph]) -> String {
        join_lines(&arrange(glyphs), glyphs)
    }

    fn plain_flows(glyphs: &[FlowGlyph], width: f32, height: f32) -> String {
        join_lines(&arrange_flows(glyphs, width, height), glyphs)
    }

    fn lines(at: &[(&str, f32, f32)]) -> String {
        let mut glyphs = Vec::new();
        for &(text, x, y) in at {
            word(&mut glyphs, text, x, y, 6.0);
        }
        plain(&glyphs)
    }

    #[test]
    fn subscript_stays_in_its_word() {
        let glyphs = vec![
            em_box("C", 0.0, 92.5, 5.0, 100.6),
            em_box("O", 5.0, 92.5, 11.0, 100.6),
            em_box("2", 11.0, 97.9, 13.5, 102.6),
            em_box("-", 13.5, 92.5, 16.0, 100.6),
            em_box("E", 16.0, 92.5, 21.0, 100.6),
        ];
        assert_eq!(plain(&glyphs), "CO2-E");
    }

    #[test]
    fn fake_bold_duplicates_are_removed() {
        let mut glyphs = Vec::new();
        for (index, ch) in "Bold".chars().enumerate() {
            let x = 10.0 + index as f32 * 7.0;
            glyphs.push(em_box(&ch.to_string(), x, 10.0, x + 6.0, 20.0));
            glyphs.push(em_box(&ch.to_string(), x + 0.3, 10.0, x + 6.3, 20.0));
        }
        assert_eq!(plain(&glyphs), "Bold");
    }

    #[test]
    fn condensed_double_letters_are_kept() {
        for scale in [0.8, 0.65, 0.5] {
            let mut glyphs = Vec::new();
            let mut x = 10.0;
            for (ch, advance) in [('A', 667.0), ('l', 222.0), ('l', 222.0), ('e', 556.0)] {
                let width = advance / 100.0 * scale;
                glyphs.push(em_box(&ch.to_string(), x, 10.0, x + width, 20.0));
                x += width;
            }
            assert_eq!(plain(&glyphs), "Alle", "at {scale} horizontal scaling");
            let bold: Vec<FlowGlyph> = glyphs
                .iter()
                .flat_map(|glyph| {
                    let mut shifted = glyph.clone();
                    shifted.rect[0] += 0.2;
                    shifted.rect[2] += 0.2;
                    [glyph.clone(), shifted]
                })
                .collect();
            assert_eq!(
                plain(&bold),
                "Alle",
                "fake bold at {scale} horizontal scaling"
            );
        }
    }

    #[test]
    fn ocr_condensed_double_letters_are_kept() {
        let advance = |ch: char| match ch {
            'M' => 833.0,
            'K' | 'B' => 667.0,
            'W' => 944.0,
            'I' | 't' | 'f' => 278.0,
            'i' | 'l' => 222.0,
            'm' => 833.0,
            'r' => 333.0,
            's' => 500.0,
            _ => 556.0,
        };
        for scale in [0.2, 0.1, 0.05] {
            for word in [
                "Hallo",
                "Mitte",
                "Wille",
                "Kommission",
                "Illustration",
                "still",
                "Brunnen",
                "Kaffee",
            ] {
                let mut glyphs = Vec::new();
                let mut x = 10.0;
                for ch in word.chars() {
                    let width = advance(ch) / 100.0 * scale;
                    glyphs.push(em_box(&ch.to_string(), x, 10.0, x + width, 20.0));
                    x += width;
                }
                assert_eq!(plain(&glyphs), word, "at {scale} horizontal scaling");
                let bold: Vec<FlowGlyph> = glyphs
                    .iter()
                    .flat_map(|glyph| [glyph.clone(), glyph.clone()])
                    .collect();
                assert_eq!(plain(&bold), word, "fake bold at {scale}");
                let shifted: Vec<FlowGlyph> = glyphs
                    .iter()
                    .flat_map(|glyph| {
                        let delta = (glyph.rect[2] - glyph.rect[0]) * 0.25;
                        let mut copy = glyph.clone();
                        copy.rect[0] += delta;
                        copy.rect[2] += delta;
                        [glyph.clone(), copy]
                    })
                    .collect();
                assert_eq!(plain(&shifted), word, "shifted fake bold at {scale}");
            }
        }
    }

    #[test]
    fn form_rows_in_mixed_sizes_still_read_across() {
        let mut glyphs = Vec::new();
        for (row, (label, value)) in [("Name", "Alice"), ("Street", "Main"), ("City", "Oslo")]
            .into_iter()
            .enumerate()
        {
            let base = 20.0 + 30.0 * row as f32;
            for (s, x, h) in [(label, 10.0, 8.0), (value, 100.0, 12.0)] {
                for (index, ch) in s.chars().enumerate() {
                    let x0 = x + index as f32 * h * 0.6;
                    glyphs.push(em_box(&ch.to_string(), x0, base - h, x0 + h * 0.6, base));
                }
            }
        }
        assert_eq!(plain(&glyphs), "Name\nAlice\nStreet\nMain\nCity\nOslo");
        let offset = [
            ("Name", 10.0, 10.0),
            ("Val1", 100.0, 16.0),
            ("Addr", 10.0, 40.0),
            ("Val2", 100.0, 46.0),
            ("City", 10.0, 70.0),
            ("Val3", 100.0, 76.0),
        ];
        assert_eq!(lines(&offset), "Name\nVal1\nAddr\nVal2\nCity\nVal3");
    }

    #[test]
    fn a_column_does_not_jump_to_a_distant_footer_footnote_or_caption() {
        let footer = [
            ("L1", 10.0, 10.0),
            ("L2", 10.0, 24.0),
            ("L3", 10.0, 48.0),
            ("R1", 200.0, 10.0),
            ("R2", 200.0, 24.0),
            ("R3", 200.0, 48.0),
            ("Pg7", 10.0, 400.0),
        ];
        assert_eq!(lines(&footer), "L1\nL2\nR1\nR2\nL3\nR3\nPg7");
        let footnote = [
            ("L1", 10.0, 10.0),
            ("L2", 10.0, 24.0),
            ("L3", 10.0, 48.0),
            ("R1", 200.0, 10.0),
            ("R2", 200.0, 24.0),
            ("R3", 200.0, 48.0),
            ("Note", 10.0, 380.0),
            ("Pg7", 200.0, 400.0),
        ];
        assert_eq!(lines(&footnote), "L1\nL2\nR1\nR2\nL3\nR3\nNote\nPg7");
        let caption = [
            ("L1", 10.0, 10.0),
            ("L2", 10.0, 24.0),
            ("L3", 10.0, 38.0),
            ("R1", 200.0, 10.0),
            ("R2", 200.0, 24.0),
            ("R3", 200.0, 38.0),
            ("Cap", 10.0, 260.0),
            ("M1", 10.0, 290.0),
            ("M2", 10.0, 304.0),
            ("N1", 200.0, 290.0),
            ("N2", 200.0, 304.0),
        ];
        assert_eq!(
            lines(&caption),
            "L1\nL2\nL3\nR1\nR2\nR3\nCap\nM1\nM2\nN1\nN2"
        );
    }

    #[test]
    fn tracked_text_keeps_letters_together() {
        let mut glyphs = Vec::new();
        word(&mut glyphs, "CHAPTER", 10.0, 10.0, 9.0);
        word(&mut glyphs, "FOUR", 10.0 + 7.0 * 9.0 + 5.0, 10.0, 9.0);
        assert_eq!(plain(&glyphs), "CHAPTER FOUR");
    }

    #[test]
    fn short_tracked_ellipses_remain_searchable() {
        for dots in [3, 4] {
            let mut glyphs = Vec::new();
            for i in 0..dots {
                let x = 10.0 + i as f32 * 4.0;
                glyphs.push(em_box(".", x, 10.0, x + 2.0, 20.0));
            }
            assert_eq!(plain(&glyphs), ".".repeat(dots));
            let mut with_text = glyphs.clone();
            with_text.insert(0, em_box("A", 0.0, 10.0, 6.0, 20.0));
            let x = 12.0 + dots as f32 * 4.0;
            with_text.push(em_box("B", x, 10.0, x + 6.0, 20.0));
            assert_eq!(plain(&with_text), format!("A {} B", ".".repeat(dots)));
        }
    }

    #[test]
    fn rtl_runs_come_out_in_logical_order_and_cjk_has_no_spaces() {
        let mut glyphs = Vec::new();
        word(&mut glyphs, "םולש", 10.0, 10.0, 6.0);
        assert_eq!(plain(&glyphs), "שלום");
        let mut glyphs = Vec::new();
        word(&mut glyphs, "每个字", 10.0, 10.0, 9.0);
        assert_eq!(plain(&glyphs), "每个字");
    }

    #[test]
    fn word_gaps_follow_position_not_drawing_order() {
        let mut glyphs = Vec::new();
        word(&mut glyphs, "19.4", 40.0, 10.0, 6.0);
        word(&mut glyphs, "20.0", 10.0, 10.0, 6.0);
        assert_eq!(plain(&glyphs), "20.0 19.4");
        let mut glyphs = Vec::new();
        word(&mut glyphs, "םלוע", 10.0, 10.0, 6.0);
        word(&mut glyphs, "םולש", 40.0, 10.0, 6.0);
        assert_eq!(plain(&glyphs), "שלום עולם");
    }

    #[test]
    fn rtl_line_with_number_and_punctuation_reads_in_logical_order() {
        let line = |words: &[&str]| {
            let mut glyphs = Vec::new();
            let mut x = 10.0;
            for text in words {
                word(&mut glyphs, text, x, 10.0, 6.0);
                x += text.chars().count() as f32 * 6.0 + 6.0;
            }
            plain(&glyphs)
        };
        assert_eq!(line(&["םילקש", "120", "ריחמ"]), "מחיר 120 שקלים");
        assert_eq!(
            line(&[".הקידב", "ךמסמ", "והז", ":תירבע"]),
            "עברית: זהו מסמך בדיקה."
        );
        assert_eq!(line(&["باتك", "12.5", "ددع"]), "عدد 12.5 كتاب");
        assert_eq!(line(&["םלוע", "םולש"]), "שלום עולם");
        assert_eq!(line(&["Total", "םולש", "price"]), "Total שלום price");
    }

    #[test]
    fn a_repeated_run_is_one_word() {
        let mut glyphs = Vec::new();
        word(&mut glyphs, "world", 10.0, 10.0, 6.0);
        word(&mut glyphs, "world", 10.0, 10.0, 6.0);
        assert_eq!(plain(&glyphs), "world");
    }

    #[test]
    fn a_run_drawn_over_a_line_leaves_the_line_whole() {
        let mut glyphs = Vec::new();
        word(&mut glyphs, "Alpha beta gamma", 10.0, 10.0, 6.0);
        let start = glyphs.len();
        word(&mut glyphs, "XX", 70.0, 10.0, 6.0);
        for glyph in &mut glyphs[start..] {
            glyph.run = 1;
        }
        let text = plain(&glyphs);
        assert!(text.contains("Alpha beta gamma"), "{text:?}");
        assert!(text.contains("XX") && !text.contains('\n'), "{text:?}");
    }

    #[test]
    fn runs_differing_only_in_glyph_boundaries_are_not_redraws() {
        let mut glyphs = Vec::new();
        glyphs.push(em_box("ab", 10.0, 10.0, 16.0, 20.0));
        glyphs.push(em_box("c", 16.0, 10.0, 22.0, 20.0));
        glyphs.push(em_box("Z", 200.0, 10.0, 206.0, 20.0));
        glyphs.push(em_box("a", 10.0, 10.0, 16.0, 20.0));
        glyphs.push(em_box("bc", 16.0, 10.0, 22.0, 20.0));
        let lines = arrange(&glyphs);
        assert_eq!(lines.iter().map(|line| line.glyphs.len()).sum::<usize>(), 5);
    }

    fn from_upright(rect: [f32; 4], quarter: u8, width: f32, height: f32) -> [f32; 4] {
        let [u0, v0, u1, v1] = rect;
        match quarter {
            1 => [width - v1, u0, width - v0, u1],
            2 => [width - u1, height - v1, width - u0, height - v0],
            3 => [v0, height - u1, v1, height - u0],
            _ => rect,
        }
    }

    fn angled_word(
        glyphs: &mut Vec<FlowGlyph>,
        text: &str,
        x: f32,
        y: f32,
        advance: f32,
        u: [f32; 2],
    ) {
        let n = [-u[1], u[0]];
        for (index, ch) in text.chars().enumerate() {
            let along = index as f32 * advance;
            let corners = [(0.0, 0.0), (6.0, 0.0), (6.0, 10.0), (0.0, 10.0)].map(|(a, b)| {
                let a = along + a;
                [x + u[0] * a + n[0] * b, y + u[1] * a + n[1] * b]
            });
            glyphs.push(FlowGlyph {
                text: ch.to_string(),
                rect: [
                    corners.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min),
                    corners.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min),
                    corners
                        .iter()
                        .map(|p| p[0])
                        .fold(f32::NEG_INFINITY, f32::max),
                    corners
                        .iter()
                        .map(|p| p[1])
                        .fold(f32::NEG_INFINITY, f32::max),
                ],
                quad: corners,
                run: 0,
                quarter: 0,
                direction: u,
            });
        }
    }

    #[test]
    fn straight_angled_text_uses_its_own_baseline() {
        let (sin, cos) = 30.0f32.to_radians().sin_cos();
        let u = [cos, sin];
        let mut glyphs = Vec::new();
        angled_word(&mut glyphs, "Angled", 10.0, 10.0, 6.0, u);
        assert_eq!(plain_flows(&glyphs, 300.0, 300.0), "Angled");
    }

    #[test]
    fn curved_text_uses_the_unrolled_pen() {
        let radius = 90.0f32;
        let step = 6.0 / radius;
        let mut glyphs = Vec::new();
        for (index, ch) in "Curved".chars().enumerate() {
            let angle = -0.4 + step * index as f32;
            let (sin, cos) = angle.sin_cos();
            let center = [150.0 + radius * cos, 150.0 + radius * sin];
            let u = [-sin, cos];
            let n = [-u[1], u[0]];
            let corners = [(-3.0, -5.0), (3.0, -5.0), (3.0, 5.0), (-3.0, 5.0)].map(|(a, b)| {
                [
                    center[0] + u[0] * a + n[0] * b,
                    center[1] + u[1] * a + n[1] * b,
                ]
            });
            glyphs.push(FlowGlyph {
                text: ch.to_string(),
                rect: [
                    corners.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min),
                    corners.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min),
                    corners
                        .iter()
                        .map(|p| p[0])
                        .fold(f32::NEG_INFINITY, f32::max),
                    corners
                        .iter()
                        .map(|p| p[1])
                        .fold(f32::NEG_INFINITY, f32::max),
                ],
                quad: corners,
                run: 0,
                quarter: 0,
                direction: u,
            });
        }
        assert_eq!(plain_flows(&glyphs, 300.0, 300.0), "Curved");
    }

    #[test]
    fn quarter_turned_columns_use_their_own_frame() {
        for quarter in 1..=3u8 {
            let mut glyphs = Vec::new();
            word(&mut glyphs, "AAAA", 10.0, 10.0, 6.0);
            word(&mut glyphs, "BBBB", 200.0, 10.0, 6.0);
            word(&mut glyphs, "CCCC", 10.0, 24.0, 6.0);
            word(&mut glyphs, "DDDD", 200.0, 24.0, 6.0);
            for glyph in &mut glyphs {
                glyph.rect = from_upright(glyph.rect, quarter, 300.0, 200.0);
                glyph.quad = [
                    [glyph.rect[0], glyph.rect[1]],
                    [glyph.rect[2], glyph.rect[1]],
                    [glyph.rect[2], glyph.rect[3]],
                    [glyph.rect[0], glyph.rect[3]],
                ];
                glyph.quarter = quarter;
            }
            assert_eq!(
                plain_flows(&glyphs, 300.0, 200.0),
                "AAAA\nCCCC\nBBBB\nDDDD",
                "quarter {quarter}"
            );
        }
    }

    #[test]
    fn two_columns_read_left_then_right_when_interleaved() {
        let mut glyphs = Vec::new();
        word(&mut glyphs, "Left1", 10.0, 10.0, 6.0);
        word(&mut glyphs, "Right1", 200.0, 10.0, 6.0);
        word(&mut glyphs, "Left2", 10.0, 24.0, 6.0);
        word(&mut glyphs, "Right2", 200.0, 24.0, 6.0);
        assert_eq!(plain(&glyphs), "Left1\nLeft2\nRight1\nRight2");
    }

    #[test]
    fn a_column_reads_on_past_a_paragraph_gap() {
        let two = [
            ("Heading", 10.0, 10.0),
            ("A1", 10.0, 30.0),
            ("A2", 10.0, 44.0),
            ("A3", 10.0, 58.0),
            ("B1", 10.0, 82.0),
            ("B2", 10.0, 96.0),
            ("B3", 200.0, 30.0),
            ("B4", 200.0, 44.0),
            ("C1", 200.0, 68.0),
            ("C2", 200.0, 82.0),
        ];
        assert_eq!(lines(&two), "Heading\nA1\nA2\nA3\nB1\nB2\nB3\nB4\nC1\nC2");
        let three = [
            ("A1", 10.0, 10.0),
            ("A2", 10.0, 24.0),
            ("B1", 10.0, 48.0),
            ("C1", 150.0, 10.0),
            ("D1", 150.0, 38.0),
            ("D2", 150.0, 52.0),
            ("E1", 290.0, 10.0),
            ("E2", 290.0, 24.0),
            ("E3", 290.0, 38.0),
            ("F1", 290.0, 62.0),
        ];
        assert_eq!(lines(&three), "A1\nA2\nB1\nC1\nD1\nD2\nE1\nE2\nE3\nF1");
    }

    #[test]
    fn a_full_width_line_ends_the_columns_above_it() {
        let page = [
            ("L1", 10.0, 10.0),
            ("L2", 10.0, 24.0),
            ("L3", 10.0, 48.0),
            ("R1", 200.0, 10.0),
            ("R2", 200.0, 38.0),
            ("Fullwidthheading", 10.0, 80.0),
            ("L4", 10.0, 110.0),
            ("L5", 10.0, 124.0),
            ("L6", 10.0, 148.0),
            ("R3", 200.0, 110.0),
            ("R4", 200.0, 138.0),
            ("Fullwidthfootnote", 10.0, 200.0),
        ];
        let mut glyphs = Vec::new();
        for &(text, x, y) in &page {
            let advance = if text.len() > 2 { 18.0 } else { 6.0 };
            word(&mut glyphs, text, x, y, advance);
        }
        assert_eq!(
            plain(&glyphs),
            "L1\nL2\nL3\nR1\nR2\nFullwidthheading\nL4\nL5\nL6\nR3\nR4\nFullwidthfootnote"
        );
    }

    #[test]
    fn table_rows_apart_still_read_across() {
        let rows = [
            ("Name", 10.0, 10.0),
            ("Qty", 100.0, 10.0),
            ("Apple", 10.0, 34.0),
            ("12", 100.0, 34.0),
            ("Pear", 10.0, 58.0),
            ("7", 100.0, 58.0),
        ];
        assert_eq!(lines(&rows), "Name\nQty\nApple\n12\nPear\n7");
    }
}
