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
        merged: false,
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
        merged: false,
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
        merged: false,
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
        merged: false,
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
            merged: false,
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

fn analysis_paragraph(id: u32, bottom_pt: i64, text: &str) -> Paragraph {
    let m = MICRO_POINTS_PER_POINT;
    Paragraph {
        id,
        src_page: 1,
        blocks: Vec::new(),
        region: Rect::new(0, bottom_pt * m, 100 * m, (bottom_pt + 20) * m),
        size_pt: 10.0,
        style_id: 0,
        class: SemClass::Body,
        text: SegText::plain(text.to_string()),
        translation: None,
        fit: None,
        status: ParagraphStatus::Pending,
        line_anchored: false,
        has_vertical_line: false,
        cell: false,
        merged: false,
    }
}

fn analysis_source_line(text: &str, baseline_pt: i64) -> SourceLine {
    SourceLine {
        text: text.to_string(),
        x_pt: 0.0,
        baseline_pt: baseline_pt as f64,
        width_pt: 100.0,
        segments: Vec::new(),
        fill_rgb: [0, 0, 0],
        runs_typography: Vec::new(),
        font: "Helvetica".into(),
        span_text: String::new(),
        style_spans: Vec::new(),
        words: Vec::new(),
        orientation_deg: 0,
        italic_angle_deg: 0.0,
        size_pt: 10.0,
    }
}

fn analyzed_line(bbox: [f64; 4], text: &str) -> AnalyzedLine {
    AnalyzedLine {
        bbox,
        text: text.to_string(),
    }
}

fn analyzed_region(
    label: &str,
    bbox: [f64; 4],
    order: Option<u32>,
    lines: Vec<AnalyzedLine>,
) -> AnalyzedRegion {
    AnalyzedRegion {
        label: label.to_string(),
        bbox,
        order,
        confidence: None,
        lines,
    }
}

