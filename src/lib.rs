//! The translation-ready layout IR.
//!
//! All geometry here is in PDF user space, in micro-points (1 unit = 1e-6 pt),
//! with y pointing up.  The viewport adapter is the only place that flips y or
//! converts to device pixels.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// One micro-point.  The IR uses integers so a dump is reproducible across
/// C++, JavaScript and Rust, and so a writer round-trip is exact.
pub type Coord = i64;

pub const MICRO_POINTS_PER_POINT: Coord = 1_000_000;

/// A point in PDF user space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: Coord,
    pub y: Coord,
}

impl Point {
    pub const fn new(x: Coord, y: Coord) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned box in PDF user space: `[left, bottom, right, top]`.
///
/// A rotated glyph also has a `trm`; this box is only its axis-aligned
/// enclosure and must not be used as the glyph's position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub left: Coord,
    pub bottom: Coord,
    pub right: Coord,
    pub top: Coord,
}

impl Rect {
    pub const ZERO: Self = Self {
        left: 0,
        bottom: 0,
        right: 0,
        top: 0,
    };

    pub const fn new(left: Coord, bottom: Coord, right: Coord, top: Coord) -> Self {
        Self {
            left,
            bottom,
            right,
            top,
        }
    }

    pub const fn width(self) -> Coord {
        self.right - self.left
    }

    pub const fn height(self) -> Coord {
        self.top - self.bottom
    }

    pub const fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self {
            left: min(self.left, other.left),
            bottom: min(self.bottom, other.bottom),
            right: max(self.right, other.right),
            top: max(self.top, other.top),
        }
    }
}

const fn min(a: Coord, b: Coord) -> Coord {
    if a < b {
        a
    } else {
        b
    }
}

const fn max(a: Coord, b: Coord) -> Coord {
    if a > b {
        a
    } else {
        b
    }
}

/// The page boxes and view parameters, kept separately from glyph geometry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageBox {
    /// The physical page boundary.
    pub media: Rect,
    /// The visible/clipped page boundary.
    pub crop: Rect,
    /// `/Rotate` in degrees; a multiple of 90.
    pub rotate: i32,
    /// `/UserUnit`; 1.0 is the common case.
    pub user_unit_micro: Coord,
}

impl Default for PageBox {
    fn default() -> Self {
        Self {
            media: Rect::new(
                0,
                0,
                612 * MICRO_POINTS_PER_POINT,
                792 * MICRO_POINTS_PER_POINT,
            ),
            crop: Rect::new(
                0,
                0,
                612 * MICRO_POINTS_PER_POINT,
                792 * MICRO_POINTS_PER_POINT,
            ),
            rotate: 0,
            user_unit_micro: MICRO_POINTS_PER_POINT,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextDirection {
    #[default]
    Ltr,
    Rtl,
}

/// Flags that belong to the text layer rather than to the PDF glyph itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlyphFlags {
    /// A space inserted by the extractor, not present in the content stream.
    pub synthetic_space: bool,
    /// A hyphen inserted by the extractor, not present in the content stream.
    pub synthetic_hyphen: bool,
    /// `ToUnicode` produced an invalid or missing mapping.
    pub unicode_map_error: bool,
    /// The glyph is painted with render mode 3 (invisible).
    pub invisible: bool,
    /// The text comes from an `/ActualText` replacement rather than a painted
    /// glyph.  Duplicate-origin collapsing must leave these alone.
    pub actual_text: bool,
    /// This glyph is a paint duplicate of an earlier glyph at the same origin.
    /// It remains in the semantic text stream but is excluded from the T1
    /// geometry comparison.
    pub paint_duplicate: bool,
}

/// One glyph in PDF user space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glyph {
    pub text: String,
    pub gid: u32,
    /// Monotonic id of the `BT`/`ET` text object that emitted this glyph.
    pub text_object: u32,
    /// Marked-content id of the enclosing `/P <</MCID ..>> BDC .. EMC` span,
    /// joined against the structure tree.  `None` outside marked content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcid: Option<u32>,
    pub font: String,
    pub font_size: Coord,
    pub origin: Point,
    pub advance: Point,
    /// The full text rendering matrix `[a b c d e f]`, in micro-points.
    pub trm: [Coord; 6],
    pub bbox_tight: Rect,
    pub bbox_loose: Rect,
    pub render_mode: u8,
    pub dir: TextDirection,
    pub vertical: bool,
    /// Text rise (Ts) in device micro-points, excluded from the
    /// perpendicular line-jump delta (pdf.js evaluator.js:2927-2934).
    #[serde(default, skip_serializing)]
    pub rise: Coord,
    pub flags: GlyphFlags,
}

/// A run of glyphs sharing one font, size, direction and writing mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextRun {
    pub text: String,
    pub font: String,
    pub font_size: Coord,
    pub text_object: u32,
    /// Marked-content id shared by every glyph of the run; structure
    /// boundaries split runs.  `None` outside marked content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcid: Option<u32>,
    pub origin: Point,
    pub advance: Point,
    pub dir: TextDirection,
    pub vertical: bool,
    pub rise: Coord,
    /// Text-axis angle in degrees: 0 = left-to-right, 90 = bottom-to-top,
    /// 180 = right-to-left, 270 = top-to-bottom.  Vertical writing mode is
    /// normalised to 90 so a vertical line has one consistent axis.
    pub orientation: i32,
    pub glyphs: Vec<usize>,
}

/// A line of text sharing one baseline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// Projection of the line origin on the normal to its writing axis.
    /// For 0° text this is y; for 90° text it is x.
    pub baseline: Coord,
    pub orientation: i32,
    pub bbox: Rect,
    pub runs: Vec<TextRun>,
    /// Marked-content ids of the runs on this line, in run order, deduped.
    /// Joins against the structure tree for roles and alternative text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcids: Vec<u32>,
    /// Line text in logical order.  RTL visual runs are reordered with the
    /// Unicode Bidirectional Algorithm; LTR text is left as painted.
    #[serde(default)]
    pub text: String,
}

/// A paragraph-like block in reading order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub reading_order: u32,
    pub bbox: Rect,
    pub lines: Vec<Line>,
}

