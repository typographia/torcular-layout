//! External layout analysis: the portable seam that lets a detector's
//! results (PP-Structure / PP-OCR, SLANet, a human, ...) feed the
//! translation pass.
//!
//! The format is deliberately neutral and small: page boxes in PDF points
//! (origin bottom-left, the document's user space), a label per region,
//! optional OCR text lines and optional table cells.  An adapter for a
//! concrete detector only has to emit this JSON.  Coordinates from
//! image-space detectors must be mapped to page points (including the y
//! flip) before import.
//!
//! OCR inference itself stays outside the engine; this module only parses
//! and applies the analysis contract.

use serde::{Deserialize, Serialize};

use super::*;

/// A whole-document analysis result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LayoutAnalysis {
    /// Who produced the analysis ("ppocr", "slanet", "torcular-heuristic",
    /// ...); free-form, informational.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub producer: Option<String>,
    #[serde(default)]
    pub pages: Vec<AnalyzedPage>,
}

/// One analyzed page.  The optional page field is the 1-based PDF page
/// number; when absent the page's position in the list (1-based) is used.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyzedPage {
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub regions: Vec<AnalyzedRegion>,
    #[serde(default)]
    pub tables: Vec<AnalyzedTable>,
}

/// One labeled region: a detector's text/title/figure/... box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalyzedRegion {
    pub label: String,
    /// `[left, bottom, right, top]` in PDF points.
    pub bbox: [f64; 4],
    /// Reading order (lower first); optional.
    #[serde(default)]
    pub order: Option<u32>,
    /// Detector confidence in `[0, 1]`; optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    /// OCR/text lines for this region (scanned pages, OCR detectors).  When
    /// present they can fill a textless page or an empty paragraph.
    #[serde(default)]
    pub lines: Vec<AnalyzedLine>,
}

/// One OCR/text line inside a region; coordinates in PDF points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalyzedLine {
    pub bbox: [f64; 4],
    pub text: String,
}

/// One detected table and its cells.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyzedTable {
    pub bbox: [f64; 4],
    #[serde(default)]
    pub cells: Vec<AnalyzedCell>,
}

/// One table cell.  Row/column may be omitted; they are then derived from
/// the cell geometry.  The core grid uses the cell boxes directly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalyzedCell {
    pub bbox: [f64; 4],
    #[serde(default)]
    pub row: Option<u32>,
    #[serde(default)]
    pub column: Option<u32>,
    #[serde(default = "one")]
    pub row_span: u32,
    #[serde(default = "one")]
    pub col_span: u32,
    #[serde(default)]
    pub header: bool,
}

fn one() -> u32 {
    1
}

impl LayoutAnalysis {
    /// The analysis for a 1-based page number, if any.
    #[must_use]
    pub fn page(&self, page: u32) -> Option<&AnalyzedPage> {
        self.pages
            .iter()
            .enumerate()
            .find(|(index, analyzed)| analyzed.page.unwrap_or(*index as u32 + 1) == page)
            .map(|(_, analyzed)| analyzed)
    }
}

impl AnalyzedPage {
    /// Convert the analyzed tables into grids (PDF points -> micro-points).
    #[must_use]
    pub fn table_grids(&self) -> Vec<TableGrid> {
        self.tables.iter().filter_map(analyzed_table_grid).collect()
    }

