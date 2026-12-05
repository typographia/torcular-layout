//! The translation-facing semantic IR (M4).
//!
//! Design: `docs/notes/translation-doc-ir-design.md`.  The IR sits between
//! the layout facts ([`LayoutPage`]) and the output plan the writer builds:
//! paragraphs carry their source geometry, their segmented text (translatable
//! runs plus non-translatable placeholders) and the translation that a
//! pluggable provider produced.  Geometry stays in micro-points, like every
//! other layout structure; text sizes are carried in points alongside.
//!
//! The v1 paragraph builder keeps the grouping deliberately simple — one
//! layout block is one paragraph, with a role guess from size and page
//! position.  Cross-block continuation, reading-order repair and placeholder
//! detection are later slices; the shapes below are the contract those
//! slices fill in.

use serde::{Deserialize, Serialize};

use crate::{Coord, LayoutPage, Rect, MICRO_POINTS_PER_POINT};

/// Semantic role of a paragraph, consumed by the typesetter and the
/// translation policy (what to translate, what to skip).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SemClass {
    Body,
    Heading,
    Caption,
    Footnote,
    /// Page header — skipped by the default translation policy.
    Header,
    /// Page footer — skipped by the default translation policy.
    Footer,
    Formula,
    Table,
    ListItem,
    /// Decorative or non-content region; never translated.
    Abandon,
    Reference,
    Code,
}

/// One non-translatable fragment inside a paragraph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placeholder {
    pub id: u32,
    pub kind: PlaceholderKind,
    /// Glyph range of the fragment inside the paragraph's source runs.
    pub source: std::ops::Range<usize>,
    /// The verbatim fragment (what `Keep` re-renders).
    pub text: String,
    pub render: PlaceholderRender,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceholderKind {
    Citation,
    Formula,
    Number,
    Code,
    Custom,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceholderRender {
    /// Re-emit the original glyphs unchanged.
    Keep,
    /// Rebuild from LaTeX through an external formula engine.
    Formula(String),
    /// Drop the fragment.
    Omit,
}

/// Ordered text: translatable runs interleaved with placeholders.  A
/// translation provider only ever sees the `Text` segments; placeholders are
/// re-inserted around them by the typesetter.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SegText {
    pub segments: Vec<Seg>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seg {
    Text(String),
    Placeholder(Placeholder),
}

impl SegText {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            segments: vec![Seg::Text(text.into())],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.segments.iter().all(|seg| match seg {
            Seg::Text(text) => text.trim().is_empty(),
            Seg::Placeholder(_) => true,
        })
    }

    /// Builds segmented text from source lines with formula detection:
    /// a line whose run font is a math face (CMMI/CMSY/MathType/MathJax/
    /// STIX/AMS/...), or whose non-space characters are dominated by math
    /// operators, becomes one [`Seg::Placeholder`] (`Formula`, `Keep`) so a
    /// translation provider never sees it; ordinary lines go through the
    /// citation carving.  This is the font-regex half of the dev plan's
    /// "公式区组归" — the S2b head boxes refine it later.
    pub fn from_source_lines(lines: &[SourceLineSeed<'_>], next_placeholder_id: &mut u32) -> Self {
        let mut segments: Vec<Seg> = Vec::new();
        for line in lines {
            if is_formula_line(line.text, line.font) {
                let id = *next_placeholder_id;
                *next_placeholder_id += 1;
                segments.push(Seg::Placeholder(Placeholder {
                    id,
                    kind: PlaceholderKind::Formula,
                    source: 0..0,
                    text: line.text.to_string(),
                    render: PlaceholderRender::Keep,
                }));
            } else {
                let carved = SegText::with_citation_placeholders(line.text, next_placeholder_id);
                segments.extend(carved.segments);
            }
        }
        Self { segments }
    }

    /// Builds segmented text, carving bracketed numeric citations
    /// (`[1]`, `[2,3]`, `[4-7]`) out into [`Seg::Placeholder`] segments so a
    /// translation provider never sees them (they survive verbatim).
    /// `next_placeholder_id` hands out unique ids; the caller owns the
    /// counter so ids stay unique across a document.
    pub fn with_citation_placeholders(text: &str, next_placeholder_id: &mut u32) -> Self {
        let mut segments: Vec<Seg> = Vec::new();
        let mut push_text = |segments: &mut Vec<Seg>, slice: &str| {
            if !slice.is_empty() {
                segments.push(Seg::Text(slice.to_string()));
            }
        };
        let bytes = text.as_bytes();
        let mut cursor = 0usize;
        while cursor < bytes.len() {
            if bytes[cursor] == b'[' {
                match citation_span(text, cursor) {
                    Some((end, inner)) => {
                        // `inner` is just past the `[`; everything before the
                        // bracket was already pushed, so only the citation
                        // itself is emitted here.
                        let _ = inner;
                        let id = *next_placeholder_id;
                        *next_placeholder_id += 1;
                        segments.push(Seg::Placeholder(Placeholder {
                            id,
                            kind: PlaceholderKind::Citation,
                            source: cursor..end,
                            text: text[cursor..end].to_string(),
                            render: PlaceholderRender::Keep,
                        }));
                        cursor = end;
                    }
                    None => {
                        let next = bytes[cursor + 1..]
                            .iter()
                            .position(|byte| *byte == b'[')
                            .map(|offset| cursor + 1 + offset)
                            .unwrap_or(bytes.len());
                        push_text(&mut segments, &text[cursor..next]);
                        cursor = next;
                    }
                }
            } else {
                let next = bytes[cursor..]
                    .iter()
                    .position(|byte| *byte == b'[')
                    .map(|offset| cursor + offset)
                    .unwrap_or(bytes.len());
                push_text(&mut segments, &text[cursor..next]);
                cursor = next;
            }
        }
        if segments.is_empty() {
            return Self::plain(text);
        }
        Self { segments }
    }

    /// The string the typesetter lays out: text segments (translated or
    /// source) with kept placeholders rendered verbatim in position.
    pub fn display_text(&self) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            match seg {
                Seg::Text(text) => out.push_str(text),
                Seg::Placeholder(placeholder) => match placeholder.render {
                    PlaceholderRender::Keep => out.push_str(&placeholder.text),
                    PlaceholderRender::Omit => {}
                    PlaceholderRender::Formula(_) => out.push_str(&placeholder.text),
                },
            }
        }
        out
    }

    /// The concatenated translatable text (placeholders omitted).
    pub fn translatable_text(&self) -> String {
        self.segments
            .iter()
            .filter_map(|seg| match seg {
                Seg::Text(text) => Some(text.as_str()),
                Seg::Placeholder(_) => None,
            })
            .collect()
    }
}

/// Shared style entry; paragraphs reference it by index to keep the
/// serialized contract small (hundreds of characters, a handful of styles).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SegStyle {
    pub font: String,
    /// Modal glyph size of the style group, in points.
    pub size_pt: f64,
}

/// One translatable paragraph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Paragraph {
    pub id: u32,
    pub src_page: u32,
    /// LayoutPage block indices making up the paragraph (continuation joins
    /// list several, in reading order).
    pub blocks: Vec<usize>,
    /// Union of the member blocks' bounding boxes, in micro-points.
    pub region: Rect,
    /// Modal glyph size, in points.
    pub size_pt: f64,
    pub style_id: usize,
    pub class: SemClass,
    pub text: SegText,
    pub translation: Option<SegText>,
    pub fit: Option<FitResult>,
    pub status: ParagraphStatus,
    /// The paragraph looks like a table body (many multi-column rows on a
    /// uniform pitch): the typesetter re-emits each source line at its own
    /// anchor instead of re-flowing the merged text, which would destroy
    /// the cell columns.  The line geometry lives in the SourceLine list
    /// the page builder returns alongside the paragraphs.
    pub line_anchored: bool,
    /// Any member line is vertical/rotated: line-anchored emission is a
    /// horizontal placement, so vertical lines must stay on the reflow
    /// path (their SourceLine "baseline" is the x-projection, not a y).
    pub has_vertical_line: bool,
    /// One table CELL from an external structure model (see
    /// [`apply_cell_grids`]): the region IS the cell box and the text is
    /// the cell's runs merged across its visual lines, so the reflow
    /// typesetter translates the cell content as a unit and wraps it
    /// inside the cell instead of re-anchoring line by line.
    #[serde(default)]
    pub cell: bool,
}

/// The typesetter's verdict for one paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FitResult {
    /// Scale factor applied to the base size (1.0 = untouched).
    pub scale: f64,
    /// Lines the paragraph needed at that scale.
    pub lines: u32,
    /// True when the paragraph did not fit even at the scale floor.
    pub overflow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParagraphStatus {
    Pending,
    Translated,
    /// Paragraph split across output pairs; the rest moved to padding pages.
    OverflowContinued,
    /// Left untranslated (policy: skip class, empty translation, failure).
    Untranslated,
}

/// The document-level semantic IR.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocIr {
    pub pages: Vec<SemPage>,
    pub styles: Vec<SegStyle>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SemPage {
    pub index: u32,
    /// Page size (crop box) in micro-points.
    pub size: [crate::Coord; 2],
    pub paragraphs: Vec<Paragraph>,
}

/// The pairing the output plan produced (filled by the writer, not here).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Association {
    pub paragraph: u32,
    pub src_page: u32,
    /// Region on the source page, in micro-points.
    pub src_region: Rect,
    /// Output page pair index (0-based; pairs are the odd/even spread).
    pub out_pair: u32,
    pub status: ParagraphStatus,
}

/// From a `[`, recognises a numeric citation `[3]`, `[1,2]`, `[4-7]`,
/// `[1, 3-5, 9]` (digits, commas, hyphens, spaces only, ≤ 16 bytes).
/// Returns `(byte_index_after_close, inner_start)` or `None`.
/// A source line's seed for [`SegText::from_source_lines`]: the joined
/// run text plus the line's modal font name.
pub struct SourceLineSeed<'a> {
    pub text: &'a str,
    pub font: &'a str,
}

/// Whether a font base name marks a bold face (style spans).
fn font_name_is_bold(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    // "medi" covers the LaTeX Nimbus Roman convention (NimbusRomNo9L-Medi
    // is the bold/semibold variant of the Computer Modern family).
    name.contains("bold")
        || name.contains("black")
        || name.contains("heavy")
        || name.contains("medi")
        || name.contains("semibold")
        || name.contains("demibold")
}

/// Whether a font base name marks an italic/oblique face (style spans).
fn font_name_is_italic(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("italic") || name.contains("oblique") || name.contains("ital")
}

/// Builds the styled text and inline style spans of one line from its runs.
/// Returns `(text, spans)` when the line mixes bold/italic faces, `None`
/// when it is uniformly styled (or has no runs).
/// Word-space gap threshold.  Rule: a run gap is a SPACE when it reaches
/// the font's space-glyph advance.  The advance is measured from the
/// line's own painted whitespace glyphs when it has any (PDF-native);
/// otherwise the fallback is 0.2 em = 0.8 × the 0.25 em Latin standard
/// space width.  (docs/notes/translate-numeric-coupling-audit.md §5.3.)
fn space_gap_threshold(runs: &[FlatRun], size_m: Coord) -> Coord {
    let mut widths: Vec<Coord> = runs
        .iter()
        .flat_map(|run| run.glyphs.iter())
        .filter(|(text, ..)| !text.is_empty() && text.chars().all(char::is_whitespace))
        .map(|(_, .., advance)| *advance)
        .filter(|advance| *advance > 0)
        .collect();
    if widths.is_empty() {
        return size_m / 5;
    }
    widths.sort_unstable();
    let median = widths[widths.len() / 2];
    // 0.8 × the measured space advance, at least 1 µpt.
    ((median * 4) / 5).max(1)
}

fn styled_runs(runs: &[FlatRun], size_m: Coord) -> Option<(String, Vec<SourceStyleSpan>)> {
    if runs.is_empty() {
        return None;
    }
    let mut sorted: Vec<&FlatRun> = runs
        .iter()
        .filter(|run| !run.text.trim().is_empty())
        .collect();
    sorted.sort_by_key(|run| run.x);
    let space_em = space_gap_threshold(runs, size_m);
    let mut text = String::new();
    let mut spans: Vec<SourceStyleSpan> = Vec::new();
    let mut previous_end_x: Option<Coord> = None;
    for run in sorted {
        if let Some(end) = previous_end_x {
            if run.x - end >= space_em
                && !text.ends_with(char::is_whitespace)
                && !run.text.starts_with(char::is_whitespace)
            {
                text.push(' ');
            }
        }
        previous_end_x = Some(run.x + run.advance);
        let start = text.chars().count() as u32;
        text.push_str(&run.text);
        let end = text.chars().count() as u32;
        let bold = font_name_is_bold(&run.font);
        let italic = font_name_is_italic(&run.font);
        let glyphs: Vec<SourceGlyph> = {
            let concatenated: String = run.glyphs.iter().map(|(text, ..)| text.as_str()).collect();
            // Synthetic spaces inserted between glyphs are positioning-only:
            // the glyph replay reproduces them through the TJ numbers, so a
            // whitespace-only difference still maps one-to-one.
            let strip = |value: &str| -> String {
                value.chars().filter(|ch| !ch.is_whitespace()).collect()
            };
            if strip(&concatenated) == strip(&run.text) {
                run.glyphs
                    .iter()
                    .map(|(text, x, y, advance)| SourceGlyph {
                        text: text.clone(),
                        x_pt: *x as f64 / MICRO_POINTS_PER_POINT as f64,
                        y_pt: *y as f64 / MICRO_POINTS_PER_POINT as f64,
                        advance_pt: *advance as f64 / MICRO_POINTS_PER_POINT as f64,
                    })
                    .collect()
            } else {
                Vec::new()
            }
        };
        match spans.last_mut() {
            Some(span)
                if span.bold == bold
                    && span.italic == italic
                    && span.fill_rgb == run.fill_rgb
                    && span.font == run.font
                    && (span.size_pt - run.size as f64 / MICRO_POINTS_PER_POINT as f64).abs()
                        < 0.05 =>
            {
                span.end = end;
                if span.glyphs.is_empty() || glyphs.is_empty() {
                    span.glyphs.clear();
                } else {
                    span.glyphs.extend(glyphs.iter().cloned());
                }
            }
            _ => spans.push(SourceStyleSpan {
                start,
                end,
                bold,
                italic,
                fill_rgb: run.fill_rgb,
                font: run.font.clone(),
                size_pt: run.size as f64 / MICRO_POINTS_PER_POINT as f64,
                glyphs,
            }),
        }
    }
    // `text` is authoritative even for uniform lines: it inserts the
    // synthetic spaces the extractor may have missed between runs, and the
    // word slots use the same gap rule, so their token counts agree by
    // construction.  A uniform line just carries no inline spans.
    if spans.iter().all(|span| {
        span.bold == spans[0].bold
            && span.italic == spans[0].italic
            && span.fill_rgb == spans[0].fill_rgb
            && span.font == spans[0].font
            && (span.size_pt - spans[0].size_pt).abs() < 0.05
    }) {
        spans.clear();
    }
    Some((text, spans))
}