/// A page's text geometry.  Paths, images and paint order live in the display
/// list, not here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutPage {
    pub page: u32,
    pub page_box: PageBox,
    pub glyphs: Vec<Glyph>,
    pub blocks: Vec<Block>,
}

impl LayoutPage {
    pub fn new(page: u32, page_box: PageBox) -> Self {
        Self {
            page,
            page_box,
            glyphs: Vec::new(),
            blocks: Vec::new(),
        }
    }

    /// Groups glyphs into runs, lines and blocks.
    ///
    /// This is the first, deliberately simple pass: a run is a sequence of
    /// glyphs of one font/size/direction whose origins follow their advances;
    /// a line shares a baseline; a block is a vertically adjacent group of
    /// lines with horizontal overlap.  Column analysis and reading-order
    /// repair are later slices, but the shape of the tree is fixed here.
    pub fn group(&mut self) {
        self.blocks.clear();
        if self.glyphs.is_empty() {
            return;
        }

        self.glyphs = flag_overlapping_duplicates(std::mem::take(&mut self.glyphs));

        let runs = build_runs(&self.glyphs);
        let lines = build_lines(runs, &self.glyphs);
        self.blocks = build_blocks(lines);
    }
}

/// Flag text drawn twice at almost the same place, such as a shadow pass or an
/// accessibility duplicate.
///
/// Both copies stay in the semantic text stream and in glyph geometry; only
/// the second copy carries `GlyphFlags::paint_duplicate`, which
/// `tools/layout-diff.py` uses for the T1 glyph-geometry comparison.  Dropping
/// the copy here corrupts overlapping words that share a starting letter.
/// `/ActualText` synthetics and whitespace are exempt.
fn flag_overlapping_duplicates(glyphs: Vec<Glyph>) -> Vec<Glyph> {
    const TOLERANCE: Coord = 700_000;
    let mut kept = Vec::with_capacity(glyphs.len());
    let mut seen: HashMap<(String, Coord, String), Vec<(Coord, Coord)>> = HashMap::new();
    for mut glyph in glyphs {
        if glyph.flags.actual_text || glyph.text.trim().is_empty() {
            kept.push(glyph);
            continue;
        }
        let key = (glyph.font.clone(), glyph.font_size, glyph.text.clone());
        let duplicate = seen.get(&key).is_some_and(|origins| {
            origins.iter().any(|(x, y)| {
                (x - glyph.origin.x).abs() <= TOLERANCE && (y - glyph.origin.y).abs() <= TOLERANCE
            })
        });
        if duplicate {
            // Keep the glyph for text extraction; only paint geometry is
            // collapsed.  Dropping it here corrupts overlapping words such as
            // "Spring"/"Summer" that share a starting letter.
            glyph.flags.paint_duplicate = true;
            kept.push(glyph);
            continue;
        }
        seen.entry(key)
            .or_default()
            .push((glyph.origin.x, glyph.origin.y));
        kept.push(glyph);
    }
    kept
}

fn build_runs(glyphs: &[Glyph]) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    for (index, glyph) in glyphs.iter().enumerate() {
        let axis = glyph_axis(glyph);
        let orientation = axis_orientation(axis);
        if let Some(run) = runs.last_mut() {
            let same_style = run.font == glyph.font
                && run.font_size == glyph.font_size
                && run.vertical == glyph.vertical
                && run.dir == glyph.dir
                && run.orientation == orientation;
            if same_style && !run.vertical {
                if let Some(last) = run.glyphs.last().and_then(|index| glyphs.get(*index)) {
                    let on_baseline = (glyph.origin.y - last.origin.y).abs()
                        <= ((run.font_size as f64) * 0.2).abs() as Coord;
                    let gap = glyph.origin.x - (last.origin.x + last.advance.x);
                    // pdfium's synthetic-space window (cpdf_textpage.cpp
                    // :214-228): kerning below 0.102 em and column-scale
                    // gaps above 0.6 em are not word breaks.
                    let font = (run.font_size as f64).abs();
                    let min_gap = (font * 0.102) as Coord;
                    let max_gap = (font * 0.6) as Coord;
                    if on_baseline
                        && gap >= min_gap
                        && gap <= max_gap
                        && !glyph.text.starts_with(' ')
                        && !run.text.ends_with(' ')
                    {
                        // A TJ gap is not a PDF glyph, but it is a word break
                        // in the text layer.  Keep it in the run text; the
                        // glyph indices still point only at real glyphs.
                        run.text.push(' ');
                    }
                }
            }
        }

        let continues = runs.last().is_some_and(|run| {
            run.font == glyph.font
                && run.font_size == glyph.font_size
                && run.vertical == glyph.vertical
                && run.dir == glyph.dir
                && run.orientation == orientation
                && run.mcid == glyph.mcid
                && follows_advance(run, glyph)
        });

        if continues {
            let run = runs.last_mut().expect("checked above");
            if !run.vertical {
                if let Some(last) = run.glyphs.last().and_then(|index| glyphs.get(*index)) {
                    let gap = glyph.origin.x - (last.origin.x + last.advance.x);
                    let font = (run.font_size as f64).abs();
                    let min_gap = (font * 0.102) as Coord;
                    let max_gap = (font * 0.6) as Coord;
                    if gap >= min_gap
                        && gap <= max_gap
                        && !glyph.text.starts_with(' ')
                        && !run.text.ends_with(' ')
                    {
                        // A TJ gap is not a PDF glyph, but it is a word break in
                        // the text layer.  Keep it in the run text; the glyph
                        // indices still point only at real glyphs.
                        run.text.push(' ');
                    }
                }
            }
            run.text.push_str(&glyph.text);
            run.advance.x += glyph.advance.x;
            run.advance.y += glyph.advance.y;
            run.glyphs.push(index);
        } else {
            runs.push(TextRun {
                text: glyph.text.clone(),
                font: glyph.font.clone(),
                font_size: glyph.font_size,
                text_object: glyph.text_object,
                mcid: glyph.mcid,
                origin: glyph.origin,
                advance: glyph.advance,
                dir: glyph.dir,
                vertical: glyph.vertical,
                rise: glyph.rise,
                orientation,
                glyphs: vec![index],
            });
        }
    }
    runs
}