#[test]
fn layout_analysis_maps_labels_tables_and_ocr_words() {
    let analysis = LayoutAnalysis {
        producer: Some("ppocr".into()),
        pages: vec![AnalyzedPage {
            page: Some(1),
            regions: vec![
                analyzed_region("title", [0.0, 700.0, 612.0, 740.0], Some(0), Vec::new()),
                analyzed_region("text", [0.0, 600.0, 612.0, 690.0], Some(1), Vec::new()),
                analyzed_region("figure", [0.0, 400.0, 300.0, 580.0], None, Vec::new()),
                analyzed_region(
                    "text",
                    [70.0, 600.0, 520.0, 680.0],
                    Some(2),
                    vec![
                        analyzed_line([72.0, 640.0, 480.0, 660.0], "Hello OCR world"),
                        analyzed_line([72.0, 610.0, 300.0, 630.0], "second line"),
                    ],
                ),
            ],
            tables: vec![AnalyzedTable {
                bbox: [10.0, 100.0, 310.0, 160.0],
                cells: vec![
                    AnalyzedCell {
                        bbox: [10.0, 100.0, 160.0, 160.0],
                        row: None,
                        column: None,
                        row_span: 1,
                        col_span: 1,
                        header: true,
                    },
                    AnalyzedCell {
                        bbox: [160.0, 100.0, 310.0, 160.0],
                        row: None,
                        column: None,
                        row_span: 1,
                        col_span: 1,
                        header: false,
                    },
                ],
            }],
        }],
    };
    assert_eq!(analysis.producer.as_deref(), Some("ppocr"));
    let page = analysis.page(1).expect("page by position");
    assert_eq!(page.regions.len(), 4);
    assert_eq!(class_for_label("title"), Some(SemClass::Heading));
    assert_eq!(class_for_label("text_block"), Some(SemClass::Body));
    assert_eq!(class_for_label("figure"), Some(SemClass::Abandon));
    assert_eq!(class_for_label("table"), None);
    assert_eq!(class_for_label("unknown-label"), None);
    for class in [
        SemClass::Body,
        SemClass::Heading,
        SemClass::Caption,
        SemClass::Footnote,
        SemClass::Header,
        SemClass::Footer,
        SemClass::Formula,
        SemClass::ListItem,
        SemClass::Reference,
        SemClass::Code,
        SemClass::Abandon,
    ] {
        assert_eq!(
            class_for_label(label_for_class(class)),
            Some(class),
            "label round trip for {class:?}"
        );
    }
    assert_eq!(class_for_label("page-footer"), Some(SemClass::Footer));
    assert_eq!(class_for_label("ref_text"), Some(SemClass::Reference));
    assert_eq!(class_for_label("page_footnote"), Some(SemClass::Footnote));
    assert_eq!(class_for_label("vertical_text"), Some(SemClass::Body));
    assert_eq!(class_for_label("reference_content"), Some(SemClass::Reference));
    assert_eq!(class_for_label("vision_footnote"), Some(SemClass::Footnote));
    assert_eq!(class_for_label("display_formula"), Some(SemClass::Formula));
    assert_eq!(class_for_label("inline_formula"), Some(SemClass::Formula));

    let grids = page.table_grids();
    assert_eq!(grids.len(), 1);
    let m = MICRO_POINTS_PER_POINT;
    assert_eq!(
        grids[0].region,
        Rect::new(10 * m, 100 * m, 310 * m, 160 * m)
    );
    assert_eq!(
        grids[0].cells,
        vec![
            CellBox {
                left: 10 * m,
                bottom: 100 * m,
                right: 160 * m,
                top: 160 * m,
            },
            CellBox {
                left: 160 * m,
                bottom: 100 * m,
                right: 310 * m,
                top: 160 * m,
            },
        ]
    );

    // OCR words on a textless/scanned page synthesize one translatable
    // paragraph with two OCR source lines.
    let mut sem = SemPage {
        index: 1,
        size: [612 * m, 792 * m],
        paragraphs: Vec::new(),
    };
    let mut source_lines = Vec::new();
    analysis
        .page(1)
        .expect("page")
        .apply_to_page(&mut sem, &mut source_lines);
    assert_eq!(sem.paragraphs.len(), 1, "only the region carrying OCR words");
    let paragraph = &sem.paragraphs[0];
    assert_eq!(
        paragraph.text.translatable_text(),
        "Hello OCR world second line"
    );
    assert_eq!(paragraph.class, SemClass::Body);
    assert_eq!(paragraph.src_page, 1);
    assert!(paragraph.size_pt > 10.0, "size follows the OCR line box");
    assert_eq!(source_lines.len(), 1);
    assert_eq!(source_lines[0].len(), 2);
    assert_eq!(source_lines[0][0].text, "Hello OCR world");
    assert_eq!(source_lines[0][0].font, "OCR");
    assert!(source_lines[0][0].baseline_pt >= 640.0);
}