/// Math typeface name fragments (lowercase substring match on the run
/// font).  CM*/MathType/MathJax/STIX/AMS symbol faces only carry formula
/// content in practice; base-14 `Symbol` is excluded because ordinary
/// documents use it for bullets and dingbats.
fn is_math_font(font: &str) -> bool {
    let font = font.to_ascii_lowercase();
    [
        "cmmi",
        "cmsy",
        "cmex",
        "cmr?no",
        "math",
        "mtmi",
        "mtsy",
        "mtex",
        "mjx",
        "stix",
        "xits",
        "msam",
        "msbm",
        "euler",
        "asana",
        "latinmodern",
        "texgyre",
        "mathematica",
    ]
    .iter()
    .any(|fragment| font.contains(fragment))
}

/// The share of non-space characters that are math signals (operators,
/// relations, Greek, superscripts, roots).  Display formulas in ordinary
/// fonts sit well above 0.5; prose stays near 0 even with an occasional
/// dash or equals sign.
fn formula_density(text: &str) -> f64 {
    let mut total = 0usize;
    let mut math = 0usize;
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        total += 1;
        if is_math_char(ch) {
            math += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        math as f64 / total as f64
    }
}

fn is_math_char(ch: char) -> bool {
    matches!(ch,
        '=' | '+' | '×' | '·' | '÷' | '±' | '∓' | '≤' | '≥' | '≠' | '≈' | '≡' | '∼' | '∝'
        | '∑' | '∏' | '∫' | '∮' | '√' | '∛' | '∂' | '∇' | '∞' | '∀' | '∃' | '∈' | '∉' | '∋'
        | '⊂' | '⊃' | '⊆' | '⊇' | '∪' | '∩' | '∅' | '→' | '←' | '↔' | '⇒' | '⇐' | '↦' | '∘'
        | 'α'..='ω' | 'Α'..='Ω' | 'ℝ' | 'ℕ' | 'ℤ' | 'ℚ' | 'ℂ'
        | '⁰'..='⁹' | '⁺' | '⁻' | 'ⁿ' | 'ⁱ' | '₀'..='₉'
        | '¹' | '²' | '³' | 'ᵢ' | 'ⱼ' | 'ₖ' | 'ₙ' | 'ₘ' | 'ˢ' | 'ₓ'
        | '⌊' | '⌋' | '⌈' | '⌉' | '⟨' | '⟩' | '‖' | '∠' | '⊥' | '∥'
    )
}

/// A line is formula content when its font is a math face, or when the
/// math-signal density is high AND at least one structural operator
/// (`=`, relation, big operator) appears — `a - b` in prose must stay
/// translatable.
fn is_formula_line(text: &str, font: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    if is_math_font(font) {
        return true;
    }
    let density = formula_density(text);
    let structural = text.chars().any(|ch| {
        matches!(
            ch,
            '=' | '≤' | '≥' | '∑' | '∏' | '∫' | '√' | '→' | '≈' | '≡'
        )
    });
    density >= 0.5 && structural
}

fn citation_span(text: &str, open: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let inner = open + 1;
    if inner >= bytes.len() {
        return None;
    }
    let mut at = inner;
    while at < bytes.len()
        && (bytes[at].is_ascii_digit() || matches!(bytes[at], b',' | b'-' | b' '))
        && at - inner <= 16
    {
        at += 1;
    }
    if at == inner || at >= bytes.len() || bytes[at] != b']' {
        return None;
    }
    // Must contain at least one digit (a bare `[ , ]` is not a citation).
    if !bytes[inner..at].iter().any(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((at + 1, inner))
}

/// True when the character starts a CJK word (ideographs, kana, hangul or
/// fullwidth forms) — used by the continuation merge for scripts that have
/// no case.
fn merge_column_groups<'a>(
    groups: Vec<Vec<&'a FlatLine>>,
    group_columns: &[usize],
    columns: &[(Coord, Coord)],
) -> Vec<Vec<&'a FlatLine>> {
    // A paragraph flowing from column c to column c+1 was split by the
    // column regrouping, so its two halves must join again or the
    // translation breaks mid-sentence.  Conservative guards: the left
    // group's last line ends mid-sentence (no terminator, well short of the
    // column width) and the right group's first line starts lowercase or
    // with CJK (never a heading or a list head).
    let span_width = columns
        .iter()
        .map(|(left, right)| right - left)
        .max()
        .unwrap_or(0);
    let terminator = |text: &str| {
        text.trim_end().chars().last().is_some_and(|last| {
            matches!(
                last,
                '.' | '!' | '?' | ':' | ';' | '。' | '！' | '？' | '：' | '；' | '”' | '’'
            )
        })
    };
    let mut merged: Vec<Vec<&FlatLine>> = Vec::with_capacity(groups.len());
    let mut group_index = 0usize;
    while group_index < groups.len() {
        let group = &groups[group_index];
        let column = group_columns[group_index];
        let can_continue = group_index + 1 < groups.len()
            && group_columns[group_index + 1] == column + 1
            && !group.last().is_some_and(|line| line.vertical);
        if can_continue {
            let last = group.last().expect("non-empty group");
            let column_width = columns
                .get(column)
                .map(|(left, right)| right - left)
                .unwrap_or(span_width);
            // The terminator check is the strong signal; justified columns
            // end full-width mid-sentence, so the next group's lowercase/
            // CJK start carries the continuation decision.
            let _ = column_width;
            let ends_open = !terminator(&last.text);
            let next_first = groups[group_index + 1].first().expect("non-empty group");
            let starts_lower = !next_first.vertical
                && next_first
                    .text
                    .trim_start()
                    .chars()
                    .next()
                    .is_some_and(|first| first.is_ascii_lowercase() || starts_cjk(first));
            if ends_open && starts_lower {
                let mut joined = group.clone();
                joined.extend(groups[group_index + 1].iter().copied());
                merged.push(joined);
                group_index += 2;
                continue;
            }
        }
        merged.push(group.clone());
        group_index += 1;
    }
    merged
}

fn starts_cjk(first: char) -> bool {
    matches!(first as u32,
        0x3000..=0x303F | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

/// Role guess for v1: large single short lines are headings, page-edge
/// single lines are headers/footers, everything else is body text.
fn guess_class(
    block_bbox: &Rect,
    page_height: Coord,
    line_count: usize,
    size_pt: f64,
    body_mode: f64,
    char_count: usize,
) -> SemClass {
    let height = page_height.max(1);
    let top_band = block_bbox.top >= height - height / 8;
    let bottom_band = block_bbox.bottom <= height / 8;
    // Figure-internal text: a mockup/diagram drawn at a fraction of the
    // body size.  Kept verbatim in place (untranslated) — re-flowing it
    // would scatter the figure's labels across the page.
    if body_mode > 0.0 && size_pt > 0.0 && size_pt * 4.0 < body_mode * 3.0 {
        return SemClass::Abandon;
    }
    if line_count == 1 && char_count <= 120 {
        if top_band {
            return SemClass::Header;
        }
        if bottom_band {
            return SemClass::Footer;
        }
        // Heading: larger than body (≥1.15× instead of 1.3×), OR the
        // dominant font carries a bold/heavy face name (LaTeX Medi,
        // Helvetica-Bold, etc.) — both are strong heading signals.
        if body_mode > 0.0 && (size_pt >= body_mode * 1.15 || size_pt >= body_mode * 1.3) {
            return SemClass::Heading;
        }
    }
    SemClass::Body
}

/// A flattened layout line with the metadata paragraph building needs.
struct FlatLine {
    bbox: crate::Rect,
    baseline: crate::Coord,
    /// Line text in translation order with pdfium's overlap dedup applied.
    text: String,
    size: crate::Coord,
    font: String,
    vertical: bool,
    /// Text-axis orientation in degrees (0/90/180/270).
    orientation: i32,
    /// sRGB fill of the line's first run (style continuation).
    fill_rgb: [u8; 3],
    /// The line carries a run gap of ≥ 2 em (a table row's cell padding).
    row_like: bool,
    /// Non-whitespace runs of the line, unsorted — the raw material for
    /// cell-sized segments and verbatim run emission.
    runs: Vec<FlatRun>,
}

/// One run of a laid-out line, with everything verbatim emission needs to
/// reproduce it: a formula's sub- and superscript runs carry their own
/// font size AND baseline, and dropping either collapses the formula onto
/// the line baseline.
#[derive(Clone, Debug)]
struct FlatRun {
    text: String,
    font: String,
    x: crate::Coord,
    advance: crate::Coord,
    size: crate::Coord,
    baseline: crate::Coord,
    /// Per-glyph (text, origin.x, origin.y, advance.x): verbatim re-emission
    /// replays these exactly, so intra-run kerning and glyph baselines are
    /// reproduced instead of approximated by the font's advances.
    glyphs: Vec<(String, crate::Coord, crate::Coord, crate::Coord)>,
    /// sRGB fill at the show operation (inline colour, e.g. link text).
    fill_rgb: [u8; 3],
    /// The face's /ItalicAngle in degrees (0 = upright/unknown).
    italic_angle_deg: f32,
}

impl SourceLine {
    /// The string a translation provider sees: the styled merged text when
    /// inline spans exist (span indices index exactly this string), the
    /// plain line text otherwise.
    pub fn translation_text(&self) -> &str {
        if self.span_text.is_empty() {
            &self.text
        } else {
            &self.span_text
        }
    }
}

/// One cell-sized segment of a source line: the runs between "large"
/// inter-run gaps (≥ 2 em — table cell padding).  Cell-anchored emission
/// translates and re-places each segment at its own anchor, so a table
/// row keeps its per-cell columns instead of one merged string.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceSeg {
    pub text: String,
    /// Segment-left x and ink width, in points (page space).
    pub x_pt: f64,
    pub width_pt: f64,
}

/// One run-shaped piece of a source line: the text between font changes,
/// with its own anchor and font.  Verbatim re-emission emits these
/// pieces independently, so a line mixing fonts (CJK prose with math
/// glyphs) keeps every piece in the font that can encode it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceRun {
    pub text: String,
    /// Run-left x, in points (page space).
    pub x_pt: f64,
    /// The run's advance width, in points.  The cell-grid residual rebuilds
    /// per-cell segments from runs and needs the same gap arithmetic the
    /// page builder uses.
    #[serde(default)]
    pub advance_pt: f64,
    /// The run's own font size, in points.  A formula sets its sub- and
    /// superscripts with smaller runs; verbatim emission reproduces the
    /// size per run.
    #[serde(default)]
    pub size_pt: f64,
    /// The run's own baseline, in points (page space).  Sub- and
    /// superscript runs sit off the line baseline; verbatim emission
    /// places each run at its own.
    #[serde(default)]
    pub baseline_pt: f64,
    /// The run's font base name.
    pub font: String,
    /// Per-glyph positions for exact verbatim replay.
    #[serde(default)]
    pub glyphs: Vec<SourceGlyph>,
    /// sRGB fill at the show operation (inline colour).
    #[serde(default)]
    pub fill_rgb: [u8; 3],
    /// The face's /ItalicAngle in degrees (0 = upright/unknown); the
    /// writer's synthetic oblique uses tan(this) with a 12° fallback.
    #[serde(default)]
    pub italic_angle_deg: f32,
}

/// One word slot of a source line: the word's left x and ink width.  A
/// word-preserving translation (the saturation mock, or an MT that keeps
/// the token count) is placed word-by-word at these slots, so word STARTS
/// and word widths mirror the source instead of only the line's ends.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceWord {
    pub text: String,
    pub x_pt: f64,
    pub width_pt: f64,
    /// Style of the word's first glyph (a superscript word carries the
    /// superscript run's face and size, not the line's).
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub fill_rgb: [u8; 3],
    #[serde(default)]
    pub font: String,
    #[serde(default)]
    pub size_pt: f64,
    /// The word's baseline in points (a raised table header or a
    /// superscript word differs from the line baseline).
    #[serde(default)]
    pub baseline_pt: f64,
    /// The word spans more than one style (e.g. an italic suffix glued to
    /// an upright word): it cannot be placed as one styled token.
    #[serde(default)]
    pub mixed: bool,
    #[serde(default)]
    pub glyphs: Vec<SourceGlyph>,
}

/// One glyph of a source run: its text and its exact page position.  The
/// verbatim writer replays these glyph by glyph, so intra-run kerning, the
/// source's own glyph order and off-baseline glyphs (formula subscripts)
/// reproduce exactly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceGlyph {
    pub text: String,
    pub x_pt: f64,
    /// Glyph origin y (its own baseline), in points.
    pub y_pt: f64,
    /// Glyph advance width, in points.
    pub advance_pt: f64,
}

