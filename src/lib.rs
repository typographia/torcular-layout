//! The translation-ready layout IR.
//!
//! All geometry here is in PDF user space, in micro-points (1 unit = 1e-6 pt),
//! with y pointing up.  The viewport adapter is the only place that flips y or
//! converts to device pixels.

use std::collections::hash_map::Entry;

use rustc_hash::FxHashMap;

use serde::{Deserialize, Serialize};

/// One micro-point.  The IR uses integers so a dump is reproducible across
/// C++, JavaScript and Rust, and so a writer round-trip is exact.
pub type Coord = i64;
/// Index into `LayoutPage::texts`.
pub type TextId = u32;
/// Index into `LayoutPage::fonts`.
pub type FontId = u32;

/// Glyph text: one Unicode scalar inline, or an index into the page table
/// for the rare multi-character entry.  The scalar range and the id range are
/// disjoint, so one `u32` fits both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphText(u32);

/// The first code above the Unicode scalar range used for text-table ids.
const TEXT_ID_OFFSET: u32 = 0x11_0000;

impl GlyphText {
    /// The text is one Unicode scalar.
    pub fn char(ch: char) -> Self {
        Self(ch as u32)
    }

    /// The text is an entry in `LayoutPage::texts`.
    pub fn id(id: TextId) -> Self {
        Self(TEXT_ID_OFFSET.saturating_add(id))
    }

    /// The inline scalar, when this glyph is one code point.
    pub fn as_char(self) -> Option<char> {
        if self.0 < TEXT_ID_OFFSET {
            char::from_u32(self.0)
        } else {
            None
        }
    }

    /// The page text-table id, when this glyph needs a string.
    pub fn as_id(self) -> Option<TextId> {
        (self.0 >= TEXT_ID_OFFSET).then_some(self.0 - TEXT_ID_OFFSET)
    }
}

pub const MICRO_POINTS_PER_POINT: Coord = 1_000_000;

/// A point in PDF user space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: Coord,
    pub y: Coord,
}

impl Point {
    pub const ZERO: Self = Self { x: 0, y: 0 };

    pub const fn new(x: Coord, y: Coord) -> Self {
        Self { x, y }
    }
}

/// A rectangle in PDF user space, in micro-points.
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

/// Axis-aligned rules (table borders/gridlines) on a page, in page
/// micro-points.  Horizontal entries are `(x0, x1, y)`, vertical entries
/// `(y0, y1, x)`; a born-digital PDF draws its table grid as vector paths,
/// so the cell structure is recoverable without a structure model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageRules {
    pub horizontal: Vec<(Coord, Coord, Coord)>,
    pub vertical: Vec<(Coord, Coord, Coord)>,
}

impl PageRules {
    pub fn is_empty(&self) -> bool {
        self.horizontal.is_empty() && self.vertical.is_empty()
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

#[cfg(feature = "translation-doc-ir")]
pub mod doc_ir;
pub mod xy_cut;

pub use xy_cut::xy_cut_order;

#[cfg(feature = "translation-doc-ir")]
pub use doc_ir::{
    apply_cell_grids, build_paragraphs, build_paragraphs_full, build_paragraphs_full_with_grids,
    grid_from_rules, grid_from_rules_and_text, protected_spans, Association, CellBox, DocIr,
    FitResult, MockZhProvider, PairImportReport, Paragraph, ParagraphPair, ParagraphStatus,
    PerturbationProvider, Placeholder, Seg, SegText, SemClass, SemPage, ShiftMockProvider,
    SourceGlyph, SourceLine, SourceRun, SourceStyleSpan, TableGrid, TranslationProvider,
};

mod bidi_mirror;
pub mod pdfjs_bidi;
mod pdfjs_bidi_tables;

mod flow;
pub mod search;
mod textpage;
pub use search::{search_page, search_text_page, SearchHit, SearchLine, SearchPage, SearchPolicy};
pub use textpage::{TextChunk, TextLine, TextPage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextDirection {
    #[default]
    Ltr,
    Rtl,
}

/// Flags that belong to the text layer rather than to the PDF glyph itself.
/// Packed into one byte so a glyph carries them without growing its stride.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphFlags(u8);

const FLAG_SYNTHETIC_SPACE: u8 = 1 << 0;
const FLAG_SYNTHETIC_HYPHEN: u8 = 1 << 1;
const FLAG_UNICODE_MAP_ERROR: u8 = 1 << 2;
const FLAG_INVISIBLE: u8 = 1 << 3;
const FLAG_ACTUAL_TEXT: u8 = 1 << 4;
const FLAG_PAINT_DUPLICATE: u8 = 1 << 5;
const FLAG_SYNTHETIC_SPACE_BEFORE: u8 = 1 << 6;
/// The glyph is the last of a line: the next text-positioning operator
/// advanced the line (T*, Td/TD with a vertical component, or a Tm that
/// changes the baseline).  This is the rule-based EOL signal for the text
/// layer; it does not depend on a font-size gap heuristic.
const FLAG_EOL: u8 = 1 << 7;

macro_rules! glyph_flag {
    ($get:ident, $set:ident, $bit:ident) => {
        pub fn $get(self) -> bool {
            self.0 & $bit != 0
        }
        pub fn $set(&mut self, value: bool) {
            if value {
                self.0 |= $bit;
            } else {
                self.0 &= !$bit;
            }
        }
    };
}

impl GlyphFlags {
    glyph_flag!(synthetic_space, set_synthetic_space, FLAG_SYNTHETIC_SPACE);
    glyph_flag!(
        synthetic_hyphen,
        set_synthetic_hyphen,
        FLAG_SYNTHETIC_HYPHEN
    );
    glyph_flag!(
        unicode_map_error,
        set_unicode_map_error,
        FLAG_UNICODE_MAP_ERROR
    );
    glyph_flag!(invisible, set_invisible, FLAG_INVISIBLE);
    glyph_flag!(actual_text, set_actual_text, FLAG_ACTUAL_TEXT);
    glyph_flag!(paint_duplicate, set_paint_duplicate, FLAG_PAINT_DUPLICATE);
    glyph_flag!(
        synthetic_space_before,
        set_synthetic_space_before,
        FLAG_SYNTHETIC_SPACE_BEFORE
    );
    glyph_flag!(eol, set_eol, FLAG_EOL);
}

#[derive(Serialize)]
struct GlyphFlagsSer {
    synthetic_space: bool,
    synthetic_hyphen: bool,
    unicode_map_error: bool,
    invisible: bool,
    actual_text: bool,
    paint_duplicate: bool,
    eol: bool,
}

impl Serialize for GlyphFlags {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        GlyphFlagsSer {
            synthetic_space: self.synthetic_space(),
            synthetic_hyphen: self.synthetic_hyphen(),
            unicode_map_error: self.unicode_map_error(),
            invisible: self.invisible(),
            actual_text: self.actual_text(),
            paint_duplicate: self.paint_duplicate(),
            eol: self.eol(),
        }
        .serialize(serializer)
    }
}

/// Side-table fields that text extraction, search and rendering never read:
/// the loose paint box, render mode, glyph id and the rendering-matrix
/// translation.  A layout dump keeps the parallel vector; the hot paths leave
/// it empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphPaint {
    pub bbox_loose: Rect,
    pub render_mode: u8,
    pub gid: u32,
    pub trm_e: Coord,
    pub trm_f: Coord,
}

/// Constant values shared by glyphs of one show operation.  A page interns
/// these so each glyph stores one style id instead of the whole tensor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphStyle {
    /// Linear part `[a b c d]` of the text rendering matrix.
    pub trm: [Coord; 4],
    pub font_size: Coord,
    pub font: FontId,
    pub text_object: u32,
    /// Show operator identity (`Tj`, `TJ`, `'` or `"`).  pdfium's text page
    /// groups characters by `CPDF_TextObject`, which is one show operation.
    pub show_object: u32,
    pub mcid: u32,
    /// Marked-content boundary epoch; see [`Glyph::marked`].
    pub marked: u32,
    pub tfs: i32,
    pub rise: i32,
    /// The face's /FontDescriptor /ItalicAngle in millidegrees (0 =
    /// upright or unknown).  The writer's synthetic italic shear is
    /// tan(angle) with a 12° typographic fallback.
    pub italic_angle_mdeg: i32,
    pub vertical: bool,
    /// The fill colour at the show operation as sRGB bytes — captured for
    /// the translation write path (style continuation).
    pub fill_rgb: [u8; 3],
    /// Font-metric band around the baseline, in user-space micro-points.
    pub band_top: Coord,
    pub band_bottom: Coord,
    /// Glyph ink box offsets from the glyph origin, in user-space
    /// micro-points as `[left, bottom, right, top]`.  Zero when the font has
    /// no program metric.
    pub ink: [Coord; 4],
    /// `[size_h, size_v, axis_x, axis_y]` as f64 bit patterns.  Computed once
    /// per style so grouping does not repeat hypot/normalization per glyph.
    pub metric_bits: [u64; 4],
}

impl GlyphStyle {
    pub fn compute_metrics(trm: [Coord; 4], vertical: bool) -> [u64; 4] {
        let a = trm[0] as f64;
        let b = trm[1] as f64;
        let size_h = column_length(a, b);
        let size_v = column_length(trm[2] as f64, trm[3] as f64);
        let axis = if vertical {
            (0.0, -1.0)
        } else if size_h <= f64::EPSILON {
            (1.0, 0.0)
        } else {
            (a / size_h, b / size_h)
        };
        [
            size_h.to_bits(),
            size_v.to_bits(),
            axis.0.to_bits(),
            axis.1.to_bits(),
        ]
    }

    #[inline]
    pub fn size_h(&self) -> f64 {
        f64::from_bits(self.metric_bits[0])
    }

    #[inline]
    pub fn size_v(&self) -> f64 {
        f64::from_bits(self.metric_bits[1])
    }

    #[inline]
    pub fn axis(&self) -> (f64, f64) {
        (
            f64::from_bits(self.metric_bits[2]),
            f64::from_bits(self.metric_bits[3]),
        )
    }

    /// The text-space y axis in page space: the direction pdfium's
    /// horizontal line test measures the next object's baseline jump on.
    #[inline]
    pub fn text_normal(&self) -> (f64, f64) {
        let c = self.trm[2] as f64;
        let d = self.trm[3] as f64;
        let length = c.hypot(d);
        if length > f64::EPSILON && length.is_finite() {
            (c / length, d / length)
        } else {
            (0.0, 1.0)
        }
    }

    /// The text-space x axis in page space: the direction pdfium's
    /// `GenerateSpace` projects a text object's position on.  Unlike
    /// [`Self::axis`], this always follows the text matrix, so a vertical
    /// font set with a horizontal matrix still advances along page x.
    #[inline]
    pub fn text_axis(&self) -> (f64, f64) {
        let a = self.trm[0] as f64;
        let b = self.trm[1] as f64;
        let length = a.hypot(b);
        if length > f64::EPSILON && length.is_finite() {
            (a / length, b / length)
        } else {
            (1.0, 0.0)
        }
    }

    pub fn mcid(&self) -> Option<u32> {
        (self.mcid != NO_MCID).then(|| self.mcid - 1)
    }

    pub fn set_mcid(&mut self, mcid: Option<u32>) {
        self.mcid = mcid.map_or(NO_MCID, |id| id.saturating_add(1));
    }
}

/// The hot per-glyph record.  Constant fields live in `GlyphStyle`, advances
/// in a page dictionary, and rare out-of-range geometry in exception vectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphCompact {
    pub text: GlyphText,
    /// Source character code before ToUnicode, the identity pdfium's text
    /// page compares for duplicate glyphs.  Zero when the glyph did not come
    /// from the content interpreter (tests, synthetic pages).
    pub char_code: u32,
    /// Origin relative to `LayoutPage::origin_base`.
    pub origin: [Coord; 2],
    /// Absolute advance vector.
    pub advance: [Coord; 2],
    /// Pen minus advance.
    pub pen_delta: [Coord; 2],
    /// Glyph-origin shift applied by vertical metrics (pdfium's
    /// `Item::origin_` offset), in micro-points.  Zero for horizontal text.
    pub shift: [Coord; 2],
    /// Index into `LayoutPage::styles`.
    pub style: u32,
    pub dir: TextDirection,
    pub flags: GlyphFlags,
    /// Precomputed text predicates used by run/line grouping.
    pub text_flags: u8,
}

const TEXT_BLANK: u8 = 1 << 0;
const TEXT_INVISIBLE: u8 = 1 << 1;
const TEXT_ENDS_SPACE: u8 = 1 << 2;
const TEXT_STARTS_SPACE: u8 = 1 << 3;

impl GlyphCompact {
    #[inline]
    pub fn is_blank(&self) -> bool {
        self.text_flags & TEXT_BLANK != 0
    }

    #[inline]
    pub fn is_invisible(&self) -> bool {
        self.text_flags & TEXT_INVISIBLE != 0
    }

    #[inline]
    pub fn ends_with_space(&self) -> bool {
        self.text_flags & TEXT_ENDS_SPACE != 0
    }

    #[inline]
    pub fn starts_with_space(&self) -> bool {
        self.text_flags & TEXT_STARTS_SPACE != 0
    }
}

/// A decoded glyph for consumers that need the full record (web highlights,
/// layout dumps, tests).  Grouping uses [`GlyphTable`] instead to avoid
/// materializing one of these per glyph.
#[derive(Clone, Copy, Debug)]
pub struct GlyphView<'a> {
    pub glyph: &'a GlyphCompact,
    pub style: &'a GlyphStyle,
    pub origin: Point,
    pub advance: Point,
    pub pen: Point,
    pub bbox_tight: Rect,
}

/// Borrowed page glyph storage with the tables needed to decode one record.
#[derive(Clone, Copy)]
pub struct GlyphTable<'a> {
    pub glyphs: &'a [GlyphCompact],
    pub styles: &'a [GlyphStyle],
    pub bboxes: &'a [Rect],
    pub texts: &'a [std::sync::Arc<str>],
    pub origin_base: Point,
}

impl<'a> GlyphTable<'a> {
    #[inline]
    pub fn len(&self) -> usize {
        self.glyphs.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    #[inline]
    pub fn glyph(&self, index: usize) -> &'a GlyphCompact {
        &self.glyphs[index]
    }

    /// pdfium's source char code for duplicate-glyph testing; zero when the
    /// glyph was not recorded by the content interpreter.
    #[inline]
    pub fn char_code(&self, index: usize) -> u32 {
        self.glyphs[index].char_code
    }

    #[inline]
    pub fn style(&self, index: usize) -> &'a GlyphStyle {
        &self.styles[self.glyphs[index].style as usize]
    }

    #[inline]
    pub fn origin(&self, index: usize) -> Point {
        let origin = self.glyphs[index].origin;
        Point::new(
            self.origin_base.x + origin[0],
            self.origin_base.y + origin[1],
        )
    }

    #[inline]
    pub fn advance(&self, index: usize) -> Point {
        let advance = self.glyphs[index].advance;
        Point::new(advance[0], advance[1])
    }

    #[inline]
    pub fn pen(&self, index: usize) -> Point {
        let delta = self.glyphs[index].pen_delta;
        let advance = self.advance(index);
        Point::new(advance.x + delta[0], advance.y + delta[1])
    }

    /// pdfium's vertical-origin shift for this glyph, in user space.
    #[inline]
    pub fn shift(&self, index: usize) -> Point {
        let shift = self.glyphs[index].shift;
        Point::new(shift[0], shift[1])
    }

    #[inline]
    pub fn bbox_tight(&self, index: usize) -> Rect {
        self.bboxes[index]
    }

    #[inline]
    pub fn text(&self, index: usize) -> GlyphText {
        self.glyphs[index].text
    }

    #[inline]
    pub fn text_flags(&self, index: usize) -> u8 {
        self.glyphs[index].text_flags
    }
}

