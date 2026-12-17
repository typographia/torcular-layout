//! XY-Cut++ reading order.
//!
//! Recursively splits a set of boxes along whitespace gaps.  A vertical gap
//! whose two sides overlap in y (text on the same rows) is a column split and
//! is taken first; otherwise the widest horizontal gap separates bands.  The
//! leaves are emitted top-to-bottom, left-to-right; `LayoutStrategy::XyCut`
//! reports this order for translated prose.

use crate::Rect;

/// Smallest gap (layout micro-points, 3 pt) that justifies a cut.
const MIN_CUT_GAP: i64 = 3_000_000;

/// Orders `items` by recursive XY-Cut++ and returns their indices.
///
/// The order is deterministic: column splits win over band splits, and leaf
/// ties fall back to the original index.
pub fn xy_cut_order(items: &[Rect]) -> Vec<usize> {
    let mut order = Vec::with_capacity(items.len());
    let mut pending: Vec<usize> = (0..items.len()).collect();
    cut(items, &mut pending, &mut order);
    order
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

fn axis_start(rect: &Rect, axis: Axis) -> i64 {
    match axis {
        Axis::X => rect.left,
        // y-up: reading starts at the largest top.
        Axis::Y => -rect.top,
    }
}

fn axis_end(rect: &Rect, axis: Axis) -> i64 {
    match axis {
        Axis::X => rect.right,
        Axis::Y => -rect.bottom,
    }
}

fn axis_centre(rect: &Rect, axis: Axis) -> i64 {
    (axis_start(rect, axis) + axis_end(rect, axis)) / 2
}

#[derive(Clone, Copy)]
struct Gap {
    gap: i64,
    split: i64,
    span: i64,
}

fn leaf_order(items: &[Rect], indices: &[usize]) -> Vec<usize> {
    let mut leaf: Vec<usize> = indices.to_vec();
    leaf.sort_by(|a, b| {
        let (ia, ib) = (*a, *b);
        let (ra, rb) = (&items[ia], &items[ib]);
        rb.top
            .cmp(&ra.top)
            .then_with(|| ra.left.cmp(&rb.left))
            .then_with(|| ia.cmp(&ib))
    });
    leaf
}

fn cut(items: &[Rect], indices: &mut [usize], out: &mut Vec<usize>) {
    if indices.is_empty() {
        return;
    }
    if indices.len() == 1 {
        out.push(indices[0]);
        return;
    }
    let vertical = widest_gap(items, indices, Axis::X);
    let horizontal = widest_gap(items, indices, Axis::Y);

    // Columns first: a vertical gap with text on both sides at the same
    // rows is a real column boundary, not an indentation.
    let column = vertical
        .as_ref()
        .filter(|gap| gap.gap >= MIN_CUT_GAP)
        .filter(|gap| vertical_sides_overlap(items, indices, gap.split))
        .copied();
    let chosen = match column {
        Some(gap) => (Axis::X, gap),
        None => match horizontal.filter(|gap| gap.gap >= MIN_CUT_GAP) {
            Some(gap) => (Axis::Y, gap),
            None => match vertical.filter(|gap| gap.gap >= MIN_CUT_GAP) {
                Some(gap) => (Axis::X, gap),
                None => {
                    out.extend(leaf_order(items, indices));
                    return;
                }
            },
        },
    };
    let (axis, gap) = chosen;
    let (mut first, mut second) = partition(items, indices, axis, gap.split);
    if first.is_empty() || second.is_empty() {
        out.extend(leaf_order(items, indices));
        return;
    }
    cut(items, &mut first, out);
    cut(items, &mut second, out);
}

/// Whether the items left and right of `split` overlap vertically enough to
/// read as two columns (their y-ranges overlap at least half the shorter one).
fn vertical_sides_overlap(items: &[Rect], indices: &[usize], split: i64) -> bool {
    let (mut left_range, mut right_range): (Option<(i64, i64)>, Option<(i64, i64)>) = (None, None);
    let mut left_count = 0;
    let mut right_count = 0;
    for index in indices {
        let rect = &items[*index];
        // A box that spans the gap (a full-width header) means this is not a
        // column boundary at this level.
        if rect.left < split && split < rect.right {
            return false;
        }
        let centre = (rect.left + rect.right) / 2;
        let (bottom, top) = (rect.bottom, rect.top);
        if centre < split {
            left_count += 1;
            left_range = Some(match left_range {
                Some((low, high)) => (low.min(bottom), high.max(top)),
                None => (bottom, top),
            });
        } else {
            right_count += 1;
            right_range = Some(match right_range {
                Some((low, high)) => (low.min(bottom), high.max(top)),
                None => (bottom, top),
            });
        }
    }
    if left_count == 0 || right_count == 0 {
        return false;
    }
    let (Some((left_low, left_high)), Some((right_low, right_high))) = (left_range, right_range) else {
        return false;
    };
    let overlap = left_high.min(right_high) - left_low.max(right_low);
    let shorter = (left_high - left_low).min(right_high - right_low).max(1);
    overlap * 2 >= shorter
}

fn widest_gap(items: &[Rect], indices: &[usize], axis: Axis) -> Option<Gap> {
    let mut spans: Vec<(i64, i64)> = indices
        .iter()
        .map(|index| (axis_start(&items[*index], axis), axis_end(&items[*index], axis)))
        .collect();
    spans.sort_by_key(|span| span.0);
    let span = spans.last().map(|span| span.1).unwrap_or(0)
        - spans.first().map(|span| span.0).unwrap_or(0);
    // The cut nearest the reading start wins: topmost band or leftmost column.
    let mut reach = spans.first()?.1;
    for (from, to) in spans.iter().skip(1) {
        let gap = *from - reach;
        if gap >= MIN_CUT_GAP {
            return Some(Gap {
                gap,
                split: reach + gap / 2,
                span: span.max(1),
            });
        }
        reach = reach.max(*to);
    }
    None
}

fn partition(
    items: &[Rect],
    indices: &[usize],
    axis: Axis,
    split: i64,
) -> (Vec<usize>, Vec<usize>) {
    let mut first = Vec::new();
    let mut second = Vec::new();
    for index in indices {
        if axis_centre(&items[*index], axis) < split {
            first.push(*index);
        } else {
            second.push(*index);
        }
    }
    (first, second)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i64, bottom: i64, right: i64, top: i64) -> Rect {
        Rect::new(left, bottom, right, top)
    }

    #[test]
    fn two_columns_after_a_full_width_header() {
        let items = vec![
            rect(260_000_000, 800_000_000, 500_000_000, 820_000_000), // right top
            rect(0, 900_000_000, 500_000_000, 920_000_000),           // header
            rect(0, 700_000_000, 240_000_000, 720_000_000),           // left second
            rect(0, 870_000_000, 240_000_000, 890_000_000),           // left first
            rect(0, 300_000_000, 240_000_000, 320_000_000),           // left third
        ];
        assert_eq!(xy_cut_order(&items), vec![1, 3, 2, 4, 0]);
    }

    #[test]
    fn single_column_is_top_down() {
        let items = vec![
            rect(0, 100_000_000, 200_000_000, 120_000_000),
            rect(0, 200_000_000, 200_000_000, 220_000_000),
            rect(0, 50_000_000, 200_000_000, 70_000_000),
        ];
        assert_eq!(xy_cut_order(&items), vec![1, 0, 2]);
    }

    #[test]
    fn empty_and_single_are_trivial() {
        assert!(xy_cut_order(&[]).is_empty());
        assert_eq!(xy_cut_order(&[rect(0, 0, 10_000_000, 10_000_000)]), vec![0]);
    }
}
