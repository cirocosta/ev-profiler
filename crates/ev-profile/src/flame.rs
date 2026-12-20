//! The flame graph of a selection: one bar per call path with a cost,
//! on an axis of weight. Rules are FLAME-n in
//! docs/spec/flame-timeline.md.
//!
//! The layout is rebuilt when the costs change and is only read while
//! the picture moves: a frame asks each visible row for the bars in the
//! shown range, which is two binary searches and the bars it draws.

use crate::axis::{edge, unit_of};
use crate::{Costs, PathId, Profile, SymbolId};
use std::ops::Range;

/// FLAME-2: a call path and where it lies on the weight axis. It covers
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

/// FLAME-26: a bar as a frame draws it. `left..right` are pixel columns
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

#[derive(Debug, Default)]
pub struct Flame {
    // the rows one after the other: row r is bars[starts[r]..starts[r + 1]].
    bars: Vec<Bar>,
    starts: Vec<usize>,
    total: u64,
    // FLAME-9, by symbol. the root stands for none.
    sites: Vec<PathId>,
}

impl Flame {
    pub fn of(profile: &Profile, costs: &Costs) -> Self {
        let mut flame = Self::default();
        flame.rebuild(profile, costs);
        flame
    }

    /// Lay out again for other costs, keeping the allocations. The work
    /// follows the number of paths that have a cost (FLAME-25).
    pub fn rebuild(&mut self, profile: &Profile, costs: &Costs) {
        self.total = costs.total();
        self.bars.clear();
        self.starts.clear();
        self.starts.push(0);
        self.sites.clear();
        self.sites.resize(profile.symbols().len(), PathId::ROOT);
        // FLAME-3: the root spans everything and is in no row.
        self.place(profile, costs, PathId::ROOT, 0);
        let mut row = 0;
        // FLAME-6: the children of one row, in its order, are the next.
        while self.starts[row] < self.bars.len() {
            self.starts.push(self.bars.len());
            for i in self.starts[row]..self.starts[row + 1] {
                let Bar { path, offset, .. } = self.bars[i];
                self.place(profile, costs, path, offset);
            }
            row += 1;
        }
    }

    /// FLAME-4, FLAME-5: the children of a path from its left edge, in
    /// the order of COST-4. What they leave free at the right is the
    /// path's own cost.
    fn place(&mut self, profile: &Profile, costs: &Costs, parent: PathId, mut offset: u64) {
        for &path in costs.children(parent) {
            let cost = costs.path(path);
            self.bars.push(Bar {
                path,
                offset,
                total: cost.total,
            });
            offset += cost.total;
            // FLAME-9: most own cost, then most total, then first seen.
            let symbol = profile.leaf(path).expect("not the root");
            let site = &mut self.sites[symbol.index()];
            let rank = |path: PathId| {
                let cost = costs.path(path);
                (cost.own, cost.total, std::cmp::Reverse(path))
            };
            if *site == PathId::ROOT || rank(path) > rank(*site) {
                *site = path;
            }
        }
    }

    /// The weight of the selection: the width of the whole graph.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// FLAME-6, FLAME-7: how many rows there are. Row 0 holds the
    /// outermost callers.
    pub fn rows(&self) -> usize {
        // a layout that was never built has no rows either.
        self.starts.len().saturating_sub(1)
    }

    /// The bars of a row from left to right. A row that does not exist
    /// is empty.
    pub fn row(&self, row: usize) -> &[Bar] {
        if row < self.rows() {
            &self.bars[self.starts[row]..self.starts[row + 1]]
        } else {
            &[]
        }
    }

    /// FLAME-8: the bars of a row that reach into a range of weight.
    pub fn bars_in(&self, row: usize, range: &Range<u64>) -> &[Bar] {
        let bars = self.row(row);
        let first = bars.partition_point(|bar| bar.end() <= range.start);
        let last = bars.partition_point(|bar| bar.offset < range.end);
        &bars[first.min(last)..last]
    }

    /// FLAME-9: where "go to this function" leads: of the paths that
    /// end in it, the one with the largest own cost.
    pub fn site(&self, function: SymbolId) -> Option<PathId> {
        let site = *self.sites.get(function.index())?;
        (site != PathId::ROOT).then_some(site)
    }

    /// FLAME-10: the bar of a path, or none when the path has no cost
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

    /// FLAME-15: the row to show first. Rows that one bar fills almost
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

    /// FLAME-26: the bars of a row to draw when `shown` fills `width`
    /// pixel columns, from left to right, into `out`. Returns how many
    /// bars after the last drawn one are hidden. The work follows the
    /// bars drawn, not the bars in the row.
    pub fn draw(&self, row: usize, shown: &Range<u64>, width: u32, out: &mut Vec<Drawn>) -> u32 {
        draw(self.bars_in(row, shown), shown, width, out)
    }
}

fn draw(bars: &[Bar], shown: &Range<u64>, width: u32, out: &mut Vec<Drawn>) -> u32 {
    out.clear();
    let (mut i, mut hidden) = (0, 0usize);
    while let Some(&bar) = bars.get(i) {
        let left = edge(shown, width, bar.offset);
        let right = edge(shown, width, bar.end());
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
        // the bar ends before the next edge, and so does every bar up
        // to the first that reaches it: they share the fate of this one.
        // offsets and ends ascend, so that bar is found by bisection.
        let reach = unit_of(shown, width, left + 1);
        let skipped = bars[i..].partition_point(|bar| bar.end() < reach).max(1);
        hidden += skipped;
        i += skipped;
    }
    u32::try_from(hidden).unwrap_or(u32::MAX)
}

/// FLAME-22: a shorter text for a name that does not fit: without what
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
            path: PathId(1),
            offset,
            total: end - offset,
        }
    }

    fn drawn(bars: &[Bar], shown: Range<u64>, width: u32) -> (Vec<(u64, u32, u32, u32)>, u32) {
        let mut out = Vec::new();
        let first = bars.partition_point(|bar| bar.end() <= shown.start);
        let last = bars.partition_point(|bar| bar.offset < shown.end);
        let after = draw(&bars[first..last], &shown, width, &mut out);
        let rows = out
            .iter()
            .map(|d| (d.bar.offset, d.left, d.right, d.hidden))
            .collect();
        (rows, after)
    }

    /// Worked example E.
    #[test]
    fn flame_26_a_bar_that_crosses_a_pixel_edge_is_drawn_and_counts_the_hidden() {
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
    fn flame_26_skipping_never_changes_what_is_drawn() {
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
    fn flame_26_drawn_bars_never_overlap_and_stay_inside() {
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
    fn flame_22_a_long_name_has_a_short_form() {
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