/// One glyph in PDF user space, materialized.  `LayoutPage` stores the compact
/// record; this type is the convenient full view for tests and tooling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub text: GlyphText,
    pub text_object: u32,
    pub mcid: u32,
    pub font: FontId,
    pub font_size: Coord,
    /// The fill colour at the show operation as sRGB bytes (style
    /// continuation for the translation write path).
    pub fill_rgb: [u8; 3],
    pub origin: Point,
    pub advance: Point,
    pub tfs: Coord,
    pub pen: Point,
    /// Glyph-origin shift from vertical metrics, in user space.  Zero for
    /// horizontal text; see [`GlyphCompact::shift`].
    pub shift: Point,
    pub trm: [Coord; 4],
    pub bbox_tight: Rect,
    pub dir: TextDirection,
    /// Marked-content boundary epoch.  Every `BMC`/`BDC`/`EMC` increments a
    /// page counter, and glyphs painted under different values never share a
    /// text chunk: pdf.js flushes its chunk at each marked-content operator,
    /// even when the block has no `MCID`.
    pub marked: u32,
    pub vertical: bool,
    pub rise: Coord,
    pub flags: GlyphFlags,
}

/// The sentinel that marks "no marked-content id" in [`Glyph::mcid`].
pub const NO_MCID: u32 = 0;

impl Glyph {
    /// The enclosing marked-content id, or `None` outside marked content.
    pub fn mcid(&self) -> Option<u32> {
        (self.mcid != NO_MCID).then(|| self.mcid - 1)
    }

    /// Store an optional marked-content id in the compact encoding.
    pub fn set_mcid(&mut self, mcid: Option<u32>) {
        self.mcid = mcid.map_or(NO_MCID, |id| id.saturating_add(1));
    }
}

/// A run of glyphs sharing one font, size, direction and writing mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRun {
    pub text: String,
    pub font_id: FontId,
    pub font: std::sync::Arc<str>,
    pub font_size: Coord,
    /// sRGB fill at the show operation (style continuation).
    pub fill_rgb: [u8; 3],
    /// The raw text-space font size the run was set with (pdf.js
    /// textState.fontSize); a change splits the run.  Layout-only.
    pub tfs: Coord,
    /// The face's /ItalicAngle in millidegrees (0 = upright/unknown).
    pub italic_angle_mdeg: i32,
    pub text_object: u32,
    /// Show operator identity (`Tj`/`TJ`/`'`/`"`) shared by the run.
    pub show_object: u32,
    /// Marked-content id shared by every glyph of the run; structure
    /// boundaries split runs.  `None` outside marked content.
    pub mcid: Option<u32>,
    /// Marked-content boundary epoch shared by every glyph of the run; see
    /// [`Glyph::marked`].  Only the item layer splits on it.
    pub marked: u32,
    pub origin: Point,
    pub advance: Point,
    pub dir: TextDirection,
    pub vertical: bool,
    pub rise: Coord,
    /// Font-metric band around the baseline, in user-space micro-points.
    pub band_top: Coord,
    pub band_bottom: Coord,
    /// Text-axis angle in degrees: 0 = left-to-right, 90 = bottom-to-top,
    /// 180 = right-to-left, 270 = top-to-bottom.  Vertical writing mode is
    /// normalised to 90 so a vertical line has one consistent axis.
    pub orientation: i32,
    /// First index into `LayoutPage::glyphs`; the run is a contiguous slice.
    pub glyph_start: u32,
    /// Number of consecutive glyphs in the run.
    pub glyph_len: u32,
    /// The run follows a walk-invisible (pure whitespace/format-mark) run
    /// on the same line: the join inserts a word space before its text,
    /// mirroring pdf.js's saveLastChar conversion of a skipped whitespace
    /// glyph (evaluator.js:3033-3049).  Not part of the interchange data.
    pub pending_space: bool,
    /// Synthetic TJ spaces before the glyph at each bit position (only when
    /// `compact`).  Two u64s cover 128 glyphs; longer runs materialize `text`.
    pub spaces: [u64; 2],
    /// Text consumers that read glyphs directly leave `text` empty and use
    /// these sparse-space bits instead of copying every run into a String.
    pub compact: bool,
}

#[derive(Serialize)]
struct TextRunSer<'a> {
    text: &'a str,
    font: &'a str,
    font_size: Coord,
    italic_angle_mdeg: i32,
    text_object: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    mcid: Option<u32>,
    origin: Point,
    advance: Point,
    dir: TextDirection,
    vertical: bool,
    rise: Coord,
    orientation: i32,
    glyphs: GlyphRangeSer,
}

struct GlyphRangeSer {
    start: u32,
    len: u32,
}

impl Serialize for GlyphRangeSer {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.start as usize..(self.start + self.len) as usize)
    }
}

impl Serialize for TextRun {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        TextRunSer {
            text: &self.text,
            font: &self.font,
            font_size: self.font_size,
            italic_angle_mdeg: self.italic_angle_mdeg,
            text_object: self.text_object,
            mcid: self.mcid,
            origin: self.origin,
            advance: self.advance,
            dir: self.dir,
            vertical: self.vertical,
            rise: self.rise,
            orientation: self.orientation,
            glyphs: GlyphRangeSer {
                start: self.glyph_start,
                len: self.glyph_len,
            },
        }
        .serialize(serializer)
    }
}

impl TextRun {
    /// The contiguous glyph indices covered by this run.
    pub fn glyphs(&self) -> std::ops::Range<usize> {
        let start = self.glyph_start as usize;
        start..start + self.glyph_len as usize
    }

    /// Number of glyphs in the run.
    pub fn glyph_count(&self) -> usize {
        self.glyph_len as usize
    }

    /// Glyph index at `position` within the run.
    pub fn glyph_at(&self, position: usize) -> usize {
        self.glyph_start as usize + position
    }
}

/// One shaped text item in PDF user space.  This is the item-level text
/// layer: unlike [`TextRun`] it does not quantise the writing axis to
/// 0/90/180/270, so slanted and sheared text keeps its full matrix.  Items
/// from mixed horizontal and vertical text coexist; line grouping is a
/// separate, later step.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextItem {
    pub text: String,
    pub font: String,
    pub font_size: f64,
    /// Item origin in PDF points.
    pub origin: [f64; 2],
    /// Advance vector in PDF points.
    pub advance: [f64; 2],
    /// Full text rendering matrix `[a b c d e f]` in PDF points; `e/f` are
    /// the origin.  Slanted text keeps its non-zero `b`/`c`.
    pub matrix: [f64; 6],
    /// Angle of the text-space x axis in degrees, from the matrix; not
    /// restricted to the four axis-aligned values.
    pub angle_deg: f64,
    pub dir: TextDirection,
    /// Simple strong-direction level: 0 for LTR, 1 for RTL.  Full UBA
    /// levels remain a property of line grouping.
    pub bidi_level: u8,
    pub vertical: bool,
    pub text_object: u32,
    pub show_object: u32,
    pub mcid: Option<u32>,
    pub glyph_start: u32,
    pub glyph_len: u32,
    /// The item ends a line (the next positioning operator advanced it).
    pub eol: bool,
}

/// One contiguous piece of an item inside a line.  Mixed-direction items are
/// split at bidi boundaries, so one item may contribute several spans.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextItemSpan {
    /// Index into [`LayoutPage::text_items`].
    pub item: u32,
    /// Character range in [`TextItemLine::text`] (start inclusive, end
    /// exclusive).  Slicing `text` by this range yields the span text.
    pub start: u32,
    pub end: u32,
    /// Visual origin in PDF points: the left edge along the writing axis for
    /// horizontal spans, the item origin for vertical spans.
    pub origin: [f64; 2],
    /// Positive advance along the writing axis, in PDF points.
    pub advance: [f64; 2],
    pub font_size: f64,
    pub rtl: bool,
    pub vertical: bool,
}

/// One item-level line: items sharing a writing axis and baseline.  Built
/// from [`TextItem`]s, so it keeps a continuous angle and can split at a
/// column gap (a same-baseline left/right pair is two lines, not one).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextItemLine {
    /// Indices into [`LayoutPage::text_items`], in first-appearance order.
    pub items: Vec<u32>,
    /// Ordered spans covering `text`.  An item split at a bidi boundary
    /// appears more than once.
    pub spans: Vec<TextItemSpan>,
    pub text: String,
    pub origin: [f64; 2],
    pub advance: [f64; 2],
    pub angle_deg: f64,
    pub vertical: bool,
    pub rtl: bool,
    /// Resolved UAX#9 level for every character of `text`, in `text`
    /// order.  The levels are computed on the assembled line text, so nested
    /// runs keep their resolved levels; vertical lines use 0 because UAX#9
    /// does not apply to them.
    pub levels: Vec<u8>,
}

/// A line of text sharing one baseline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Projection of the line origin on the normal to its writing axis.
    /// For 0° text this is y; for 90° text it is x.
    pub baseline: Coord,
    pub orientation: i32,
    pub bbox: Rect,
    /// First index into `LayoutPage::runs`; line runs are contiguous.
    pub run_start: u32,
    /// Number of consecutive runs on this line.
    pub run_len: u32,
    /// Marked-content ids of this line: a range into `LayoutPage::mcids`,
    /// in run order and deduped.
    pub mcid_start: u32,
    pub mcid_len: u32,
    /// Line text in logical order.  RTL visual runs are reordered with the
    /// Unicode Bidirectional Algorithm; LTR text is left as painted.
    pub text: String,
}

/// A paragraph-like block in reading order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub reading_order: u32,
    pub bbox: Rect,
    pub lines: Vec<Line>,
}

/// A page's text geometry.  Paths, images and paint order live in the display
/// list, not here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutPage {
    pub page: u32,
    pub page_box: PageBox,
    /// Compact per-glyph records; constant fields are page style entries.
    pub glyphs: Vec<GlyphCompact>,
    /// Tight glyph boxes, parallel to `glyphs`.
    pub bboxes: Vec<Rect>,
    pub blocks: Vec<Block>,
    /// All line runs in line order; `Line` stores a contiguous range.
    pub runs: Vec<TextRun>,
    /// All line marked-content ids in line order; `Line` stores a range.
    pub mcids: Vec<u32>,
    /// Parallel paint data; empty in text-only mode.
    pub paint: Vec<GlyphPaint>,
    /// Interned glyph texts for this page; `Glyph::text` indexes this.
    pub texts: Vec<std::sync::Arc<str>>,
    /// Interned font names for this page; `Glyph::font` indexes this.
    pub fonts: Vec<std::sync::Arc<str>>,
    /// Constant per-show style records referenced by `GlyphCompact::style`.
    pub styles: Vec<GlyphStyle>,
    /// Base for the compact origin offsets.
    pub origin_base: Point,
    style_ids: FxHashMap<GlyphStyle, u32>,
}

enum TextSer<'a> {
    Char(char),
    Str(&'a str),
}

impl Serialize for TextSer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            TextSer::Char(ch) => serializer.serialize_char(*ch),
            TextSer::Str(text) => serializer.serialize_str(text),
        }
    }
}

#[derive(Serialize)]
struct GlyphSer<'a> {
    text: TextSer<'a>,
    gid: u32,
    text_object: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    mcid: Option<u32>,
    font: &'a str,
    font_size: Coord,
    /// sRGB fill at the show op (style continuation for translation).
    #[serde(skip_serializing_if = "Option::is_none")]
    fill_rgb: Option<[u8; 3]>,
    origin: Point,
    advance: Point,
    trm: [Coord; 6],
    bbox_tight: Rect,
    bbox_loose: Rect,
    render_mode: u8,
    dir: TextDirection,
    vertical: bool,
    flags: GlyphFlags,
}

#[derive(Serialize)]
struct LineSer<'a> {
    baseline: Coord,
    orientation: i32,
    bbox: Rect,
    runs: &'a [TextRun],
    #[serde(skip_serializing_if = "<[u32]>::is_empty")]
    mcids: &'a [u32],
    text: &'a str,
}

#[derive(Serialize)]
struct BlockSer<'a> {
    reading_order: u32,
    bbox: Rect,
    lines: Vec<LineSer<'a>>,
}

#[derive(Serialize)]
struct LayoutPageSer<'a> {
    page: u32,
    page_box: &'a PageBox,
    glyphs: Vec<GlyphSer<'a>>,
    blocks: Vec<BlockSer<'a>>,
}

impl Serialize for LayoutPage {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let glyphs = self
            .glyphs
            .iter()
            .enumerate()
            .map(|(index, glyph)| {
                let style = &self.styles[glyph.style as usize];
                let origin = self.glyph_origin(index);
                let advance = self.glyph_advance(index);
                let paint = self.paint.get(index).copied().unwrap_or(GlyphPaint {
                    bbox_loose: self.glyph_bbox(index),
                    render_mode: 0,
                    gid: 0,
                    trm_e: origin.x,
                    trm_f: origin.y,
                });
                GlyphSer {
                    text: match glyph.text.as_char() {
                        Some(ch) => TextSer::Char(ch),
                        None => {
                            TextSer::Str(checked_text(&self.texts, glyph.text.as_id().unwrap_or(0)))
                        }
                    },
                    gid: paint.gid,
                    text_object: style.text_object,
                    mcid: style.mcid(),
                    font: self.font(style),
                    font_size: style.font_size,
                    fill_rgb: Some(style.fill_rgb),
                    origin,
                    advance,
                    trm: [
                        style.trm[0],
                        style.trm[1],
                        style.trm[2],
                        style.trm[3],
                        paint.trm_e,
                        paint.trm_f,
                    ],
                    bbox_tight: self.glyph_bbox(index),
                    bbox_loose: paint.bbox_loose,
                    render_mode: paint.render_mode,
                    dir: glyph.dir,
                    vertical: style.vertical,
                    flags: glyph.flags,
                }
            })
            .collect();
        let blocks = self
            .blocks
            .iter()
            .map(|block| BlockSer {
                reading_order: block.reading_order,
                bbox: block.bbox,
                lines: block
                    .lines
                    .iter()
                    .map(|line| LineSer {
                        baseline: line.baseline,
                        orientation: line.orientation,
                        bbox: line.bbox,
                        runs: self.line_runs(line),
                        mcids: self.line_mcids(line),
                        text: &line.text,
                    })
                    .collect(),
            })
            .collect();
        LayoutPageSer {
            page: self.page,
            page_box: &self.page_box,
            glyphs,
            blocks,
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
fn clamp_i32(value: Coord) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

impl LayoutPage {
    pub fn new(page: u32, page_box: PageBox) -> Self {
        Self {
            page,
            page_box,
            glyphs: Vec::new(),
            bboxes: Vec::new(),
            blocks: Vec::new(),
            runs: Vec::new(),
            mcids: Vec::new(),
            paint: Vec::new(),
            texts: Vec::new(),
            fonts: Vec::new(),
            styles: Vec::new(),
            origin_base: Point::ZERO,
            style_ids: FxHashMap::default(),
        }
    }

    /// The single MCID that marks a whole line, when unambiguous.
    ///
    /// A line can carry zero MCIDs (untagged source) or several (a producer
    /// splitting one baseline into multiple tagged spans).  Only a line with
    /// exactly one distinct MCID can be re-marked as a unit when its text is
    /// replaced; a caller that cannot satisfy that condition must leave the
    /// replacement untagged rather than invent a tag.
    pub fn line_mcid(&self, line: &Line) -> Option<u32> {
        if line.mcid_len == 0 {
            return None;
        }
        let start = line.mcid_start as usize;
        let end = start.checked_add(line.mcid_len as usize)?;
        let mcids = self.mcids.get(start..end)?;
        let first = *mcids.first()?;
        mcids.iter().all(|mcid| *mcid == first).then_some(first)
    }

    /// Borrow the page's glyph storage and lookup tables.
    pub fn table(&self) -> GlyphTable<'_> {
        GlyphTable {
            glyphs: &self.glyphs,
            styles: &self.styles,
            bboxes: &self.bboxes,
            texts: &self.texts,
            origin_base: self.origin_base,
        }
    }

    /// The page's layout blocks in reading order.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Decode one glyph for consumers that need a full record.
    pub fn glyph(&self, index: usize) -> Option<GlyphView<'_>> {
        let glyph = self.glyphs.get(index)?;
        let style = self.styles.get(glyph.style as usize)?;
        Some(GlyphView {
            glyph,
            style,
            origin: self.glyph_origin(index),
            advance: self.glyph_advance(index),
            pen: self.glyph_pen(index),
            bbox_tight: self.glyph_bbox(index),
        })
    }