#[test]
fn layout_analysis_applies_labels_reading_order_and_keeps_partial_order() {
    let m = MICRO_POINTS_PER_POINT;
    let mut page = SemPage {
        index: 1,
        size: [612 * m, 792 * m],
        paragraphs: vec![
            analysis_paragraph(1, 200, "Body A"),
            analysis_paragraph(2, 150, "Title"),
            analysis_paragraph(3, 100, "Body B"),
        ],
    };
    let mut lines = vec![
        vec![analysis_source_line("Body A", 210)],
        vec![analysis_source_line("Title", 160)],
        vec![analysis_source_line("Body B", 110)],
    ];
    let full = AnalyzedPage {
        page: Some(1),
        regions: vec![
            analyzed_region("text", [0.0, 200.0, 100.0, 220.0], Some(1), Vec::new()),
            analyzed_region("title", [0.0, 150.0, 100.0, 170.0], Some(0), Vec::new()),
            analyzed_region("text", [0.0, 100.0, 100.0, 120.0], Some(2), Vec::new()),
        ],
        tables: Vec::new(),
    };
    full.apply_to_page(&mut page, &mut lines);
    assert_eq!(page.paragraphs[0].class, SemClass::Heading);
    assert_eq!(page.paragraphs[1].class, SemClass::Body);
    let texts: Vec<String> = page
        .paragraphs
        .iter()
        .map(|paragraph| paragraph.text.translatable_text())
        .collect();
    assert_eq!(texts, ["Title", "Body A", "Body B"]);
    assert_eq!(lines[0][0].text, "Title");
    assert_eq!(lines[1][0].text, "Body A");

    // Partial coverage: labels still apply, but builder order stays stable
    // so the uncovered paragraph is not pushed to the end.
    let mut page = SemPage {
        index: 1,
        size: [612 * m, 792 * m],
        paragraphs: vec![
            analysis_paragraph(1, 200, "Body A"),
            analysis_paragraph(2, 150, "Title"),
            analysis_paragraph(3, 100, "Uncovered footer"),
        ],
    };
    let mut lines = vec![
        vec![analysis_source_line("Body A", 210)],
        vec![analysis_source_line("Title", 160)],
        vec![analysis_source_line("Uncovered footer", 110)],
    ];
    let partial = AnalyzedPage {
        page: Some(1),
        regions: vec![
            analyzed_region("text", [0.0, 200.0, 100.0, 220.0], Some(1), Vec::new()),
            analyzed_region("title", [0.0, 150.0, 100.0, 170.0], Some(0), Vec::new()),
        ],
        tables: Vec::new(),
    };
    partial.apply_to_page(&mut page, &mut lines);
    let texts: Vec<String> = page
        .paragraphs
        .iter()
        .map(|paragraph| paragraph.text.translatable_text())
        .collect();
    assert_eq!(texts, ["Body A", "Title", "Uncovered footer"]);
    assert_eq!(page.paragraphs[0].class, SemClass::Body);
    assert_eq!(page.paragraphs[1].class, SemClass::Heading);
}

#[test]
fn layout_analysis_ocr_fills_empty_text_without_overwriting_reader_text() {
    let m = MICRO_POINTS_PER_POINT;
    let analyzed = AnalyzedPage {
        page: Some(1),
        regions: vec![
            analyzed_region(
                "text",
                [0.0, 600.0, 100.0, 620.0],
                None,
                vec![analyzed_line([0.0, 600.0, 100.0, 620.0], "Filled by OCR")],
            ),
            analyzed_region(
                "text",
                [0.0, 500.0, 100.0, 520.0],
                None,
                vec![analyzed_line([0.0, 500.0, 100.0, 520.0], "OCR guess")],
            ),
        ],
        tables: Vec::new(),
    };

    // Empty existing paragraph is filled and no duplicate is synthesized.
    let mut page = SemPage {
        index: 1,
        size: [612 * m, 792 * m],
        paragraphs: vec![analysis_paragraph(1, 600, "")],
    };
    let mut lines = vec![Vec::new()];
    analyzed.apply_to_page(&mut page, &mut lines);
    assert_eq!(page.paragraphs.len(), 2, "empty filled + uncovered OCR region");
    assert_eq!(
        page.paragraphs[0].text.translatable_text(),
        "Filled by OCR"
    );
    assert_eq!(lines[0][0].text, "Filled by OCR");
    assert_eq!(page.paragraphs[1].text.translatable_text(), "OCR guess");

    // Reader text is never overwritten by OCR lines.
    let mut page = SemPage {
        index: 1,
        size: [612 * m, 792 * m],
        paragraphs: vec![analysis_paragraph(1, 600, "Reader text")],
    };
    let mut lines = vec![vec![analysis_source_line("Reader text", 610)]];
    analyzed.apply_to_page(&mut page, &mut lines);
    assert_eq!(page.paragraphs[0].text.translatable_text(), "Reader text");
    assert_eq!(lines[0][0].text, "Reader text");
    assert_eq!(page.paragraphs.len(), 2, "uncovered OCR region adds its block");
    assert_eq!(page.paragraphs[1].text.translatable_text(), "OCR guess");
}
