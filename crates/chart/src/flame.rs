//! The flame graph of a selection: one bar per call path with a cost,
//! on an axis of weight.
//!
//! The layout is rebuilt when the costs change and is only read while
//! the picture moves: a frame asks each visible row for the bars in the
//! shown range, which is two binary searches and the bars it draws.

use crate::{axis::edge, axis::unit_of};
use evp_analysis::Costs;
use evp_model::{PathId, Profile};
use std::ops::Range;

/// a call path and where it lies on the weight axis. It covers
/// `offset .. offset + total`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bar {
    pub path: PathId,
    pub offset: u64,
    pub total: u64,
}

impl Bar {
    pub fn end(&self) -> u64 {
        self.offset + self.total
    }

    pub fn span(&self) -> Range<u64> {
        self.offset..self.end()
    }
}

/// a bar as a frame draws it. `left..right` are pixel columns
/// and never empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawn {
    pub bar: Bar,
    pub left: u32,
    pub right: u32,
    /// bars narrower than a pixel that lie between this bar and the
    /// one drawn before it, and are not drawn themselves.
    pub hidden: u32,
}

// one extra byte per bar in a large layout. don't pay for an index
// when even the widest row is small.
const BLOCK: usize = 8;
const LONG_ROW: usize = 8192;
// below this density a direct search was faster when zooming.
const BARS_PER_PIXEL: usize = 48;

// how many bars get their children between two times of asking
// whether a layout is stopped.
const STRIDE: usize = 4096;

#[derive(Debug)]
struct Row {
    bars: Range<usize>,
    block: usize,
}

#[derive(Debug, Default)]
pub struct Flame {
    bars: Vec<Bar>,
    rows: Vec<Row>,
    // last end of each complete block in a long row.
    ends: Vec<u64>,
    total: u64,
}

impl Flame {
    pub fn of(costs: &Costs) -> Self {
        let mut flame = Self::default();
        flame.rebuild(costs);
        flame
    }

    /// Lay out again for other costs, keeping the allocations. The work
    /// follows the number of paths that have a cost.
    pub fn rebuild(&mut self, costs: &Costs) {
        self.rebuild_unless(costs, || false);
    }

    /// [`Flame::rebuild`], given up when `stopped` says so, which is
    /// asked once for every few thousand bars. Gives whether the layout
    /// was made. When it was not, the layout is an empty one.
    pub fn rebuild_unless(&mut self, costs: &Costs, stopped: impl Fn() -> bool) -> bool {
        self.total = costs.total();
        self.bars.clear();
        self.rows.clear();
        self.ends.clear();
        // the root spans everything and is in no row.
        self.place(costs, PathId::ROOT, 0);
        let mut first = 0;
        // the children of one row, in its order, are the next.
        while first < self.bars.len() {
            let last = self.bars.len();
            self.finish_row(first);
            let mut from = first;
            while from < last {
                if stopped() {
                    self.total = 0;
                    self.bars.clear();
                    self.rows.clear();
                    self.ends.clear();
                    return false;
                }
                let to = last.min(from + STRIDE);
                for i in from..to {
                    let Bar { path, offset, .. } = self.bars[i];
                    self.place(costs, path, offset);
                }
                from = to;
            }
            first = last;
        }
        true
    }

    fn finish_row(&mut self, first: usize) {
        let bars = &self.bars[first..];
        self.rows.push(Row {
            bars: first..self.bars.len(),
            block: self.ends.len(),
        });
        if bars.len() >= LONG_ROW {
            let (blocks, _) = bars.as_chunks::<BLOCK>();
            self.ends
                .extend(blocks.iter().map(|block| block[BLOCK - 1].end()));
        }
    }

    /// the children of a path from its left edge, the
    /// heaviest first. What they leave free at the right is the
    /// path's own cost.
    fn place(&mut self, costs: &Costs, parent: PathId, mut offset: u64) {
        for &path in costs.children(parent) {
            let cost = costs.path(path);
            self.bars.push(Bar {
                path,
                offset,
                total: cost.total,
            });
            offset += cost.total;
        }
    }

    /// The weight of the selection: the width of the whole graph.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// how many rows there are. Row 0 holds the
    /// outermost callers.
    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    /// The bars of a row from left to right. A row that does not exist
    /// is empty.
    pub fn row(&self, row: usize) -> &[Bar] {
        self.rows
            .get(row)
            .map_or(&[], |r| &self.bars[r.bars.clone()])
    }

    /// the bars of a row that reach into a range of weight.
    pub fn bars_in(&self, row: usize, range: &Range<u64>) -> &[Bar] {
        self.visible(row, range).1
    }