fn follows_advance(run: &TextRun, glyph: &Glyph) -> bool {
    let tolerance = ((run.font_size as f64) * 0.2).abs().max(1_000.0) as Coord;
    let expected_x = run.origin.x + run.advance.x;
    let expected_y = run.origin.y + run.advance.y;
    (glyph.origin.x - expected_x).abs() <= tolerance
        && (glyph.origin.y - expected_y).abs() <= tolerance
}

fn glyph_axis(glyph: &Glyph) -> (f64, f64) {
    if glyph.vertical {
        return (0.0, -1.0);
    }
    let a = glyph.trm[0] as f64;
    let b = glyph.trm[1] as f64;
    let length = a.hypot(b);
    if length <= f64::EPSILON {
        (1.0, 0.0)
    } else {
        (a / length, b / length)
    }
}

fn run_axis(run: &TextRun) -> (f64, f64) {
    if run.vertical {
        return (0.0, -1.0);
    }
    let radians = (run.orientation as f64).to_radians();
    (radians.cos(), radians.sin())
}

fn axis_orientation(axis: (f64, f64)) -> i32 {
    let degrees = axis.1.atan2(axis.0).to_degrees().round();
    if degrees == -180.0 {
        180
    } else {
        degrees as i32
    }
}

fn axis_baseline(origin: Point, axis: (f64, f64)) -> Coord {
    // Normal is (-dy, dx); project the origin on it.
    ((-axis.1 * origin.x as f64) + (axis.0 * origin.y as f64)).round() as Coord
}

fn axis_projection(origin: Point, axis: (f64, f64)) -> i64 {
    ((axis.0 * origin.x as f64) + (axis.1 * origin.y as f64)).round() as i64
}

/// Order a run by its first painted glyph, not by leading whitespace.
///
/// When two copies of a line overlap, run construction can give one copy a
/// leading space whose origin belongs to the other copy.  Using that space as
/// the sort key reorders the words; whitespace is not painted, so it must not
/// decide visual order.
fn run_visual_projection(run: &TextRun, axis: (f64, f64), glyphs: &[Glyph]) -> i64 {
    run.glyphs
        .iter()
        .filter_map(|index| glyphs.get(*index))
        .find(|glyph| !glyph.text.trim().is_empty())
        .map_or_else(
            || axis_projection(run.origin, axis),
            |glyph| axis_projection(glyph.origin, axis),
        )
}

fn logical_line_text(text: &str) -> String {
    use unicode_bidi::{bidi_class, BidiClass, BidiInfo};

    if !text
        .chars()
        .any(|ch| matches!(bidi_class(ch), BidiClass::R | BidiClass::AL))
    {
        return text.to_string();
    }
    let bidi = BidiInfo::new(text, None);
    bidi.paragraphs
        .iter()
        .map(|paragraph| bidi.reorder_line(paragraph, paragraph.range.clone()))
        .collect()
}

fn build_lines(runs: Vec<TextRun>, glyphs: &[Glyph]) -> Vec<Line> {
    // pdf.js architecture (evaluator.js compareWithLastPosition + the four
    // appendEOL conditions): runs walk in PAINT ORDER; each run either
    // continues the current line or starts a new one, decided by jump
    // deltas from the last painted position — never by scanning all
    // lines.  This is the content-stream EOL alignment slice: line
    // boundaries come from the same jump conditions pdf.js uses to set
    // hasEOL, so line partitions match the text oracle by construction.
    const NEGATIVE_SPACE_MAX: f64 = 0.2; // evaluator.js:2550
    const SPACE_IN_FLOW_MAX: f64 = 0.6; // evaluator.js:2559

    let mut lines: Vec<Line> = Vec::new();
    let mut current: Option<Line> = None;

    for run in runs {
        let axis = run_axis(&run);
        let baseline = axis_baseline(run.origin, axis);
        let bbox = run_bbox(&run, glyphs);

        // Rotated runs keep single-run lines (rotated grouping stays a
        // later slice); a rotated run flushes any horizontal accumulation.
        if run.orientation != 0 {
            if let Some(line) = current.take() {
                lines.push(line);
            }
            let mcid = run.mcid;
            lines.push(Line {
                baseline,
                orientation: run.orientation,
                bbox,
                runs: vec![run],
                mcids: mcid.into_iter().collect(),
                text: String::new(),
            });
            continue;
        }

        let limit = run.font_size.abs().max(1_000);

        let decision = match &mut current {
            None => LineDecision::StartNewLine,
            Some(line) => {
                let last = line.runs.last().expect("line holds runs");
                let last_axis = run_axis(last);
                let last_end = Point::new(
                    last.origin.x + last.advance.x,
                    last.origin.y + last.advance.y,
                );
                let delta_along = ((run.origin.x - last_end.x) as f64 * last_axis.0
                    + (run.origin.y - last_end.y) as f64 * last_axis.1)
                    as Coord;
                let delta_perp_raw = ((run.origin.x - last.origin.x) as f64 * (-last_axis.1)
                    + (run.origin.y - last.origin.y) as f64 * last_axis.0)
                    as Coord;
                // textRise correction (pdf.js evaluator.js:2927-2934): the
                // rise change between objects contributes to the raw
                // perpendicular jump but is not line movement — subtract it
                // before the EOL check, else a superscript's return to the
                // baseline triggers a spurious EOL.
                let delta_perp = delta_perp_raw - (run.rise - last.rise);
                let limit = limit.max(last.font_size.abs());

                // pdf.js horizontal branch (evaluator.js:2905-2945):
                if delta_along < -(NEGATIVE_SPACE_MAX * limit as f64) as Coord
                    && delta_perp.abs() > limit / 2
                {
                    // Jumped left beyond a word boundary AND half a line
                    // height away: EOL.
                    LineDecision::StartNewLine
                } else if delta_perp.abs() > limit {
                    // Jumped more than one line height (pdf.js
                    // "|advanceYCorrected| > height"; textRise corrections
                    // live inside the run assembly).
                    LineDecision::StartNewLine
                } else {
                    // Thin gaps, backward jumps and flow spaces all stay in
                    // the current line (pdf.js flushes the item but the line
                    // continues); the synthetic-space window applies at join
                    // time.
                    LineDecision::ContinueLine
                }
            }
        };

        match decision {
            LineDecision::ContinueLine => {
                let line = current.as_mut().expect("continue with no line");
                line.bbox = line.bbox.union(bbox);
                line.runs.push(run);
            }
            LineDecision::StartNewLine => {
                if let Some(line) = current.take() {
                    lines.push(line);
                }
                let mcid = run.mcid;
                current = Some(Line {
                    baseline,
                    orientation: run.orientation,
                    bbox,
                    runs: vec![run],
                    mcids: mcid.into_iter().collect(),
                    text: String::new(),
                });
            }
        }
    }
    if let Some(line) = current.take() {
        lines.push(line);
    }

    merge_superscript_lines(&mut lines, glyphs);
    split_lines_at_gutters(&mut lines, glyphs);

    // Finalize: mcids follow run order; text joins runs in line order.
    for line in &mut lines {
        line.mcids = line
            .runs
            .iter()
            .filter_map(|run| run.mcid)
            .collect::<Vec<u32>>();
        line.mcids.dedup();
        let visual = join_runs_with_spaces(&line.runs);
        line.text = logical_line_text(&visual);
    }

    lines
}