    #[inline]
    pub fn glyph_origin(&self, index: usize) -> Point {
        let origin = self.glyphs[index].origin;
        Point::new(
            self.origin_base.x + origin[0],
            self.origin_base.y + origin[1],
        )
    }

    #[inline]
    pub fn glyph_advance(&self, index: usize) -> Point {
        let advance = self.glyphs[index].advance;
        Point::new(advance[0], advance[1])
    }

    #[inline]
    pub fn glyph_pen(&self, index: usize) -> Point {
        let delta = self.glyphs[index].pen_delta;
        let advance = self.glyph_advance(index);
        Point::new(advance.x + delta[0], advance.y + delta[1])
    }

    #[inline]
    pub fn glyph_bbox(&self, index: usize) -> Rect {
        self.bboxes[index]
    }

    /// Build the item-level text layer.  Runs are split by font, size,
    /// direction, writing mode and show object, so one item carries one
    /// shaped slice; the full matrix comes from the run's first glyph and
    /// preserves slant/shear.  Mixed writing modes are returned as separate
    /// items rather than being dropped by line grouping.
    pub fn text_items(&self) -> Vec<TextItem> {
        if self.glyphs.is_empty() {
            return Vec::new();
        }
        // Item boundaries follow pdf.js text chunking, not pdfium's text-page
        // grouping: consecutive show operations that keep the same font,
        // size, writing mode, direction and marked-content id stay one item.
        // Splitting on the show object (pdfium's grouping) turned a single
        // word such as "Outline" into "O" + "utline".
        let table = self.table();
        // No split on the per-glyph bidi direction: a neutral space between
        // two RTL words is LTR by itself, and pdf.js keeps one text chunk for
        // the whole line (bidi is applied to the chunk, not used as a chunk
        // boundary).
        let runs = build_runs(&table, &self.fonts, false, false, false, true);
        self.text_items_from_runs(&runs)
    }

    fn text_items_from_runs(&self, runs: &[TextRun]) -> Vec<TextItem> {
        const SCALE: f64 = 1_000_000.0;
        let mut items = runs
            .iter()
            .filter_map(|run| {
                let view = self.glyph(run.glyph_start as usize)?;
                let [a, b, c, d] = view.style.trm;
                let a = a as f64 / SCALE;
                let b = b as f64 / SCALE;
                let c = c as f64 / SCALE;
                let d = d as f64 / SCALE;
                let x = view.origin.x as f64 / SCALE;
                let y = view.origin.y as f64 / SCALE;
                let angle_deg = if a == 0.0 && b == 0.0 {
                    0.0
                } else {
                    b.atan2(a).to_degrees()
                };
                let raw = self.run_text(run).into_owned();
                // pdf.js reports the chunk in logical order and derives the
                // item direction from the first strong character
                // (runBidiTransform -> bidi(text, -1)).  The painted glyph
                // order is visual, so reorder it here, exactly as the line
                // text path does.
                let dir = item_direction(&raw, run.dir);
                let text = logical_line_text(raw);
                Some(TextItem {
                    text,
                    font: run.font.to_string(),
                    font_size: run.font_size as f64 / SCALE,
                    origin: [x, y],
                    advance: [run.advance.x as f64 / SCALE, run.advance.y as f64 / SCALE],
                    matrix: [a, b, c, d, x, y],
                    angle_deg,
                    dir,
                    bidi_level: u8::from(dir == TextDirection::Rtl),
                    vertical: run.vertical,
                    text_object: run.text_object,
                    show_object: run.show_object,
                    mcid: run.mcid,
                    glyph_start: run.glyph_start,
                    glyph_len: run.glyph_len,
                    eol: self
                        .glyphs
                        .get((run.glyph_start + run.glyph_len).saturating_sub(1) as usize)
                        .is_some_and(|glyph| glyph.flags.eol()),
                })
            })
            .collect::<Vec<_>>();
        // EOL is a comparison with the next painted item, not a raw operator
        // at the time it happened: a superscript/return-to-baseline move must
        // not end the line when the next item sits on the same baseline.  Use
        // the same positional rule as run building.
        let mut eol = vec![false; items.len()];
        for index in 0..items.len().saturating_sub(1) {
            let current = &items[index];
            let next = &items[index + 1];
            let radians = current.angle_deg.to_radians();
            let next_radians = next.angle_deg.to_radians();
            eol[index] = text_line_break(
                current.origin,
                (radians.cos(), radians.sin()),
                current.vertical,
                current.font_size,
                next.origin,
                (next_radians.cos(), next_radians.sin()),
                next.vertical,
                next.font_size,
            );
        }
        for (item, eol) in items.iter_mut().zip(eol) {
            item.eol = eol;
        }
        items
    }

    /// Group items into lines by writing axis and baseline, splitting on a
    /// column-sized gap.  This is the item-level replacement for the old
    /// run-only grouping: slanted text keeps its angle, mixed writing modes
    /// stay separate, and a two-column row is not merged into one line.
    pub fn text_item_lines(&self) -> Vec<TextItemLine> {
        let gap_factor: f64 = std::env::var("TORCULAR_ITEM_LINE_GAP")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(f64::INFINITY);
        let items = self.text_items();
        self.text_item_lines_from(&items, gap_factor)
    }

    /// Item lines with an explicit column-gap factor.  The production rule
    /// uses EOL only (factor = infinity); this is for layout comparison and
    /// tests that need a column fallback.
    pub fn text_item_lines_with_gap(&self, gap_factor: f64) -> Vec<TextItemLine> {
        let items = self.text_items();
        self.text_item_lines_from(&items, gap_factor)
    }

    /// Item lines for an item slice the caller already materialised.  The
    /// web selection layer builds item objects once and needs the line
    /// membership without recomputing the text items.
    pub fn text_item_lines_for(&self, items: &[TextItem]) -> Vec<TextItemLine> {
        self.text_item_lines_from(items, f64::INFINITY)
    }

    fn text_item_lines_from(&self, items: &[TextItem], gap_factor: f64) -> Vec<TextItemLine> {
        use std::collections::BTreeMap;
        let mut buckets: BTreeMap<(i32, i32), Vec<usize>> = BTreeMap::new();
        for (index, item) in items.iter().enumerate() {
            let angle = if item.vertical {
                90.0
            } else {
                item.angle_deg.rem_euclid(180.0)
            };
            let bucket = (angle / 2.0).round() as i32;
            let radians = angle.to_radians();
            let baseline = -radians.sin() * item.origin[0] + radians.cos() * item.origin[1];
            let key = (baseline / 0.5).round() as i32;
            buckets.entry((bucket, key)).or_default().push(index);
        }
        let project = |item: &TextItem, ux: f64, uy: f64| item.origin[0] * ux + item.origin[1] * uy;
        let mut lines = Vec::new();
        for ((bucket, _), mut ids) in buckets {
            let angle = f64::from(bucket) * 2.0;
            let radians = angle.to_radians();
            let (ux, uy) = (radians.cos(), radians.sin());
            let vertical = items[ids[0]].vertical;
            // The item array is in paint order.  A horizontal RTL line runs
            // right-to-left, so project descending to recover logical order;
            // LTR (and vertical top-to-bottom) runs ascending.
            let rtl_count = ids
                .iter()
                .filter(|id| items[**id].dir == TextDirection::Rtl)
                .count();
            let base_rtl = rtl_count * 2 > ids.len();
            let descending = base_rtl && !vertical;
            ids.sort_by(|a, b| {
                let order = project(&items[*a], ux, uy)
                    .partial_cmp(&project(&items[*b], ux, uy))
                    .unwrap_or(std::cmp::Ordering::Equal);
                if descending {
                    order.reverse()
                } else {
                    order
                }
            });
            let mut start = 0;
            for k in 1..=ids.len() {
                let split = if k == ids.len() {
                    true
                } else {
                    let left = &items[ids[k - 1]];
                    let right = &items[ids[k]];
                    let left_end =
                        project(left, ux, uy) + left.advance[0] * ux + left.advance[1] * uy;
                    let right_start = project(right, ux, uy);
                    let font = left.font_size.max(right.font_size).max(1.0);
                    left.eol || right_start - left_end > gap_factor * font
                };
                if !split {
                    continue;
                }
                let slice = &ids[start..k];
                let rtl = slice
                    .iter()
                    .filter(|id| items[**id].dir == TextDirection::Rtl)
                    .count()
                    * 2
                    > slice.len();
                let (text, levels, spans, items_order) = if vertical {
                    self.assemble_vertical_line(items, slice, ux, uy)
                } else {
                    self.assemble_horizontal_line(items, slice, ux, uy, rtl)
                };
                if items_order.is_empty() {
                    start = k;
                    continue;
                }
                let first = &items[items_order[0]];
                let last = &items[*items_order.last().unwrap()];
                let end_x = last.origin[0] + last.advance[0];
                let end_y = last.origin[1] + last.advance[1];
                lines.push(TextItemLine {
                    items: items_order.iter().map(|id| *id as u32).collect(),
                    spans,
                    text,
                    origin: first.origin,
                    advance: [end_x - first.origin[0], end_y - first.origin[1]],
                    angle_deg: angle,
                    vertical,
                    rtl,
                    levels,
                });
                start = k;
            }
        }
        lines
    }

    /// Assemble a vertical line.  UAX#9 does not apply to vertical writing,
    /// so item texts keep their order and every character level is 0.
    fn assemble_vertical_line(
        &self,
        items: &[TextItem],
        ids: &[usize],
        ux: f64,
        uy: f64,
    ) -> (String, Vec<u8>, Vec<TextItemSpan>, Vec<usize>) {
        let project = |item: &TextItem| item.origin[0] * ux + item.origin[1] * uy;
        let mut text = String::new();
        let mut spans = Vec::with_capacity(ids.len());
        for (position, id) in ids.iter().enumerate() {
            let item = &items[*id];
            if position > 0 {
                let previous = &items[ids[position - 1]];
                let previous_start = project(previous);
                let previous_advance = previous.advance[0] * ux + previous.advance[1] * uy;
                let item_start = project(item);
                let item_advance = item.advance[0] * ux + item.advance[1] * uy;
                let previous_right = previous_start.max(previous_start + previous_advance);
                let item_left = item_start.min(item_start + item_advance);
                if item_left - previous_right > 0.25 * item.font_size.max(1.0) {
                    text.push(' ');
                }
            }
            let start = text.chars().count();
            text.push_str(&item.text);
            spans.push(TextItemSpan {
                item: *id as u32,
                start: start as u32,
                end: text.chars().count() as u32,
                origin: item.origin,
                advance: item.advance,
                font_size: item.font_size,
                rtl: item.dir == TextDirection::Rtl,
                vertical: true,
            });
        }
        let levels = vec![0; text.chars().count()];
        (text, levels, spans, ids.to_vec())
    }

    /// Assemble a horizontal line from glyphs in visual left-to-right order,
    /// then apply UAX#9 with the line's base direction.  The result is
    /// logical, and `spans` records which item each output character came
    /// from; a mixed-direction item is split where bidi reorders it.
    fn assemble_horizontal_line(
        &self,
        items: &[TextItem],
        ids: &[usize],
        ux: f64,
        uy: f64,
        rtl: bool,
    ) -> (String, Vec<u8>, Vec<TextItemSpan>, Vec<usize>) {
        const SCALE: f64 = 1_000_000.0;

        struct Token {
            position: f64,
            end: f64,
            baseline: f64,
            item: usize,
            glyph: usize,
            ch: char,
        }

        let mut tokens: Vec<Token> = Vec::new();
        for id in ids {
            let item = &items[*id];
            let start = item.glyph_start as usize;
            let end = start + item.glyph_len as usize;
            for index in start..end {
                let Some(view) = self.glyph(index) else {
                    continue;
                };
                let position = (view.origin.x as f64 * ux + view.origin.y as f64 * uy) / SCALE;
                let advance = (view.advance.x as f64 * ux + view.advance.y as f64 * uy) / SCALE;
                let end = position + advance;
                let baseline = view.origin.y as f64 / SCALE;
                if view.glyph.flags.synthetic_space_before() {
                    tokens.push(Token {
                        position,
                        end,
                        baseline,
                        item: *id,
                        glyph: index,
                        ch: ' ',
                    });
                }
                let text = self.text(view.glyph.text);
                for ch in text.chars() {
                    tokens.push(Token {
                        position,
                        end,
                        baseline,
                        item: *id,
                        glyph: index,
                        ch,
                    });
                }
            }
        }
        tokens.sort_by(|a, b| {
            a.position
                .partial_cmp(&b.position)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut visual = String::new();
        let mut owners: Vec<usize> = Vec::with_capacity(tokens.len());
        // (visual start, visual end, baseline) per visual character.
        let mut geometry: Vec<(f64, f64, f64)> = Vec::with_capacity(tokens.len());
        let mut glyph = usize::MAX;
        let mut glyph_end = 0.0;
        let mut baseline = 0.0;
        for token in &tokens {
            if token.glyph != glyph {
                if glyph != usize::MAX {
                    let font = items[token.item].font_size.max(1.0);
                    let previous = visual.chars().last().unwrap_or(' ');
                    let ends_space = previous.is_whitespace();
                    // RTL glyph boxes run leftward; the visual gap between
                    // two of them is not a word space.
                    let both_rtl = flow::is_rtl(previous) && flow::is_rtl(token.ch);
                    if !both_rtl
                        && token.position - glyph_end > 0.25 * font
                        && !ends_space
                        && !token.ch.is_whitespace()
                    {
                        visual.push(' ');
                        owners.push(owners.last().copied().unwrap_or(token.item));
                        geometry.push((glyph_end, token.position, baseline));
                    }
                }
                glyph = token.glyph;
                glyph_end = token.end;
                baseline = token.baseline;
            }
            visual.push(token.ch);
            owners.push(token.item);
            geometry.push((token.position, token.end, token.baseline));
        }

        let (text, levels, order) = bidi_with_base(&visual, rtl);
        let mut spans: Vec<TextItemSpan> = Vec::new();
        for (output, input) in order.iter().enumerate() {
            let item = owners.get(*input).copied().unwrap_or(0);
            if let Some(last) = spans.last_mut() {
                if last.item as usize == item && last.end as usize == output {
                    last.end = output as u32 + 1;
                    continue;
                }
            }
            spans.push(TextItemSpan {
                item: item as u32,
                start: output as u32,
                end: output as u32 + 1,
                origin: [0.0; 2],
                advance: [0.0; 2],
                font_size: 0.0,
                rtl: false,
                vertical: false,
            });
        }
        for span in &mut spans {
            let mut left = f64::INFINITY;
            let mut right = f64::NEG_INFINITY;
            let mut baseline = 0.0;
            let mut first = true;
            for output in span.start..span.end {
                let input = order[output as usize];
                let (start, end, line) = geometry[input];
                left = left.min(start);
                right = right.max(end);
                if first {
                    baseline = line;
                    first = false;
                }
            }
            let width = (right - left).max(0.0);
            let span_text: String = text
                .chars()
                .skip(span.start as usize)
                .take((span.end - span.start) as usize)
                .collect();
            let item = &items[span.item as usize];
            span.origin = [left, baseline];
            span.advance = [width * ux, width * uy];
            span.font_size = item.font_size;
            span.rtl = item_direction(&span_text, item.dir) == TextDirection::Rtl;
            span.vertical = false;
        }
        let mut items_order: Vec<usize> = Vec::new();
        for span in &spans {
            let item = span.item as usize;
            if !items_order.contains(&item) {
                items_order.push(item);
            }
        }
        (text, levels, spans, items_order)
    }

    /// The contiguous runs of one line.
    pub fn line_runs<'a>(&'a self, line: &Line) -> &'a [TextRun] {
        let start = line.run_start as usize;
        &self.runs[start..start + line.run_len as usize]
    }