    /// Apply the analysis to a page's paragraphs and source lines:
    ///
    /// 1. region labels override paragraph classes (cells excepted);
    /// 2. OCR lines fill an empty paragraph, or synthesize a paragraph when
    ///    no paragraph overlaps the region (textless/scanned pages);
    /// 3. a complete reading order re-sorts paragraphs and lines.
    pub fn apply(
        &self,
        page_index: u32,
        paragraphs: &mut Vec<Paragraph>,
        source_lines: &mut Vec<Vec<SourceLine>>,
    ) {
        if source_lines.len() < paragraphs.len() {
            source_lines.resize(paragraphs.len(), Vec::new());
        }
        source_lines.truncate(paragraphs.len());
        let mut best_ocr: Vec<Option<usize>> = vec![None; paragraphs.len()];
        for (index, paragraph) in paragraphs.iter_mut().enumerate() {
            let bbox = paragraph_bbox_pt(paragraph);
            let center = [(bbox[0] + bbox[2]) / 2.0, (bbox[1] + bbox[3]) / 2.0];
            let mut best: Option<(f64, SemClass)> = None;
            let mut best_lines: Option<(f64, usize)> = None;
            for (region_index, region) in self.regions.iter().enumerate() {
                let overlap = bbox_overlap(&region.bbox, &bbox);
                let inside = center[0] >= region.bbox[0]
                    && center[0] <= region.bbox[2]
                    && center[1] >= region.bbox[1]
                    && center[1] <= region.bbox[3];
                let score = if inside { 1.0 } else { overlap };
                if score <= 0.0 {
                    continue;
                }
                if let Some(class) = class_for_label(&region.label) {
                    if best.is_none_or(|(best_score, _)| score > best_score) {
                        best = Some((score, class));
                    }
                }
                if !region.lines.is_empty()
                    && best_lines.is_none_or(|(best_score, _)| score > best_score)
                {
                    best_lines = Some((score, region_index));
                }
            }
            if let Some((_, class)) = best {
                if !paragraph.cell {
                    paragraph.class = class;
                }
            }
            best_ocr[index] = best_lines.map(|(_, region_index)| region_index);
        }

        let mut used_regions = vec![false; self.regions.len()];
        for index in 0..paragraphs.len() {
            let Some(region_index) = best_ocr[index] else {
                continue;
            };
            let has_lines = source_lines
                .get(index)
                .is_some_and(|lines| !lines.is_empty());
            if !paragraphs[index].text.translatable_text().trim().is_empty() || has_lines {
                continue;
            }
            let region = &self.regions[region_index];
            let lines = ocr_lines(region);
            let Some(first) = lines.first() else {
                continue;
            };
            let size_pt = first.size_pt;
            paragraphs[index].text = SegText::plain(region_text(region));
            paragraphs[index].size_pt = size_pt;
            if source_lines.len() <= index {
                source_lines.resize(index + 1, Vec::new());
            }
            source_lines[index] = lines;
            used_regions[region_index] = true;
        }

        let mut next_id = paragraphs
            .iter()
            .map(|paragraph| paragraph.id)
            .max()
            .map_or(0, |id| id + 1);
        let fallback_style = paragraphs.first().map_or(0, |paragraph| paragraph.style_id);
        for (region_index, region) in self.regions.iter().enumerate() {
            if region.lines.is_empty() || used_regions[region_index] {
                continue;
            }
            let overlaps = paragraphs
                .iter()
                .any(|paragraph| bbox_overlap(&region.bbox, &paragraph_bbox_pt(paragraph)) > 0.5);
            if overlaps {
                continue;
            }
            let lines = ocr_lines(region);
            let Some(first) = lines.first() else {
                continue;
            };
            let size_pt = first.size_pt;
            let class = class_for_label(&region.label).unwrap_or(SemClass::Body);
            paragraphs.push(Paragraph {
                id: next_id,
                src_page: page_index,
                blocks: Vec::new(),
                region: rect_from_bbox(&region.bbox),
                size_pt,
                style_id: fallback_style,
                class,
                text: SegText::plain(region_text(region)),
                translation: None,
                fit: None,
                status: ParagraphStatus::Pending,
                line_anchored: false,
                has_vertical_line: false,
                cell: false,
                merged: false,
            });
            source_lines.push(lines);
            next_id += 1;
        }

        self.apply_reading_order(paragraphs, source_lines);
    }

    /// Convenience wrapper for a `SemPage` and its parallel source lines.
    pub fn apply_to_page(&self, page: &mut SemPage, source_lines: &mut Vec<Vec<SourceLine>>) {
        let page_index = page.index;
        self.apply(page_index, &mut page.paragraphs, source_lines);
    }

    fn apply_reading_order(
        &self,
        paragraphs: &mut Vec<Paragraph>,
        source_lines: &mut Vec<Vec<SourceLine>>,
    ) {
        if !self.regions.iter().any(|region| region.order.is_some()) {
            return;
        }
        let order_of = |paragraph: &Paragraph| -> Option<u32> {
            let bbox = paragraph_bbox_pt(paragraph);
            self.regions
                .iter()
                .filter(|region| bbox_overlap(&region.bbox, &bbox) > 0.5)
                .filter_map(|region| region.order)
                .min()
        };
        let orders: Vec<Option<u32>> = paragraphs.iter().map(order_of).collect();
        // A detector may cover only part of the page: reordering then would
        // push the uncovered paragraphs to the end.  Keep the builder order
        // unless the analysis orders every paragraph.
        if orders.iter().any(Option::is_none) {
            return;
        }
        let mut indices: Vec<usize> = (0..paragraphs.len()).collect();
        indices.sort_by_key(|index| orders[*index].unwrap_or(u32::MAX));
        if indices.windows(2).all(|pair| pair[0] < pair[1]) {
            return;
        }
        let reordered: Vec<Paragraph> = indices
            .iter()
            .map(|index| paragraphs[*index].clone())
            .collect();
        let reordered_lines: Vec<Vec<SourceLine>> = indices
            .iter()
            .map(|index| source_lines.get(*index).cloned().unwrap_or_default())
            .collect();
        *paragraphs = reordered;
        *source_lines = reordered_lines;
    }
}

