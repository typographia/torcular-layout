//! The translation-ready layout IR.
//!
//! All geometry here is in PDF user space, in micro-points (1 unit = 1e-6 pt),
//! with y pointing up.  The viewport adapter is the only place that flips y or
//! converts to device pixels.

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
}

/// One glyph in PDF user space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glyph {
    pub text: String,
    pub gid: u32,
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
    pub flags: GlyphFlags,
}

/// A run of glyphs sharing one font, size, direction and writing mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextRun {
    pub text: String,
    pub font: String,
    pub font_size: Coord,
    pub origin: Point,
    pub advance: Point,
    pub dir: TextDirection,
    pub vertical: bool,
    pub glyphs: Vec<usize>,
}

/// A line of text sharing one baseline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub baseline: Coord,
    pub bbox: Rect,
    pub runs: Vec<TextRun>,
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

    #[test]
    fn a_page_starts_empty() {
        let page = LayoutPage::new(0, PageBox::default());
        assert!(page.glyphs.is_empty());
        assert!(page.blocks.is_empty());
        assert_eq!(page.page_box.rotate, 0);
    }
}