    /// The marked-content ids of one line.
    pub fn line_mcids<'a>(&'a self, line: &Line) -> &'a [u32] {
        let start = line.mcid_start as usize;
        &self.mcids[start..start + line.mcid_len as usize]
    }

    /// Resolve a glyph's text.  Inline scalars are copied into a one-char
    /// String; multi-character entries borrow from the page table.
    pub fn text(&self, text: GlyphText) -> String {
        let mut out = String::with_capacity(4);
        push_glyph_text(&self.texts, text, &mut out);
        out
    }

    /// Number of Unicode scalars in a glyph's text.
    pub fn text_char_count(&self, text: GlyphText) -> usize {
        text.as_char().map_or_else(
            || {
                checked_text(&self.texts, text.as_id().unwrap_or(0))
                    .chars()
                    .count()
            },
            |_| 1,
        )
    }

    /// Resolve a style's interned font name.
    pub fn font(&self, style: &GlyphStyle) -> &str {
        self.fonts
            .get(style.font as usize)
            .map_or("", |font| font.as_ref())
    }

    /// Materialize one run's text.  Compact text-mode runs resolve their
    /// glyph range lazily; layout-mode runs return their owned string.
    pub fn run_text<'a>(&'a self, run: &'a TextRun) -> std::borrow::Cow<'a, str> {
        if !run.compact {
            return std::borrow::Cow::Borrowed(&run.text);
        }
        let mut text = String::new();
        self.for_each_run_text(run, |piece| text.push_str(piece));
        std::borrow::Cow::Owned(text)
    }

    /// Feed a run's text pieces (synthetic spaces and glyph texts) in order.
    pub fn for_each_run_text(&self, run: &TextRun, mut push: impl FnMut(&str)) {
        if !run.compact {
            push(&run.text);
            return;
        }
        for (position, index) in run.glyphs().enumerate() {
            if position < 128 && run.spaces[position / 64] & (1u64 << (position % 64)) != 0 {
                push(" ");
            }
            if let Some(glyph) = self.glyphs.get(index) {
                if let Some(ch) = glyph.text.as_char() {
                    let mut buffer = [0u8; 4];
                    push(ch.encode_utf8(&mut buffer));
                } else {
                    push(checked_text(&self.texts, glyph.text.as_id().unwrap_or(0)));
                }
            }
        }
    }

    /// Text id of the empty string, created on first use.  An unmapped glyph
    /// keeps its advance but contributes no character; sharing one empty
    /// entry avoids interning a string per glyph.
    pub fn empty_text_id(&mut self) -> TextId {
        if let Some(index) = self.texts.iter().position(|text| text.is_empty()) {
            return index as TextId;
        }
        self.texts.push(std::sync::Arc::from(""));
        (self.texts.len() - 1) as TextId
    }

    /// Intern a per-show style.
    pub fn intern_style(&mut self, style: GlyphStyle) -> u32 {
        if let Some(last) = self.styles.last() {
            if *last == style {
                return (self.styles.len() - 1) as u32;
            }
        }
        if let Some(&id) = self.style_ids.get(&style) {
            return id;
        }
        let id = self.styles.len() as u32;
        self.styles.push(style);
        self.style_ids.insert(style, id);
        id
    }

    /// Encode an advance vector, or keep an exception when it does not fit.
    #[inline]
    pub fn compact_advance(&mut self, advance: Point) -> [Coord; 2] {
        [advance.x, advance.y]
    }

    /// Encode an absolute origin relative to the page base, or as an
    /// exception when the delta does not fit in `i32`.
    #[inline]
    pub fn compact_origin(&mut self, origin: Point) -> [Coord; 2] {
        if self.glyphs.is_empty() {
            self.origin_base = origin;
        }
        [
            origin.x.wrapping_sub(self.origin_base.x),
            origin.y.wrapping_sub(self.origin_base.y),
        ]
    }

    /// Encode a pen displacement relative to its advance, or as an exception.
    #[inline]
    pub fn compact_pen(&mut self, pen: Point, advance: Point) -> [Coord; 2] {
        [pen.x - advance.x, pen.y - advance.y]
    }

    /// Clears this page for reuse while retaining the glyph/block vector
    /// capacities across pages of a document scan.
    pub fn reset(&mut self, page: u32, page_box: PageBox) {
        self.page = page;
        self.page_box = page_box;
        self.glyphs.clear();
        self.bboxes.clear();
        self.blocks.clear();
        self.runs.clear();
        self.mcids.clear();
        self.paint.clear();
        self.texts.clear();
        self.fonts.clear();
        self.styles.clear();
        self.origin_base = Point::ZERO;
        self.style_ids.clear();
    }

    /// Groups glyphs into runs, lines and blocks.
    pub fn group(&mut self) {
        self.group_with_options(true, true);
    }

    /// Build runs, lines and blocks without marking paint duplicates.
    pub fn group_without_duplicate_flags(&mut self) {
        self.group_with_options(false, true);
    }

    /// Grouping for line-text consumers that read runs directly.
    pub fn group_for_text(&mut self) {
        self.group_with_options(false, false);
    }

    fn group_with_options(&mut self, flag_duplicates: bool, build_line_text: bool) {
        self.blocks.clear();
        if self.glyphs.is_empty() {
            return;
        }

        if flag_duplicates {
            flag_overlapping_duplicates(
                &mut self.glyphs,
                &self.styles,
                &self.bboxes,
                self.origin_base,
                &self.texts,
            );
        }

        let table = self.table();
        let runs = build_runs(&table, &self.fonts, !build_line_text, false, true, false);
        let (lines, runs, mcids) = build_lines(runs, &table, build_line_text);
        self.runs = runs;
        self.mcids = mcids;
        self.blocks = build_blocks(lines, &self.mcids);
    }

    /// Test-only convenience: install materialized glyphs into compact storage.
    #[cfg(test)]
    pub fn set_glyphs(&mut self, glyphs: Vec<Glyph>) {
        self.glyphs.clear();
        self.bboxes.clear();
        self.styles.clear();
        self.style_ids.clear();
        self.origin_base = Point::ZERO;
        for glyph in glyphs {
            let style = GlyphStyle {
                trm: glyph.trm,
                font_size: glyph.font_size,
                font: glyph.font,
                fill_rgb: glyph.fill_rgb,
                text_object: glyph.text_object,
                show_object: glyph.text_object,
                mcid: glyph.mcid,
                marked: glyph.marked,
                tfs: clamp_i32(glyph.tfs),
                rise: clamp_i32(glyph.rise),
                italic_angle_mdeg: 0,
                vertical: glyph.vertical,
                band_top: glyph.bbox_tight.top - glyph.origin.y,
                band_bottom: glyph.bbox_tight.bottom - glyph.origin.y,
                ink: [
                    glyph.bbox_tight.left - glyph.origin.x,
                    glyph.bbox_tight.bottom - glyph.origin.y,
                    glyph.bbox_tight.right - glyph.origin.x,
                    glyph.bbox_tight.top - glyph.origin.y,
                ],
                metric_bits: GlyphStyle::compute_metrics(glyph.trm, glyph.vertical),
            };
            let style_id = self.intern_style(style);
            let origin = self.compact_origin(glyph.origin);
            let advance = self.compact_advance(glyph.advance);
            let pen_delta = self.compact_pen(glyph.pen, glyph.advance);
            let text_flags = text_flags_for(&self.texts, glyph.text);
            self.glyphs.push(GlyphCompact {
                text: glyph.text,
                char_code: 0,
                origin,
                advance,
                pen_delta,
                shift: [glyph.shift.x, glyph.shift.y],
                style: style_id,
                dir: glyph.dir,
                flags: glyph.flags,
                text_flags,
            });
            self.bboxes.push(glyph.bbox_tight);
        }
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
fn flag_overlapping_duplicates(
    glyphs: &mut [GlyphCompact],
    styles: &[GlyphStyle],
    bboxes: &[Rect],
    origin_base: Point,
    texts: &[std::sync::Arc<str>],
) {
    const TOLERANCE: Coord = 700_000;
    struct Origins {
        first: (Coord, Coord),
        more: Vec<(Coord, Coord)>,
    }
    impl Origins {
        fn any_near(&self, x: Coord, y: Coord) -> bool {
            let near = |(ox, oy): &(Coord, Coord)| {
                (ox - x).abs() <= TOLERANCE && (oy - y).abs() <= TOLERANCE
            };
            near(&self.first) || self.more.iter().any(near)
        }
    }
    let table = GlyphTable {
        glyphs,
        styles,
        bboxes,
        texts,
        origin_base,
    };
    let duplicates = {
        let mut seen: FxHashMap<(FontId, Coord, GlyphText), Origins> = FxHashMap::default();
        let mut duplicates = Vec::new();
        for index in 0..table.len() {
            let glyph = table.glyph(index);
            let style = table.style(index);
            if glyph.flags.actual_text() || glyph.is_blank() {
                continue;
            }
            let key = (style.font, style.font_size, glyph.text);
            let origin = table.origin(index);
            let (x, y) = (origin.x, origin.y);
            let duplicate = match seen.entry(key) {
                Entry::Occupied(mut entry) => {
                    if entry.get().any_near(x, y) {
                        true
                    } else {
                        entry.get_mut().more.push((x, y));
                        false
                    }
                }
                Entry::Vacant(entry) => {
                    entry.insert(Origins {
                        first: (x, y),
                        more: Vec::new(),
                    });
                    false
                }
            };
            if duplicate {
                duplicates.push(index);
            }
        }
        duplicates
    };
    for index in duplicates {
        glyphs[index].flags.set_paint_duplicate(true);
    }
}

/// ASCII fast path for `text.trim().is_empty()`.
fn is_blank(text: &str) -> bool {
    if text.is_ascii() {
        text.bytes().all(|byte| byte.is_ascii_whitespace())
    } else {
        text.chars().all(char::is_whitespace)
    }
}

#[cfg(test)]
thread_local! {
    static TEST_TEXTS: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static TEST_FONTS: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn test_intern_text(text: &str) -> TextId {
    TEST_TEXTS.with(|texts| {
        let mut texts = texts.borrow_mut();
        if let Some(index) = texts.iter().position(|known| *known == text) {
            return index as TextId;
        }
        texts.push(Box::leak(text.to_string().into_boxed_str()));
        (texts.len() - 1) as TextId
    })
}

#[cfg(test)]
pub(crate) fn test_intern_font(font: &str) -> FontId {
    TEST_FONTS.with(|fonts| {
        let mut fonts = fonts.borrow_mut();
        if let Some(index) = fonts.iter().position(|known| *known == font) {
            return index as FontId;
        }
        fonts.push(Box::leak(font.to_string().into_boxed_str()));
        (fonts.len() - 1) as FontId
    })
}

#[cfg(test)]
fn test_text(id: TextId) -> &'static str {
    TEST_TEXTS.with(|texts| texts.borrow().get(id as usize).copied().unwrap_or(""))
}

#[cfg(test)]
fn test_font(id: FontId) -> &'static str {
    TEST_FONTS.with(|fonts| fonts.borrow().get(id as usize).copied().unwrap_or(""))
}

fn push_glyph_text(texts: &[std::sync::Arc<str>], text: GlyphText, out: &mut String) {
    if let Some(ch) = text.as_char() {
        out.push(ch);
    } else {
        out.push_str(checked_text(texts, text.as_id().unwrap_or(0)));
    }
}

fn checked_text(texts: &[std::sync::Arc<str>], id: TextId) -> &str {
    if let Some(text) = texts.get(id as usize) {
        return text.as_ref();
    }
    #[cfg(test)]
    {
        return test_text(id);
    }
    #[cfg(not(test))]
    {
        ""
    }
}

pub fn text_flags_for(texts: &[std::sync::Arc<str>], text: GlyphText) -> u8 {
    let mut flags = 0;
    if let Some(ch) = text.as_char() {
        if ch.is_whitespace() {
            flags |= TEXT_BLANK;
        }
        if invisible_char(ch) {
            flags |= TEXT_INVISIBLE;
        }
        if ch == ' ' {
            flags |= TEXT_ENDS_SPACE | TEXT_STARTS_SPACE;
        }
    } else {
        let text = checked_text(texts, text.as_id().unwrap_or(0));
        if is_blank(text) {
            flags |= TEXT_BLANK;
        }
        if walk_invisible(text) {
            flags |= TEXT_INVISIBLE;
        }
        if text.ends_with(' ') {
            flags |= TEXT_ENDS_SPACE;
        }
        if text.starts_with(' ') {
            flags |= TEXT_STARTS_SPACE;
        }
    }
    flags
}

#[inline]
pub fn text_flags_for_char(ch: char) -> u8 {
    if ch.is_ascii() {
        if ch.is_ascii_whitespace() {
            return TEXT_BLANK | TEXT_INVISIBLE;
        }
        return if ch == ' ' {
            TEXT_ENDS_SPACE | TEXT_STARTS_SPACE
        } else {
            0
        };
    }
    let mut flags = 0;
    if ch.is_whitespace() {
        flags |= TEXT_BLANK;
    }
    if invisible_char(ch) {
        flags |= TEXT_INVISIBLE;
    }
    if ch == ' ' {
        flags |= TEXT_ENDS_SPACE | TEXT_STARTS_SPACE;
    }
    flags
}

fn glyph_first_char(texts: &[std::sync::Arc<str>], text: GlyphText) -> char {
    text.as_char().unwrap_or_else(|| {
        checked_text(texts, text.as_id().unwrap_or(0))
            .chars()
            .next()
            .unwrap_or(' ')
    })
}