    fn visible(&self, row: usize, range: &Range<u64>) -> (usize, &[Bar]) {
        let bars = self.row(row);
        let first = bars.partition_point(|bar| bar.end() <= range.start);
        let last = bars.partition_point(|bar| bar.offset < range.end);
        (first, &bars[first.min(last)..last])
    }

    /// the bar of a path, or none when the path has no cost
    /// here. Found from the outermost caller inward: the bars under a
    /// bar's span on the next row are its children.
    pub fn locate(&self, profile: &Profile, path: PathId) -> Option<Bar> {
        let mut above = Vec::with_capacity(usize::from(profile.depth(path)));
        let mut at = path;
        while at != PathId::ROOT {
            above.push(at);
            at = profile.parent(at);
        }
        let mut span = 0..self.total;
        let mut found = None;
        for (row, &path) in above.iter().rev().enumerate() {
            let bar = self
                .bars_in(row, &span)
                .iter()
                .find(|bar| bar.path == path)?;
            span = bar.span();
            found = Some(*bar);
        }
        found
    }

    /// the row to show first. Rows that one bar fills almost
    /// alone, above 98% of the selection, are callers that every stack
    /// shares. All but two of them are skipped.
    pub fn first_row(&self) -> usize {
        let common = (0..self.rows())
            .take_while(|&row| {
                let widest = u128::from(self.row(row)[0].total);
                widest * 100 > u128::from(self.total) * 98
            })
            .count();
        common.saturating_sub(2)
    }

    /// the bars of a row to draw when `shown` fills `width`
    /// pixel columns, from left to right, into `out`. Returns how many
    /// bars after the last drawn one are hidden. The work follows the
    /// bars drawn, not the bars in the row.
    pub fn draw(&self, row: usize, shown: &Range<u64>, width: u32, out: &mut Vec<Drawn>) -> u32 {
        // a range that is turned around shows nothing.
        if shown.end < shown.start {
            out.clear();
            return 0;
        }
        let (first, bars) = self.visible(row, shown);
        // zoomed rows usually skip just a few bars.
        if bars.len() >= LONG_ROW && width > 0 && bars.len() / BARS_PER_PIXEL >= width as usize {
            let ends = &self.ends[self.rows[row].block..];
            draw(bars, shown, width, out, |i, reach| {
                skip_blocks(&bars[i..], first + i, ends, reach)
            })
        } else {
            draw(bars, shown, width, out, |i, reach| {
                skip(&bars[i..], |bar| bar.end() < reach)
            })
        }
    }
}

// double the step before bisecting. a bisection of the whole row
// would leave the cache even to skip a few bars.
fn skip<T>(items: &[T], before: impl Fn(&T) -> bool) -> usize {
    let mut far = 1;
    while far < items.len() && before(&items[far]) {
        far *= 2;
    }
    let near = far / 2;
    near + items[near..far.min(items.len())].partition_point(before)
}

fn skip_blocks(bars: &[Bar], first: usize, ends: &[u64], reach: u64) -> usize {
    // the first block may start before the visible row.
    let head = (BLOCK - first % BLOCK).min(bars.len());
    if head == bars.len() || bars[head - 1].end() >= reach {
        return bars[..head].partition_point(|bar| bar.end() < reach);
    }

    // skip complete blocks, then finish inside the first one that
    // reaches the next pixel, or inside the partial block at the end.
    let blocks = &ends[(first + head) / BLOCK..(first + bars.len()) / BLOCK];
    let start = head + BLOCK * skip(blocks, |&end| end < reach);
    let rest = &bars[start..];
    start + rest[..BLOCK.min(rest.len())].partition_point(|bar| bar.end() < reach)
}