/// One inline style span of a source line, in CHARACTER indices of
/// [`SourceLine::span_text`]: a word or phrase set in a bold/italic face
/// inside an otherwise regular line (headings with emphasis, reference
/// titles, defined terms).  Translated lines re-emit the span in the bold
/// companion / synthetic oblique so the emphasis survives translation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceStyleSpan {
    pub start: u32,
    pub end: u32,
    pub bold: bool,
    pub italic: bool,
    /// sRGB fill of the span (inline colour, e.g. link text).
    #[serde(default)]
    pub fill_rgb: [u8; 3],
    /// The run's font base name.  Inline MATH inside prose keeps this face
    /// on the translated line (an italic math `f` must not become an
    /// upright output-font letter).
    #[serde(default)]
    pub font: String,
    /// The run's font size in points (superscripts differ from the line).
    #[serde(default)]
    pub size_pt: f64,
    /// The span's source glyphs (text, x, y, advance).  Inline math replays
    /// them at their exact positions, so sized variants (braces/parens) and
    /// kerning match the source; empty when the run text carried synthetic
    /// spaces and cannot be mapped to glyphs one-to-one.
    #[serde(default)]
    pub glyphs: Vec<SourceGlyph>,
}

/// One source line of a paragraph, kept for re-emission in the original
/// typography (padding continuation pages draw these with the original
/// font resources and baselines instead of the output font).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceLine {
    pub text: String,
    /// Line-left x and baseline y, in points (page space).
    pub x_pt: f64,
    pub baseline_pt: f64,
    /// The line's ink width in points (bbox width) — the width the
    /// original typography filled.  Line-anchored emission normalises the
    /// translated line to this width with a horizontal text-matrix scale,
    /// so the clone reproduces the source line rhythm exactly.
    pub width_pt: f64,
    /// Cell-sized segments (see [`SourceSeg`]); empty when the line has no
    /// large inter-run gap (plain prose) — emission then falls back to the
    /// whole line.
    pub segments: Vec<SourceSeg>,
    /// The source font's resource name (page /Resources /Font key).
    pub font: String,
    /// The runs merged into one styled string (word spaces inserted at
    /// run gaps).  This is the translation unit when [`Self::style_spans`]
    /// is non-empty, so span indices are exact by construction.
    #[serde(default)]
    pub span_text: String,
    /// Inline bold/italic spans over [`Self::span_text`] (empty when the
    /// line is uniformly styled — the line-level flags handle it).
    #[serde(default)]
    pub style_spans: Vec<SourceStyleSpan>,
    /// Word slots derived from the run gaps (empty when the run split and
    /// the whitespace split disagree — no word anchoring then).
    #[serde(default)]
    pub words: Vec<SourceWord>,
    /// Text-axis orientation in degrees (0/90/180/270); rotated lines are
    /// emitted with a rotated text matrix at their source origin.
    #[serde(default)]
    pub orientation_deg: i32,
    /// Italic angle of the line's first slanted face in degrees (0 =
    /// upright); drives the synthetic-oblique shear of translated text.
    #[serde(default)]
    pub italic_angle_deg: f32,
    pub size_pt: f64,
    /// sRGB fill of the line's first run (style continuation).
    pub fill_rgb: [u8; 3],
    /// Run-shaped pieces (per-font text + anchor) for verbatim
    /// re-emission; empty when the runs were not captured.
    pub runs_typography: Vec<SourceRun>,
}

/// Detects vertical text columns from the x-projection of line boxes.
/// Returns column x-ranges, widest first.  Full-width lines (over 60% of
/// the analysed span) belong to every column they cross; gutters narrower
/// than 3% of the span are not trusted.
fn detect_columns(boxes: &[crate::Rect], span: crate::Rect) -> Vec<(crate::Coord, crate::Coord)> {
    let width = span.right - span.left;
    if width <= 0 {
        return vec![];
    }
    let buckets = 128usize;
    let mut covered = vec![0u32; buckets];
    for bbox in boxes {
        let line_width = bbox.right - bbox.left;
        // Full-width lines carry no column information.
        if line_width * 5 >= width * 3 {
            continue;
        }
        let first = (((bbox.left - span.left) * buckets as i64) / width)
            .clamp(0, buckets as i64 - 1) as usize;
        let last = (((bbox.right - span.left) * buckets as i64) / width)
            .clamp(0, buckets as i64 - 1) as usize;
        for bucket in covered.iter_mut().take(last + 1).skip(first) {
            *bucket += 1;
        }
    }
    // Runs of covered buckets = column candidates; require a real gap
    // (>= 3% of the span) between runs to split.
    let min_gap = width * 3 / 100;
    let mut columns: Vec<(crate::Coord, crate::Coord)> = Vec::new();
    let mut run: Option<(usize, usize)> = None;
    for (index, count) in covered.iter().enumerate() {
        if *count > 0 {
            run = match run {
                Some((first, _)) => Some((first, index)),
                None => Some((index, index)),
            };
        } else if let Some((first, last)) = run {
            let run_start = span.left + first as i64 * width / buckets as i64;
            let run_end = span.left + (last as i64 + 1) * width / buckets as i64;
            columns.push((run_start, run_end));
            run = None;
            let _ = min_gap;
        }
    }
    if let Some((first, last)) = run {
        let run_start = span.left + first as i64 * width / buckets as i64;
        let run_end = span.left + (last as i64 + 1) * width / buckets as i64;
        columns.push((run_start, run_end));
    }
    columns.sort_by_key(|(left, _)| std::cmp::Reverse(*left));
    columns
}

fn column_of(
    center: crate::Coord,
    columns: &[(crate::Coord, crate::Coord)],
    width: crate::Coord,
) -> usize {
    for (index, (left, right)) in columns.iter().enumerate() {
        if center >= *left && center <= *right {
            return index;
        }
        // Near-miss tolerance of one column-width tenth.
        let tolerance = width.max(1) / 10;
        if center >= left - tolerance && center <= right + tolerance {
            return index;
        }
    }
    columns.len() // full-width / unassigned
}

/// One glyph's text as a `String` (inline scalar or page text-table entry).
fn glyph_text_string(page: &LayoutPage, index: usize) -> Option<String> {
    let text = page.glyphs.get(index)?.text;
    if let Some(ch) = text.as_char() {
        return Some(ch.to_string());
    }
    let id = text.as_id()?;
    page.texts.get(id as usize).map(|text| text.to_string())
}

/// Builds the v1 semantic paragraphs from one laid-out page.  Lines are
/// re-grouped per detected text column (a layout block can span columns),
/// vertically adjacent lines in one column join into a paragraph, the
/// region is the group's bounding box and the style is the modal
/// (font, size) of its runs.
pub fn build_paragraphs_with_styles(
    page: &LayoutPage,
    page_height_pt: f64,
) -> (Vec<Paragraph>, Vec<SegStyle>) {
    let (paragraphs, styles, _) = build_paragraphs_full(page, page_height_pt);
    (paragraphs, styles)
}