/// A rule-based line break between two painted text positions.  This is the
/// single source of truth for both run building and `TextItem::eol`: a line
/// ends when the writing mode changes, the writing axis turns by more than
/// 5 degrees, or the next origin sits more than half an em off the previous
/// baseline.  It looks at the painted position, not at the operator that
/// produced it: an identity `Tm` followed by a `Td` back to the same
/// baseline is not a line break.
fn text_line_break(
    previous_origin: [f64; 2],
    previous_axis: (f64, f64),
    previous_vertical: bool,
    previous_font: f64,
    origin: [f64; 2],
    axis: (f64, f64),
    vertical: bool,
    font: f64,
) -> bool {
    if previous_vertical != vertical {
        return true;
    }
    let dot = (previous_axis.0 * axis.0 + previous_axis.1 * axis.1).clamp(-1.0, 1.0);
    if dot.acos().to_degrees() > 5.0 {
        return true;
    }
    let dx = origin[0] - previous_origin[0];
    let dy = origin[1] - previous_origin[1];
    let normal = (-dx * previous_axis.1 + dy * previous_axis.0).abs();
    let em = previous_font.max(font).max(1.0);
    normal > 0.5 * em
}

fn build_runs(
    table: &GlyphTable<'_>,
    fonts: &[std::sync::Arc<str>],
    compact_text: bool,
    pdfium: bool,
    split_on_dir: bool,
    split_on_marked: bool,
) -> Vec<TextRun> {
    let texts = &table.texts;
    let mut runs: Vec<TextRun> = Vec::with_capacity(table.len() / 8 + 1);
    let mut cached_style_id = table.glyph(0).style;
    let mut cached_style = &table.styles[cached_style_id as usize];
    for index in 0..table.len() {
        let glyph = table.glyph(index);
        if glyph.style != cached_style_id {
            cached_style_id = glyph.style;
            cached_style = &table.styles[cached_style_id as usize];
        }
        let style = cached_style;
        let origin = table.origin(index);
        let advance = table.advance(index);
        let axis = style.axis();
        let orientation = axis_orientation(axis);
        let mut synthetic_space = false;
        let first_char = glyph_first_char(texts, glyph.text);
        let is_zero_width_mark = !first_char.is_ascii()
            && unicode_bidi::bidi_class(first_char) == unicode_bidi::BidiClass::NSM;
        let breaks_line = index > 0 && {
            let previous = table.glyph(index - 1);
            let previous_style = &table.styles[previous.style as usize];
            let previous_origin = table.origin(index - 1);
            text_line_break(
                [previous_origin.x as f64, previous_origin.y as f64],
                previous_style.axis(),
                previous_style.vertical,
                previous_style.font_size as f64,
                [origin.x as f64, origin.y as f64],
                style.axis(),
                style.vertical,
                style.font_size as f64,
            )
        };
        let continues = match runs.last_mut() {
            Some(run)
                if run.font_id == style.font
                    && run.tfs == i64::from(style.tfs)
                    && run.vertical == style.vertical
                    && (!split_on_dir || run.dir == glyph.dir)
                    && run.orientation == orientation
                    && run.mcid == style.mcid()
                    && (!split_on_marked || run.marked == style.marked)
                    && !breaks_line
                    && (!pdfium || run.show_object == style.show_object) =>
            {
                if is_zero_width_mark {
                    true
                } else {
                    // Vertical text uses the same pdf.js windows as
                    // horizontal text: the negative-space, tracking-space and
                    // space-in-flow factors are applied on the writing axis,
                    // and VERTICAL_SHIFT_RATIO on the perpendicular axis.
                    let ws_before = if run.glyph_len >= 2 {
                        let last = run.glyph_at(run.glyph_count() - 1);
                        let second_last = last - 1;
                        table.glyph(last).is_invisible() && !table.glyph(second_last).is_invisible()
                    } else {
                        false
                    };
                    let trailing_space = if compact_text && run.compact {
                        (run.glyph_len > 0)
                            .then(|| table.glyph(run.glyph_at(run.glyph_count() - 1)))
                            .is_some_and(|last| last.ends_with_space())
                    } else {
                        ends_with_whitespace(&run.text)
                    };
                    match last_visible_glyph(run, table) {
                        Some(anchor) => continues_chunk(
                            table,
                            run.dir,
                            axis,
                            style.vertical,
                            anchor,
                            ws_before,
                            index,
                            &mut synthetic_space,
                            trailing_space,
                            glyph.starts_with_space(),
                            table.glyph(anchor).ends_with_space(),
                            !pdfium,
                        ),
                        None => false,
                    }
                }
            }
            _ => false,
        };

        if continues {
            let run = runs.last_mut().expect("checked above");
            if synthetic_space {
                if compact_text && run.compact {
                    let position = run.glyph_count();
                    if position < 128 {
                        run.spaces[position / 64] |= 1u64 << (position % 64);
                    } else {
                        materialize_run_text(run, table, texts);
                        run.text.push(' ');
                    }
                } else {
                    run.text.push(' ');
                }
            }
            if !compact_text || !run.compact {
                // A whitespace glyph the interpreter dropped still separated
                // two words (pdf.js saveLastChar); the flag survives on the
                // next glyph in both the pdfium and the item grouping.
                if glyph.flags.synthetic_space_before()
                    && !run.text.ends_with(' ')
                    && !glyph.starts_with_space()
                {
                    run.text.push(' ');
                }
                push_glyph_text(texts, glyph.text, &mut run.text);
            }
            run.advance.x += advance.x;
            run.advance.y += advance.y;
            run.band_top = run.band_top.max(style.band_top);
            run.band_bottom = run.band_bottom.min(style.band_bottom);
            if !glyph.is_invisible() {
                run.rise = i64::from(style.rise);
            }
            debug_assert_eq!(index, run.glyph_at(run.glyph_count()));
            run.glyph_len += 1;
        } else {
            let mut text = String::new();
            if !compact_text {
                text = String::with_capacity(128);
                // A whitespace glyph the interpreter dropped still separates
                // two words; the flag lives on the next glyph, including the
                // first glyph of a new run (FRC_33/34/37 split the show op).
                if glyph.flags.synthetic_space_before() {
                    text.push(' ');
                }
                push_glyph_text(texts, glyph.text, &mut text);
            }
            runs.push(TextRun {
                text,
                font_id: style.font,
                font: fonts.get(style.font as usize).cloned().unwrap_or_else(|| {
                    #[cfg(test)]
                    {
                        std::sync::Arc::from(test_font(style.font))
                    }
                    #[cfg(not(test))]
                    {
                        std::sync::Arc::from("")
                    }
                }),
                font_size: style.font_size,
                tfs: i64::from(style.tfs),
                italic_angle_mdeg: style.italic_angle_mdeg,
                text_object: style.text_object,
                show_object: style.show_object,
                mcid: style.mcid(),
                marked: style.marked,
                fill_rgb: style.fill_rgb,
                origin,
                advance,
                dir: glyph.dir,
                vertical: style.vertical,
                rise: i64::from(style.rise),
                band_top: style.band_top,
                band_bottom: style.band_bottom,
                orientation,
                glyph_start: index as u32,
                glyph_len: 1,
                pending_space: false,
                spaces: [0; 2],
                compact: compact_text,
            });
        }
    }
    runs
}

fn materialize_run_text(run: &mut TextRun, table: &GlyphTable<'_>, texts: &[std::sync::Arc<str>]) {
    let mut text = String::with_capacity(run.glyph_count() * 2 + 8);
    for (position, index) in run.glyphs().enumerate() {
        if position < 128 && run.spaces[position / 64] & (1u64 << (position % 64)) != 0 {
            text.push(' ');
        }
        if let Some(glyph) = table.glyphs.get(index) {
            push_glyph_text(texts, glyph.text, &mut text);
        }
    }
    run.text = text;
    run.compact = false;
}

fn run_invisible(run: &TextRun, table: &GlyphTable<'_>) -> bool {
    if run.compact {
        return run.glyphs().all(|index| {
            table
                .glyphs
                .get(index)
                .is_none_or(|glyph| glyph.is_invisible())
        });
    }
    walk_invisible(&run.text)
}

fn last_visible_glyph(run: &TextRun, table: &GlyphTable<'_>) -> Option<usize> {
    run.glyphs().rev().find(|&index| {
        table
            .glyphs
            .get(index)
            .is_some_and(|glyph| !glyph.is_invisible())
    })
}

/// pdf.js `applyInverseRotation` (evaluator.js:2740-2748): project a device
/// position back onto the glyph's own writing axes.
fn apply_inverse_rotation(position: [f64; 2], linear: [f64; 4]) -> [f64; 2] {
    let scale = linear[0].hypot(linear[1]);
    if scale == 0.0 {
        return position;
    }
    [
        (linear[0] * position[0] + linear[1] * position[1]) / scale,
        (linear[2] * position[0] + linear[3] * position[1]) / scale,
    ]
}

fn continues_chunk(
    table: &GlyphTable<'_>,
    dir: TextDirection,
    axis: (f64, f64),
    vertical: bool,
    anchor: usize,
    ws_before: bool,
    glyph: usize,
    synthetic_space: &mut bool,
    trailing_space: bool,
    glyph_starts_space: bool,
    anchor_ends_space: bool,
    synthetic_spaces: bool,
) -> bool {
    const SCALE: f64 = 1_000_000.0;
    // pdf.js compares advances in user-space points against factors of the
    // text-state font size (evaluator.js:2538-2565).  Keep the same units and
    // f64 arithmetic: at the 0.6 em boundary the product's rounding decides
    // whether a gap is in flow or starts a new chunk, and that is observable
    // (0.6 * 12 == 7.199999999999999, so a 7.2 pt gap flushes).
    const TRACKING_SPACE_FACTOR: f64 = 0.102;
    const NOT_A_SPACE_FACTOR: f64 = 0.03;
    const NEGATIVE_SPACE_FACTOR: f64 = 0.2;
    const SPACE_IN_FLOW_MAX_FACTOR: f64 = 0.6;
    const VERTICAL_SHIFT_RATIO: f64 = 0.25;

    let anchor_style = table.style(anchor);
    let glyph_style = table.style(glyph);
    let anchor_origin = table.origin(anchor);
    let anchor_pen = table.pen(anchor);
    let glyph_origin = table.origin(glyph);
    let size_h = anchor_style.size_h().max(1_000.0) as f64 / SCALE;
    let height = anchor_style.size_v().max(1_000.0) as f64 / SCALE;
    let (advance_x, advance_y) = if vertical {
        // Vertical writing is compared along the run axis; the per-glyph
        // projection below is pdf.js's horizontal branch.
        let advance_x = ((glyph_origin.x - (anchor_origin.x + anchor_pen.x)) as f64 * axis.0
            + (glyph_origin.y - (anchor_origin.y + anchor_pen.y)) as f64 * axis.1)
            / SCALE;
        let advance_y = ((glyph_origin.x - anchor_origin.x) as f64 * (-axis.1)
            + (glyph_origin.y - anchor_origin.y) as f64 * axis.0)
            / SCALE;
        (advance_x, advance_y)
    } else {
        // pdf.js compareWithLastPosition: invert each glyph's own transform
        // before comparing, so text on an arch or with per-glyph shear is
        // measured in the glyph's local frame.  Axis-aligned text falls into
        // the 0/90/180/270 cases and keeps the plain device delta.
        // Work in micro-points and divide once at the end: subtracting
        // already-divided points adds noise exactly at the 0.6 em window
        // boundary (7.2 pt must stay 7.2 to flush like pdf.js).
        let mut pos = [glyph_origin.x as f64, glyph_origin.y as f64];
        let mut last = [
            (anchor_origin.x + anchor_pen.x) as f64,
            (anchor_origin.y + anchor_pen.y) as f64,
        ];
        let current = [
            glyph_style.trm[0] as f64,
            glyph_style.trm[1] as f64,
            glyph_style.trm[2] as f64,
            glyph_style.trm[3] as f64,
        ];
        let previous = [
            anchor_style.trm[0] as f64,
            anchor_style.trm[1] as f64,
            anchor_style.trm[2] as f64,
            anchor_style.trm[3] as f64,
        ];
        let rotate = if current[0] != 0.0 && current[1] == 0.0 && current[2] == 0.0 {
            Some(if current[0] > 0.0 { 0 } else { 180 })
        } else if current[1] != 0.0 && current[0] == 0.0 && current[3] == 0.0 {
            Some(if current[1] > 0.0 { 90 } else { 270 })
        } else {
            None
        };
        match rotate {
            Some(0) => {}
            Some(90) => {
                pos.swap(0, 1);
                last.swap(0, 1);
            }
            Some(180) => {
                pos = [-pos[0], -pos[1]];
                last = [-last[0], -last[1]];
            }
            Some(270) => {
                pos = [-pos[1], -pos[0]];
                last = [-last[1], -last[0]];
            }
            _ => {
                pos = apply_inverse_rotation(pos, current);
                last = apply_inverse_rotation(last, previous);
            }
        }
        ((pos[0] - last[0]) / SCALE, (pos[1] - last[1]) / SCALE)
    };
    let backward = match dir {
        TextDirection::Rtl => advance_x > NEGATIVE_SPACE_FACTOR * size_h,
        _ => advance_x < -NEGATIVE_SPACE_FACTOR * size_h,
    };
    if backward {
        return false;
    }
    if advance_y.abs() > VERTICAL_SHIFT_RATIO * height {
        return false;
    }
    // A pending whitespace glyph closer than NOT_A_SPACE_FACTOR is dropped
    // (resetLastChars) and the next glyph stays in the same chunk.  Between
    // that and the tracking-space window the whitespace keeps its own span,
    // so the chunk flushes.
    let pending_space = ws_before && advance_x > NOT_A_SPACE_FACTOR * size_h;
    if pending_space && advance_x <= TRACKING_SPACE_FACTOR * size_h {
        return false;
    }
    let gap = advance_x;
    if synthetic_spaces
        && gap > TRACKING_SPACE_FACTOR * size_h
        && gap <= SPACE_IN_FLOW_MAX_FACTOR * size_h
        && !glyph_starts_space
        && !anchor_ends_space
        && !trailing_space
    {
        *synthetic_space = true;
    }
    if std::env::var_os("TORCULAR_DEBUG_RUN").is_some() {
        eprintln!(
            "continue? g={glyph} anchor={anchor} axis={axis:?} gap={gap} adv_y={advance_y} size_h={size_h} height={height} synth={synthetic_spaces} ws_before={ws_before} gs={glyph_starts_space} ae={anchor_ends_space} ts={trailing_space} set={}",
            *synthetic_space
        );
    }
    gap <= SPACE_IN_FLOW_MAX_FACTOR * size_h
}