fn draw(
    bars: &[Bar],
    shown: &Range<u64>,
    width: u32,
    out: &mut Vec<Drawn>,
    hidden_run: impl Fn(usize, u64) -> usize,
) -> u32 {
    out.clear();
    // without a pixel column no bar is drawn, and no edge tells how far
    // to skip: the loop below would visit each bar.
    if width == 0 {
        return u32::try_from(bars.len()).unwrap_or(u32::MAX);
    }
    let (mut i, mut hidden) = (0, 0usize);
    // adjacent bars share a rounded edge. gaps and jumps over hidden
    // bars still need a fresh conversion from weight to pixels.
    let (mut end, mut column) = (0, 0);
    while let Some(&bar) = bars.get(i) {
        let left = if end == bar.offset {
            column
        } else {
            edge(shown, width, bar.offset)
        };
        end = bar.end();
        let right = edge(shown, width, end);
        column = right;
        if left < right {
            let hidden = u32::try_from(std::mem::take(&mut hidden)).unwrap_or(u32::MAX);
            out.push(Drawn {
                bar,
                left,
                right,
                hidden,
            });
            i += 1;
            continue;
        }
        // the rest also rounds to the last edge. there is no next
        // column, and at the maximum width its index would overflow.
        if left == width {
            hidden += bars.len() - i;
            break;
        }
        // the bar ends before the next edge, and so does every bar up
        // to the first that reaches it: they share the fate of this one.
        // offsets and ends ascend, so that bar is found by bisection.
        let reach = unit_of(shown, width, left + 1);
        let skipped = hidden_run(i, reach).max(1);
        hidden += skipped;
        i += skipped;
    }
    u32::try_from(hidden).unwrap_or(u32::MAX)
}