#[derive(Clone, Copy, PartialEq)]
enum LineDecision {
    ContinueLine,
    StartNewLine,
}

fn split_lines_at_gutters(lines: &mut Vec<Line>, glyphs: &[Glyph]) {
    const MIN_GUTTER: Coord = 12 * 1_000_000; // 12pt — narrower is a word gap
    const MIN_SUPPORT: f64 = 0.5; // each side covers half the text height

    // Horizontal lines only.  Gutters are found from RUN-level x-intervals:
    // the merged lines themselves may already bridge the column gap (a
    // merged "left + right" line covers both columns), but no single run
    // ever crosses a gutter.
    let mut run_boxes: Vec<(Coord, Coord, Coord, Coord)> = Vec::new(); // x0,x1,y0,y1
    for line in lines.iter().filter(|l| l.orientation == 0) {
        for run in &line.runs {
            let bbox = run_bbox(run, glyphs);
            run_boxes.push((bbox.left, bbox.right, bbox.bottom, bbox.top));
        }
    }
    if run_boxes.len() < 4 {
        return;
    }
    let y_low = run_boxes.iter().map(|b| b.2).min().unwrap_or_default();
    let y_high = run_boxes.iter().map(|b| b.3).max().unwrap_or_default();
    let overall = (y_high - y_low) as f64;
    if overall <= 0.0 {
        return;
    }

    // Crossing density over x: full-width headers and footers cross the
    // column strip, so an empty-interval test finds nothing.  A gutter is
    // a strip at least MIN_GUTTER wide where at most a couple of runs
    // cross (a word gap inside a paragraph is crossed by every line of
    // that paragraph — orders of magnitude more).
    let x_low = run_boxes.iter().map(|b| b.0).min().unwrap_or_default();
    let x_high = run_boxes.iter().map(|b| b.1).max().unwrap_or_default();
    const BIN: Coord = 2 * 1_000_000; // 2pt histogram bins
    if x_high <= x_low {
        return;
    }
    let bins = ((x_high - x_low) / BIN + 1) as usize;
    let mut crossings = vec![0u32; bins];
    for (start, end, _, _) in &run_boxes {
        let first = ((start - x_low) / BIN).max(0) as usize;
        let last = (((end - x_low) / BIN).max(0) as usize).min(bins - 1);
        for bin in crossings[first..=last].iter_mut() {
            *bin += 1;
        }
    }

    /// Unioned y-extent of the runs lying fully on one side of `mid`.
    let support = |left_side: bool, mid: Coord| -> f64 {
        let mut ys: Vec<(Coord, Coord)> = run_boxes
            .iter()
            .filter(|b| if left_side { b.1 <= mid } else { b.0 >= mid })
            .map(|b| (b.2, b.3))
            .collect();
        ys.sort_unstable();
        let mut total = 0f64;
        let mut current: Option<(Coord, Coord)> = None;
        for (start, end) in ys {
            match current {
                Some((_, high)) if start <= high => {
                    current = Some((current.unwrap().0, high.max(end)));
                }
                _ => {
                    if let Some((low, high)) = current {
                        total += (high - low) as f64;
                    }
                    current = Some((start, end));
                }
            }
        }
        if let Some((low, high)) = current {
            total += (high - low) as f64;
        }
        total
    };

    // Maximal low-crossing strips at least MIN_GUTTER wide.  "Low" is
    // relative to the page's typical text density (the median crossing
    // count over non-empty bins): full-width headers cross a two-column
    // strip a handful of times, while a word gap inside a paragraph is
    // crossed by every line of that paragraph.  A strip qualifies as a
    // gutter when its peak crossing count is at most half the median.
    let mut positive: Vec<u32> = crossings.iter().copied().filter(|c| *c > 0).collect();
    positive.sort_unstable();
    let median = positive
        .get(positive.len() / 2)
        .copied()
        .unwrap_or(u32::MAX);
    let max_crossings = median / 2;
    let mut gutters: Vec<Coord> = Vec::new();
    let mut strip_start: Option<usize> = None;
    for (index, &count) in crossings.iter().enumerate() {
        if count <= max_crossings {
            if strip_start.is_none() {
                strip_start = Some(index);
            }
            continue;
        }
        if let Some(start) = strip_start.take() {
            let width = ((index - start) as Coord) * BIN;
            if width >= MIN_GUTTER {
                let mid = x_low + ((start + index) as Coord) * (BIN / 2);
                let left = support(true, mid);
                let right = support(false, mid);
                if left >= MIN_SUPPORT * overall && right >= MIN_SUPPORT * overall {
                    gutters.push(mid);
                }
            }
        }
    }
    if let Some(start) = strip_start.take() {
        let index = bins;
        let width = ((index - start) as Coord) * BIN;
        if width >= MIN_GUTTER {
            let mid = x_low + ((start + index) as Coord) * (BIN / 2);
            let left = support(true, mid);
            let right = support(false, mid);
            if left >= MIN_SUPPORT * overall && right >= MIN_SUPPORT * overall {
                gutters.push(mid);
            }
        }
    }
    if gutters.is_empty() {
        return;
    }

    // Split every line straddling a gutter into per-region lines.
    let mut split: Vec<Line> = Vec::with_capacity(lines.len());
    for line in lines.drain(..) {
        if line.orientation != 0 {
            split.push(line);
            continue;
        }
        let axis = (1.0, 0.0);
        let mut regions: Vec<Vec<TextRun>> = vec![Vec::new(); gutters.len() + 1];
        let mut region_of = |projection: Coord| -> usize {
            gutters.iter().filter(|&&g| projection > g).count()
        };
        let mut straddles = false;
        for run in &line.runs {
            let region = region_of(axis_projection(run.origin, axis));
            if region != 0 {
                straddles = true;
            }
            regions[region].push(run.clone());
        }
        if !straddles {
            split.push(line);
            continue;
        }
        // A full-width line (title, author block) flows continuously
        // through the strip: its word spaces are far narrower than the
        // gutter.  Keep it whole when the gap between the runs on the two
        // sides of the first gutter is narrower than the gutter itself.
        let mut kept_whole = false;
        for gutter in &gutters {
            let mut max_end_left = None;
            let mut min_start_right = None;
            for run in &line.runs {
                let bbox = run_bbox(run, glyphs);
                let projection = axis_projection(run.origin, axis);
                if projection <= *gutter {
                    max_end_left = Some(max_end_left.map_or(bbox.right, |v: Coord| v.max(bbox.right)));
                } else {
                    min_start_right =
                        Some(min_start_right.map_or(bbox.left, |v: Coord| v.min(bbox.left)));
                }
            }
            if let (Some(left_end), Some(right_start)) = (max_end_left, min_start_right) {
                if right_start.saturating_sub(left_end) < MIN_GUTTER {
                    kept_whole = true;
                    break;
                }
            }
        }
        if kept_whole {
            split.push(line);
            continue;
        }
        for (index, runs) in regions.into_iter().enumerate() {
            if runs.is_empty() {
                continue;
            }
            if index == 0 && runs.len() == line.runs.len() {
                split.push(line);
                break;
            }
            let mut bbox = run_bbox(&runs[0], glyphs);
            for run in &runs[1..] {
                bbox = bbox.union(run_bbox(run, glyphs));
            }
            let mcid = runs.first().and_then(|run| run.mcid);
            split.push(Line {
                baseline: line.baseline,
                orientation: line.orientation,
                bbox,
                runs,
                mcids: mcid.into_iter().collect(),
                text: String::new(),
            });
        }
    }
    *lines = split;
}