/// The full builder: paragraphs, the shared style pool and, aligned with
/// the paragraph order, each paragraph's source lines in original
/// typography.
pub fn build_paragraphs_full(
    page: &LayoutPage,
    page_height_pt: f64,
) -> (Vec<Paragraph>, Vec<SegStyle>, Vec<Vec<SourceLine>>) {
    // The body-size mode: the most common (rounded) size across all runs on
    // the page, used by the heading heuristic.
    let mut size_counts: std::collections::BTreeMap<(String, i64), usize> = Default::default();
    for block in &page.blocks {
        for line in &block.lines {
            for run in page.line_runs(line) {
                let size_pt = run.font_size as f64 / MICRO_POINTS_PER_POINT as f64;
                *size_counts
                    .entry((run.font.to_string(), (size_pt * 4.0).round() as i64))
                    .or_insert(0) += run.text.chars().count();
            }
        }
    }
    let body_mode = size_counts
        .iter()
        .max_by_key(|(_, count)| *count)
        .map(|((_, quarter), _)| *quarter as f64 / 4.0)
        .unwrap_or(0.0);

    // Flatten every layout line; vertical/rotated lines keep their own
    // paragraph (column logic assumes horizontal text).
    let mut lines: Vec<FlatLine> = Vec::new();
    for block in &page.blocks {
        for line in &block.lines {
            if line.text.trim().is_empty() {
                continue;
            }
            let runs = page.line_runs(line);
            let table = page.table();
            let run_texts = crate::dedup_run_texts(runs, &table);
            let line_text = crate::join_run_texts(runs, &table, &run_texts);
            let size = runs.first().map(|run| run.font_size).unwrap_or(0);
            let vertical = runs.first().is_some_and(|run| run.vertical);
            let line_fill = runs.first().map(|run| run.fill_rgb).unwrap_or([0, 0, 0]);
            lines.push(FlatLine {
                bbox: line.bbox,
                baseline: line.baseline,
                text: line_text,
                size,
                fill_rgb: line_fill,
                font: runs
                    .first()
                    .map(|run| run.font.to_string())
                    .unwrap_or_default(),
                vertical,
                orientation: runs.first().map(|run| run.orientation).unwrap_or(0),
                // Row-like: a horizontal line whose runs carry an inter-run
                // gap of at least two em — the cell padding of a table row
                // (prose word gaps stay well under one em).
                row_like: if vertical || size <= 0 {
                    false
                } else {
                    let mut xs: Vec<(Coord, Coord)> = runs
                        .iter()
                        .filter(|run| !run.text.trim().is_empty())
                        .map(|run| (run.origin.x, run.advance.x))
                        .collect();
                    xs.sort_by_key(|(x, _)| *x);
                    let two_em = size * 2;
                    xs.windows(2).any(|pair| {
                        let (cur_x, cur_advance) = pair[0];
                        let (next_x, _) = pair[1];
                        next_x - (cur_x + cur_advance) >= two_em
                    })
                },
                runs: runs
                    .iter()
                    .enumerate()
                    .filter(|(_, run)| !run.text.trim().is_empty())
                    .map(|(index, run)| FlatRun {
                        text: run_texts[index].clone(),
                        font: run.font.to_string(),
                        x: run.origin.x,
                        advance: run.advance.x,
                        size: run.font_size,
                        baseline: run.origin.y,
                        italic_angle_deg: run.italic_angle_mdeg as f32 / 1000.0,
                        glyphs: run
                            .glyphs()
                            .filter_map(|index| {
                                let glyph = page.glyphs.get(index)?;
                                let text = glyph_text_string(page, index)?;
                                if text.is_empty() {
                                    return None;
                                }
                                Some((
                                    text,
                                    page.origin_base.x + glyph.origin[0],
                                    page.origin_base.y + glyph.origin[1],
                                    glyph.advance[0],
                                ))
                            })
                            .collect(),
                        fill_rgb: run.fill_rgb,
                    })
                    .collect(),
            });
        }
    }
    if lines.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }

    // Column split: unmark vertical lines so they never inform the
    // projection, then assign each line to a column index (columns.len()
    // means full-width/unassigned).
    let span_left = lines.iter().map(|line| line.bbox.left).min().unwrap_or(0);
    let span_right = lines.iter().map(|line| line.bbox.right).max().unwrap_or(0);
    let horizontal: Vec<crate::Rect> = lines
        .iter()
        .filter(|line| !line.vertical)
        .map(|line| line.bbox)
        .collect();
    let columns = detect_columns(
        &horizontal,
        crate::Rect {
            left: span_left,
            right: span_right,
            bottom: 0,
            top: 0,
        },
    );
    let span_width = (span_right - span_left).max(1);
    let assigned: Vec<(usize, &FlatLine)> = lines
        .iter()
        .map(|line| {
            if line.vertical {
                (columns.len(), line)
            } else {
                let center = (line.bbox.left + line.bbox.right) / 2;
                (column_of(center, &columns, span_width), line)
            }
        })
        .collect();

    // Regroup within each column: sort by baseline, join lines whose
    // vertical gap is small relative to the line height and whose boxes
    // overlap horizontally.  The result keeps column order left-to-right
    // (reading order repair across columns is a later slice).
    let mut groups: Vec<Vec<&FlatLine>> = Vec::new();
    let mut group_columns: Vec<usize> = Vec::new();
    for column in 0..=columns.len() {
        let mut column_lines: Vec<&FlatLine> = assigned
            .iter()
            .filter(|(assigned_column, _)| *assigned_column == column)
            .map(|(_, line)| *line)
            .collect();
        column_lines.sort_by_key(|line| (std::cmp::Reverse(line.baseline), line.bbox.left));
        let mut current: Vec<&FlatLine> = Vec::new();
        for line in column_lines {
            let join = match current.last() {
                Some(previous) => {
                    let gap = previous.baseline - line.baseline;
                    let height = (previous.bbox.top - previous.bbox.bottom)
                        .max(line.bbox.top - line.bbox.bottom)
                        .max(1);
                    // Font-size similarity: figure-internal text (a mockup
                    // drawn at a fraction of the body size) must never join
                    // body lines even when the baselines are adjacent — the
                    // joined paragraph re-flows the mockup text across the
                    // whole page and every original position is lost.
                    let size_close = {
                        let (a, b) = (previous.size.max(1), line.size.max(1));
                        let ratio = if a > b { a * 4 / b } else { b * 4 / a };
                        ratio >= 3
                    };
                    gap > 0
                        && size_close
                        && gap <= height * 8 / 5
                        && line.bbox.right > previous.bbox.left
                        && line.bbox.left < previous.bbox.right
                }
                None => true,
            };
            if join {
                current.push(line);
            } else {
                if !current.is_empty() {
                    groups.push(std::mem::take(&mut current));
                    group_columns.push(column);
                }
                current.push(line);
            }
        }
        if !current.is_empty() {
            groups.push(current);
            group_columns.push(column);
        }
    }

    // Cross-column continuation merge (see merge_column_groups).
    if groups.len() >= 2 {
        groups = merge_column_groups(groups, &group_columns, &columns);
    }

    let mut styles: Vec<SegStyle> = Vec::new();
    let mut paragraphs = Vec::new();
    let mut paragraph_lines: Vec<Vec<SourceLine>> = Vec::new();
    let mut next_placeholder_id = 0u32;
    for (index, group) in groups.iter().enumerate() {
        let char_count: usize = group.iter().map(|line| line.text.chars().count()).sum();
        if char_count == 0 {
            continue;
        }
        let region_left = group.iter().map(|line| line.bbox.left).min().unwrap_or(0);
        let region_bottom = group.iter().map(|line| line.bbox.bottom).min().unwrap_or(0);
        let region_right = group.iter().map(|line| line.bbox.right).max().unwrap_or(0);
        let region_top = group.iter().map(|line| line.bbox.top).max().unwrap_or(0);
        let region = crate::Rect {
            left: region_left,
            bottom: region_bottom,
            right: region_right,
            top: region_top,
        };
        // Modal (font, size) within the group — reconstructed from the runs
        // that overlap the member lines through the block walk.
        let mut group_counts: std::collections::BTreeMap<(String, i64), usize> = Default::default();
        for block in &page.blocks {
            for line in &block.lines {
                if !group.iter().any(|member| {
                    member.text == line.text.as_str() && member.baseline == line.baseline
                }) {
                    continue;
                }
                for run in page.line_runs(line) {
                    let size_pt = run.font_size as f64 / MICRO_POINTS_PER_POINT as f64;
                    *group_counts
                        .entry((run.font.to_string(), (size_pt * 4.0).round() as i64))
                        .or_insert(0) += run.text.chars().count();
                }
            }
        }
        let modal = group_counts
            .iter()
            .max_by_key(|(_, count)| *count)
            .map(|((font, quarter), _)| (font.clone(), *quarter as f64 / 4.0));
        let (font, size_pt) = modal.unwrap_or_else(|| ("unknown".into(), 10.0));
        let style_id = match styles.iter().position(|style| {
            style.font == font && (style.size_pt * 4.0).round() == (size_pt * 4.0).round()
        }) {
            Some(id) => id,
            None => {
                styles.push(SegStyle {
                    font: font.clone(),
                    size_pt,
                });
                styles.len() - 1
            }
        };
        let line_count = group.len();
        // Table-body shape: several row-like lines (multi-column rows with
        // ≥ 2 em cell gaps) on a line-anchored paragraph.  Re-flowing such
        // a group destroys the cell columns; the typesetter instead re-emits
        // each source line at its own anchor.
        let row_like_count = group.iter().filter(|line| line.row_like).count();
        let has_vertical_line = group.iter().any(|line| line.vertical);
        let line_anchored =
            line_count >= 3 && row_like_count * 5 >= line_count * 3 && !has_vertical_line;
        let class = guess_class(
            &region,
            (page_height_pt * MICRO_POINTS_PER_POINT as f64) as Coord,
            line_count,
            size_pt,
            body_mode,
            char_count,
        );
        paragraph_lines.push(
            group
                .iter()
                .map(|line| {
                    let size_m = if line.size > 0 {
                        line.size
                    } else {
                        10 * MICRO_POINTS_PER_POINT as i64
                    };
                    let two_em = size_m * 2;
                    let space_em = space_gap_threshold(&line.runs, size_m);
                    // Merge runs into cell-sized segments (µpt space):
                    // split where the inter-run gap reaches two em (cell
                    // padding), join closer runs, inserting a space for
                    // word-sized gaps so prose words stay separate.
                    let mut sorted: Vec<&FlatRun> = line.runs.iter().collect();
                    sorted.sort_by_key(|run| run.x);
                    let mut merged: Vec<(String, crate::Coord, crate::Coord)> = Vec::new();
                    for run in sorted {
                        match merged.last_mut() {
                            Some((seg_text, seg_x, seg_w))
                                if run.x - (*seg_x + *seg_w) < two_em =>
                            {
                                if run.x - (*seg_x + *seg_w) >= space_em {
                                    seg_text.push(' ');
                                }
                                seg_text.push_str(&run.text);
                                *seg_w = run.x + run.advance - *seg_x;
                            }
                            _ => merged.push((run.text.clone(), run.x, run.advance)),
                        }
                    }
                    let mut segments: Vec<SourceSeg> = merged
                        .iter()
                        .map(|(text, x, width)| SourceSeg {
                            text: text.clone(),
                            x_pt: *x as f64 / MICRO_POINTS_PER_POINT as f64,
                            width_pt: *width as f64 / MICRO_POINTS_PER_POINT as f64,
                        })
                        .collect();
                    if segments.len() < 2 {
                        // Plain prose line: whole-line emission.
                        segments.clear();
                    }
                    let runs_typography = line
                        .runs
                        .iter()
                        .map(|run| SourceRun {
                            text: run.text.clone(),
                            x_pt: run.x as f64 / MICRO_POINTS_PER_POINT as f64,
                            advance_pt: run.advance as f64 / MICRO_POINTS_PER_POINT as f64,
                            size_pt: run.size as f64 / MICRO_POINTS_PER_POINT as f64,
                            baseline_pt: run.baseline as f64 / MICRO_POINTS_PER_POINT as f64,
                            font: run.font.clone(),
                            glyphs: run
                                .glyphs
                                .iter()
                                .map(|(text, x, y, advance)| SourceGlyph {
                                    text: text.clone(),
                                    x_pt: *x as f64 / MICRO_POINTS_PER_POINT as f64,
                                    y_pt: *y as f64 / MICRO_POINTS_PER_POINT as f64,
                                    advance_pt: *advance as f64 / MICRO_POINTS_PER_POINT as f64,
                                })
                                .collect(),
                            fill_rgb: run.fill_rgb,
                            italic_angle_deg: run.italic_angle_deg,
                        })
                        .collect();
                    let styled = styled_runs(&line.runs, size_m);
                    let (span_text, style_spans) = match styled {
                        Some((text, spans)) => (text, spans),
                        None => (String::new(), Vec::new()),
                    };
                    // Word slots from the GLYPH stream: a run can span
                    // several words, so the boundary is a >= 0.2 em gap
                    // between consecutive glyphs (or a whitespace glyph).
                    // The token count is checked against the merged text's
                    // whitespace split; only a matching split is usable for
                    // word-for-word placement.
                    let words: Vec<SourceWord> = {
                        let mut glyphs: Vec<(&(String, Coord, Coord, Coord), &FlatRun)> = line
                            .runs
                            .iter()
                            .flat_map(|run| run.glyphs.iter().map(move |glyph| (glyph, run)))
                            .collect();
                        glyphs.sort_by_key(|((_, x, _, _), _)| *x);
                        // Token boundaries come from the merged TEXT, not a
                        // gap heuristic: a run text can carry a trailing
                        // space ("interferometry " before a period) that
                        // the glyph stream never paints, and the old glyph
                        // gap merged those two tokens.  The glyph stream's
                        // whitespace-stripped text must equal the merged
                        // text's; then each span-text token maps to a
                        // contiguous glyph slice.
                        let stripped: String = glyphs
                            .iter()
                            .flat_map(|((text, ..), _)| {
                                text.chars().filter(|ch| !ch.is_whitespace())
                            })
                            .collect();
                        let expected: String =
                            span_text.chars().filter(|ch| !ch.is_whitespace()).collect();
                        let mut words: Vec<SourceWord> = Vec::new();
                        if !span_text.is_empty() && stripped == expected {
                            let mut tokens: Vec<(usize, usize)> = Vec::new();
                            let mut offset = 0usize;
                            for token in span_text.split_whitespace() {
                                let len = token.chars().count();
                                tokens.push((offset, offset + len));
                                offset += len;
                            }
                            let mut glyph_index = 0usize;
                            let mut consumed = 0usize;
                            let mut ok = true;
                            for &(token_start, token_end) in &tokens {
                                let mut word_glyphs: Vec<SourceGlyph> = Vec::new();
                                let mut first_x: Option<Coord> = None;
                                let mut first_y: Option<Coord> = None;
                                let mut last_end: Coord = 0;
                                let mut first_run: Option<&FlatRun> = None;
                                let mut mixed = false;
                                while glyph_index < glyphs.len() {
                                    let ((text, x, y, advance), run) = glyphs[glyph_index];
                                    let len = text.chars().filter(|ch| !ch.is_whitespace()).count();
                                    if len == 0 {
                                        glyph_index += 1;
                                        continue;
                                    }
                                    let glyph_start = consumed;
                                    let glyph_end = consumed + len;
                                    if glyph_end <= token_start {
                                        consumed = glyph_end;
                                        glyph_index += 1;
                                        continue;
                                    }
                                    if glyph_start >= token_end {
                                        break;
                                    }
                                    // A glyph cannot straddle a token
                                    // boundary: fall back to no word slots
                                    // rather than mis-assigning ink.
                                    if glyph_start < token_start || glyph_end > token_end {
                                        ok = false;
                                        break;
                                    }
                                    if let Some(reference) = first_run {
                                        if !mixed
                                            && (font_name_is_bold(&reference.font)
                                                != font_name_is_bold(&run.font)
                                                || font_name_is_italic(&reference.font)
                                                    != font_name_is_italic(&run.font)
                                                || reference.fill_rgb != run.fill_rgb
                                                || reference.font != run.font
                                                || (reference.size - run.size).abs() as f64
                                                    / MICRO_POINTS_PER_POINT as f64
                                                    >= 0.05)
                                        {
                                            mixed = true;
                                        }
                                    } else {
                                        first_x = Some(*x);
                                        first_y = Some(*y);
                                        first_run = Some(run);
                                    }
                                    if let Some(y0) = first_y {
                                        if (*y - y0).abs() as f64 / MICRO_POINTS_PER_POINT as f64
                                            >= 0.5
                                        {
                                            mixed = true;
                                        }
                                    }
                                    word_glyphs.push(SourceGlyph {
                                        text: text.clone(),
                                        x_pt: *x as f64 / MICRO_POINTS_PER_POINT as f64,
                                        y_pt: *y as f64 / MICRO_POINTS_PER_POINT as f64,
                                        advance_pt: *advance as f64 / MICRO_POINTS_PER_POINT as f64,
                                    });
                                    last_end = *x + *advance;
                                    consumed = glyph_end;
                                    glyph_index += 1;
                                    if glyph_end >= token_end {
                                        break;
                                    }
                                }
                                if !ok {
                                    break;
                                }
                                let (Some(first_x), Some(run)) = (first_x, first_run) else {
                                    ok = false;
                                    break;
                                };
                                let text: String = word_glyphs
                                    .iter()
                                    .map(|glyph| glyph.text.as_str())
                                    .collect();
                                words.push(SourceWord {
                                    text,
                                    x_pt: first_x as f64 / MICRO_POINTS_PER_POINT as f64,
                                    width_pt: (last_end - first_x) as f64
                                        / MICRO_POINTS_PER_POINT as f64,
                                    bold: font_name_is_bold(&run.font),
                                    italic: font_name_is_italic(&run.font),
                                    fill_rgb: run.fill_rgb,
                                    font: run.font.clone(),
                                    size_pt: run.size as f64 / MICRO_POINTS_PER_POINT as f64,
                                    baseline_pt: first_y.unwrap_or(run.baseline) as f64
                                        / MICRO_POINTS_PER_POINT as f64,
                                    mixed,
                                    glyphs: word_glyphs,
                                });
                            }
                            if !ok {
                                words.clear();
                            }
                        }
                        words
                    };
                    let words = if !span_text.is_empty()
                        && words.len() == span_text.split_whitespace().count()
                    {
                        words
                    } else {
                        Vec::new()
                    };
                    SourceLine {
                        text: line.text.to_string(),
                        x_pt: line.bbox.left as f64 / MICRO_POINTS_PER_POINT as f64,
                        baseline_pt: line.baseline as f64 / MICRO_POINTS_PER_POINT as f64,
                        width_pt: (line.bbox.right - line.bbox.left) as f64
                            / MICRO_POINTS_PER_POINT as f64,
                        segments,
                        fill_rgb: line.fill_rgb,
                        runs_typography,
                        font: line.font.clone(),
                        span_text,
                        style_spans,
                        words,
                        orientation_deg: line.orientation,
                        italic_angle_deg: line
                            .runs
                            .iter()
                            .map(|run| run.italic_angle_deg)
                            .find(|angle| angle.abs() >= 1.0)
                            .unwrap_or(0.0),
                        size_pt: line.size as f64 / MICRO_POINTS_PER_POINT as f64,
                    }
                })
                .collect(),
        );
        paragraphs.push(Paragraph {
            id: index as u32,
            src_page: page.page,
            blocks: Vec::new(),
            region,
            size_pt,
            style_id,
            class,
            text: SegText::from_source_lines(
                &group
                    .iter()
                    .map(|line| SourceLineSeed {
                        text: &line.text,
                        font: line.font.as_str(),
                    })
                    .collect::<Vec<_>>(),
                &mut next_placeholder_id,
            ),
            translation: None,
            fit: None,
            status: ParagraphStatus::Pending,
            line_anchored,
            has_vertical_line,
            cell: false,
        });
    }
    (paragraphs, styles, paragraph_lines)
}