/// a shorter text for a name that does not fit: without what
/// follows the first `::<`, and then without what precedes the last
/// `::`. A name that has neither is returned whole.
pub fn short(name: &str) -> &str {
    let plain = name.split_once("::<").map_or(name, |(plain, _)| plain);
    match plain.rsplit_once("::") {
        Some((_, last)) if !last.is_empty() => last,
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(offset: u64, end: u64) -> Bar {
        Bar {
            path: PathId::from_index(1),
            offset,
            total: end - offset,
        }
    }

    fn drawn(bars: &[Bar], shown: Range<u64>, width: u32) -> (Vec<(u64, u32, u32, u32)>, u32) {
        let mut out = Vec::new();
        let first = bars.partition_point(|bar| bar.end() <= shown.start);
        let last = bars.partition_point(|bar| bar.offset < shown.end);
        let slice = &bars[first..last];
        let after = draw(slice, &shown, width, &mut out, |i, reach| {
            skip(&slice[i..], |bar| bar.end() < reach)
        });
        let ends: Vec<_> = bars
            .as_chunks::<BLOCK>()
            .0
            .iter()
            .map(|b| b[BLOCK - 1].end())
            .collect();
        let mut indexed = Vec::new();
        let tail = draw(slice, &shown, width, &mut indexed, |i, reach| {
            skip_blocks(&slice[i..], first + i, &ends, reach)
        });
        assert_eq!(out, indexed);
        assert_eq!(after, tail);
        let rows = out
            .iter()
            .map(|d| (d.bar.offset, d.left, d.right, d.hidden))
            .collect();
        (rows, after)
    }

    #[test]
    fn a_bar_that_crosses_a_pixel_edge_is_drawn_and_counts_the_hidden() {
        let bars = [bar(0, 4), bar(4, 7), bar(7, 9), bar(9, 19), bar(19, 1000)];
        assert_eq!(
            drawn(&bars, 0..1000, 100),
            (vec![(4, 0, 1, 1), (9, 1, 2, 1), (19, 2, 100, 0)], 0)
        );
        // hidden bars after the last drawn one are reported apart.
        let bars = [bar(0, 996), bar(996, 997), bar(997, 998)];
        assert_eq!(drawn(&bars, 0..1000, 100), (vec![(0, 0, 100, 0)], 2));
        assert_eq!(drawn(&bars, 0..1000, 0), (vec![], 3));
        assert_eq!(drawn(&[], 0..1000, 100), (vec![], 0));
    }

    #[test]
    fn a_hidden_tail_at_the_last_edge_needs_no_next_column() {
        let end = u64::MAX;
        let bars = [bar(0, end - 3), bar(end - 2, end - 1), bar(end - 1, end)];
        for width in [1, 800, u32::MAX] {
            assert_eq!(drawn(&bars, 0..end, width), (vec![(0, 0, width, 0)], 2));
        }
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    #[test]
    fn skipping_never_changes_what_is_drawn() {
        let mut random = Random(0x2545_F491_4F6C_DD1D);
        for round in 0..200 {
            // many slivers, a few wide bars and gaps between them.
            let mut bars = Vec::new();
            let mut offset = random.below(50);
            for _ in 0..random.below(3000) {
                let wide = random.below(40) == 0;
                let total = 1 + random.below(if wide { 5000 } else { 6 });
                bars.push(bar(offset, offset + total));
                offset += total + random.below(4) * random.below(2);
            }
            let end = offset + random.below(50);
            let width = [1, 7, 100, 1272, 3840][round % 5];
            let shown = match round % 3 {
                0 => 0..end.max(1),
                1 => end / 3..(end / 2).max(end / 3 + 1),
                _ => end / 2..end / 2 + 1 + random.below(300),
            };
            let (fast, fast_after) = drawn(&bars, shown.clone(), width);
            // the slow way: every bar in the range.
            let mut slow = Vec::new();
            let mut hidden = 0;
            for bar in &bars {
                if bar.offset >= shown.end || bar.end() <= shown.start {
                    continue;
                }
                let left = edge(&shown, width, bar.offset);
                let right = edge(&shown, width, bar.end());
                if left < right {
                    slow.push((bar.offset, left, right, hidden));
                    hidden = 0;
                } else {
                    hidden += 1;
                }
            }
            assert_eq!((fast, fast_after), (slow, hidden), "round {round}");
        }
    }

    #[test]
    fn drawn_bars_never_overlap_and_stay_inside() {
        let bars: Vec<_> = (0..10_000).map(|i| bar(i * 3, i * 3 + 3)).collect();
        for width in [1, 2, 333, 1272] {
            let (rows, _) = drawn(&bars, 100..29_000, width);
            assert!(rows.len() <= width as usize);
            let mut edge = 0;
            for (_, left, right, _) in rows {
                assert!(edge <= left && left < right && right <= width);
                edge = right;
            }
        }
    }

    #[test]
    fn dense_rows_ignore_cross_row_blocks_and_drop_stale_ends() {
        let mut flame = Flame::default();
        for count in [LONG_ROW + 31, 4, LONG_ROW, 0] {
            flame.rebuild(&Costs::default());
            assert_eq!(flame.ends, []);
            // high ends to the left and low ends to the right break
            // the ordering outside the middle row.
            flame.bars.extend([bar(0, 100_000); 5]);
            flame.finish_row(0);
            let n = u64::try_from(count).unwrap();
            flame.bars.extend((0..n).map(|i| bar(i * 3, i * 3 + 1)));
            flame.finish_row(5);
            flame.bars.extend([bar(0, 1); 7]);
            flame.finish_row(5 + count);
            assert_eq!(flame.ends.is_empty(), count < LONG_ROW);

            for width in [0, 1, 73, 170, 171, 172, u32::MAX] {
                for first in 0..BLOCK as u64 {
                    let shown = first..(3 * n).saturating_sub(first).max(first);
                    let mut out = Vec::new();
                    let tail = flame.draw(1, &shown, width, &mut out);
                    let (expected, after) = drawn(flame.row(1), shown, width);
                    let actual: Vec<_> = out
                        .iter()
                        .map(|d| (d.bar.offset, d.left, d.right, d.hidden))
                        .collect();
                    assert_eq!((actual, tail), (expected, after));
                }
            }
        }
    }

    #[test]
    fn a_dense_second_row_uses_its_own_ends_across_the_density_threshold() {
        let mut flame = Flame::default();
        let mut random = Random(0x2545_F491_4F6C_DD1D);
        for first in [0, LONG_ROW + 3] {
            let mut offset = 0;
            for _ in 0..LONG_ROW + 3 {
                let total = if random.below(100) == 0 { 3000 } else { 1 };
                flame.bars.push(bar(offset, offset + total));
                offset += total + random.below(7);
            }
            flame.finish_row(first);
        }
        let bars = flame.row(1);
        let threshold = u32::try_from(bars.len() / BARS_PER_PIXEL).unwrap();
        for width in [1, threshold - 1, threshold, threshold + 1] {
            let shown = 0..bars.last().unwrap().end();
            let mut out = Vec::new();
            let after = flame.draw(1, &shown, width, &mut out);
            let mut expected = Vec::new();
            let mut hidden = 0;
            for &bar in bars {
                let left = edge(&shown, width, bar.offset);
                let right = edge(&shown, width, bar.end());
                if left == right {
                    hidden += 1;
                } else {
                    expected.push(Drawn {
                        bar,
                        left,
                        right,
                        hidden,
                    });
                    hidden = 0;
                }
            }
            assert_eq!((out, after), (expected, hidden));
        }
    }

    #[test]
    fn a_long_name_has_a_short_form() {
        for (name, expected) in [
            ("core::fmt::write", "write"),
            ("alloc::vec::Vec<T>::push", "push"),
            ("<T as core::fmt::Debug>::fmt", "fmt"),
            ("alloc::vec::Vec::<T>::with_capacity", "Vec"),
            ("std::collections::HashMap::<K, V>", "HashMap"),
            ("main", "main"),
            ("trailing::", "trailing::"),
            ("::<T>", "::<T>"),
            ("", ""),
        ] {
            assert_eq!(short(name), expected, "{name}");
        }
    }
}
