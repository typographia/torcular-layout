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
/// for the rare multi-character entry.  Production glyphs are one scalar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlyphText {
    Char(char),
    Id(TextId),
}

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

#[cfg(feature = "pdfjs-bidi")]
pub mod pdfjs_bidi;
#[cfg(feature = "pdfjs-bidi")]
mod pdfjs_bidi_tables;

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

/// One glyph in PDF user space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub text: GlyphText,
    /// Monotonic id of the `BT`/`ET` text object that emitted this glyph.
    pub text_object: u32,
    /// Marked-content id of the enclosing `/P <</MCID ..>> BDC .. EMC` span,
    /// joined against the structure tree.  Zero outside marked content;
    /// otherwise the MCID plus one, so the common case stays one word.
    pub mcid: u32,
    pub font: FontId,
    pub font_size: Coord,
    pub origin: Point,
    pub advance: Point,
    /// The raw text-space font size (Tfs, pdf.js textState.fontSize).
    /// Its change flushes the pdf.js chunk (evaluator.js:2979-2987) even
    /// when the device size is identical.  Layout-only.
    pub tfs: Coord,
    /// The pen displacement after this glyph's pure width, before the
    /// charSpacing / wordSpacing / TJ application — pdf.js's
    /// comparison anchor (evaluator.js:3098-3111).  Layout-only; the
    /// line walk and the run-gap join anchor on this, not on `advance`.
    pub pen: Point,
    /// The linear part `[a b c d]` of the text rendering matrix, in
    /// micro-points.  The translation lives in [`GlyphPaint`] because only
    /// the layout dump serializes it.
    pub trm: [Coord; 4],
    pub bbox_tight: Rect,
    pub dir: TextDirection,
    pub vertical: bool,
    /// Text rise (Ts) in device micro-points, excluded from the
    /// perpendicular line-jump delta (pdf.js evaluator.js:2927-2934).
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
    /// The raw text-space font size the run was set with (pdf.js
    /// textState.fontSize); a change splits the run.  Layout-only.
    pub tfs: Coord,
    pub text_object: u32,
    /// Marked-content id shared by every glyph of the run; structure
    /// boundaries split runs.  `None` outside marked content.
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

/// A line of text sharing one baseline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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
    pub glyphs: Vec<Glyph>,
    pub blocks: Vec<Block>,
    /// Parallel paint data; empty in text-only mode.
    pub paint: Vec<GlyphPaint>,
    /// Interned glyph texts for this page; `Glyph::text` indexes this.
    pub texts: Vec<std::sync::Arc<str>>,
    /// Interned font names for this page; `Glyph::font` indexes this.
    pub fonts: Vec<std::sync::Arc<str>>,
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
struct LayoutPageSer<'a> {
    page: u32,
    page_box: &'a PageBox,
    glyphs: Vec<GlyphSer<'a>>,
    blocks: &'a [Block],
}

impl Serialize for LayoutPage {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let glyphs = self
            .glyphs
            .iter()
            .enumerate()
            .map(|(index, glyph)| {
                let paint = self.paint.get(index).copied().unwrap_or(GlyphPaint {
                    bbox_loose: glyph.bbox_tight,
                    render_mode: 0,
                    gid: 0,
                    trm_e: glyph.origin.x,
                    trm_f: glyph.origin.y,
                });
                GlyphSer {
                    text: match glyph.text {
                        GlyphText::Char(ch) => TextSer::Char(ch),
                        GlyphText::Id(id) => TextSer::Str(checked_text(&self.texts, id)),
                    },
                    gid: paint.gid,
                    text_object: glyph.text_object,
                    mcid: glyph.mcid(),
                    font: self.font(glyph),
                    font_size: glyph.font_size,
                    origin: glyph.origin,
                    advance: glyph.advance,
                    trm: [
                        glyph.trm[0],
                        glyph.trm[1],
                        glyph.trm[2],
                        glyph.trm[3],
                        paint.trm_e,
                        paint.trm_f,
                    ],
                    bbox_tight: glyph.bbox_tight,
                    bbox_loose: paint.bbox_loose,
                    render_mode: paint.render_mode,
                    dir: glyph.dir,
                    vertical: glyph.vertical,
                    flags: glyph.flags,
                }
            })
            .collect();
        LayoutPageSer {
            page: self.page,
            page_box: &self.page_box,
            glyphs,
            blocks: &self.blocks,
        }
        .serialize(serializer)
    }
}