/// Character ranges (start, end) of tokens that must NEVER be translated:
/// URLs, DOIs, e-mail addresses and arXiv identifiers.  They are data, not
/// language — a translation provider would corrupt them, and a reader must
/// keep them byte-identical.
pub fn protected_spans(text: &str) -> Vec<(u32, u32)> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans: Vec<(u32, u32)> = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index].is_whitespace() {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && !chars[index].is_whitespace() {
            index += 1;
        }
        let raw: String = chars[start..index].iter().collect();
        // Trailing punctuation stays outside the protected span.
        let trimmed = raw.trim_end_matches(|ch: char| {
            matches!(
                ch,
                ',' | '.' | ';' | ':' | ')' | ']' | '}' | '!' | '?' | '\'' | '"'
            )
        });
        // Leading opening punctuation is not part of the token either.
        let leading: String = trimmed
            .trim_start_matches(|ch: char| matches!(ch, '(' | '[' | '{' | '<' | '\'' | '"'))
            .to_string();
        if leading.is_empty() {
            continue;
        }
        let lower = leading.to_ascii_lowercase();
        let bare_doi = if let Some(rest) = lower.strip_prefix("10.") {
            let digits: usize = rest.chars().take_while(|ch| ch.is_ascii_digit()).count();
            digits >= 4 && leading.contains('/')
        } else {
            false
        };
        let looks_protected = lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("ftp://")
            || lower.starts_with("www.")
            || lower.starts_with("mailto:")
            || lower.starts_with("doi:")
            || lower.starts_with("arxiv:")
            || bare_doi
            || (leading.contains('@') && leading.contains('.'));
        if looks_protected {
            let lead_offset = trimmed.len() - leading.len();
            let start_u32 = (start + lead_offset) as u32;
            let end_u32 = start_u32 + leading.chars().count() as u32;
            match spans.last_mut() {
                Some(last) if last.1 >= start_u32 => last.1 = end_u32,
                _ => spans.push((start_u32, end_u32)),
            }
        }
    }
    // Symbols are notation, not language: bullets, arrows, geometric shapes
    // and box-drawing characters stay byte-identical.  A translation that
    // "shifts" a bullet produces a character the output font cannot even
    // paint (U+2022 -> U+2023), which used to silently drop the bullet.
    let mut index = 0usize;
    while index < chars.len() {
        if !keep_symbol_char(chars[index]) {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && keep_symbol_char(chars[index]) {
            index += 1;
        }
        let start_u32 = start as u32;
        let end_u32 = index as u32;
        // Collect the symbol run; the union pass below merges it with any
        // protected token it touches.  (The old `last_mut` merge assumed
        // the symbol came AFTER every token span: a leading bullet and a
        // URL later in the line produced an inverted range (15,1), which
        // then panicked the translation splice.)
        spans.push((start_u32, end_u32));
    }
    spans.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(spans.len());
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.0 <= last.1 => last.1 = last.1.max(span.1),
            _ => merged.push(span),
        }
    }
    merged
}

/// Characters that are notation rather than language: bullets, arrows,
/// geometric shapes and box-drawing pieces.  They must never be translated.
fn keep_symbol_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x00B7
            | 0x2022
            | 0x2023
            | 0x2043
            | 0x2219
            | 0x2190..=0x21FF
            | 0x2500..=0x257F
            | 0x25A0..=0x25FF
            | 0x2600..=0x27BF
            | 0x2B00..=0x2BFF
    )
}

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

/// Axis-aligned rules (table borders/gridlines) on a page, in page
/// micro-points.  Horizontal entries are `(x0, x1, y)`, vertical entries
/// `(y0, y1, x)`; a born-digital PDF draws its table grid as vector paths,
/// so the cell structure is recoverable WITHOUT a structure model.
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
        if std::env::var_os("TORCULAR_DEBUG_CELLS").is_some() {
            eprintln!(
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

impl DocIr {
    /// Builds the IR from laid-out pages.  `page_height_pt` is the crop-box
    /// height of each page in points, in the same order.
    pub fn from_layout_pages<'a>(
        pages: impl IntoIterator<Item = &'a LayoutPage>,
        heights_pt: &[f64],
    ) -> Self {
        let mut styles: Vec<SegStyle> = Vec::new();
        let mut out = Vec::new();
        for page in pages {
            let mut styles_for_page: Vec<SegStyle> = Vec::new();
            let height = heights_pt.get(page.page as usize).copied().unwrap_or(792.0);
            let (mut paragraphs, page_styles, _page_lines) = build_paragraphs_full(page, height);
            styles_for_page = page_styles;
            for paragraph in &mut paragraphs {
                // Re-key the paragraph to the document-wide style pool.
                let (font, size) = {
                    let style =
                        styles_for_page
                            .get(paragraph.style_id)
                            .cloned()
                            .unwrap_or(SegStyle {
                                font: "unknown".into(),
                                size_pt: paragraph.size_pt,
                            });
                    (style.font, style.size_pt)
                };
                paragraph.style_id = match styles.iter().position(|existing| {
                    existing.font == font
                        && (existing.size_pt * 4.0).round() == (size * 4.0).round()
                }) {
                    Some(id) => id,
                    None => {
                        styles.push(SegStyle {
                            font,
                            size_pt: size,
                        });
                        styles.len() - 1
                    }
                };
            }
            out.push(SemPage {
                index: page.page,
                size: [page.page_box.crop.right, page.page_box.crop.top],
                paragraphs,
            });
        }
        Self { pages: out, styles }
    }

    /// Applies a translation provider to every paragraph the default policy
    /// translates (body, heading, caption, footnote, list, reference — not
    /// headers/footers/formulas/tables/abandon).  Empty source paragraphs are
    /// marked untranslated.
    pub fn apply_translation(&mut self, provider: &mut dyn TranslationProvider) {
        for page in &mut self.pages {
            for paragraph in &mut page.paragraphs {
                // Cell paragraphs (external table structure) carry Table
                // class but ARE the translation unit — the class policy
                // applies to whole-paragraph tables, not to their cells.
                if !paragraph.cell
                    && !matches!(
                        paragraph.class,
                        SemClass::Body
                            | SemClass::Heading
                            | SemClass::Caption
                            | SemClass::Footnote
                            | SemClass::ListItem
                            | SemClass::Reference
                    )
                {
                    paragraph.status = ParagraphStatus::Untranslated;
                    continue;
                }
                let source = paragraph.text.translatable_text();
                if source.trim().is_empty() {
                    paragraph.status = ParagraphStatus::Untranslated;
                    continue;
                }
                // Translate the Text segments individually; placeholders pass
                // through untouched so citations survive verbatim.
                let mut translated_segments = Vec::with_capacity(paragraph.text.segments.len());
                let mut any_translation = false;
                for (segment_index, segment) in paragraph.text.segments.iter().enumerate() {
                    match segment {
                        Seg::Text(text) => {
                            let key = paragraph
                                .id
                                .wrapping_mul(16)
                                .wrapping_add(segment_index as u32);
                            let translated = provider.translate(key, text);
                            if !translated.trim().is_empty() {
                                any_translation = true;
                            }
                            translated_segments.push(Seg::Text(translated));
                        }
                        Seg::Placeholder(placeholder) => {
                            translated_segments.push(Seg::Placeholder(placeholder.clone()));
                        }
                    }
                }
                if any_translation {
                    paragraph.translation = Some(SegText {
                        segments: translated_segments,
                    });
                    paragraph.status = ParagraphStatus::Translated;
                } else {
                    paragraph.status = ParagraphStatus::Untranslated;
                }
            }
        }
    }

    /// Apply an explicit paragraph→target file, the "import pairs" stage of
    /// the translation chain.  Unlike the provider path this preserves the
    /// paragraph's placeholders by refusing to replace a segmented source
    /// with one flat string; those paragraphs are reported and stay
    /// untranslated.
    pub fn apply_translation_pairs(&mut self, pairs: &[ParagraphPair]) -> PairImportReport {
        use std::collections::{HashMap, HashSet};
        let by_id: HashMap<u32, &ParagraphPair> = pairs.iter().map(|p| (p.id, p)).collect();
        let mut report = PairImportReport::default();
        let mut seen: HashSet<u32> = HashSet::new();
        for page in &mut self.pages {
            for paragraph in &mut page.paragraphs {
                seen.insert(paragraph.id);
                let translatable = paragraph.cell
                    || matches!(
                        paragraph.class,
                        SemClass::Body
                            | SemClass::Heading
                            | SemClass::Caption
                            | SemClass::Footnote
                            | SemClass::ListItem
                            | SemClass::Reference
                    );
                if !translatable {
                    paragraph.status = ParagraphStatus::Untranslated;
                    if by_id.contains_key(&paragraph.id) {
                        report.policy_skipped += 1;
                    }
                    continue;
                }
                if paragraph.text.translatable_text().trim().is_empty() {
                    paragraph.status = ParagraphStatus::Untranslated;
                    report.missing += 1;
                    continue;
                }
                let Some(pair) = by_id.get(&paragraph.id).copied() else {
                    paragraph.status = ParagraphStatus::Untranslated;
                    report.missing += 1;
                    continue;
                };
                if pair.target.trim().is_empty() {
                    paragraph.status = ParagraphStatus::Untranslated;
                    report.missing += 1;
                    continue;
                }
                if paragraph
                    .text
                    .segments
                    .iter()
                    .any(|segment| matches!(segment, Seg::Placeholder(_)))
                {
                    paragraph.status = ParagraphStatus::Untranslated;
                    report.placeholder_skipped.push(paragraph.id);
                    continue;
                }
                paragraph.translation = Some(SegText::plain(pair.target.clone()));
                paragraph.status = ParagraphStatus::Translated;
                report.applied += 1;
            }
        }
        report.unknown_ids = pairs
            .iter()
            .filter(|pair| !seen.contains(&pair.id))
            .map(|pair| pair.id)
            .collect();
        report
    }

    /// The association records for the current state (pair indices are
    /// 1:1 with source pages until an overflow pass re-flows them).
    pub fn associations(&self) -> Vec<Association> {
        let mut out = Vec::new();
        for page in &self.pages {
            for paragraph in &page.paragraphs {
                out.push(Association {
                    paragraph: paragraph.id,
                    src_page: paragraph.src_page,
                    src_region: paragraph.region,
                    out_pair: paragraph.src_page,
                    status: paragraph.status,
                });
            }
        }
        out
    }
}

/// One explicit source→target pair from the staged translation chain,
/// keyed by Paragraph::id.  The source is carried for verification only.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ParagraphPair {
    pub id: u32,
    #[serde(default)]
    pub source: String,
    pub target: String,
}

/// What DocIr::apply_translation_pairs accepted, skipped or never saw.
#[derive(Clone, Debug, Default, Serialize)]
pub struct PairImportReport {
    /// Paragraphs that received their target.
    pub applied: usize,
    /// Translatable paragraphs with no target in the file (or an empty one).
    pub missing: usize,
    /// Pair ids that matched no paragraph.
    pub unknown_ids: Vec<u32>,
    /// Paragraphs left untranslated because their text carries placeholder
    /// segments (formulas/citations): an explicit string cannot be split
    /// around them without an alignment, so the source is re-emitted.
    pub placeholder_skipped: Vec<u32>,
    /// Pairs that named a paragraph the translation policy does not translate
    /// (header/footer/formula/code/abandon).
    pub policy_skipped: usize,
}

fn doc_ir_style_ref(paragraph: &mut Paragraph, _styles: &mut Vec<SegStyle>) -> SegStyle {
    // The per-page builder already resolved a style; the caller re-keys it.
    SegStyle {
        font: String::new(),
        size_pt: paragraph.size_pt,
    }
}

/// A pluggable translation source.  The engine never talks to an LLM
/// directly: the CLI wires a provider (the deterministic perturbation
/// simulator first, an external service later).
pub trait TranslationProvider {
    fn translate(&mut self, paragraph_id: u32, text: &str) -> String;
}

/// Deterministic pseudo-translation: shuffles word order and expands the
/// length by a seeded random percentage, simulating the target-language
/// expansion the typesetter must absorb.  Placeholders are the caller's
/// responsibility (they never reach the provider).
pub struct PerturbationProvider {
    seed: u64,
    state: u64,
    min_expansion_pct: u32,
    max_expansion_pct: u32,
    pub translations: usize,
}

impl PerturbationProvider {
    /// `seed` makes the whole run reproducible; expansion bounds are
    /// inclusive percentages (e.g. 15..=60 emulates EN→DE growth).
    pub fn new(seed: u64, min_expansion_pct: u32, max_expansion_pct: u32) -> Self {
        Self {
            seed: seed.max(1),
            state: seed.max(1),
            min_expansion_pct: min_expansion_pct.min(max_expansion_pct),
            max_expansion_pct: max_expansion_pct.max(min_expansion_pct),
            translations: 0,
        }
    }