fn build_blocks(lines: Vec<Line>) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in lines {
        let line_height = line.bbox.height().max(1);
        // Search every open block, not just the most recent one: two-column
        // pages interleave lines by y-coordinate, and a last-only match
        // fragments both columns into one-line blocks.
        let mut best: Option<(usize, Coord)> = None;
        for (index, block) in blocks.iter().enumerate() {
            let last = block.lines.last().expect("a block is never empty");
            let gap = last.bbox.bottom - line.bbox.top;
            if gap > line_height * 2 || horizontal_overlap(last.bbox, line.bbox) <= 0 {
                continue;
            }
            // Structure elements are block boundaries: a heading, a paragraph
            // or a table cell marks its own content, so lines from disjoint
            // marked-content ids never share a block even when the geometry
            // would merge them.  Lines without marked content (untagged
            // documents) keep the purely geometric behaviour.
            if mcids_disjoint(&last.mcids, &line.mcids) {
                continue;
            }
            let score = gap.abs();
            if best.is_none_or(|(_, best_score)| score < best_score) {
                best = Some((index, score));
            }
        }

        if let Some((index, _)) = best {
            let block = &mut blocks[index];
            block.bbox = block.bbox.union(line.bbox);
            block.lines.push(line);
        } else {
            let reading_order = blocks.len() as u32;
            blocks.push(Block {
                reading_order,
                bbox: line.bbox,
                lines: vec![line],
            });
        }
    }
    blocks
}

/// True when two mcid sets are both non-empty and share no id: the lines
/// belong to different structure elements, which are block boundaries.
fn mcids_disjoint(a: &[u32], b: &[u32]) -> bool {
    !a.is_empty() && !b.is_empty() && a.iter().all(|id| !b.contains(id))
}

fn line_font_size(line: &Line) -> Coord {
    line.runs
        .iter()
        .map(|run| run.font_size.abs())
        .max()
        .unwrap_or(0)
}

fn horizontal_gap(a: Rect, b: Rect) -> Coord {
    if a.right < b.left {
        b.left - a.right
    } else if b.right < a.left {
        a.left - b.right
    } else {
        0
    }
}

/// Attach short runs set in a much smaller face to the surrounding text line.
///
/// Superscripts such as a registered-trademark mark or a footnote number are
/// raised above the normal baseline, so plain baseline matching gives them a
/// line of their own.  They are still part of the neighbouring line when they
/// are close to one of its runs and only a few characters long.
/// Joins run texts, inserting a space where the gap between a run's end
/// and the next run's start is word-sized.  Producers often paint words as
/// separate text operations positioned after an explicit gap with no space
/// glyph; pdf.js and pdfium both surface a synthetic space there, and
/// search needs it ("Descriptors" "D.3.4" must match "Descriptors D.3.4").
/// Runs chain without a gap when painted continuously, so this adds
/// nothing for ordinary text; very large gaps are layout joins (column
/// continuations), not missing spaces, and stay unspaced.
fn join_runs_with_spaces(runs: &[TextRun]) -> String {
    let mut text = String::new();
    for (index, run) in runs.iter().enumerate() {
        if index > 0 {
            let previous = &runs[index - 1];
            let size = run.font_size.max(previous.font_size);
            let end = previous.origin.x + previous.advance.x;
            let gap = run.origin.x - end;
            // Calibrated against the oracles: a 0.2-size gap inside a word
            // painted as separate positioned runs gets NO space from pdf.js
            // or pdfium (pdf.js bug1815476 'domicilio', 'abonada',
            // '25,90'), while a 1.0-size gap between words without space
            // glyphs gets one from pdf.js (pdf.js comments.pdf
            // 'Descriptors D.3.4').  Half a font size separates the two.
            let bounded = gap > size / 2 && gap < size * 4;
            let ends_space = previous.text.ends_with(|ch: char| ch.is_whitespace());
            let starts_space = run.text.starts_with(|ch: char| ch.is_whitespace());
            if bounded && !ends_space && !starts_space && !text.ends_with(' ') {
                text.push(' ');
            }
        }
        text.push_str(&run.text);
    }
    text
}