impl LayoutPage {
    pub fn new(page: u32, page_box: PageBox) -> Self {
        Self {
            page,
            page_box,
            glyphs: Vec::new(),
            blocks: Vec::new(),
            paint: Vec::new(),
            texts: Vec::new(),
            fonts: Vec::new(),
        }
    }

    /// Resolve a glyph's text.  Inline scalars are copied into a one-char
    /// String; multi-character entries borrow from the page table.
    pub fn text(&self, glyph: &Glyph) -> String {
        let mut text = String::with_capacity(4);
        push_glyph_text(&self.texts, glyph, &mut text);
        text
    }

    /// Number of Unicode scalars in a glyph's text.
    pub fn text_char_count(&self, glyph: &Glyph) -> usize {
        match glyph.text {
            GlyphText::Char(_) => 1,
            GlyphText::Id(id) => checked_text(&self.texts, id).chars().count(),
        }
    }

    /// Resolve a glyph's interned font name.
    pub fn font(&self, glyph: &Glyph) -> &str {
        self.fonts
            .get(glyph.font as usize)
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
                match glyph.text {
                    GlyphText::Char(ch) => {
                        let mut buffer = [0u8; 4];
                        push(ch.encode_utf8(&mut buffer));
                    }
                    GlyphText::Id(id) => push(checked_text(&self.texts, id)),
                }
            }
        }
    }

    /// Clears this page for reuse while retaining the glyph/block vector
    /// capacities across pages of a document scan.
    pub fn reset(&mut self, page: u32, page_box: PageBox) {
        self.page = page;
        self.page_box = page_box;
        self.glyphs.clear();
        self.blocks.clear();
        self.paint.clear();
        self.texts.clear();
        self.fonts.clear();
    }

    /// Groups glyphs into runs, lines and blocks.
    ///
    /// This is the first, deliberately simple pass: a run is a sequence of
    /// glyphs of one font/size/direction whose origins follow their advances;
    /// a line shares a baseline; a block is a vertically adjacent group of
    /// lines with horizontal overlap.  Column analysis and reading-order
    /// repair are later slices, but the shape of the tree is fixed here.
    pub fn group(&mut self) {
        self.group_with_options(true, true);
    }

    /// Build runs, lines and blocks without marking paint duplicates.  The
    /// duplicate pass is only consumed by layout-diff glyph geometry; plain
    /// text/search/translate output does not read the flag.
    pub fn group_without_duplicate_flags(&mut self) {
        self.group_with_options(false, true);
    }

    /// Grouping for line-text consumers that read runs directly: skip the
    /// duplicate pass and the per-line joined `Line::text`.
    pub fn group_for_text(&mut self) {
        self.group_with_options(false, false);
    }

    fn group_with_options(&mut self, flag_duplicates: bool, build_line_text: bool) {
        self.blocks.clear();
        if self.glyphs.is_empty() {
            return;
        }

        if flag_duplicates {
            flag_overlapping_duplicates(&mut self.glyphs, &self.texts);
        }

        let runs = build_runs(&self.glyphs, &self.texts, &self.fonts, !build_line_text);
        let lines = build_lines(runs, &self.glyphs, &self.texts, build_line_text);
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
fn flag_overlapping_duplicates(glyphs: &mut [Glyph], texts: &[std::sync::Arc<str>]) {
    const TOLERANCE: Coord = 700_000;
    // Most keys have one origin; keep it inline so only characters that
    // really recur at different positions allocate a list.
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
    // Key by borrowed font/text slices: cloning both strings per glyph was a
    // measurable part of text extraction.  The map is dropped before the
    // mutable flag pass so the slices do not escape.
    let duplicates = {
        let mut seen: FxHashMap<(FontId, Coord, GlyphText), Origins> = FxHashMap::default();
        let mut duplicates = Vec::new();
        for (index, glyph) in glyphs.iter().enumerate() {
            if glyph.flags.actual_text || glyph_is_blank(texts, glyph) {
                continue;
            }
            let key = (glyph.font, glyph.font_size, glyph.text);
            let (x, y) = (glyph.origin.x, glyph.origin.y);
            // One hash lookup serves both the duplicate probe and the
            // insertion; the old `get` + `entry` pair hashed every key twice.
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
                // Keep the glyph for text extraction; only paint geometry is
                // collapsed.  Dropping it here corrupts overlapping words such
                // as "Spring"/"Summer" that share a starting letter.
                duplicates.push(index);
            }
        }
        duplicates
    };
    for index in duplicates {
        glyphs[index].flags.paint_duplicate = true;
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

fn push_glyph_text(texts: &[std::sync::Arc<str>], glyph: &Glyph, out: &mut String) {
    match glyph.text {
        GlyphText::Char(ch) => out.push(ch),
        GlyphText::Id(id) => out.push_str(checked_text(texts, id)),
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

fn glyph_first_char(texts: &[std::sync::Arc<str>], glyph: &Glyph) -> char {
    match glyph.text {
        GlyphText::Char(ch) => ch,
        GlyphText::Id(id) => checked_text(texts, id).chars().next().unwrap_or(' '),
    }
}

fn glyph_is_blank(texts: &[std::sync::Arc<str>], glyph: &Glyph) -> bool {
    match glyph.text {
        GlyphText::Char(ch) => ch.is_whitespace(),
        GlyphText::Id(id) => is_blank(checked_text(texts, id)),
    }
}

fn glyph_invisible(texts: &[std::sync::Arc<str>], glyph: &Glyph) -> bool {
    match glyph.text {
        GlyphText::Char(ch) => invisible_char(ch),
        GlyphText::Id(id) => walk_invisible(checked_text(texts, id)),
    }
}

fn glyph_ends_with_space(texts: &[std::sync::Arc<str>], glyph: &Glyph) -> bool {
    match glyph.text {
        GlyphText::Char(ch) => ch == ' ',
        GlyphText::Id(id) => checked_text(texts, id).ends_with(' '),
    }
}

fn glyph_starts_with_space(texts: &[std::sync::Arc<str>], glyph: &Glyph) -> bool {
    match glyph.text {
        GlyphText::Char(ch) => ch == ' ',
        GlyphText::Id(id) => checked_text(texts, id).starts_with(' '),
    }
}

fn build_runs(
    glyphs: &[Glyph],
    texts: &[std::sync::Arc<str>],
    fonts: &[std::sync::Arc<str>],
    compact_text: bool,
) -> Vec<TextRun> {
    // pdf.js chunk semantics (evaluator.js buildTextContentItem): a text
    // run is the pdf.js textContent item — it splits only when the style
    // changes, on a backward jump past -0.2 x font size, or on a vertical
    // shift past VERTICAL_SHIFT_RATIO x font height.  Forward gaps of any
    // width continue the chunk; gaps inside the space-in-flow window
    // become synthetic word spaces (addFakeSpaces).  This granularity is
    // what the oracle's item-level x-sort assumes: a kern pair inside one
    // chunk keeps paint order while items across a line are x-ordered.
    let mut runs: Vec<TextRun> = Vec::with_capacity(glyphs.len() / 8 + 1);
    for (index, glyph) in glyphs.iter().enumerate() {
        let axis = glyph_axis(glyph);
        let orientation = axis_orientation(axis);
        let mut synthetic_space = false;
        // pdf.js skips compareWithLastPosition for zero-width diacritics
        // (buildTextContentItem: `if (category.isZeroWidthDiacritic)`,
        // evaluator.js:3040 — a combining mark neither splits the chunk
        // nor updates the anchor, wherever a Td painted it).
        let first_char = glyph_first_char(texts, glyph);
        let is_zero_width_mark = !first_char.is_ascii()
            && unicode_bidi::bidi_class(first_char) == unicode_bidi::BidiClass::NSM;
        let continues = match runs.last_mut() {
            Some(run)
                if run.font_id == glyph.font
                    && run.tfs == glyph.tfs
                    && run.vertical == glyph.vertical
                    && run.dir == glyph.dir
                    && run.orientation == orientation
                    && run.mcid == glyph.mcid() =>
            {
                if is_zero_width_mark {
                    // Combining marks join unconditionally and leave the
                    // anchor alone.
                    true
                } else if run.vertical {
                    // Vertical writing keeps the proximity path: the chunk
                    // conditions are the horizontal-branch geometry.
                    follows_advance(run, glyph)
                } else {
                    // The axis is the run's own text direction — pdf.js
                    // rotates the comparison into text space for 90/180/270
                    // and applies the inverse rotation for arbitrary angles
                    // (evaluator.js:2770-2800), so the chunk conditions
                    // project onto the axis the same way for rotated runs.
                    // shouldAddWhitepsace (evaluator.js:2524-2530): the
                    // last two consumed chars are non-whitespace followed
                    // by whitespace.
                    let ws_before = if run.glyph_len >= 2 {
                        let last = run.glyph_at(run.glyph_count() - 1);
                        let second_last = last - 1;
                        glyphs.get(last).is_some_and(|g| glyph_invisible(texts, g))
                            && glyphs
                                .get(second_last)
                                .is_some_and(|g| !glyph_invisible(texts, g))
                    } else {
                        false
                    };
                    let trailing_space = if compact_text && run.compact {
                        (run.glyph_len > 0)
                            .then(|| run.glyph_at(run.glyph_count() - 1))
                            .and_then(|index| glyphs.get(index))
                            .is_some_and(|last| glyph_ends_with_space(texts, last))
                    } else {
                        ends_with_whitespace(&run.text)
                    };
                    match last_visible_glyph(run, glyphs, texts) {
                        Some(anchor) => continues_chunk(
                            run.dir,
                            axis,
                            anchor,
                            ws_before,
                            glyph,
                            &mut synthetic_space,
                            trailing_space,
                            glyph_starts_with_space(texts, glyph),
                            glyph_ends_with_space(texts, anchor),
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
                // A TJ gap is not a PDF glyph, but it is a word break in
                // the text layer.  Compact runs record the position; full
                // runs keep the space in `text` immediately.
                if compact_text && run.compact {
                    let position = run.glyph_count();
                    if position < 128 {
                        run.spaces[position / 64] |= 1u64 << (position % 64);
                    } else {
                        materialize_run_text(run, glyphs, texts);
                        run.text.push(' ');
                    }
                } else {
                    run.text.push(' ');
                }
            }
            if !compact_text || !run.compact {
                push_glyph_text(texts, glyph, &mut run.text);
            }
            run.advance.x += glyph.advance.x;
            run.advance.y += glyph.advance.y;
            // pdf.js's prevTextRise is the rise of the LAST painted glyph
            // (evaluator.js:3098-3102) — the anchor the EOL check compares
            // against — so the run's rise follows the walk-visible glyphs.
            if !glyph_invisible(texts, glyph) {
                run.rise = glyph.rise;
            }
            debug_assert_eq!(index, run.glyph_at(run.glyph_count()));
            run.glyph_len += 1;
        } else {
            let mut text = String::new();
            if !compact_text {
                text = String::with_capacity(128);
                push_glyph_text(texts, glyph, &mut text);
            }
            runs.push(TextRun {
                text,
                font_id: glyph.font,
                font: fonts.get(glyph.font as usize).cloned().unwrap_or_else(|| {
                    #[cfg(test)]
                    {
                        std::sync::Arc::from(test_font(glyph.font))
                    }
                    #[cfg(not(test))]
                    {
                        std::sync::Arc::from("")
                    }
                }),
                font_size: glyph.font_size,
                tfs: glyph.tfs,
                text_object: glyph.text_object,
                mcid: glyph.mcid(),
                origin: glyph.origin,
                advance: glyph.advance,
                dir: glyph.dir,
                vertical: glyph.vertical,
                rise: glyph.rise,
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

fn materialize_run_text(
    run: &mut TextRun,
    glyphs: &[Glyph],
    texts: &[std::sync::Arc<str>],
) {
    let mut text = String::with_capacity(run.glyph_count() * 2 + 8);
    for (position, index) in run.glyphs().enumerate() {
        if position < 128 && run.spaces[position / 64] & (1u64 << (position % 64)) != 0 {
            text.push(' ');
        }
        if let Some(glyph) = glyphs.get(index) {
            push_glyph_text(texts, glyph, &mut text);
        }
    }
    run.text = text;
    run.compact = false;
}

fn run_invisible(run: &TextRun, glyphs: &[Glyph], texts: &[std::sync::Arc<str>]) -> bool {
    if run.compact {
        return run.glyphs().all(|index| {
            glyphs
                .get(index)
                .is_none_or(|glyph| glyph_invisible(texts, glyph))
        });
    }
    walk_invisible(&run.text)
}

/// The last walk-visible glyph of a run — pdf.js's prevTransform anchor
/// never sits on a whitespace glyph (evaluator.js:3033-3049 consumes them
/// as cursor movement).
fn last_visible_glyph<'a>(
    run: &TextRun,
    glyphs: &'a [Glyph],
    texts: &[std::sync::Arc<str>],
) -> Option<&'a Glyph> {
    run.glyphs().rev().find_map(|index| {
        glyphs
            .get(index)
            .filter(|glyph| !glyph_invisible(texts, glyph))
    })
}

/// pdf.js's chunk-continuation conditions (evaluator.js:2912-2945,
/// :2951-2957, :2966, :3152-3159): a backward jump past -0.2 x font size
/// flushes the chunk, a thin advance (<= 0.102 x font size) right after a
/// consumed whitespace flushes it as a tracking-space item, a vertical
/// shift past 0.25 x font height flushes it (VERTICAL_SHIFT_RATIO,
/// evaluator.js:2565), and every other jump continues — including
/// forward gaps of any width, whose in-window portion becomes a synthetic
/// word space.  The anchor is the last visible glyph's pen (pure width,
/// before Tc/Tw/TJ — evaluator.js:3098-3111).  Thresholds come from the
/// anchor's transform columns, exactly like pdf.js's
/// ensureTextContentItem: the X column magnitude is textAdvanceScale x
/// |fontSize|, the Y column is the item height.
fn continues_chunk(
    dir: TextDirection,
    axis: (f64, f64),
    anchor: &Glyph,
    ws_before: bool,
    glyph: &Glyph,
    synthetic_space: &mut bool,
    trailing_space: bool,
    glyph_starts_space: bool,
    anchor_ends_space: bool,
) -> bool {
    let size_h = column_length(anchor.trm[0] as f64, anchor.trm[1] as f64).max(1_000.0);
    let height = column_length(anchor.trm[2] as f64, anchor.trm[3] as f64).max(1_000.0);
    let advance_x = ((glyph.origin.x - (anchor.origin.x + anchor.pen.x)) as f64 * axis.0
        + (glyph.origin.y - (anchor.origin.y + anchor.pen.y)) as f64 * axis.1)
        as Coord;
    let advance_y = ((glyph.origin.x - anchor.origin.x) as f64 * (-axis.1)
        + (glyph.origin.y - anchor.origin.y) as f64 * axis.0) as Coord;
    let backward = match dir {
        TextDirection::Rtl => advance_x > (0.2 * size_h) as Coord,
        _ => advance_x < (-0.2 * size_h) as Coord,
    };
    if backward {
        return false;
    }
    if advance_y.abs() > (0.25 * height) as Coord {
        return false;
    }
    // Thin advance after a consumed whitespace: pdf.js flushes the chunk
    // and pushes a standalone whitespace item (tracking-space split).
    if ws_before && advance_x <= (0.102 * size_h) as Coord {
        return false;
    }
    let gap = advance_x;
    // pdf.js's addFakeSpaces (pdf.worker.mjs 6.5.438, matching evaluator.js
    // :3152-3176): an advance inside the space-in-flow window (0.102,
    // 0.6] x font size pushes a word space into the chunk and the chunk
    // CONTINUES; an advance PAST the window flushes the chunk and pushes
    // a standalone whitespace item — every forward gap wider than
    // 0.6 x font size is a chunk boundary.  The join's window re-inserts
    // the word space between the split runs.  pdf.js never doubles the
    // space: the glyph before us may be a literal space char that already
    // carries the word break (the oracle consumes whitespace glyphs as
    // cursor movement and synthesises at most one space per gap), so a run
    // text already ending in whitespace suppresses the synthesis.
    if gap > (0.102 * size_h) as Coord
        && gap <= (0.6 * size_h) as Coord
        && !glyph_starts_space
        && !anchor_ends_space
        && !trailing_space
    {
        *synthetic_space = true;
    }
    gap <= (0.6 * size_h) as Coord
}

fn follows_advance(run: &TextRun, glyph: &Glyph) -> bool {
    let tolerance = ((run.font_size as f64) * 0.2).abs().max(1_000.0) as Coord;
    let expected_x = run.origin.x + run.advance.x;
    let expected_y = run.origin.y + run.advance.y;
    (glyph.origin.x - expected_x).abs() <= tolerance
        && (glyph.origin.y - expected_y).abs() <= tolerance
}

/// Magnitude of a matrix column; `hypot(a, 0)` is exactly `|a|`.
fn column_length(a: f64, b: f64) -> f64 {
    if b == 0.0 {
        a.abs()
    } else {
        a.hypot(b)
    }
}

fn glyph_axis(glyph: &Glyph) -> (f64, f64) {
    if glyph.vertical {
        return (0.0, -1.0);
    }
    let a = glyph.trm[0] as f64;
    let b = glyph.trm[1] as f64;
    let length = column_length(a, b);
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
fn run_visual_projection(
    run: &TextRun,
    axis: (f64, f64),
    glyphs: &[Glyph],
    texts: &[std::sync::Arc<str>],
) -> i64 {
    run.glyphs()
        .filter_map(|index| glyphs.get(index))
        .find(|glyph| !glyph_is_blank(texts, glyph))
        .map_or_else(
            || axis_projection(run.origin, axis),
            |glyph| axis_projection(glyph.origin, axis),
        )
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
    glyphs: &[Glyph],
    texts: &[std::sync::Arc<str>],
    build_line_text: bool,
) -> Vec<Line> {
    // pdf.js architecture (evaluator.js compareWithLastPosition + the four
    // appendEOL conditions): runs walk in PAINT ORDER; each run either
    // continues the current line or starts a new one, decided by jump
    // deltas from the last painted position — never by scanning all
    // lines.  This is the content-stream EOL alignment slice: line
    // boundaries come from the same jump conditions pdf.js uses to set
    // hasEOL, so line partitions match the text oracle by construction.
    const NEGATIVE_SPACE_MAX: f64 = 0.2; // evaluator.js:2550

    let mut lines: Vec<Line> = Vec::with_capacity(runs.len() / 2 + 1);
    let mut current: Option<Line> = None;
    // A whitespace/format-mark run was skipped on the current line: the
    // next run that continues this line joins with a word space.
    let mut ws_pending = false;

    for run in runs {
        let axis = run_axis(&run);
        let baseline = axis_baseline(run.origin, axis);
        let bbox = run_bbox(&run, glyphs);

        // pdf.js buildTextContentItem: invisible format marks are dropped
        // outright (evaluator.js:3018) and whitespace glyphs only move the
        // cursor (:3033-3049) — neither updates prevTransform, so a
        // literal \n or \r painted at an unrelated position never breaks
        // a line.  A run made entirely of such glyphs is walk-invisible.
        if run_invisible(&run, glyphs, texts) {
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
                let last = line.runs.last().expect("line holds runs");
                // An orientation change between runs starts a new line:
                // pdf.js's cross-rotation compares mix frames and flush,
                // and its line grouping separates items by rounded axis.
                if run.orientation != last.orientation {
                    LineDecision::StartNewLine
                } else {
                    let last_axis = run_axis(last);
                    let last_end = run_anchor(last, glyphs, texts);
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
                        .find_map(|index| {
                            glyphs
                                .get(index)
                                .filter(|g| !glyph_invisible(texts, g))
                        })
                        .map(|g| {
                            (
                                column_length(g.trm[0] as f64, g.trm[1] as f64).max(1_000.0),
                                column_length(g.trm[2] as f64, g.trm[3] as f64).max(1_000.0),
                            )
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
                let mut run = run;
                run.pending_space = ws_pending;
                ws_pending = false;
                line.runs.push(run);
            }
            LineDecision::StartNewLine => {
                // The pending space dies at an EOL (pdf.js appendEOL
                // resets the last-char memory).
                ws_pending = false;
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
        let axis = run_axis(line.runs.first().expect("line holds runs"));
        line.runs
            .sort_by_cached_key(|run| run_visual_projection(run, axis, glyphs, texts));
        line.mcids.clear();
        line.mcids
            .extend(line.runs.iter().filter_map(|run| run.mcid));
        line.mcids.dedup();
        if build_line_text {
            let visual = join_runs_with_spaces(&line.runs, glyphs, texts);
            line.text = logical_line_text(visual);
        }
    }

    lines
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
    ch.is_whitespace() || matches!(ch, '\u{00ad}' | '\u{0600}'..='\u{0605}' | '\u{061c}' | '\u{06dd}' | '\u{070f}' | '\u{0890}'..='\u{0891}' | '\u{08e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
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
        Some(_) => text
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace),
        None => false,
    }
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

/// Joins run texts, inserting a space where the gap between a run's end
/// and the next run's start is word-sized.  Producers often paint words as
/// separate text operations positioned after an explicit gap with no space
/// glyph; pdf.js and pdfium both surface a synthetic space there, and
/// search needs it ("Descriptors" "D.3.4" must match "Descriptors D.3.4").
/// Runs chain without a gap when painted continuously, so this adds
/// nothing for ordinary text; very large gaps are layout joins (column
/// continuations), not missing spaces, and stay unspaced.
fn join_runs_with_spaces(
    runs: &[TextRun],
    glyphs: &[Glyph],
    texts: &[std::sync::Arc<str>],
) -> String {
    let mut text = String::with_capacity(
        runs.iter().map(|run| run.text.len() + 1).sum::<usize>(),
    );
    for (index, run) in runs.iter().enumerate() {
        if index > 0 {
            let previous = &runs[index - 1];
            let size = run.font_size.max(previous.font_size);
            let end = run_anchor(previous, glyphs, texts).x;
            let gap = run.origin.x - end;
            // pdf.js surfaces a word space for EVERY forward gap past
            // 0.102 x font size: gaps inside the window push a fake space
            // into the chunk str (addFakeSpaces), gaps past the window
            // flush the chunk and push a standalone whitespace item — the
            // oracle's x-sorted item join carries both.  issue3205r's math
            // fragments ('D = log c') and issue19971's bullet gap (0.14 x
            // size) both come from this.
            let bounded = gap > (size as f64 * 0.102) as Coord;
            let ends_space = ends_with_whitespace(&previous.text);
            let starts_space = starts_with_whitespace(&run.text);
            if bounded && !ends_space && !starts_space && !text.ends_with(' ') {
                text.push(' ');
            }
        }
        // A skipped walk-invisible run left a space pending (pdf.js
        // saveLastChar converts the consumed whitespace when text resumes).
        if run.pending_space && !text.is_empty() && !text.ends_with(' ') {
            text.push(' ');
        }
        text.push_str(&run.text);
    }
    text
}

fn run_anchor(run: &TextRun, glyphs: &[Glyph], texts: &[std::sync::Arc<str>]) -> Point {
    run.glyphs()
        .rev()
        .find_map(|index| {
            let glyph = glyphs.get(index)?;
            (!glyph_invisible(texts, glyph))
                .then(|| Point::new(glyph.origin.x + glyph.pen.x, glyph.origin.y + glyph.pen.y))
        })
        .unwrap_or_else(|| Point::new(run.origin.x + run.advance.x, run.origin.y + run.advance.y))
}

fn run_bbox(run: &TextRun, glyphs: &[Glyph]) -> Rect {
    let mut bbox = Rect::ZERO;
    let mut first = true;
    for index in run.glyphs() {
        if let Some(glyph) = glyphs.get(index) {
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
            text: GlyphText::Id(test_intern_text(text)),
            text_object: 1,
            mcid: NO_MCID,
            font: test_intern_font("F1"),
            font_size: 12 * MICRO_POINTS_PER_POINT,
            tfs: 12 * MICRO_POINTS_PER_POINT,
            origin: Point::new(x, y),
            advance: Point::new(advance, 0),
            pen: Point::new(advance, 0),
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
        first.set_mcid(Some(0));
        let mut second = glyph("B", 107 * m, 200 * m);
        second.set_mcid(Some(1));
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
        // The 7pt forward jump passes the 0.6 x size window of the
        // synthetic 1pt-scale transform, so the run splits — pdf.js's
        // addFakeSpaces out-of-window flush — but the line keeps both
        // runs (no EOL fired).
        let text: String = line.runs.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(text, "AB");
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
        page.glyphs = vec![
            glyph_at_size("Adobe", 100 * m, 200 * m, 12),
            mark,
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
            font_id: 0,
            font: "F1".into(),
            font_size: 12 * m,
            tfs: 12 * m,
            text_object: 1,
            mcid: None,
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
            run_visual_projection(&run, (1.0, 0.0), &glyphs, &[])
                > run_visual_projection(&other, (1.0, 0.0), &glyphs, &[])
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
    fn rotated_labels_follow_the_chunk_conditions() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        // Forward jumps along the 90-degree axis chain into one chunk —
        // pdf.js's compareWithLastPosition only flushes on backward jumps,
        // perpendicular shifts past VERTICAL_SHIFT_RATIO, and EOLs.
        page.glyphs = vec![
            rotated_glyph("A", 100 * m, 100 * m, (0, 1)),
            rotated_glyph("B", 100 * m, 200 * m, (0, 1)),
        ];
        page.group();

        let line_count: usize = page.blocks.iter().map(|block| block.lines.len()).sum();
        assert_eq!(line_count, 1, "forward-axis jumps stay one line");

        // A perpendicular jump past 0.25 x height flushes the chunk.
        let mut page = LayoutPage::new(1, PageBox::default());
        page.glyphs = vec![
            rotated_glyph("A", 100 * m, 100 * m, (0, 1)),
            rotated_glyph("B", 110 * m, 200 * m, (0, 1)),
        ];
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
        // order; the line's runs are x-ordered to match the oracle, which
        // sorts pdf.js items by transform[4].  The backward jump splits
        // the chunk (run), the same baseline keeps one line, and the 33pt
        // gap is outside the space-in-flow window — 'AB' without a space.
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        page.glyphs = vec![
            glyph_at_size("B", 140 * m, 200 * m, 12),
            glyph_at_size("A", 100 * m, 200 * m, 12),
        ];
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
    fn eol_walk_splits_painted_columns() {
        let mut page = LayoutPage::new(1, PageBox::default());
        let m = MICRO_POINTS_PER_POINT;
        let local_glyph = |text: &str, x: i64, y: i64| -> Glyph {
            Glyph {
                text: GlyphText::Id(test_intern_text(text)),
                text_object: 1,
                mcid: NO_MCID,
                font: test_intern_font("F1"),
                font_size: 12 * m,
                tfs: 12 * m,
                origin: Point::new(x, y),
                advance: Point::new(10 * m, 0),
                pen: Point::new(10 * m, 0),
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
        page.glyphs = glyphs;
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