/// Map a detector label to a source class.  Unknown labels and pure table
/// regions (handled by the cell split) return None.
#[must_use]
pub fn class_for_label(label: &str) -> Option<SemClass> {
    let label = label.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    match label.as_str() {
        // Generic / PP-Structure / PubLayNet / DocLayNet / MinerU prose labels.
        "text" | "plain_text" | "paragraph" | "abstract" | "content" | "text_block"
        | "text_level_0" | "vertical_text" => Some(SemClass::Body),
        "title" | "doc_title" | "paragraph_title" | "heading" | "section_title"
        | "section_header" => Some(SemClass::Heading),
        "caption" | "figure_title" | "table_title" | "figure_caption" | "table_caption"
        | "image_caption" | "code_caption" | "table_footnote" | "code_footnote" => {
            Some(SemClass::Caption)
        }
        "header" | "page_header" => Some(SemClass::Header),
        "footer" | "page_footer" | "number" | "page_number" | "aside_text" => {
            Some(SemClass::Footer)
        }
        "footnote" | "page_footnote" | "vision_footnote" => Some(SemClass::Footnote),
        "reference" | "ref_text" | "reference_list" | "reference_content" => {
            Some(SemClass::Reference)
        }
        "equation" | "formula" | "formula_number" | "interline_equation"
        | "display_formula" | "inline_formula" => Some(SemClass::Formula),
        "list" | "list_item" | "list_item_body" => Some(SemClass::ListItem),
        "code" | "algorithm" => Some(SemClass::Code),
        "figure" | "picture" | "image" | "chart" | "seal" | "header_image" | "footer_image" => {
            Some(SemClass::Abandon)
        }
        // A table region is consumed by the cell split, not by classification.
        _ => None,
    }
}

/// The canonical label for a source class (the inverse of
/// [`class_for_label`] for the labels the heuristic analyzer emits).
#[must_use]
pub fn label_for_class(class: SemClass) -> &'static str {
    match class {
        SemClass::Body => "text",
        SemClass::Heading => "title",
        SemClass::Caption => "caption",
        SemClass::Footnote => "footnote",
        SemClass::Header => "header",
        SemClass::Footer => "footer",
        SemClass::Formula => "equation",
        SemClass::Table => "table",
        SemClass::ListItem => "list_item",
        SemClass::Reference => "reference",
        SemClass::Code => "code",
        SemClass::Abandon => "figure",
    }
}

fn paragraph_bbox_pt(paragraph: &Paragraph) -> [f64; 4] {
    let pt = MICRO_POINTS_PER_POINT as f64;
    [
        paragraph.region.left as f64 / pt,
        paragraph.region.bottom as f64 / pt,
        paragraph.region.right as f64 / pt,
        paragraph.region.top as f64 / pt,
    ]
}

fn bbox_overlap(inner: &[f64; 4], outer: &[f64; 4]) -> f64 {
    let left = inner[0].max(outer[0]);
    let right = inner[2].min(outer[2]);
    let bottom = inner[1].max(outer[1]);
    let top = inner[3].min(outer[3]);
    if right <= left || top <= bottom {
        return 0.0;
    }
    let inner_area = ((inner[2] - inner[0]) * (inner[3] - inner[1])).max(1e-9);
    ((right - left) * (top - bottom)) / inner_area
}

fn to_micro(value: f64) -> Coord {
    (value * MICRO_POINTS_PER_POINT as f64).round() as Coord
}

fn rect_from_bbox(bbox: &[f64; 4]) -> Rect {
    Rect {
        left: to_micro(bbox[0]),
        bottom: to_micro(bbox[1]),
        right: to_micro(bbox[2]),
        top: to_micro(bbox[3]),
    }
}

fn analyzed_table_grid(table: &AnalyzedTable) -> Option<TableGrid> {
    if table.cells.len() < 2 {
        return None;
    }
    let region = rect_from_bbox(&table.bbox);
    if region.is_empty() {
        return None;
    }
    let mut cells = Vec::with_capacity(table.cells.len());
    for cell in &table.cells {
        let rect = rect_from_bbox(&cell.bbox);
        if rect.is_empty() {
            continue;
        }
        cells.push(CellBox {
            left: rect.left,
            bottom: rect.bottom,
            right: rect.right,
            top: rect.top,
        });
    }
    if cells.len() < 2 {
        return None;
    }
    Some(TableGrid { region, cells })
}

fn region_text(region: &AnalyzedRegion) -> String {
    region
        .lines
        .iter()
        .map(|line| line.text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Synthesize source lines from a region's OCR lines.  The line box height
/// drives the font size (ascender+descender ≈ 1.33 em); the baseline sits
/// slightly above the box bottom so descenders stay inside.
fn ocr_lines(region: &AnalyzedRegion) -> Vec<SourceLine> {
    region
        .lines
        .iter()
        .filter(|line| !line.text.trim().is_empty())
        .map(|line| {
            let height = (line.bbox[3] - line.bbox[1]).max(1.0);
            let size_pt = (height * 0.75).clamp(4.0, 72.0);
            SourceLine {
                text: line.text.clone(),
                x_pt: line.bbox[0],
                baseline_pt: line.bbox[1] + size_pt * 0.2,
                width_pt: (line.bbox[2] - line.bbox[0]).max(1.0),
                segments: Vec::new(),
                fill_rgb: [0, 0, 0],
                runs_typography: Vec::new(),
                font: "OCR".to_string(),
                span_text: String::new(),
                style_spans: Vec::new(),
                words: Vec::new(),
                orientation_deg: 0,
                italic_angle_deg: 0.0,
                size_pt,
            }
        })
        .collect()
}