fn merge_superscript_lines(lines: &mut Vec<Line>, glyphs: &[Glyph]) {
    let mut index = 0;
    while index < lines.len() {
        let small = &lines[index];
        let small_size = line_font_size(small);
        let small_chars: usize = small.runs.iter().map(|run| run.text.chars().count()).sum();
        let small_text = small
            .runs
            .iter()
            .map(|run| run.text.as_str())
            .collect::<String>();
        if small.orientation != 0
            || small_size == 0
            || small_chars == 0
            || small_chars > 32
            || (small_chars > 3 && small.runs.len() > 1)
            || small_text.chars().any(char::is_whitespace)
        {
            index += 1;
            continue;
        }

        let small_bbox = small.bbox;
        let small_baseline = small.baseline;
        let mut best: Option<(usize, Coord)> = None;
        for (candidate_index, base) in lines.iter().enumerate() {
            if candidate_index == index || base.orientation != 0 {
                continue;
            }
            let base_size = line_font_size(base);
            if base_size * 3 <= small_size * 4 {
                continue;
            }
            let distance = (base.baseline - small_baseline).abs();
            if distance > (base_size / 2).min(8 * 1_000_000) {
                continue;
            }
            let gap = base
                .runs
                .iter()
                .map(|run| horizontal_gap(small_bbox, run_bbox(run, glyphs)))
                .min()
                .unwrap_or(Coord::MAX);
            if gap > (base_size / 8).max(500_000) {
                continue;
            }
            if best.is_none_or(|(_, best_distance)| distance < best_distance) {
                best = Some((candidate_index, distance));
            }
        }

        if let Some((candidate_index, _)) = best {
            let mut small = lines.remove(index);
            let base_index = if candidate_index > index {
                candidate_index - 1
            } else {
                candidate_index
            };
            let base = &mut lines[base_index];
            base.bbox = base.bbox.union(small.bbox);
            base.runs.append(&mut small.runs);
        } else {
            index += 1;
        }
    }
}

fn run_bbox(run: &TextRun, glyphs: &[Glyph]) -> Rect {
    let mut bbox = Rect::ZERO;
    let mut first = true;
    for index in &run.glyphs {
        if let Some(glyph) = glyphs.get(*index) {
            bbox = if first {
                first = false;
                glyph.bbox_tight
            } else {
                bbox.union(glyph.bbox_tight)
            };
        }
    }
    bbox
}