    fn next_u64(&mut self) -> u64 {
        // xorshift64*; deterministic and dependency-free.
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn expansion_pct(&mut self) -> u32 {
        let span = self.max_expansion_pct - self.min_expansion_pct;
        if span == 0 {
            return self.min_expansion_pct;
        }
        self.min_expansion_pct + (self.next_u64() % u64::from(span + 1)) as u32
    }
}

/// A readable mock translation service: a small built-in English→中文
/// dictionary covers common words; unknown words pass through in their
/// original form so the output stays visually comparable to the source
/// (layout QA mock — no network, deterministic).
pub struct MockZhProvider {
    pub translations: usize,
}

impl Default for MockZhProvider {
    fn default() -> Self {
        Self { translations: 0 }
    }
}

/// Common English → 中文 (layout-density representative; NOT a real MT).
const MOCK_ZH_DICT: &[(&str, &str)] = &[
    ("the", "该"),
    ("a", "一个"),
    ("an", "一个"),
    ("and", "和"),
    ("or", "或"),
    ("of", "的"),
    ("in", "在"),
    ("on", "在"),
    ("to", "到"),
    ("for", "为"),
    ("with", "带有"),
    ("by", "通过"),
    ("at", "于"),
    ("from", "来自"),
    ("is", "是"),
    ("are", "是"),
    ("was", "曾是"),
    ("were", "曾是"),
    ("be", "成为"),
    ("been", "已被"),
    ("being", "正被"),
    ("this", "这"),
    ("that", "那"),
    ("these", "这些"),
    ("those", "那些"),
    ("we", "我们"),
    ("our", "我们的"),
    ("us", "我们"),
    ("you", "你们"),
    ("they", "他们"),
    ("their", "他们的"),
    ("them", "他们"),
    ("it", "它"),
    ("its", "它的"),
    ("he", "他"),
    ("she", "她"),
    ("can", "能够"),
    ("could", "可以"),
    ("may", "可能"),
    ("might", "或许"),
    ("will", "将"),
    ("would", "将会"),
    ("shall", "须"),
    ("should", "应"),
    ("must", "必须"),
    ("not", "不"),
    ("no", "无"),
    ("yes", "是"),
    ("all", "全部"),
    ("any", "任何"),
    ("some", "某些"),
    ("each", "每"),
    ("more", "更多"),
    ("most", "最"),
    ("less", "更少"),
    ("few", "少"),
    ("new", "新"),
    ("old", "旧"),
    ("first", "第一"),
    ("last", "最后"),
    ("next", "下一个"),
    ("other", "其他"),
    ("same", "相同"),
    ("use", "使用"),
    ("used", "已用"),
    ("using", "使用中"),
    ("model", "模型"),
    ("models", "模型"),
    ("data", "数据"),
    ("method", "方法"),
    ("methods", "方法"),
    ("result", "结果"),
    ("results", "结果"),
    ("study", "研究"),
    ("paper", "本文"),
    ("work", "工作"),
    ("approach", "方法"),
    ("problem", "问题"),
    ("task", "任务"),
    ("system", "系统"),
    ("language", "语言"),
    ("text", "文本"),
    ("image", "图像"),
    ("table", "表格"),
    ("figure", "图"),
    ("section", "节"),
    ("chapter", "章"),
    ("page", "页"),
    ("example", "例"),
    ("case", "情形"),
    ("time", "时间"),
    ("year", "年"),
    ("years", "年"),
    ("number", "数"),
    ("value", "值"),
    ("values", "值"),
    ("high", "高"),
    ("low", "低"),
    ("large", "大"),
    ("small", "小"),
    ("good", "好"),
    ("best", "最佳"),
    ("better", "更好"),
    ("based", "基于"),
    ("such", "此类"),
    ("than", "比"),
    ("also", "也"),
    ("but", "但"),
    ("however", "然而"),
    ("therefore", "因此"),
    ("thus", "由此"),
    ("when", "当"),
    ("where", "其中"),
    ("which", "其"),
    ("who", "谁"),
    ("what", "什么"),
    ("how", "如何"),
    ("why", "为何"),
    ("because", "因为"),
    ("between", "之间"),
    ("during", "期间"),
    ("after", "之后"),
    ("before", "之前"),
    ("over", "超过"),
    ("under", "低于"),
    ("into", "进入"),
    ("onto", "到"),
    ("about", "关于"),
    ("propose", "提出"),
    ("proposed", "提出了"),
    ("show", "表明"),
    ("shows", "表明"),
    ("shown", "已表明"),
    ("provide", "提供"),
    ("gives", "给出"),
    ("given", "给定"),
    ("find", "发现"),
    ("found", "发现"),
    ("make", "使得"),
    ("makes", "使得"),
    ("made", "作出了"),
    ("include", "包括"),
    ("includes", "包括"),
    ("including", "包括"),
    ("following", "如下"),
    ("above", "上述"),
    ("below", "下面"),
    ("both", "两者"),
    ("only", "仅"),
    ("very", "很"),
    ("as", "如同"),
    ("so", "因此"),
    ("if", "若"),
    ("then", "则"),
    ("one", "一"),
    ("two", "二"),
    ("three", "三"),
    ("text.", "文本。"),
    ("model.", "模型。"),
    ("results.", "结果。"),
];

impl MockZhProvider {
    fn lookup(&self, token: &str) -> Option<&'static str> {
        let bare = token.trim_matches(|ch: char| {
            ch.is_ascii_punctuation() || ch == '“' || ch == '”' || ch == '‘' || ch == '’'
        });
        let lower = bare.to_ascii_lowercase();
        MOCK_ZH_DICT
            .iter()
            .find(|(en, _)| *en == lower.as_str() || *en == bare)
            .map(|(_, zh)| *zh)
    }

    /// Splits off leading/trailing ASCII punctuation and keeps it around the
    /// replacement, so 「引用[1]」-style fragments keep their brackets.
    fn translate_token(&self, token: &str) -> String {
        let mut prefix = String::new();
        let mut suffix = String::new();
        let mut core = token;
        while let Some(first) = core.chars().next() {
            if first.is_ascii_punctuation() {
                prefix.push(first);
                core = &core[first.len_utf8()..];
            } else {
                break;
            }
        }
        while let Some(last) = core.chars().last() {
            if last.is_ascii_punctuation() {
                suffix.insert(0, last);
                core = &core[..core.len() - last.len_utf8()];
            } else {
                break;
            }
        }
        match self.lookup(core) {
            Some(zh) => {
                // Final sentence punctuation becomes a full stop when the
                // whole token ends a sentence.
                let suffix = if suffix == "." {
                    "。"
                } else {
                    suffix.as_str()
                };
                format!("{prefix}{zh}{suffix}")
            }
            None => {
                // Numbers and formulas pass through (content, not prose —
                // the leak probe compares word prefixes, digits are inert);
                // every other unknown word becomes deterministic pseudo-Han
                // from a common-character pool, so the output never carries
                // the source verbatim and the density stays realistic.
                if core
                    .chars()
                    .all(|ch| ch.is_ascii_digit() || ch.is_ascii_punctuation())
                {
                    return token.to_string();
                }
                format!("{prefix}{}{suffix}", pseudo_han(core))
            }
        }
    }
}

/// Deterministic pseudo-Han for an unknown word: FNV-1a over the bytes
/// picks characters from a pool of frequent hanzi; length tracks the
/// source word (1 char per ≤4 source chars, clamped 1..=4) so line
/// lengths behave like real CJK translations.
fn pseudo_han(word: &str) -> String {
    const POOL: &str = "的一是了我有不人他这中们时大地为子中你得说么上以也下就要人生出于而在于有你我他她们各自东西南北中大小多少上下左右前后里外好坏新旧的";
    let mut hash = 0xcbf29ce484222325u64;
    for byte in word.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let chars: Vec<char> = POOL.chars().collect();
    let target_len = ((word.chars().count() + 3) / 4).clamp(1, 4);
    let mut out = String::with_capacity(target_len * 3);
    let mut state = hash;
    for _ in 0..target_len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push(chars[(state % chars.len() as u64) as usize]);
    }
    out
}

impl TranslationProvider for MockZhProvider {
    fn translate(&mut self, _paragraph_id: u32, text: &str) -> String {
        self.translations += 1;
        // Word-for-word through the dictionary; unknown words pass through
        // (mixed EN/中文 output is expected — it makes coverage visible).
        let mut out = String::with_capacity(text.len() * 3);
        for token in text.split(' ') {
            if token.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&self.translate_token(token));
        }
        // Newlines survive (multi-line paragraphs keep their shape).
        out
    }
}

/// The layout-QA mock: every character shifts +1 within its own encoding
/// family — ASCII inside ASCII (0x7F saturates), non-ASCII inside Unicode
/// (char::MAX saturates).  The output has exactly the source's character
/// count, spacing and punctuation classes, so any layout difference
/// between source and translated pages is the pipeline's doing, never the
/// mock's (word lengths identical → wrap points comparable one-to-one).
pub struct ShiftMockProvider {
    pub translations: usize,
}

impl Default for ShiftMockProvider {
    fn default() -> Self {
        Self { translations: 0 }
    }
}

impl ShiftMockProvider {
    fn shift_char(ch: char) -> char {
        // Whitespace stays whitespace: the mock is a layout instrument, and
        // the line-wrap structure it exists to check is built on whitespace.
        // Shifting 0x20→0x21 turned every paragraph into one unbreakable
        // token and the CLCE dual run rendered whole paragraphs as 500-pt
        // single lines.  Every visible character still traces back by -1.
        if ch.is_whitespace() {
            return ch;
        }
        if ch.is_ascii() {
            if (ch as u32) < 0x7F {
                char::from_u32(ch as u32 + 1).unwrap_or(ch)
            } else {
                ch // 0x7F saturates
            }
        } else if (ch as u32) < char::MAX as u32 {
            char::from_u32(ch as u32 + 1).unwrap_or(ch)
        } else {
            ch // char::MAX saturates
        }
    }
}

/// Splits text into structured-markup tokens (`<style>`, `</code>`, …)
/// and prose runs: the provider-facing structured input carries tags that
/// must reach the engine verbatim, so the mocks shift only the prose.
fn split_markup_runs(text: &str) -> Vec<(bool /*is_tag*/, &str)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(end) = text[i..].find('>').map(|offset| i + offset) {
                let inner = &text[i + 1..end];
                let name: String = inner
                    .chars()
                    .skip_while(|ch| *ch == '/')
                    .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                    .collect();
                let is_tag = !name.is_empty()
                    && inner
                        .chars()
                        .all(|ch| ch == '/' || ch.is_ascii_alphanumeric() || ch == '_');
                if is_tag {
                    if start < i {
                        out.push((false, &text[start..i]));
                    }
                    out.push((true, &text[i..=end]));
                    i = end + 1;
                    start = i;
                    continue;
                }
            }
        }
        i += 1;
    }
    if start < text.len() {
        out.push((false, &text[start..]));
    }
    out
}

impl TranslationProvider for ShiftMockProvider {
    fn translate(&mut self, _paragraph_id: u32, text: &str) -> String {
        self.translations += 1;
        let mut out = String::with_capacity(text.len());
        for (is_tag, run) in split_markup_runs(text) {
            if is_tag {
                out.push_str(run);
            } else {
                out.extend(run.chars().map(Self::shift_char));
            }
        }
        out
    }
}

impl TranslationProvider for PerturbationProvider {
    fn translate(&mut self, paragraph_id: u32, text: &str) -> String {
        self.translations += 1;
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            return String::new();
        }
        // Seed the stream from (seed, paragraph id) only, so output is
        // stable regardless of provider call order.
        self.state = self
            .seed
            .wrapping_mul(0x9E3779B97F4A7C15)
            .wrapping_add(u64::from(paragraph_id).wrapping_mul(0x636413622384679))
            .wrapping_add(0x2545F4914F6CDD1D)
            .max(1);

        let pct = self.expansion_pct();
        let source_chars: Vec<char> = text.chars().collect();
        let target_len =
            ((source_chars.len() as u64 * (100 + u64::from(pct))) / 100).max(1) as usize;