/// Magnitude of a matrix column; `hypot(a, 0)` is exactly `|a|`.
fn column_length(a: f64, b: f64) -> f64 {
    if b == 0.0 {
        a.abs()
    } else {
        a.hypot(b)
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
    // Most text is axis-aligned; avoid atan2 for those columns.
    if axis.1 == 0.0 && axis.0.is_finite() {
        return if axis.0 >= 0.0 { 0 } else { 180 };
    }
    if axis.0 == 0.0 && axis.1.is_finite() {
        return if axis.1 > 0.0 { 90 } else { -90 };
    }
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
fn run_visual_projection(run: &TextRun, axis: (f64, f64), table: &GlyphTable<'_>) -> i64 {
    run.glyphs()
        .filter_map(|index| table.glyphs.get(index).map(|glyph| (index, glyph)))
        .find(|(_, glyph)| !glyph.is_blank())
        .map_or_else(
            || axis_projection(run.origin, axis),
            |(index, _)| axis_projection(table.origin(index), axis),
        )
}

/// Direction of a text chunk from its first strong character (pdf.js
/// `bidi(text, -1)`); neutrals alone keep the run's fallback direction.
fn item_direction(text: &str, fallback: TextDirection) -> TextDirection {
    use unicode_bidi::{bidi_class, BidiClass};
    for ch in text.chars() {
        match bidi_class(ch) {
            BidiClass::R | BidiClass::AL => return TextDirection::Rtl,
            BidiClass::L => return TextDirection::Ltr,
            _ => {}
        }
    }
    fallback
}

/// Apply UAX#9 to a visual left-to-right line and return the logical text,
/// one resolved level per output character, and `order[output] = input`
/// character indices.
fn bidi_with_base(text: &str, rtl: bool) -> (String, Vec<u8>, Vec<usize>) {
    use unicode_bidi::{BidiInfo, Level};

    let chars: Vec<char> = text.chars().collect();
    let count = chars.len();
    if count == 0 {
        return (String::new(), Vec::new(), Vec::new());
    }
    let base = rtl.then_some(Level::rtl());
    let info = BidiInfo::new(text, base);
    let mut out = String::with_capacity(text.len());
    let mut out_levels = Vec::with_capacity(count);
    let mut out_order = Vec::with_capacity(count);
    for paragraph in &info.paragraphs {
        let start = text[..paragraph.range.start].chars().count();
        let end = start + text[paragraph.range.clone()].chars().count();
        if start == end {
            continue;
        }
        let all_levels = info.reordered_levels_per_char(paragraph, paragraph.range.clone());
        let levels = &all_levels[start..end];
        for index in BidiInfo::reorder_visual(levels) {
            out.push(chars[start + index]);
            out_levels.push(levels[index].number());
            out_order.push(start + index);
        }
    }
    (out, out_levels, out_order)
}

fn logical_line_text(text: String) -> String {
    // 兼容模式（pdfjs-bidi feature）：pdf.js 的遗留 bidi 算法逐位对齐
    // T1 文本 oracle；默认路径 = unicode_bidi 的现代 UAX#9。
    #[cfg(feature = "pdfjs-bidi")]
    {
        return crate::pdfjs_bidi::reorder(&text);
    }

    #[cfg(not(feature = "pdfjs-bidi"))]
    {
        use unicode_bidi::{bidi_class, BidiClass, BidiInfo};

        // ASCII has no right-to-left classes; skip the char table walk for
        // ordinary Latin runs.
        if text.is_ascii()
            || !text
                .chars()
                .any(|ch| matches!(bidi_class(ch), BidiClass::R | BidiClass::AL))
        {
            return text;
        }
        let bidi = BidiInfo::new(&text, None);
        bidi.paragraphs
            .iter()
            .map(|paragraph| bidi.reorder_line(paragraph, paragraph.range.clone()))
            .collect()
    }
}

fn build_lines(
    runs: Vec<TextRun>,
    table: &GlyphTable<'_>,
    build_line_text: bool,
) -> (Vec<Line>, Vec<TextRun>, Vec<u32>) {
    // pdf.js architecture (evaluator.js compareWithLastPosition + the four
    // appendEOL conditions): runs walk in PAINT ORDER; each run either
    // continues the current line or starts a new one, decided by jump
    // deltas from the last painted position — never by scanning all
    // lines.  This is the content-stream EOL alignment slice: line
    // boundaries come from the same jump conditions pdf.js uses to set
    // hasEOL, so line partitions match the text oracle by construction.
    const NEGATIVE_SPACE_MAX: f64 = 0.2; // evaluator.js:2550

    let mut lines: Vec<Line> = Vec::with_capacity(runs.len() / 2 + 1);
    let mut all_runs: Vec<TextRun> = Vec::with_capacity(runs.len());
    let mut all_mcids: Vec<u32> = Vec::new();
    let mut current: Option<Line> = None;
    // A whitespace/format-mark run was skipped on the current line: the
    // next run that continues this line joins with a word space.
    let mut ws_pending = false;

    for run in runs {
        let axis = run_axis(&run);
        let baseline = axis_baseline(run.origin, axis);
        let bbox = run_bbox(&run, table);

        // pdf.js buildTextContentItem: invisible format marks are dropped
        // outright (evaluator.js:3018) and whitespace glyphs only move the
        // cursor (:3033-3049) — neither updates prevTransform, so a
        // literal \n or \r painted at an unrelated position never breaks
        // a line.  A run made entirely of such glyphs is walk-invisible.
        if run_invisible(&run, table) {
            ws_pending = true;
            continue;
        }

        // Rotated runs walk the same way: pdf.js's chunk conditions are
        // axis-agnostic (compareWithLastPosition rotates into text space)
        // and its rotated-line grouping chains items on the axis — a
        // chunk split at a wide forward gap stays the same line.

        let decision = match &mut current {
            None => LineDecision::StartNewLine,
            Some(line) => {
                let last_index = line.run_start as usize + line.run_len as usize - 1;
                let last = &all_runs[last_index];
                // An orientation change between runs starts a new line:
                // pdf.js's cross-rotation compares mix frames and flush,
                // and its line grouping separates items by rounded axis.
                if run.orientation != last.orientation {
                    LineDecision::StartNewLine
                } else {
                    let last_axis = run_axis(last);
                    let last_end = run_anchor(last, table);
                    let delta_along = ((run.origin.x - last_end.x) as f64 * last_axis.0
                        + (run.origin.y - last_end.y) as f64 * last_axis.1)
                        as Coord;
                    let delta_perp_raw = ((run.origin.x - last.origin.x) as f64 * (-last_axis.1)
                        + (run.origin.y - last.origin.y) as f64 * last_axis.0)
                        as Coord;
                    // textRise correction (pdf.js evaluator.js:2927-2934): the
                    // rise change between objects contributes to the raw
                    // perpendicular jump but is not line movement.  pdf.js
                    // applies the correction ONLY in the |advanceYCorrected| >
                    // height branch — the backward-jump branch tests the RAW
                    // advanceY (:2913), rise baked into both transforms.
                    let delta_perp = delta_perp_raw - (run.rise - last.rise);
                    // All three thresholds come from the CURRENT chunk's
                    // transform, set once at chunk init from its first glyph
                    // (evaluator.js ensureTextContentItem): height =
                    // hypot(trm[2], trm[3]), the horizontal scale =
                    // hypot(trm[0], trm[1]) — never from the incoming glyph.
                    let (size_h, height) = last
                        .glyphs()
                        .rev()
                        .find_map(|index| table.glyphs.get(index).filter(|g| !g.is_invisible()))
                        .map(|g| {
                            let style = &table.styles[g.style as usize];
                            (style.size_h().max(1_000.0), style.size_v().max(1_000.0))
                        })
                        .unwrap_or_else(|| {
                            let s = last.font_size.abs().max(1_000) as f64;
                            (s, s)
                        });

                    // The oracle repairs pdf.js's hasEOL omissions between
                    // two text objects with different baselines, capping the
                    // window at 12pt so large display type does not swallow
                    // small baseline jumps (text-run-diff pdfjs_lines: |dy| >
                    // max(2, min(size, 12))).
                    let baseline_jump = 2_000_000i64.max((height as i64).min(12 * 1_000_000));
                    // pdf.js horizontal branch (evaluator.js:2905-2945):
                    if delta_perp_raw.abs() > baseline_jump {
                        // Baseline change past the repair window.
                        LineDecision::StartNewLine
                    } else if run.orientation != 0 && delta_perp_raw.abs() > 4 * 1_000_000 {
                        // The oracle's rotated grouping chains items on one
                        // axis within a 4pt perpendicular baseline tolerance
                        // (text-run-diff pdfjs_rotated_lines); a wider jump is
                        // a second parallel row (issue9949: two 10-degree rows
                        // 10pt apart stay separate groups).
                        LineDecision::StartNewLine
                    } else if delta_along < -(NEGATIVE_SPACE_MAX * size_h) as Coord
                        && delta_perp_raw.abs() > (height / 2.0) as Coord
                    {
                        // Jumped left beyond a word boundary AND half a line
                        // height away: EOL.
                        LineDecision::StartNewLine
                    } else if delta_perp.abs() > height as Coord {
                        // Jumped more than one rise-corrected line height.
                        // Equal row spacing (leading == font size) stays: pdf.js
                        // splits such rows only when its raw-float |advanceY|
                        // exceeds height by an accumulation epsilon
                        // (issue11913's 9.6032-on-9.6032 header rows), which
                        // micro-point geometry cannot reproduce — the fixture is
                        // registered.
                        LineDecision::StartNewLine
                    } else {
                        // Thin gaps, backward jumps and flow spaces all stay in
                        // the current line (pdf.js flushes the item but the line
                        // continues); the synthetic-space window applies at join
                        // time.
                        LineDecision::ContinueLine
                    }
                }
            }
        };

        match decision {
            LineDecision::ContinueLine => {
                let line = current.as_mut().expect("continue with no line");
                line.bbox = line.bbox.union(bbox);
                line.run_len += 1;
                let mut run = run;
                run.pending_space = ws_pending;
                all_runs.push(run);
                ws_pending = false;
            }
            LineDecision::StartNewLine => {
                // The pending space dies at an EOL (pdf.js appendEOL
                // resets the last-char memory).
                ws_pending = false;
                if let Some(line) = current.take() {
                    lines.push(line);
                }
                let orientation = run.orientation;
                let run_start = all_runs.len() as u32;
                let mut run = run;
                run.pending_space = false;
                all_runs.push(run);
                current = Some(Line {
                    baseline,
                    orientation,
                    bbox,
                    run_start,
                    run_len: 1,
                    mcid_start: 0,
                    mcid_len: 0,
                    text: String::new(),
                });
            }
        }
    }
    if let Some(line) = current.take() {
        lines.push(line);
    }

    // No geometric post-split or post-merge: pdf.js partitions lines by
    // hasEOL alone
    // (evaluator.js appendEOL, four jump conditions above).  A page-level
    // gutter histogram splits sparse form rows at their label gaps — the
    // oracle keeps such rows whole, so the geometric split diverges by
    // construction.

    // Finalize: mcids follow run order; text joins runs in line order.
    for line in &mut lines {
        // The oracle's line text orders pdf.js items along the line axis
        // (they arrive in content-operator order, which form pages
        // scramble); order the runs the same way.  The key is the first
        // painted glyph — a leading space's origin can belong to an
        // overlapping copy — and the sort is stable, keeping paint order
        // for equal projections.
        let start = line.run_start as usize;
        let end = start + line.run_len as usize;
        let line_runs = &mut all_runs[start..end];
        let axis = run_axis(line_runs.first().expect("line holds runs"));
        line_runs.sort_by(|a, b| {
            run_visual_projection(a, axis, table).cmp(&run_visual_projection(b, axis, table))
        });
        let mcid_start = all_mcids.len();
        for id in line_runs.iter().filter_map(|run| run.mcid) {
            if !all_mcids[mcid_start..].contains(&id) {
                all_mcids.push(id);
            }
        }
        line.mcid_start = mcid_start as u32;
        line.mcid_len = (all_mcids.len() - mcid_start) as u32;
        if build_line_text {
            let visual = join_runs_with_spaces(line_runs, table);
            line.text = logical_line_text(visual);
        }
    }

    (lines, all_runs, all_mcids)
}

#[derive(Clone, Copy, PartialEq)]
enum LineDecision {
    ContinueLine,
    StartNewLine,
}

/// Whitespace and invisible format marks never participate in the line
/// walk: pdf.js drops format marks outright (evaluator.js:3018) and turns
/// whitespace into cursor movement (:3033-3049) — JS `\s` plus the full
/// Unicode Cf (format) category that pdf.js's SpecialCharRegExp routes to
/// format marks (generated from Unicode 15; 21 ranges).
fn invisible_char(ch: char) -> bool {
    if ch.is_ascii() {
        return ch.is_ascii_whitespace();
    }
    ch.is_whitespace()
        || matches!(ch, '\u{00ad}' | '\u{0600}'..='\u{0605}' | '\u{061c}' | '\u{06dd}' | '\u{070f}' | '\u{0890}'..='\u{0891}' | '\u{08e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
}

fn walk_invisible(text: &str) -> bool {
    // Every ASCII character is visible except the whitespace set, which is
    // word-for-word the same as `char::is_whitespace` there.
    if text.is_ascii() {
        return text.bytes().all(|byte| byte.is_ascii_whitespace());
    }
    text.chars().all(invisible_char)
}

/// `text.starts_with(char::is_whitespace)` with an ASCII byte fast path.
fn starts_with_whitespace(text: &str) -> bool {
    match text.as_bytes().first() {
        Some(byte) if byte.is_ascii() => byte.is_ascii_whitespace(),
        Some(_) => text.chars().next().is_some_and(char::is_whitespace),
        None => false,
    }
}

/// `text.ends_with(char::is_whitespace)` with an ASCII byte fast path.
fn ends_with_whitespace(text: &str) -> bool {
    match text.as_bytes().last() {
        Some(byte) if byte.is_ascii() => byte.is_ascii_whitespace(),
        Some(_) => text.chars().next_back().is_some_and(char::is_whitespace),
        None => false,
    }
}

fn build_blocks(lines: Vec<Line>, mcids: &[u32]) -> Vec<Block> {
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
            if mcids_disjoint(line_mcids(last, mcids), line_mcids(&line, mcids)) {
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

fn line_mcids<'a>(line: &Line, mcids: &'a [u32]) -> &'a [u32] {
    let start = line.mcid_start as usize;
    &mcids[start..start + line.mcid_len as usize]
}

/// True when two mcid sets are both non-empty and share no id: the lines
/// belong to different structure elements, which are block boundaries.
fn mcids_disjoint(a: &[u32], b: &[u32]) -> bool {
    !a.is_empty() && !b.is_empty() && a.iter().all(|id| !b.contains(id))
}

/// Joins run texts, inserting a space where the gap between a run's end
/// and the next run's start is word-sized.  Producers often paint words as
/// separate text operations positioned after an explicit gap with no space
/// glyph; pdf.js and pdfium both surface a synthetic space there, and
/// search needs it ("Descriptors" "D.3.4" must match "Descriptors D.3.4").
/// Runs chain without a gap when painted continuously, so this adds
/// nothing for ordinary text; very large gaps are layout joins (column
/// continuations), not missing spaces, and stay unspaced.
fn join_runs_with_spaces(runs: &[TextRun], table: &GlyphTable<'_>) -> String {
    let texts: Vec<String> = runs.iter().map(|run| run.text.clone()).collect();
    join_run_texts(runs, table, &texts)
}

/// The same join, with precomputed per-run texts (the translation IR feeds
/// deduplicated run text through this).
pub fn join_run_texts(runs: &[TextRun], table: &GlyphTable<'_>, texts: &[String]) -> String {
    let mut text = String::with_capacity(runs.iter().map(|run| run.text.len() + 1).sum::<usize>());
    for (index, run) in runs.iter().enumerate() {
        let current = texts.get(index).map_or("", String::as_str);
        if index > 0 {
            let previous = &runs[index - 1];
            let previous_text = texts.get(index - 1).map_or("", String::as_str);
            let size = run.font_size.max(previous.font_size);
            let end = run_anchor(previous, table).x;
            let gap = run.origin.x - end;
            // pdf.js surfaces a word space for EVERY forward gap past
            // 0.102 x font size: gaps inside the window push a fake space
            // into the chunk str (addFakeSpaces), gaps past the window
            // flush the chunk and push a standalone whitespace item — the
            // oracle's x-sorted item join carries both.  issue3205r's math
            // fragments ('D = log c') and issue19971's bullet gap (0.14 x
            // size) both come from this.
            let bounded = gap > (size as f64 * 0.102) as Coord;
            let ends_space = ends_with_whitespace(previous_text);
            let starts_space = starts_with_whitespace(current);
            if bounded && !ends_space && !starts_space && !text.ends_with(' ') {
                text.push(' ');
            }
        }
        // A skipped walk-invisible run left a space pending (pdf.js
        // saveLastChar converts the consumed whitespace when text resumes).
        if run.pending_space && !text.is_empty() && !text.ends_with(' ') {
            text.push(' ');
        }
        text.push_str(current);
    }
    text
}

/// Per-run texts with pdfium's seven-glyph overlap dedup applied across the
/// line: shadow text and faux bold paint the same source char code at the
/// same origin, and the translation IR must not show those repeats.  Runs
/// whose text does not map one char per glyph keep their text unchanged and
/// reset the window.  Mirrors the text page's finish_line rule (same char
/// code, same font, < 0.07 em apart, non-zero advance).
pub fn dedup_run_texts(runs: &[TextRun], table: &GlyphTable<'_>) -> Vec<String> {
    let mut recent: Vec<(u32, char, FontId, Point, (Coord, Coord))> = Vec::with_capacity(7);
    let mut out = Vec::with_capacity(runs.len());
    for run in runs {
        let chars: Vec<char> = run.text.chars().collect();
        if chars.len() != run.glyph_len as usize {
            out.push(run.text.clone());
            recent.clear();
            continue;
        }
        let mut text = String::with_capacity(run.text.len());
        for (offset, ch) in chars.iter().enumerate() {
            let glyph = run.glyph_start as usize + offset;
            if glyph >= table.len() {
                text.push(*ch);
                continue;
            }
            let style = table.style(glyph);
            let advance = table.advance(glyph);
            let origin = table.origin(glyph);
            let code = table.char_code(glyph);
            let duplicate = (advance.x != 0 || advance.y != 0)
                && recent.iter().any(
                    |&(recent_code, recent_char, recent_font, recent_origin, recent_advance)| {
                        (if code != 0 && recent_code != 0 {
                            code == recent_code
                        } else {
                            recent_char == *ch
                        }) && recent_font == style.font
                            && recent_advance == (advance.x, advance.y)
                            && ((recent_origin.x - origin.x).abs() as f64) < 0.07 * style.size_h()
                            && ((recent_origin.y - origin.y).abs() as f64) < 0.07 * style.size_h()
                    },
                );
            if duplicate {
                continue;
            }
            text.push(*ch);
            recent.push((code, *ch, style.font, origin, (advance.x, advance.y)));
            if recent.len() > 7 {
                recent.remove(0);
            }
        }
        out.push(text);
    }
    out
}

fn run_anchor(run: &TextRun, table: &GlyphTable<'_>) -> Point {
    run.glyphs()
        .rev()
        .find_map(|index| {
            let glyph = table.glyphs.get(index)?;
            (!glyph.is_invisible()).then(|| {
                let origin = table.origin(index);
                let pen = table.pen(index);
                Point::new(origin.x + pen.x, origin.y + pen.y)
            })
        })
        .unwrap_or_else(|| Point::new(run.origin.x + run.advance.x, run.origin.y + run.advance.y))
}

fn run_bbox(run: &TextRun, table: &GlyphTable<'_>) -> Rect {
    let mut bbox = Rect::ZERO;
    let mut first = true;
    for index in run.glyphs() {
        if table.glyphs.get(index).is_some() {
            bbox = if first {
                first = false;
                table.bbox_tight(index)
            } else {
                bbox.union(table.bbox_tight(index))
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
    fn line_mcid_is_only_set_for_one_distinct_id() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let line = |mcid_start, mcid_len| Line {
            baseline: 0,
            orientation: 0,
            bbox: Rect::ZERO,
            run_start: 0,
            run_len: 1,
            mcid_start,
            mcid_len,
            text: String::new(),
        };
        page.mcids = vec![7, 7, 9];
        assert_eq!(page.line_mcid(&line(0, 0)), None, "untagged line");
        assert_eq!(page.line_mcid(&line(0, 2)), Some(7), "one distinct id");
        assert_eq!(page.line_mcid(&line(0, 3)), None, "two distinct ids");
        assert_eq!(page.line_mcid(&line(2, 2)), None, "out-of-range slice");
    }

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
            fill_rgb: [0, 0, 0],
            text: GlyphText::id(test_intern_text(text)),
            text_object: 1,
            mcid: NO_MCID,
            marked: 0,
            font: test_intern_font("F1"),
            font_size: 12 * MICRO_POINTS_PER_POINT,
            tfs: 12 * MICRO_POINTS_PER_POINT,
            origin: Point::new(x, y),
            advance: Point::new(advance, 0),
            pen: Point::new(advance, 0),
            shift: Point::ZERO,
            rise: 0,
            trm: [
                12 * MICRO_POINTS_PER_POINT,
                0,
                0,
                12 * MICRO_POINTS_PER_POINT,
            ],
            bbox_tight: Rect::new(
                x,
                y - 2 * MICRO_POINTS_PER_POINT,
                x + advance,
                y + 8 * MICRO_POINTS_PER_POINT,
            ),
            dir: TextDirection::Ltr,
            vertical: false,
            flags: GlyphFlags::default(),
        }
    }

    fn vertical_glyph(text: &str, x: i64, y: i64) -> Glyph {
        let advance = 7 * MICRO_POINTS_PER_POINT;
        let mut glyph = glyph(text, x, y);
        glyph.advance = Point::new(0, -advance);
        glyph.pen = Point::new(0, -advance);
        glyph.vertical = true;
        glyph.bbox_tight = Rect::new(
            x - 2 * MICRO_POINTS_PER_POINT,
            y - advance,
            x + 8 * MICRO_POINTS_PER_POINT,
            y,
        );
        glyph
    }

    #[test]
    fn disjoint_marked_content_ids_split_blocks() {
        // Two lines close enough to merge geometrically, but tagged as
        // different structure elements (a heading above its paragraph): the
        // structure boundary wins and each becomes its own block.
        let m = MICRO_POINTS_PER_POINT;
        let mut heading = glyph("Heading", 100 * m, 300 * m);
        heading.set_mcid(Some(0));
        let mut body = glyph("Body text runs here", 100 * m, 282 * m);
        body.set_mcid(Some(1));
        let mut page = LayoutPage::new(0, Default::default());
        page.set_glyphs(vec![heading, body]);
        page.group();
        assert_eq!(page.blocks.len(), 2, "the structure boundary splits blocks");
        assert_eq!(page.line_mcids(&page.blocks[0].lines[0]), &[0]);
        assert_eq!(page.line_mcids(&page.blocks[1].lines[0]), &[1]);
    }

    #[test]
    fn a_structure_boundary_splits_runs_but_keeps_the_line() {
        // Same style, same advance chain, different marked-content ids: the
        // run splits at the structure boundary while the line keeps both
        // parts and carries both ids for the structure-tree join.
        let m = MICRO_POINTS_PER_POINT;
        let mut first = glyph("A", 100 * m, 200 * m);
        first.set_mcid(Some(0));
        let mut second = glyph("B", 107 * m, 200 * m);
        second.set_mcid(Some(1));
        let mut page = LayoutPage::new(0, Default::default());
        page.set_glyphs(vec![first, second]);
        page.group();
        assert_eq!(page.blocks.len(), 1, "one block across the boundary");
        let lines = &page.blocks[0].lines;
        let runs = page.line_runs(&lines[0]);
        assert_eq!(lines.len(), 1, "one line across the boundary");
        assert_eq!(runs.len(), 2, "the boundary splits the run");
        assert_eq!(runs[0].mcid, Some(0));
        assert_eq!(runs[1].mcid, Some(1));
        assert_eq!(page.line_mcids(&lines[0]), &[0, 1]);
    }

    fn rotated_glyph(text: &str, x: i64, y: i64, orientation: (i64, i64)) -> Glyph {
        let mut glyph = glyph(text, x, y);
        let (a, b) = orientation;
        glyph.trm = [
            a * MICRO_POINTS_PER_POINT,
            b * MICRO_POINTS_PER_POINT,
            -b * MICRO_POINTS_PER_POINT,
            a * MICRO_POINTS_PER_POINT,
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
        page.set_glyphs(vec![
            rotated_glyph("A", 100 * m, 100 * m, (0, 1)),
            rotated_glyph("B", 100 * m, 107 * m, (0, 1)),
        ]);
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 1);
        let line = &page.blocks[0].lines[0];
        assert_eq!(line.orientation, 90);
        // The 7pt forward jump passes the 0.6 x size window of the
        // synthetic 1pt-scale transform, so the run splits — pdf.js's
        // addFakeSpaces out-of-window flush — but the line keeps both
        // runs (no EOL fired).
        let text: String = page
            .line_runs(line)
            .iter()
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(text, "AB");
    }

    #[test]
    fn vertical_runs_are_ordered_top_to_bottom() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.set_glyphs(vec![
            vertical_glyph("H", 100 * m, 200 * m),
            vertical_glyph("e", 100 * m, 193 * m),
            vertical_glyph("l", 100 * m, 186 * m),
        ]);
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 1);
        assert_eq!(page.line_runs(&page.blocks[0].lines[0])[0].text, "Hel");
    }

    fn glyph_at_size(text: &str, x: i64, y: i64, size: i64) -> Glyph {
        let m = MICRO_POINTS_PER_POINT;
        let mut glyph = glyph(text, x, y);
        let advance = text.chars().count() as i64 * 7 * m;
        glyph.font_size = size * m;
        glyph.tfs = size * m;
        glyph.advance = Point::new(advance, 0);
        glyph.trm = [size * m, 0, 0, size * m];
        glyph.bbox_tight = Rect::new(x, y - 2 * m, x + advance, y + 8 * m);
        glyph
    }

    #[test]
    fn raised_superscript_joins_the_surrounding_line() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let mut mark = glyph_at_size("®", 135 * m, 205 * m, 6);
        // The producer positions the period right after the mark's
        // advance; a wider mark advance would paint the period backward,
        // which is the raw-advanceY EOL branch even for pdf.js.
        mark.advance = Point::new(3 * m, 0);
        mark.pen = Point::new(3 * m, 0);
        page.set_glyphs(vec![
            glyph_at_size("Adobe", 100 * m, 200 * m, 12),
            mark,
            glyph_at_size(".", 138 * m, 200 * m, 12),
        ]);
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 1);
        let text: String = page
            .line_runs(&page.blocks[0].lines[0])
            .iter()
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(text, "Adobe®.");
    }

    #[test]
    fn text_items_keep_a_slanted_matrix() {
        let m = MICRO_POINTS_PER_POINT;
        let mut slanted = glyph_at_size("Hi", 100 * m, 200 * m, 12);
        slanted.trm = [12 * m, 36 * m / 10, 0, 12 * m];
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![slanted]);
        page.group();

        let items = page.text_items();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert!((item.matrix[0] - 12.0).abs() < 1e-9);
        assert!((item.matrix[1] - 3.6).abs() < 1e-9);
        assert!((item.angle_deg - 3.6f64.atan2(12.0).to_degrees()).abs() < 1e-9);
        assert!(!item.vertical);
        assert_eq!(item.text, "Hi");
    }

    #[test]
    fn text_items_keep_mixed_horizontal_and_vertical_runs() {
        let m = MICRO_POINTS_PER_POINT;
        let horizontal = glyph_at_size("A", 100 * m, 200 * m, 12);
        let mut vertical = glyph_at_size("V", 200 * m, 200 * m, 12);
        vertical.vertical = true;
        vertical.trm = [0, 12 * m, -12 * m, 0];
        vertical.advance = Point::new(0, -12 * m);
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![horizontal, vertical]);
        page.group();

        let items = page.text_items();
        assert_eq!(items.len(), 2);
        let horizontal = items.iter().find(|item| !item.vertical).unwrap();
        let vertical = items.iter().find(|item| item.vertical).unwrap();
        assert!((horizontal.angle_deg - 0.0).abs() < 1e-9);
        assert!((vertical.angle_deg - 90.0).abs() < 1e-9);
        assert_eq!(horizontal.text, "A");
        assert_eq!(vertical.text, "V");
    }

    #[test]
    fn text_items_merge_consecutive_show_operations() {
        // pdf.js keeps one text chunk across consecutive Tj/TJ in the same
        // style; pdfium's text page groups per show object.  The item layer
        // follows pdf.js.
        let m = MICRO_POINTS_PER_POINT;
        let mut first = glyph_at_size("A", 50 * m, 200 * m, 12);
        first.text_object = 1;
        let mut second = glyph_at_size("B", 57 * m, 200 * m, 12);
        second.text_object = 2;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![first, second]);
        page.group();

        let items = page.text_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "AB");
        assert_eq!(items[0].glyph_len, 2);
    }

    #[test]
    fn item_gap_uses_each_glyph_own_transform() {
        // pdf.js compareWithLastPosition applies the inverse of each glyph's
        // transform before comparing positions.  Two glyphs on the same
        // baseline with opposite shear project to very different local
        // positions, so the chunk flushes; equal shear keeps it.
        let m = MICRO_POINTS_PER_POINT;
        let mut first = glyph_at_size("A", 50 * m, 200 * m, 12);
        first.trm = [12 * m, 0, -6 * m, 12 * m];
        let mut second = glyph_at_size("A", 57 * m, 200 * m, 12);
        second.trm = [12 * m, 0, 6 * m, 12 * m];
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![first, second.clone()]);
        page.group();
        assert_eq!(page.text_items().len(), 2);

        let mut third = glyph_at_size("A", 64 * m, 200 * m, 12);
        third.trm = [12 * m, 0, 6 * m, 12 * m];
        let mut same = LayoutPage::new(1, PageBox::default());
        same.set_glyphs(vec![second, third]);
        same.group();
        assert_eq!(same.text_items().len(), 1);
    }

    #[test]
    fn item_gap_inside_the_space_in_flow_window_adds_a_space() {
        // pdf.js SPACE_IN_FLOW window: a gap in (0.102 em, 0.6 em] joins the
        // chunk with one space (evaluator.js:2523-2565, addFakeSpaces).
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![
            glyph_at_size("A", 50 * m, 200 * m, 12),
            glyph_at_size("B", 62 * m, 200 * m, 12),
        ]);
        page.group();

        let items = page.text_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "A B");
    }

    #[test]
    fn item_gap_beyond_the_space_in_flow_window_splits() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![
            glyph_at_size("A", 50 * m, 200 * m, 12),
            glyph_at_size("B", 65 * m, 200 * m, 12),
        ]);
        page.group();

        let items = page.text_items();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].text, "A");
        assert_eq!(items[1].text, "B");
    }

    #[test]
    fn item_gap_at_the_window_boundary_follows_pdfjs_float_math() {
        // pdf.js multiplies the font size by 0.6 in f64: 0.6 * 12 is
        // 7.199999999999999, so a 7.2 pt gap is already outside the window,
        // while 0.6 * 10 is 6.0 and a 6.0 pt gap stays inside.
        let m = MICRO_POINTS_PER_POINT;
        let mut split = LayoutPage::new(1, PageBox::default());
        split.set_glyphs(vec![
            glyph_at_size("A", 50 * m, 200 * m, 12),
            glyph_at_size("B", 64 * m + 200_000, 200 * m, 12),
        ]);
        split.group();
        assert_eq!(split.text_items().len(), 2);

        let mut joined = LayoutPage::new(1, PageBox::default());
        joined.set_glyphs(vec![
            glyph_at_size("A", 50 * m, 200 * m, 10),
            glyph_at_size("B", 63 * m, 200 * m, 10),
        ]);
        joined.group();
        assert_eq!(joined.text_items().len(), 1);
    }

    #[test]
    fn text_items_split_at_marked_content_boundaries() {
        // pdf.js flushes its text chunk at every BMC/BDC/EMC, including
        // blocks without an MCID (octest.pdf: two /OC BDC sections).
        let m = MICRO_POINTS_PER_POINT;
        let mut first = glyph_at_size("A", 50 * m, 200 * m, 12);
        first.marked = 1;
        let mut second = glyph_at_size("B", 57 * m, 200 * m, 12);
        second.marked = 2;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![first, second]);
        page.group();

        let items = page.text_items();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].text, "A");
        assert_eq!(items[1].text, "B");
    }

    #[test]
    fn text_items_do_not_split_on_neutral_direction() {
        // The space between two RTL words is a neutral character whose own
        // direction is LTR; it must not start a new item.
        let m = MICRO_POINTS_PER_POINT;
        let first = glyph_at_size("A", 50 * m, 200 * m, 12);
        let mut second = glyph_at_size("B", 57 * m, 200 * m, 12);
        second.dir = TextDirection::Rtl;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![first, second]);
        page.group();

        assert_eq!(page.text_items().len(), 1);
    }

    #[test]
    fn item_direction_uses_the_first_strong_character() {
        assert_eq!(
            item_direction("123", TextDirection::Ltr),
            TextDirection::Ltr
        );
        assert_eq!(
            item_direction("123 \u{0627}", TextDirection::Ltr),
            TextDirection::Rtl
        );
    }

    fn assert_span_coverage(line: &TextItemLine) {
        let mut start = 0u32;
        for span in &line.spans {
            assert_eq!(span.start, start, "spans must be contiguous");
            assert!(span.end > span.start, "empty span");
            start = span.end;
        }
        assert_eq!(start as usize, line.text.chars().count());
        assert_eq!(line.levels.len(), line.text.chars().count());
    }

    #[test]
    fn text_item_lines_split_a_column_gap() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![
            glyph_at_size("A", 50 * m, 200 * m, 12),
            glyph_at_size("B", 62 * m, 200 * m, 12),
            glyph_at_size("C", 300 * m, 200 * m, 12),
        ]);
        page.group();
        let lines = page.text_item_lines_with_gap(1.5);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "A B");
        assert_eq!(lines[1].text, "C");
    }

    #[test]
    fn eol_follows_the_next_item_baseline() {
        let m = MICRO_POINTS_PER_POINT;
        let first = glyph_at_size("A", 50 * m, 200 * m, 12);
        let second = glyph_at_size("B", 50 * m, 220 * m, 12);
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![first, second]);
        page.group();
        let lines = page.text_item_lines();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "A");
        assert_eq!(lines[1].text, "B");
    }

    #[test]
    fn text_item_lines_order_rtl_items_right_to_left() {
        let m = MICRO_POINTS_PER_POINT;
        let mut right = glyph_at_size("ا", 112 * m, 200 * m, 12);
        right.text_object = 1;
        let mut left = glyph_at_size("ب", 100 * m, 200 * m, 12);
        left.text_object = 2;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![right, left]);
        page.group();

        let lines = page.text_item_lines();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].items.len(), 2, "two item spans must survive");
        assert!(lines[0].rtl, "line should be RTL");
        assert_eq!(lines[0].text, "اب", "RTL items must be in logical order");
        assert_eq!(lines[0].levels, vec![1, 1], "one level per character");
        assert_span_coverage(&lines[0]);
        // The line origin is the logical start (right edge) and the advance
        // runs leftward.
        assert!(lines[0].advance[0] < 0.0, "advance={:?}", lines[0].advance);
    }

    #[test]
    fn synthetic_space_survives_a_run_split() {
        let m = MICRO_POINTS_PER_POINT;
        let mut first = glyph_at_size(">>", 100 * m, 200 * m, 12);
        first.text_object = 1;
        let mut second = glyph_at_size("endobj", 114 * m, 200 * m, 12);
        second.text_object = 2;
        second.flags.set_synthetic_space_before(true);
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![first, second]);
        page.group();
        let lines = page.text_item_lines();
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].text.contains('>') && lines[0].text.contains("endobj"),
            "text={:?}",
            lines[0].text
        );
        assert!(
            lines[0].text.contains(" >>") || lines[0].text.contains(">> "),
            "synthetic space missing: {:?}",
            lines[0].text
        );
    }

    #[test]
    fn text_item_lines_reverse_embedded_rtl_items() {
        let m = MICRO_POINTS_PER_POINT;
        let mut latin = glyph_at_size("A", 100 * m, 200 * m, 12);
        latin.text_object = 0;
        let mut beh = glyph_at_size("ب", 112 * m, 200 * m, 12);
        beh.text_object = 1;
        let mut alef = glyph_at_size("ا", 124 * m, 200 * m, 12);
        alef.text_object = 2;
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![latin, beh, alef]);
        page.group();
        let lines = page.text_item_lines();
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].rtl);
        let logical: String = lines[0]
            .text
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert_eq!(logical, "Aاب", "logical order, not paint order");
        let levels: Vec<u8> = lines[0]
            .text
            .chars()
            .zip(&lines[0].levels)
            .filter(|(ch, _)| !ch.is_whitespace())
            .map(|(_, level)| *level)
            .collect();
        assert_eq!(
            levels,
            vec![0, 1, 1],
            "levels follow the logical text, not the item list"
        );
        assert_span_coverage(&lines[0]);
    }

    #[test]
    fn text_item_lines_keep_mixed_modes_separate() {
        let m = MICRO_POINTS_PER_POINT;
        let mut vertical = glyph_at_size("V", 200 * m, 200 * m, 12);
        vertical.vertical = true;
        vertical.trm = [0, 12 * m, -12 * m, 0];
        vertical.advance = Point::new(0, -12 * m);
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![glyph_at_size("A", 100 * m, 200 * m, 12), vertical]);
        page.group();
        let lines = page.text_item_lines();
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().any(|line| line.vertical && line.text == "V"));
        assert!(lines.iter().any(|line| !line.vertical && line.text == "A"));
    }

    #[test]
    fn text_item_lines_keep_the_slanted_angle() {
        let m = MICRO_POINTS_PER_POINT;
        let mut slanted = glyph_at_size("S", 100 * m, 200 * m, 12);
        slanted.trm = [12 * m, 36 * m / 10, 0, 12 * m];
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![slanted]);
        page.group();
        let lines = page.text_item_lines();
        assert_eq!(lines.len(), 1);
        assert!(
            (lines[0].angle_deg - 16.0).abs() <= 1.0,
            "angle={}",
            lines[0].angle_deg
        );
    }

    #[test]
    fn equal_size_text_on_the_next_table_row_stays_separate() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let mut second_row = glyph_at_size("XXXX", 105 * m, 206 * m, 8);
        second_row.text_object = 2;
        page.set_glyphs(vec![glyph_at_size("2.", 100 * m, 200 * m, 8), second_row]);
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 2);
    }

    #[test]
    fn distant_small_text_stays_separate() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.set_glyphs(vec![
            glyph_at_size("cell", 100 * m, 200 * m, 8),
            glyph_at_size("1", 105 * m, 210 * m, 6),
        ]);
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
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(glyphs);
        let table = page.table();
        let run = TextRun {
            fill_rgb: [0, 0, 0],
            text: " A".to_string(),
            font_id: 0,
            font: "F1".into(),
            font_size: 12 * m,
            tfs: 12 * m,
            italic_angle_mdeg: 0,
            text_object: 1,
            show_object: 1,
            band_top: 8 * m,
            band_bottom: -2 * m,
            mcid: None,
            marked: 0,
            origin: Point::new(100 * m, 200 * m),
            advance: Point::new(57 * m, 0),
            dir: TextDirection::Ltr,
            vertical: false,
            rise: 0,
            orientation: 0,
            glyph_start: 0,
            glyph_len: 2,
            pending_space: false,
            spaces: [0; 2],
            compact: false,
        };
        let other = TextRun {
            text: "B".to_string(),
            origin: Point::new(130 * m, 200 * m),
            advance: Point::new(7 * m, 0),
            glyph_start: 2,
            glyph_len: 1,
            ..run.clone()
        };

        assert!(
            run_visual_projection(&run, (1.0, 0.0), &table)
                > run_visual_projection(&other, (1.0, 0.0), &table)
        );
    }

    #[test]
    fn scaled_single_characters_in_one_text_object_share_a_line() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.set_glyphs(vec![
            glyph_at_size("A", 100 * m, 200 * m, 10),
            glyph_at_size("A", 130 * m, 205 * m, 14),
        ]);
        page.group();

        let line_count: usize = page.blocks.iter().map(|block| block.lines.len()).sum();
        assert_eq!(line_count, 1);
    }

    #[test]
    fn rotated_labels_follow_the_chunk_conditions() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        // Forward jumps along the 90-degree axis chain into one chunk —
        // pdf.js's compareWithLastPosition only flushes on backward jumps,
        // perpendicular shifts past VERTICAL_SHIFT_RATIO, and EOLs.
        page.set_glyphs(vec![
            rotated_glyph("A", 100 * m, 100 * m, (0, 1)),
            rotated_glyph("B", 100 * m, 200 * m, (0, 1)),
        ]);
        page.group();

        let line_count: usize = page.blocks.iter().map(|block| block.lines.len()).sum();
        assert_eq!(line_count, 1, "forward-axis jumps stay one line");

        // A perpendicular jump past 0.25 x height flushes the chunk.
        let mut page = LayoutPage::new(1, PageBox::default());
        page.set_glyphs(vec![
            rotated_glyph("A", 100 * m, 100 * m, (0, 1)),
            rotated_glyph("B", 110 * m, 200 * m, (0, 1)),
        ]);
        page.group();

        let line_count: usize = page.blocks.iter().map(|block| block.lines.len()).sum();
        assert_eq!(line_count, 2, "perpendicular shift splits the chunk");
    }

    #[test]
    fn visual_rtl_text_is_reordered_to_logical_order() {
        assert_eq!(logical_line_text("םולש".to_string()), "שלום");
        assert_eq!(logical_line_text("abc".to_string()), "abc");
    }

    #[test]
    fn bidi_levels_are_one_per_character() {
        for text in ["abc", "اب", "Aاب", "123 ا 456"] {
            let (logical, levels, order) = bidi_with_base(text, false);
            assert_eq!(levels.len(), logical.chars().count(), "{text:?}");
            assert_eq!(order.len(), logical.chars().count(), "{text:?}");
            let mut sorted = order;
            sorted.sort_unstable();
            assert_eq!(sorted, (0..logical.chars().count()).collect::<Vec<_>>());
        }
        assert_eq!(bidi_with_base("abc", false).0, "abc");
    }

    #[test]
    fn duplicate_paint_is_flagged_but_both_copies_stay() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let first = glyph_at_size("A", 100 * m, 200 * m, 12);
        let mut second = glyph_at_size("A", 100 * m, 200 * m, 12);
        // A separate paint pass; same text, font, size and origin.
        second.text_object = 2;
        page.set_glyphs(vec![first, second]);
        page.group();

        assert_eq!(page.glyphs.len(), 2, "both copies stay in glyph geometry");
        assert!(!page.glyphs[0].flags.paint_duplicate());
        assert!(page.glyphs[1].flags.paint_duplicate());
        let text: String = page.blocks[0]
            .lines
            .iter()
            .flat_map(|line| page.line_runs(line).iter())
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
        synthetic.flags.set_actual_text(true);
        synthetic.text_object = 2;
        page.set_glyphs(vec![painted, synthetic]);
        page.group();

        assert!(!page.glyphs[1].flags.paint_duplicate());
    }

    #[test]
    fn reading_order_follows_paint_order_not_visual_order() {
        // The bottom line is painted first.  A global top/left sort would put
        // the top line first; reference reading order is paint order.
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.set_glyphs(vec![
            glyph_at_size("bottom", 100 * m, 100 * m, 12),
            glyph_at_size("top", 100 * m, 300 * m, 12),
        ]);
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
        // order; the line's runs are x-ordered to match the oracle, which
        // sorts pdf.js items by transform[4].  The backward jump splits
        // the chunk (run), the same baseline keeps one line, and the 33pt
        // gap is outside the space-in-flow window — 'AB' without a space.
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.set_glyphs(vec![
            glyph_at_size("B", 140 * m, 200 * m, 12),
            glyph_at_size("A", 100 * m, 200 * m, 12),
        ]);
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].lines.len(), 1);
        // pdf.js pushes a whitespace item at the out-of-window 33pt gap,
        // so the x-sorted join carries a space.
        assert_eq!(page.blocks[0].lines[0].text, "A B");
    }

    #[test]
    fn groups_glyphs_into_runs_lines_and_blocks() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.set_glyphs(vec![
            glyph("A", 100 * m, 200 * m),
            glyph("B", 107 * m, 200 * m),
            glyph("C", 100 * m, 186 * m),
            glyph("D", 107 * m, 186 * m),
        ]);
        page.group();

        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].reading_order, 0);
        assert_eq!(page.blocks[0].lines.len(), 2);
        assert_eq!(page.line_runs(&page.blocks[0].lines[0])[0].text, "AB");
        assert_eq!(page.line_runs(&page.blocks[0].lines[1])[0].text, "CD");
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
    fn eol_walk_splits_painted_columns() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let local_glyph = |text: &str, x: i64, y: i64| -> Glyph {
            Glyph {
                fill_rgb: [0, 0, 0],
                text: GlyphText::id(test_intern_text(text)),
                text_object: 1,
                mcid: NO_MCID,
                marked: 0,
                font: test_intern_font("F1"),
                font_size: 12 * m,
                tfs: 12 * m,
                origin: Point::new(x, y),
                advance: Point::new(10 * m, 0),
                pen: Point::new(10 * m, 0),
                shift: Point::ZERO,
                rise: 0,
                trm: [12 * m, 0, 0, 12 * m],
                bbox_tight: Rect::new(x, y - 2 * m, x + 10 * m, y + 8 * m),
                dir: TextDirection::Ltr,
                vertical: false,
                flags: GlyphFlags::default(),
            }
        };
        let mut glyphs = Vec::new();
        // Left column lines at y=200, 186, 172 (x 100..260), right column
        // lines at the same baselines (x 300..460).  Column-major paint
        // order: every row transition jumps backward past a line height,
        // which is the pdf.js EOL condition — no geometric gutter needed.
        let mut push = |text: &str, x: i64, y: i64, glyphs: &mut Vec<Glyph>| {
            for (index, ch) in text.chars().enumerate() {
                glyphs.push(local_glyph(&ch.to_string(), x + index as i64 * 10 * m, y));
            }
        };
        for y in [200, 186, 172] {
            push("LEFTCOLUMN", 100 * m, y * m, &mut glyphs);
        }
        for y in [200, 186, 172] {
            push("RIGHTCOLUMN", 300 * m, y * m, &mut glyphs);
        }
        page.set_glyphs(glyphs);
        page.group();
        // Each column row is its own line; the column transition also
        // fires the EOL, so nothing merges across the column.
        let texts: Vec<String> = page
            .blocks
            .iter()
            .flat_map(|b| b.lines.iter().map(|l| l.text.clone()))
            .collect();
        assert_eq!(
            texts.iter().filter(|t| *t == "LEFTCOLUMN").count(),
            3,
            "'LEFTCOLUMN' lines in {texts:?}"
        );
        assert_eq!(
            texts.iter().filter(|t| *t == "RIGHTCOLUMN").count(),
            3,
            "'RIGHTCOLUMN' lines in {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("LEFTCOLUMNRIGHT")),
            "still merged: {texts:?}"
        );
    }
}