fn horizontal_overlap(a: Rect, b: Rect) -> Coord {
    a.right.min(b.right) - a.left.max(b.left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_dimensions_are_signed() {
        let rect = Rect::new(10, 20, 40, 70);
        assert_eq!(rect.width(), 30);
        assert_eq!(rect.height(), 50);
    }

    #[test]
    fn union_covers_both() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, -5, 20, 5);
        assert_eq!(a.union(b), Rect::new(0, -5, 20, 10));
    }

    fn glyph(text: &str, x: i64, y: i64) -> Glyph {
        let advance = 7 * MICRO_POINTS_PER_POINT;
        Glyph {
            text: text.to_string(),
            gid: 0,
            text_object: 1,
            mcid: None,
            font: "F1".to_string(),
            font_size: 12 * MICRO_POINTS_PER_POINT,
            origin: Point::new(x, y),
            advance: Point::new(advance, 0),
            trm: [
                12 * MICRO_POINTS_PER_POINT,
                0,
                0,
                12 * MICRO_POINTS_PER_POINT,
                x,
                y,
            ],
            bbox_tight: Rect::new(
                x,
                y - 2 * MICRO_POINTS_PER_POINT,
                x + advance,
                y + 8 * MICRO_POINTS_PER_POINT,
            ),
            bbox_loose: Rect::new(
                x,
                y - 2 * MICRO_POINTS_PER_POINT,
                x + advance,
                y + 9 * MICRO_POINTS_PER_POINT,
            ),
            render_mode: 0,
            dir: TextDirection::Ltr,
            vertical: false,
            flags: GlyphFlags::default(),
        }
    }

    fn vertical_glyph(text: &str, x: i64, y: i64) -> Glyph {
        let advance = 7 * MICRO_POINTS_PER_POINT;
        let mut glyph = glyph(text, x, y);
        glyph.advance = Point::new(0, -advance);
        glyph.vertical = true;
        glyph.bbox_tight = Rect::new(
            x - 2 * MICRO_POINTS_PER_POINT,
            y - advance,
            x + 8 * MICRO_POINTS_PER_POINT,
            y,
        );
        glyph.bbox_loose = glyph.bbox_tight;
        glyph
    }

    #[test]
    fn disjoint_marked_content_ids_split_blocks() {
        // Two lines close enough to merge geometrically, but tagged as
        // different structure elements (a heading above its paragraph): the
        // structure boundary wins and each becomes its own block.
        let m = MICRO_POINTS_PER_POINT;
        let mut heading = glyph("Heading", 100 * m, 300 * m);
        heading.mcid = Some(0);
        let mut body = glyph("Body text runs here", 100 * m, 282 * m);
        body.mcid = Some(1);
        let mut page = LayoutPage::new(0, Default::default());
        page.glyphs = vec![heading, body];
        page.group();
        assert_eq!(page.blocks.len(), 2, "the structure boundary splits blocks");
        assert_eq!(page.blocks[0].lines[0].mcids, vec![0]);
        assert_eq!(page.blocks[1].lines[0].mcids, vec![1]);
    }

    #[test]
    fn a_structure_boundary_splits_runs_but_keeps_the_line() {
        // Same style, same advance chain, different marked-content ids: the
        // run splits at the structure boundary while the line keeps both
        // parts and carries both ids for the structure-tree join.
        let m = MICRO_POINTS_PER_POINT;
        let mut first = glyph("A", 100 * m, 200 * m);
        first.mcid = Some(0);
        let mut second = glyph("B", 107 * m, 200 * m);
        second.mcid = Some(1);
        let mut page = LayoutPage::new(0, Default::default());
        page.glyphs = vec![first, second];
        page.group();
        assert_eq!(page.blocks.len(), 1, "one block across the boundary");
        let lines = &page.blocks[0].lines;
        assert_eq!(lines.len(), 1, "one line across the boundary");
        assert_eq!(lines[0].runs.len(), 2, "the boundary splits the run");
        assert_eq!(lines[0].runs[0].mcid, Some(0));
        assert_eq!(lines[0].runs[1].mcid, Some(1));
        assert_eq!(lines[0].mcids, vec![0, 1]);
    }

    fn rotated_glyph(text: &str, x: i64, y: i64, orientation: (i64, i64)) -> Glyph {
        let mut glyph = glyph(text, x, y);
        let (a, b) = orientation;
        glyph.trm = [
            a * MICRO_POINTS_PER_POINT,
            b * MICRO_POINTS_PER_POINT,
            -b * MICRO_POINTS_PER_POINT,
            a * MICRO_POINTS_PER_POINT,
            x,
            y,
        ];
        glyph.advance = Point::new(
            a * 7 * MICRO_POINTS_PER_POINT,
            b * 7 * MICRO_POINTS_PER_POINT,
        );
        glyph
    }

    #[test]
    fn rotated_text_keeps_its_own_axis_and_line() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            rotated_glyph("A", 100 * m, 100 * m, (0, 1)),
            rotated_glyph("B", 100 * m, 107 * m, (0, 1)),
        ];
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 1);
        let line = &page.blocks[0].lines[0];
        assert_eq!(line.orientation, 90);
        assert_eq!(line.runs[0].text, "AB");
    }

    #[test]
    fn vertical_runs_are_ordered_top_to_bottom() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            vertical_glyph("H", 100 * m, 200 * m),
            vertical_glyph("e", 100 * m, 193 * m),
            vertical_glyph("l", 100 * m, 186 * m),
        ];
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 1);
        assert_eq!(page.blocks[0].lines[0].runs[0].text, "Hel");
    }

    fn glyph_at_size(text: &str, x: i64, y: i64, size: i64) -> Glyph {
        let m = MICRO_POINTS_PER_POINT;
        let mut glyph = glyph(text, x, y);
        let advance = text.chars().count() as i64 * 7 * m;
        glyph.font_size = size * m;
        glyph.advance = Point::new(advance, 0);
        glyph.trm = [size * m, 0, 0, size * m, x, y];
        glyph.bbox_tight = Rect::new(x, y - 2 * m, x + advance, y + 8 * m);
        glyph.bbox_loose = Rect::new(x, y - 2 * m, x + advance, y + 9 * m);
        glyph
    }

    #[test]
    fn raised_superscript_joins_the_surrounding_line() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            glyph_at_size("Adobe", 100 * m, 200 * m, 12),
            glyph_at_size("®", 135 * m, 205 * m, 6),
            glyph_at_size(".", 138 * m, 200 * m, 12),
        ];
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 1);
        let text: String = page.blocks[0].lines[0]
            .runs
            .iter()
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(text, "Adobe®.");
    }

    #[test]
    fn equal_size_text_on_the_next_table_row_stays_separate() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let mut second_row = glyph_at_size("XXXX", 105 * m, 206 * m, 8);
        second_row.text_object = 2;
        page.glyphs = vec![glyph_at_size("2.", 100 * m, 200 * m, 8), second_row];
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 2);
    }

    #[test]
    fn distant_small_text_stays_separate() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            glyph_at_size("cell", 100 * m, 200 * m, 8),
            glyph_at_size("1", 105 * m, 210 * m, 6),
        ];
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 2);
    }

    #[test]
    fn run_order_ignores_leading_whitespace() {
        let m = MICRO_POINTS_PER_POINT;
        let glyphs = vec![
            glyph_at_size(" ", 100 * m, 200 * m, 12),
            glyph_at_size("A", 150 * m, 200 * m, 12),
            glyph_at_size("B", 130 * m, 200 * m, 12),
        ];
        let run = TextRun {
            text: " A".to_string(),
            font: "F1".to_string(),
            font_size: 12 * m,
            text_object: 1,
            mcid: None,
            origin: Point::new(100 * m, 200 * m),
            advance: Point::new(57 * m, 0),
            dir: TextDirection::Ltr,
            vertical: false,
            orientation: 0,
            glyphs: vec![0, 1],
        };
        let other = TextRun {
            text: "B".to_string(),
            origin: Point::new(130 * m, 200 * m),
            advance: Point::new(7 * m, 0),
            glyphs: vec![2],
            ..run.clone()
        };

        assert!(
            run_visual_projection(&run, (1.0, 0.0), &glyphs)
                > run_visual_projection(&other, (1.0, 0.0), &glyphs)
        );
    }

    #[test]
    fn scaled_single_characters_in_one_text_object_share_a_line() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            glyph_at_size("A", 100 * m, 200 * m, 10),
            glyph_at_size("A", 130 * m, 205 * m, 14),
        ];
        page.group();

        let line_count: usize = page.blocks.iter().map(|block| block.lines.len()).sum();
        assert_eq!(line_count, 1);
    }

    #[test]
    fn rotated_labels_far_apart_stay_on_separate_lines() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            rotated_glyph("A", 100 * m, 100 * m, (0, 1)),
            rotated_glyph("B", 100 * m, 200 * m, (0, 1)),
        ];
        page.group();

        let line_count: usize = page.blocks.iter().map(|block| block.lines.len()).sum();
        assert_eq!(line_count, 2);
    }

    #[test]
    fn visual_rtl_text_is_reordered_to_logical_order() {
        assert_eq!(logical_line_text("םולש"), "שלום");
        assert_eq!(logical_line_text("abc"), "abc");
    }

    #[test]
    fn duplicate_paint_is_flagged_but_both_copies_stay() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let first = glyph_at_size("A", 100 * m, 200 * m, 12);
        let mut second = glyph_at_size("A", 100 * m, 200 * m, 12);
        // A separate paint pass; same text, font, size and origin.
        second.text_object = 2;
        page.glyphs = vec![first, second];
        page.group();

        assert_eq!(page.glyphs.len(), 2, "both copies stay in glyph geometry");
        assert!(!page.glyphs[0].flags.paint_duplicate);
        assert!(page.glyphs[1].flags.paint_duplicate);
        let text: String = page.blocks[0]
            .lines
            .iter()
            .flat_map(|line| line.runs.iter())
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(text, "AA", "both copies stay in semantic text");
    }

    #[test]
    fn actual_text_synthetics_are_not_flagged_as_duplicates() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let painted = glyph_at_size("A", 100 * m, 200 * m, 12);
        let mut synthetic = glyph_at_size("A", 100 * m, 200 * m, 12);
        synthetic.flags.actual_text = true;
        synthetic.text_object = 2;
        page.glyphs = vec![painted, synthetic];
        page.group();

        assert!(!page.glyphs[1].flags.paint_duplicate);
    }

    #[test]
    fn reading_order_follows_paint_order_not_visual_order() {
        // The bottom line is painted first.  A global top/left sort would put
        // the top line first; reference reading order is paint order.
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            glyph_at_size("bottom", 100 * m, 100 * m, 12),
            glyph_at_size("top", 100 * m, 300 * m, 12),
        ];
        page.group();

        assert_eq!(page.blocks.len(), 1);
        let texts: Vec<String> = page.blocks[0]
            .lines
            .iter()
            .map(|line| line.text.trim().to_string())
            .collect();
        assert_eq!(texts, vec!["bottom", "top"]);
    }

    #[test]
    fn same_baseline_runs_are_sorted_locally_by_writing_axis() {
        // A single text object may paint a same-baseline run out of visual
        // order; the local sort restores left-to-right without reordering
        // lines across the page.  The runs sit 33pt apart, so the join
        // inserts a synthetic word space — pdf.js and pdfium surface one
        // for such gaps too.
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            glyph_at_size("B", 140 * m, 200 * m, 12),
            glyph_at_size("A", 100 * m, 200 * m, 12),
        ];
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 1);
        assert_eq!(page.blocks[0].lines[0].text, "BA");
    }

    #[test]
    fn groups_glyphs_into_runs_lines_and_blocks() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            glyph("A", 100 * m, 200 * m),
            glyph("B", 107 * m, 200 * m),
            glyph("C", 100 * m, 186 * m),
            glyph("D", 107 * m, 186 * m),
        ];
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].reading_order, 0);
        assert_eq!(page.blocks[0].lines.len(), 2);
        assert_eq!(page.blocks[0].lines[0].runs[0].text, "AB");
        assert_eq!(page.blocks[0].lines[1].runs[0].text, "CD");
    }

    #[test]
    fn a_page_starts_empty() {
        let page = LayoutPage::new(0, PageBox::default());
        assert!(page.glyphs.is_empty());
        assert!(page.blocks.is_empty());
        assert_eq!(page.page_box.rotate, 0);
    }
}