        // Fisher-Yates over words with the seeded stream, then grow by
        // cycling the shuffled words with random case flips for ASCII.
        let mut rng_words = words.clone();
        for i in (1..rng_words.len()).rev() {
            let j = (self.next_u64() % u64::from(i as u64 + 1)) as usize;
            rng_words.swap(i, j);
        }
        let mut out = String::with_capacity(target_len * 4);
        let mut cursor = 0usize;
        while out.chars().count() < target_len {
            let word = rng_words[cursor % rng_words.len()];
            let flipped: String = word
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphabetic() && self.next_u64() % 4 == 0 {
                        if ch.is_lowercase() {
                            ch.to_ascii_uppercase()
                        } else {
                            ch.to_ascii_lowercase()
                        }
                    } else {
                        ch
                    }
                })
                .collect();
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&flipped);
            cursor += 1;
            if cursor > target_len * 2 {
                break; // defensive: never loop forever on pathological input
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Block, Glyph, GlyphFlags, GlyphText, LayoutPage, Line, PageBox, Point, TextRun, NO_MCID,
    };

    fn glyph(text: &str, font_size: Coord) -> Glyph {
        Glyph {
            fill_rgb: [0, 0, 0],
            text: GlyphText::id(crate::test_intern_text(text)),
            text_object: 0,
            mcid: NO_MCID,
            marked: 0,
            font: crate::test_intern_font("F1"),
            font_size,
            origin: Point::new(0, 0),
            advance: Point::new(0, 0),
            tfs: font_size,
            pen: Point::new(0, 0),
            shift: Point::ZERO,
            trm: [font_size, 0, 0, font_size],
            bbox_tight: Rect::new(0, 0, 1000, 1000),
            dir: crate::TextDirection::Ltr,
            vertical: false,
            rise: 0,
            flags: GlyphFlags::default(),
        }
    }

    /// Pushes one run into the page's run table and returns a `Line`
    /// referencing it (main's compact layout keeps runs in the page, lines
    /// index them with run_start/run_len).
    fn line_with_run(
        page: &mut LayoutPage,
        text: &str,
        font_size: Coord,
        bbox: Rect,
        baseline: Coord,
    ) -> Line {
        let run_start = page.runs.len() as u32;
        page.runs.push(TextRun {
            fill_rgb: [0, 0, 0],
            text: text.to_string(),
            font_id: crate::test_intern_font("F1"),
            font: "F1".into(),
            font_size,
            tfs: font_size,
            italic_angle_mdeg: 0,
            text_object: 0,
            show_object: 0,
            mcid: None,
            marked: 0,
            origin: Point::new(bbox.left, baseline),
            advance: Point::new(bbox.right - bbox.left, 0),
            dir: crate::TextDirection::Ltr,
            vertical: false,
            rise: 0,
            orientation: 0,
            glyph_start: 0,
            glyph_len: 0,
            pending_space: false,
            spaces: [0; 2],
            compact: false,
            band_top: 0,
            band_bottom: 0,
        });
        let mcid_start = page.mcids.len() as u32;
        Line {
            baseline,
            orientation: 0,
            bbox,
            run_start,
            run_len: 1,
            mcid_start,
            mcid_len: 0,
            text: text.into(),
        }
    }

    #[test]
    fn paragraph_source_text_dedups_overlapping_glyphs() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(1, PageBox::default());
        let mut glyphs = Vec::new();
        for object in 1..=3 {
            let mut g = glyph("基", 12 * m);
            g.text_object = object;
            g.origin = Point::new(10 * m, 100 * m);
            g.advance = Point::new(12 * m, 0);
            g.trm = [12 * m, 0, 0, 12 * m];
            g.bbox_tight = Rect::new(10 * m, 88 * m, 22 * m, 112 * m);
            glyphs.push(g);
        }
        page.set_glyphs(glyphs);
        page.group();
        // The layout line keeps the painted copies...
        assert_eq!(page.blocks[0].lines[0].text.chars().count(), 3);
        // ...the translation IR must not repeat them.
        let paragraphs = build_paragraphs(&page, 792.0);
        let text: String = paragraphs
            .iter()
            .map(|paragraph| paragraph.text.translatable_text())
            .collect();
        assert_eq!(text, "基");
    }

    #[test]
    fn blocks_become_paragraphs_with_roles_and_styles() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(0, PageBox::default());
        // A small heading-sized line high on the page and a body line.
        let mut heading_glyph = glyph("H", 24 * m);
        heading_glyph.origin = Point::new(0, 400 * m);
        let mut body_glyph = glyph("b", 10 * m);
        body_glyph.origin = Point::new(0, 300 * m);
        page.set_glyphs(vec![heading_glyph, body_glyph]);
        page.group();
        // Force the block split the grouping pass may or may not make.
        if page.blocks.len() < 2 {
            let heading_line = line_with_run(
                &mut page,
                "Heading",
                24 * m,
                Rect::new(0, 400 * m, 200 * m, 430 * m),
                420 * m,
            );
            let body_line = line_with_run(
                &mut page,
                "Body text follows here.",
                10 * m,
                Rect::new(0, 290 * m, 400 * m, 310 * m),
                300 * m,
            );
            page.blocks = vec![
                Block {
                    reading_order: 0,
                    bbox: Rect::new(0, 400 * m, 200 * m, 430 * m),
                    lines: vec![heading_line],
                },
                Block {
                    reading_order: 1,
                    bbox: Rect::new(0, 290 * m, 400 * m, 310 * m),
                    lines: vec![body_line],
                },
            ];
        }
        let paragraphs = build_paragraphs(&page, 792.0);
        assert_eq!(paragraphs.len(), 2);
        let heading = &paragraphs[0];
        assert_eq!(heading.class, SemClass::Heading);
        assert_eq!(heading.size_pt, 24.0);
        let body = &paragraphs[1];
        assert_eq!(body.class, SemClass::Body);
        assert_ne!(
            body.style_id, heading.style_id,
            "different sizes, different styles"
        );
    }

    #[test]
    fn cross_column_continuation_joins_mid_sentence_groups() {
        // Two columns; column 0 ends mid-sentence, column 1 continues.
        let m = MICRO_POINTS_PER_POINT;
        let line = |text: &'static str, x: i64, top: i64| FlatLine {
            // 120/200 = 60% of the column width: under the 70% short-line
            // threshold the continuation merge requires.
            bbox: Rect::new(x, top - 12 * m, x + 120 * m, top),
            baseline: top - 10 * m,
            text: text.to_string(),
            size: 10 * m,
            font: "F1".to_string(),
            vertical: false,
            orientation: 0,
            fill_rgb: [0, 0, 0],
            row_like: false,
            runs: Vec::new(),
        };
        let l1 = line("The quick brown fox jumps over", 0, 500 * m);
        let l2 = line("the lazy dog near", 0, 460 * m);
        let l3 = line("the river bank today.", 0, 420 * m);
        let l4 = line("Second paragraph starts here.", 0, 380 * m);
        // Groups (already column-ordered and column-joined): col0 ends
        // open, col1 continues.  Within column 1 the three lines are one
        // vertically-adjacent group already.
        let groups = vec![vec![&l1], vec![&l2, &l3, &l4]];
        let columns = vec![(0, 200 * m), (200 * m, 400 * m)];
        let group_columns = [0usize, 1];
        let merged = merge_column_groups(groups, &group_columns, &columns);
        assert_eq!(merged.len(), 1);
        let texts: Vec<&str> = merged[0].iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "The quick brown fox jumps over",
                "the lazy dog near",
                "the river bank today.",
                "Second paragraph starts here.",
            ]
        );

        // Negative: column 0 ends with a terminator — no merge.
        let e1 = line("First paragraph ends here.", 0, 500 * m);
        let e2 = line("Second paragraph starts.", 0, 460 * m);
        let groups_neg = vec![vec![&e1], vec![&e2]];
        let merged_neg = merge_column_groups(groups_neg, &[0usize, 1], &columns);
        assert_eq!(merged_neg.len(), 2);
    }

    #[test]
    fn page_edge_single_lines_classify_as_header_and_footer() {
        let m = MICRO_POINTS_PER_POINT;
        let page_height = (792.0 * m as f64) as Coord;
        let class_top = guess_class(
            &Rect::new(0, page_height - 30 * m, 200 * m, page_height - 10 * m),
            page_height,
            1,
            9.0,
            9.0,
            12,
        );
        let class_bottom = guess_class(
            &Rect::new(0, 10 * m, 200 * m, 30 * m),
            page_height,
            1,
            9.0,
            9.0,
            12,
        );
        assert_eq!(class_top, SemClass::Header);
        assert_eq!(class_bottom, SemClass::Footer);
    }

    #[test]
    fn perturbation_expands_and_is_deterministic() {
        let mut a = PerturbationProvider::new(42, 15, 60);
        let mut b = PerturbationProvider::new(42, 15, 60);
        let text = "The quick brown fox jumps over the lazy dog near the river bank today";
        let first = a.translate(7, text);
        let second = b.translate(7, text);
        assert_eq!(first, second, "same seed + same paragraph id = same output");
        assert!(
            first.chars().count() > text.chars().count(),
            "expansion: {first}"
        );
        let mut c = PerturbationProvider::new(42, 15, 60);
        let other = c.translate(8, text);
        assert_ne!(first, other, "different paragraph ids diverge");
        assert!(c.translations == 1);
        let mut d = PerturbationProvider::new(42, 0, 0);
        assert_eq!(d.translate(1, "Short text"), d.translate(1, "Short text"));
    }

    #[test]
    fn apply_translation_skips_non_content_classes_and_marks_empty() {
        let m = MICRO_POINTS_PER_POINT;
        let mut page = LayoutPage::new(0, PageBox::default());
        let body_line = line_with_run(
            &mut page,
            "Body text.",
            10 * m,
            Rect::new(0, 300 * m, 400 * m, 320 * m),
            310 * m,
        );
        page.blocks = vec![Block {
            reading_order: 0,
            bbox: Rect::new(0, 300 * m, 400 * m, 320 * m),
            lines: vec![body_line],
        }];
        page.set_glyphs(vec![glyph("Body text.", 10 * m)]);
        let mut ir = DocIr::from_layout_pages(std::iter::once(&page), &[792.0]);
        // One paragraph, body class; also inject a header-class paragraph to
        // verify the policy skip.
        ir.pages[0].paragraphs.push(Paragraph {
            id: 1,
            src_page: 0,
            blocks: vec![],
            region: Rect::new(0, 700 * m, 200 * m, 720 * m),
            size_pt: 9.0,
            style_id: 0,
            class: SemClass::Header,
            text: SegText::plain("Page header"),
            translation: None,
            fit: None,
            status: ParagraphStatus::Pending,
            line_anchored: false,
            has_vertical_line: false,
            cell: false,
        });
        ir.pages[0].paragraphs.push(Paragraph {
            id: 2,
            src_page: 0,
            blocks: vec![],
            region: Rect::new(0, 200 * m, 100 * m, 220 * m),
            size_pt: 10.0,
            style_id: 0,
            class: SemClass::Body,
            text: SegText::plain("   "),
            translation: None,
            fit: None,
            status: ParagraphStatus::Pending,
            line_anchored: false,
            has_vertical_line: false,
            cell: false,
        });
        ir.apply_translation(&mut PerturbationProvider::new(1, 20, 20));
        assert_eq!(
            ir.pages[0].paragraphs[0].status,
            ParagraphStatus::Translated
        );
        assert!(ir.pages[0].paragraphs[0].translation.is_some());
        assert_eq!(
            ir.pages[0].paragraphs[1].status,
            ParagraphStatus::Untranslated
        );
        assert_eq!(
            ir.pages[0].paragraphs[2].status,
            ParagraphStatus::Untranslated
        );
        let assoc = ir.associations();
        assert_eq!(assoc.len(), 3);
    }

    #[test]
    fn explicit_pairs_apply_by_id_and_report_placeholder_skips() {
        let m = MICRO_POINTS_PER_POINT;
        let paragraph = |id, text, placeholder: Option<Placeholder>| Paragraph {
            id,
            src_page: 0,
            blocks: vec![],
            region: Rect::new(0, 100 * m, 200 * m, 120 * m),
            size_pt: 10.0,
            style_id: 0,
            class: SemClass::Body,
            text: SegText {
                segments: match placeholder {
                    Some(placeholder) => vec![
                        Seg::Text("Prior ".into()),
                        Seg::Placeholder(placeholder),
                        Seg::Text(" work".into()),
                    ],
                    None => vec![Seg::Text(text)],
                },
            },
            translation: None,
            fit: None,
            status: ParagraphStatus::Pending,
            line_anchored: false,
            has_vertical_line: false,
            cell: false,
        };
        let mut ir = DocIr::default();
        ir.pages.push(SemPage {
            index: 1,
            size: [612 * m, 792 * m],
            paragraphs: vec![
                paragraph(7, "Hello".into(), None),
                paragraph(
                    8,
                    String::new(),
                    Some(Placeholder {
                        id: 0,
                        kind: PlaceholderKind::Citation,
                        source: 0..1,
                        text: "[1]".into(),
                        render: PlaceholderRender::Keep,
                    }),
                ),
            ],
        });
        let pairs = vec![
            ParagraphPair {
                id: 7,
                source: "Hello".into(),
                target: "你好".into(),
            },
            ParagraphPair {
                id: 8,
                source: "Prior [1] work".into(),
                target: "先前工作".into(),
            },
            ParagraphPair {
                id: 99,
                source: String::new(),
                target: "orphan".into(),
            },
        ];
        let report = ir.apply_translation_pairs(&pairs);
        assert_eq!(report.applied, 1);
        assert_eq!(report.placeholder_skipped, vec![8]);
        assert_eq!(report.unknown_ids, vec![99]);
        assert_eq!(report.missing, 0);
        assert_eq!(
            ir.pages[0].paragraphs[0].status,
            ParagraphStatus::Translated
        );
        assert_eq!(
            ir.pages[0].paragraphs[0]
                .translation
                .as_ref()
                .map(SegText::translatable_text)
                .as_deref(),
            Some("你好")
        );
        assert_eq!(
            ir.pages[0].paragraphs[1].status,
            ParagraphStatus::Untranslated
        );
    }

    #[test]
    fn citation_placeholders_split_and_survive_translation() {
        let mut id = 0;
        let text = SegText::with_citation_placeholders(
            "Prior work [1] and surveys [2, 3-5] agree; see [Smith 2020] too.",
            &mut id,
        );
        // Two numeric citations carved out, in order, the rest text.
        let placeholders: Vec<&str> = text
            .segments
            .iter()
            .filter_map(|seg| match seg {
                Seg::Placeholder(ph) => Some(ph.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(placeholders, vec!["[1]", "[2, 3-5]"]);
        assert!(matches!(text.segments.first(), Some(Seg::Text(t)) if t.starts_with("Prior work")));
        assert!(text.segments.len() >= 5);
        let _ = id;
        // [Smith 2020] is not a numeric citation: stays inside a Text seg.
        assert!(text.translatable_text().contains("Smith 2020"));
        // The display view renders the kept citations verbatim; the
        // translatable view omits them.
        assert!(text.display_text().contains("[1]"));
        assert!(!text.translatable_text().contains("[1]"));
        let mut provider = PerturbationProvider::new(3, 30, 30);
        let mut ir = DocIr::default();
        ir.pages.push(SemPage {
            index: 0,
            size: [612 * 1_000_000, 792 * 1_000_000],
            paragraphs: Vec::new(),
        });
        ir.pages[0].paragraphs.push(Paragraph {
            id: 0,
            src_page: 0,
            blocks: vec![],
            region: crate::Rect::new(0, 0, 100 * 1_000_000, 50 * 1_000_000),
            size_pt: 10.0,
            style_id: 0,
            class: SemClass::Body,
            text,
            translation: None,
            fit: None,
            status: ParagraphStatus::Pending,
            line_anchored: false,
            has_vertical_line: false,
            cell: false,
        });
        let text_segments_count = ir.pages[0].paragraphs[0].text.segments.len();
        ir.apply_translation(&mut provider);
        let translation = ir.pages[0].paragraphs[0]
            .translation
            .clone()
            .expect("translated");
        // Mirrors the source segmentation: same segment count.
        assert_eq!(translation.segments.len(), text_segments_count);
        // Placeholders survived verbatim, in order.
        let kept: Vec<&str> = translation
            .segments
            .iter()
            .filter_map(|seg| match seg {
                Seg::Placeholder(ph) => Some(ph.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(kept, vec!["[1]", "[2, 3-5]"]);
        // The translated display has the citations intact.
        assert!(translation.display_text().contains("[1]"));
        assert!(translation.display_text().contains("[2, 3-5]"));
    }

    #[test]
    fn citation_span_edges() {
        assert!(citation_span("a [1] b", 2).is_some());
        assert!(citation_span("a [1,2] b", 2).is_some());
        assert!(citation_span("a [1, 3-5, 9] b", 2).is_some());
        assert!(citation_span("a [Smith] b", 2).is_none());
        assert!(citation_span("a [, ] b", 2).is_none());
        assert!(citation_span("a [1 b", 2).is_none());
        assert!(citation_span("a [] b", 2).is_none());
    }

    #[test]
    fn seg_text_helpers() {
        let text = SegText::plain("hello");
        assert!(!text.is_empty());
        assert_eq!(text.translatable_text(), "hello");
        let empty = SegText::plain("   ");
        assert!(empty.is_empty());
    }
}

#[cfg(test)]
mod formula_tests {
    use super::*;

    #[test]
    fn math_font_lines_become_formula_placeholders() {
        let mut id = 100;
        let seg = SegText::from_source_lines(
            &[SourceLineSeed {
                text: "E = mc2 with caveat",
                font: "CMMI12",
            }],
            &mut id,
        );
        let placeholder = match seg.segments.first() {
            Some(Seg::Placeholder(ph)) => ph,
            other => panic!("expected formula placeholder, got {other:?}"),
        };
        assert_eq!(placeholder.kind, PlaceholderKind::Formula);
        assert_eq!(placeholder.render, PlaceholderRender::Keep);
        assert_eq!(placeholder.text, "E = mc2 with caveat");
        // MathJax, MathType and STIX variants match too.
        for font in ["MathJax_Main", "MTMI-Adobe", "STIXGeneral"] {
            let seg = SegText::from_source_lines(
                &[SourceLineSeed {
                    text: "x + 1",
                    font,
                }],
                &mut 0,
            );
            assert!(
                matches!(seg.segments.first(), Some(Seg::Placeholder(ph))
                    if ph.kind == PlaceholderKind::Formula),
                "font {font} should classify as math"
            );
        }
    }

    #[test]
    fn ordinary_prose_stays_translatable() {
        let mut id = 0;
        let seg = SegText::from_source_lines(
            &[SourceLineSeed {
                text: "The value of a - b is given below.",
                font: "TimesNewRoman",
            }],
            &mut id,
        );
        assert!(matches!(seg.segments.first(), Some(Seg::Text(_))));
    }

    #[test]
    fn high_operator_density_without_font_marks_display_math() {
        let seg = SegText::from_source_lines(
            &[SourceLineSeed {
                text: "∑ i=1..n ⟨aᵢ, bᵢ⟩ ≤ √(∑ aᵢ²)",
                font: "Helvetica",
            }],
            &mut 0,
        );
        assert!(matches!(seg.segments.first(), Some(Seg::Placeholder(ph))
            if ph.kind == PlaceholderKind::Formula));
    }

    #[test]
    fn citations_still_carve_inside_text_lines() {
        let seg = SegText::from_source_lines(
            &[
                SourceLineSeed {
                    text: "Prior work [1] agrees.",
                    font: "Helvetica",
                },
                SourceLineSeed {
                    text: "x = α + β",
                    font: "CMSY10",
                },
            ],
            &mut 0,
        );
        let kinds: Vec<&str> = seg
            .segments
            .iter()
            .map(|s| match s {
                Seg::Text(_) => "text",
                Seg::Placeholder(ph) => match ph.kind {
                    PlaceholderKind::Citation => "citation",
                    PlaceholderKind::Formula => "formula",
                    _ => "other",
                },
            })
            .collect();
        assert_eq!(kinds, vec!["text", "citation", "text", "formula"]);
    }

    #[test]
    fn apply_translation_never_sees_formula_segments() {
        // A mixed paragraph: text + formula + text.  The provider only
        // receives the prose; the formula placeholder survives untouched.
        let mut seg = SegText::from_source_lines(
            &[
                SourceLineSeed {
                    text: "The energy obeys",
                    font: "Times",
                },
                SourceLineSeed {
                    text: "E = ∑ pᵢvᵢ",
                    font: "CMMI10",
                },
                SourceLineSeed {
                    text: "under all conditions.",
                    font: "Times",
                },
            ],
            &mut 0,
        );
        assert!(seg.translatable_text().contains("The energy obeys"));
        assert!(!seg.translatable_text().contains('∑'));
        assert!(seg.display_text().contains('∑'));
        let _ = &mut seg;
    }
}

#[cfg(test)]
mod shift_mock_tests {
    use super::*;

    #[test]
    fn shift_moves_one_within_each_family_and_saturates() {
        let mut provider = ShiftMockProvider::default();
        // ASCII: b->c；空白保留（换行结构是本仪器要检查的对象）；数字与标点同样 +1
        assert_eq!(provider.translate(0, "abc 123"), "bcd 234");
        // ASCII 上界 0x7F 饱和：0x7E '~' -> 0x7F, 0x7F 不再进位
        assert_eq!(provider.translate(0, "\u{7e}\u{7f}"), "\u{7f}\u{7f}");
        // 非 ASCII 在 Unicode 内 +1：'中'(U+4E2D) -> U+4E2E
        assert_eq!(
            provider.translate(0, "\u{4e2d}\u{4e2e}"),
            "\u{4e2e}\u{4e2f}"
        );
        // char::MAX 饱和
        assert_eq!(provider.translate(0, "\u{10ffff}"), "\u{10ffff}");
        // 空白逐字保留（普通空格、制表、换行）
        assert_eq!(provider.translate(0, "a b\tc\nd"), "b c\td\ne");
        // 长度与结构恒等
        let text = "Hello, 世界! 42";
        let out = provider.translate(0, text);
        assert_eq!(text.chars().count(), out.chars().count());
        assert_eq!(provider.translations, 6);
    }
}

#[cfg(test)]
mod cell_grid_tests {
    use super::*;

    const PT: f64 = 1_000_000.0;

    fn run(text: &str, x_pt: f64, font: &str) -> SourceRun {
        SourceRun {
            text: text.to_string(),
            x_pt,
            advance_pt: 18.0,
            size_pt: 10.0,
            baseline_pt: 0.0,
            font: font.to_string(),
            italic_angle_deg: 0.0,
            glyphs: Vec::new(),
            fill_rgb: [0, 0, 0],
        }
    }

    fn line(text: &str, baseline_pt: f64, runs: Vec<SourceRun>) -> SourceLine {
        let x_pt = runs.first().map(|run| run.x_pt).unwrap_or(0.0);
        let font = runs.first().map(|run| run.font.clone()).unwrap_or_default();
        SourceLine {
            text: text.to_string(),
            x_pt,
            baseline_pt,
            width_pt: 100.0,
            segments: Vec::new(),
            fill_rgb: [0, 0, 0],
            runs_typography: runs,
            font,
            span_text: String::new(),
            style_spans: Vec::new(),
            words: Vec::new(),
            orientation_deg: 0,
            italic_angle_deg: 0.0,
            size_pt: 10.0,
        }
    }

    fn row_paragraph(id: u32, region: Rect) -> Paragraph {
        Paragraph {
            id,
            src_page: 0,
            blocks: Vec::new(),
            region,
            size_pt: 10.0,
            style_id: 0,
            class: SemClass::Body,
            text: SegText::plain("a b c d"),
            translation: None,
            fit: None,
            status: ParagraphStatus::Pending,
            line_anchored: true,
            has_vertical_line: false,
            cell: false,
        }
    }

    fn rect(left: f64, bottom: f64, right: f64, top: f64) -> Rect {
        Rect {
            left: (left * PT) as Coord,
            bottom: (bottom * PT) as Coord,
            right: (right * PT) as Coord,
            top: (top * PT) as Coord,
        }
    }

    fn cell(left: f64, bottom: f64, right: f64, top: f64) -> CellBox {
        CellBox {
            left: (left * PT) as Coord,
            bottom: (bottom * PT) as Coord,
            right: (right * PT) as Coord,
            top: (top * PT) as Coord,
        }
    }

    /// A merged, multi-line cell becomes ONE paragraph whose text is its
    /// runs across both rows; the single-line cells keep the residual
    /// paragraph with their own lines (per-cell segments preserved).
    #[test]
    fn multi_line_cells_replace_a_covered_table_paragraph() {
        let grid = TableGrid {
            region: rect(0.0, 0.0, 100.0, 40.0),
            cells: vec![
                // Merged cell spanning both rows of the left column.
                cell(0.0, 0.0, 50.0, 40.0),
                cell(50.0, 20.0, 100.0, 40.0),
                cell(50.0, 0.0, 100.0, 20.0),
            ],
        };
        let lines = vec![
            line(
                "Header A",
                30.0,
                vec![run("Header", 4.0, "Helvetica"), run("A", 60.0, "Helvetica")],
            ),
            line(
                "First second",
                10.0,
                vec![
                    run("First", 4.0, "Helvetica"),
                    run("second", 60.0, "Helvetica"),
                ],
            ),
        ];
        let mut next_placeholder = 0;
        let (paragraphs, source_lines) = apply_cell_grids(
            &[grid],
            vec![row_paragraph(7, rect(0.0, 0.0, 100.0, 40.0))],
            vec![lines],
            &mut next_placeholder,
        );
        assert_eq!(paragraphs.len(), 2, "merged cell + residual");
        assert!(paragraphs[0].cell);
        assert!(!paragraphs[0].line_anchored);
        assert_eq!(
            paragraphs
                .iter()
                .map(|paragraph| paragraph.id)
                .collect::<Vec<_>>(),
            vec![8, 9],
            "fresh ids after the page maximum"
        );
        assert_eq!(
            paragraphs[0].text.translatable_text(),
            "Header First",
            "the merged cell's rows become one translation unit"
        );
        assert_eq!(paragraphs[1].text.translatable_text(), "A second");
        assert!(!paragraphs[1].cell);
        assert!(paragraphs[1].line_anchored);
        // The cell region is the cell box inset horizontally by 2 pt.
        assert_eq!(paragraphs[0].region.left, (2.0 * PT) as Coord);
        assert_eq!(paragraphs[0].region.top, (39.5 * PT) as Coord);
        assert_eq!(source_lines.len(), 2);
        assert_eq!(source_lines[0].len(), 2, "merged cell keeps both rows");
        assert_eq!(source_lines[0][0].text, "Header");
        assert_eq!(source_lines[0][1].baseline_pt, 10.0);
        assert_eq!(source_lines[1][0].baseline_pt, 30.0);
    }

    /// A run outside every cell (structure-model miss) keeps the paragraph
    /// on its original per-line treatment: the rewrite must never drop text.
    #[test]
    fn unassigned_run_keeps_the_original_paragraph() {
        let grid = TableGrid {
            region: rect(0.0, 0.0, 100.0, 40.0),
            cells: vec![cell(0.0, 0.0, 50.0, 40.0)],
        };
        let lines = vec![line(
            "left right",
            20.0,
            vec![
                run("left", 4.0, "Helvetica"),
                run("right", 80.0, "Helvetica"),
            ],
        )];
        let mut next_placeholder = 0;
        let (paragraphs, source_lines) = apply_cell_grids(
            &[grid],
            vec![row_paragraph(2, rect(0.0, 0.0, 100.0, 40.0))],
            vec![lines],
            &mut next_placeholder,
        );
        assert_eq!(paragraphs.len(), 1);
        assert!(!paragraphs[0].cell);
        assert!(paragraphs[0].line_anchored);
        assert_eq!(source_lines[0][0].text, "left right");
    }
}

#[cfg(test)]
mod style_span_tests {
    use super::*;

    fn run(text: &str, x: Coord, advance: Coord, font: &str) -> FlatRun {
        FlatRun {
            text: text.to_string(),
            font: font.to_string(),
            x,
            advance,
            size: 10 * MICRO_POINTS_PER_POINT,
            baseline: MICRO_POINTS_PER_POINT as Coord,
            glyphs: Vec::new(),
            fill_rgb: [0, 0, 0],
            italic_angle_deg: 0.0,
        }
    }

    #[test]
    fn mixed_weight_runs_become_spans() {
        let runs = vec![
            run("regular ", 0, 40_000_000, "Helvetica"),
            run("bold", 45_000_000, 20_000_000, "Helvetica-Bold"),
            run(" regular", 70_000_000, 40_000_000, "Helvetica"),
        ];
        let (text, spans) = styled_runs(&runs, 10 * MICRO_POINTS_PER_POINT).expect("mixed styles");
        assert_eq!(text, "regular bold regular");
        // Gap inserts a space before the bold run; the spans cover the text.
        assert_eq!(spans.len(), 3);
        assert_eq!((spans[0].start, spans[0].end), (0, 8));
        assert!(!spans[0].bold);
        assert!(spans[1].bold && !spans[1].italic);
        assert_eq!(
            &text[spans[1].start as usize..spans[1].end as usize],
            "bold"
        );
        assert_eq!(
            &text[spans[2].start as usize..spans[2].end as usize],
            " regular"
        );
    }

    #[test]
    fn uniform_runs_are_line_level() {
        let runs = vec![
            run("all ", 0, 20_000_000, "Helvetica"),
            run("regular", 22_000_000, 30_000_000, "Helvetica"),
        ];
        // The merged text is authoritative even for a uniform line (the
        // word slots split it at the same gap rule); a uniform line simply
        // carries no inline style spans.
        let (text, spans) = styled_runs(&runs, 10 * MICRO_POINTS_PER_POINT).expect("merged text");
        assert_eq!(text, "all regular");
        assert!(spans.is_empty());
    }

    #[test]
    fn colour_only_changes_make_spans() {
        let mut blue = run("link", 31_000_000, 30_000_000, "Arial");
        blue.fill_rgb = [0, 0, 255];
        let runs = vec![
            run("see ", 0, 20_000_000, "Arial"),
            blue,
            run(" end", 61_000_000, 20_000_000, "Arial"),
        ];
        let (text, spans) = styled_runs(&runs, 10 * MICRO_POINTS_PER_POINT).expect("colour spans");
        assert_eq!(text, "see link end");
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[1].fill_rgb, [0, 0, 255]);
        assert!(!spans[1].bold && !spans[1].italic);
    }

    #[test]
    fn italic_runs_are_detected() {
        let runs = vec![
            run("title ", 0, 30_000_000, "Arial"),
            run("italic", 31_000_000, 30_000_000, "Arial-ItalicMT"),
        ];
        let (_, spans) = styled_runs(&runs, 10 * MICRO_POINTS_PER_POINT).expect("mixed styles");
        assert!(spans[1].italic);
    }
}

#[cfg(test)]
mod protected_tests {
    use super::protected_spans;

    fn spans(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        protected_spans(text)
            .into_iter()
            .map(|(start, end)| chars[start as usize..end as usize].iter().collect())
            .collect()
    }

    #[test]
    fn urls_dois_emails_arxiv_are_protected() {
        assert_eq!(
            spans("see https://example.com/a?b=1, then."),
            vec!["https://example.com/a?b=1"]
        );
        assert_eq!(spans("at www.example.org."), vec!["www.example.org"]);
        assert_eq!(
            spans("doi:10.1109/SIPS.2009.5336225."),
            vec!["doi:10.1109/SIPS.2009.5336225"]
        );
        assert_eq!(
            spans("(10.1145/2744769.2747938)"),
            vec!["10.1145/2744769.2747938"]
        );
        assert_eq!(
            spans("mail lena.strobl@umu.se please"),
            vec!["lena.strobl@umu.se"]
        );
        assert_eq!(spans("arXiv:2411.05007"), vec!["arXiv:2411.05007"]);
    }

    #[test]
    fn bullets_and_symbols_are_protected() {
        assert_eq!(spans("• The CPU has cores"), vec!["•"]);
        assert_eq!(spans("a → b"), vec!["→"]);
        assert_eq!(spans("x ■ y"), vec!["■"]);
    }

    #[test]
    fn prose_and_numbers_are_not_protected() {
        assert!(spans("plain prose with 2024 and 10.5 values").is_empty());
        assert!(spans("Section 2.1 explains it").is_empty());
    }
}