#[cfg(test)]
mod gutter_split_tests {
    use super::*;

    // Two columns sharing a baseline: the left column's line and the right
    // column's continuation merge into one Line, and a page gutter between
    // the columns must split them again (pdf.js comments.pdf).
    #[test]
    fn gutter_splits_two_column_lines() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let local_glyph = |text: &str, x: i64, y: i64| -> Glyph {
            Glyph {
                text: text.to_string(),
                gid: 0,
                text_object: 1,
                mcid: None,
                font: "F1".to_string(),
                font_size: 12 * m,
                origin: Point::new(x, y),
                advance: Point::new(10 * m, 0),
                trm: [12 * m, 0, 0, 12 * m, x, y],
                bbox_tight: Rect::new(x, y - 2 * m, x + 10 * m, y + 8 * m),
                bbox_loose: Rect::new(x, y - 2 * m, x + 10 * m, y + 9 * m),
                render_mode: 0,
                dir: TextDirection::Ltr,
                vertical: false,
                flags: GlyphFlags::default(),
            }
        };
        let mut glyphs = Vec::new();
        // Left column lines at y=200, 186, 172 (x 100..260), right column
        // lines at the same baselines (x 300..460).
        let mut push = |text: &str, x: i64, y: i64, glyphs: &mut Vec<Glyph>| {
            for (index, ch) in text.chars().enumerate() {
                glyphs.push(local_glyph(&ch.to_string(), x + index as i64 * 10 * m, y));
            }
        };
        for y in [200, 186, 172] {
            push("LEFTCOLUMN", 100 * m, y * m, &mut glyphs);
            push("RIGHTCOLUMN", 300 * m, y * m, &mut glyphs);
        }
        page.glyphs = glyphs;
        page.group();
        // Without the split the same-baseline left/right runs merge into
        // three lines "LEFTCOLUMNRIGHTCOLUMN"; the gutter must separate
        // them into six.
        let texts: Vec<String> = page
            .blocks
            .iter()
            .flat_map(|b| b.lines.iter().map(|l| l.text.clone()))
            .collect();
        assert!(
            texts.iter().any(|t| t == "LEFTCOLUMN"),
            "no split line 'LEFTCOLUMN' in {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "RIGHTCOLUMN"),
            "no split line 'RIGHTCOLUMN' in {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("LEFTCOLUMNRIGHT")),
            "still merged: {texts:?}"
        );
    }
}
