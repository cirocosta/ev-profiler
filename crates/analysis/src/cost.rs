//! The costs of a selection: per call path, per function, and the order
//! in which a call tree lists them. One pass over the selected samples
//! and passes over the call paths that never follow a child list,
//! however the result is then viewed.

use crate::Selection;
use crate::select::seen_before;
use evp_model::{Kind, PathId, Profile, Sample, SymbolId};
use std::cmp::Reverse;

/// `own` is what profilers call self cost: weight observed with this
/// path, or this function, as the leaf. `total` includes callees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    pub own: u64,
    pub total: u64,
}

#[derive(Debug, Default)]
pub struct Costs {
    paths: Vec<Cost>,
    // The child table may be incomplete if a rebuild callback unwound.
    complete: bool,
    // the children of path i are children[kids[i].0..][..kids[i].1].
    kids: Vec<(u32, u32)>,
    children: Vec<PathId>,
    // the paths with a cost, the root left out, children before their
    // parents. what a rebuild wrote is found again through this list,
    // so the next rebuild clears that and nothing else.
    touched: Vec<PathId>,
    // one bit per path, set for the paths that a rebuild has met.
    met: Vec<u64>,
    symbols: Vec<Function>,
    functions: Vec<SymbolId>,
    hot: usize,
    depth: u16,
    samples: usize,
    marks: usize,
    unfiltered: Unfiltered,
}

/// How much work a rebuild does between two times of asking whether
/// it is stopped: this many samples or paths. At the rates measured
/// in `docs/scale.md` that is some tens of microseconds.
const STRIDE: usize = 4096;

/// Counts work down to the next time of asking, across the windows
/// and the tracks of a selection: thousands of small windows do not
/// ask thousands of times.
#[derive(Default)]
struct Pace {
    done: usize,
}

impl Pace {
    /// Whether, with `work` more, it is time to ask.
    #[inline]
    fn due(&mut self, work: usize) -> bool {
        self.done += work;
        if self.done < STRIDE {
            return false;
        }
        self.done = 0;
        true
    }
}

/// What the paths that end in one function add up to.
#[derive(Clone, Copy, Debug)]
struct Function {
    cost: Cost,
    // of those paths the one with the most own cost, then
    // the most total, then the first seen, and its cost.
    site: PathId,
    most: Cost,
}

impl Default for Function {
    fn default() -> Self {
        Self {
            cost: Cost::default(),
            site: PathId::ROOT,
            most: Cost::default(),
        }
    }
}

/// An order for the function list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// own cost, then total, then id.
    #[default]
    Own,
    /// Total cost, then own, then id.
    Total,
    /// Name, then module, file, line and id.
    Name,
}

/// what the selection held before its filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unfiltered {
    pub samples: usize,
    pub weight: u64,
}

impl Costs {
    pub fn of(selection: &Selection<'_>) -> Self {
        let mut costs = Self::default();
        costs.rebuild(selection);
        costs
    }

    /// Compute again for another selection, keeping the allocations.
    /// For a selection that holds few samples the work follows those
    /// samples and the paths that they and their callers are on. For
    /// one that holds at least half as many samples as the recording
    /// has paths, a pass over every path is cheaper and is what runs.
    pub fn rebuild(&mut self, selection: &Selection<'_>) {
        self.rebuild_unless(selection, || false);
    }

    /// [`Costs::rebuild`], given up when `stopped` says so: a wide
    /// selection of a large recording takes many frames of a viewer to
    /// compute, and one that is not wanted any more must not hold up
    /// the next. `stopped` is asked once for every few thousand samples
    /// and paths. Gives whether the costs were computed. When they were
    /// not, they are as costs that were never built, and the next
    /// rebuild starts from nothing.
    pub fn rebuild_unless(
        &mut self,
        selection: &Selection<'_>,
        stopped: impl Fn() -> bool,
    ) -> bool {
        // A callback can unwind before touched paths have been recorded.
        // Reusing those partial values would contaminate a later build.
        if !self.complete {
            self.abandon();
        }
        self.complete = false;
        let built = self.build(selection, &stopped);
        if !built {
            self.abandon();
        }
        self.complete = built;
        built
    }

    /// Leave nothing of a rebuild that stopped part way. What it wrote
    /// is not on the lists that the next rebuild clears by, so all of
    /// it goes. The allocations stay.
    fn abandon(&mut self) {
        self.paths.clear();
        self.kids.clear();
        self.children.clear();
        self.touched.clear();
        self.met.clear();
        self.symbols.clear();
        self.functions.clear();
        self.hot = 0;
        self.depth = 0;
        self.samples = 0;
        self.marks = 0;
        self.unfiltered = Unfiltered::default();
    }

    /// The rebuild. `false` when it stopped, with the costs half
    /// written.
    fn build(&mut self, selection: &Selection<'_>, stopped: &impl Fn() -> bool) -> bool {
        let profile = selection.profile();
        let n = profile.path_count();
        let mut pace = Pace::default();
        if !self.forget(profile, &mut pace, stopped) {
            return false;
        }
        // each sample gives its own path what it weighs inside each
        // window, added up over the windows.
        for track in selection.tracks() {
            let mut counted = 0;
            // the windows are in order and apart, so each is looked for
            // from where the one before it was found.
            let (mut marks_from, mut samples_from) = (0, 0);
            let windows = selection.windows();
            // outside the track's extent (including marks), no window can
            // contribute work. Keep the original bounds of those that meet it.
            let windows = if windows.len() > 1 {
                let extent = track.extent();
                let first = windows.partition_point(|window| window.end <= extent.start);
                let end = windows[first..].partition_point(|window| window.start < extent.end);
                &windows[first..first + end]
            } else {
                windows
            };
            for window in windows {
                let marks = track.marks_from(marks_from, window);
                marks_from = marks.end;
                self.marks += marks.len();
                let inside = track.samples_from(samples_from, window);
                // a point belongs to at most one window and contributes
                // its whole weight. advance past it for the next search.
                if track.kind() == Kind::Points {
                    samples_from = inside.end;
                    if !self.points(selection, &track.samples()[inside], &mut pace, stopped) {
                        return false;
                    }
                    continue;
                }
                samples_from = inside.start;
                // a sample that reaches into two windows is one sample.
                let again = seen_before(&mut counted, &inside);
                self.unfiltered.samples += inside.len() - again;
                let mut kept = 0;
                let mut at = 0;
                for some in track.samples()[inside].chunks(STRIDE) {
                    if pace.due(some.len()) && stopped() {
                        return false;
                    }
                    for &sample in some {
                        let weight = track.weight_in(sample, window);
                        self.unfiltered.weight += weight;
                        if selection.keeps(sample.path) {
                            let path = sample.path.index();
                            self.paths[path].own += weight;
                            self.met[path >> 6] |= 1 << (path & 63);
                            kept += usize::from(at >= again);
                        }
                        at += 1;
                    }
                }
                self.samples += kept;
            }
        }
        // a child's id is above its parent's, so going down the
        // ids meets every child before its parent.
        if self.samples >= n / 2 {
            // Many retained samples can make a walk over every path cheaper.
            let mut end = n;
            while end > 1 {
                if pace.due(STRIDE) && stopped() {
                    return false;
                }
                let start = end.saturating_sub(STRIDE).max(1);
                for index in (start..end).rev() {
                    self.climb(profile, index);
                }
                end = start;
            }
        } else {
            for word in (0..self.met.len()).rev() {
                // a word is 64 paths.
                if pace.due(64) && stopped() {
                    return false;
                }
                // a parent may be in the word of its child, below it:
                // the word is held here and takes those bits itself.
                let mut bits = self.met[word];
                while bits != 0 {
                    let bit = bits.ilog2();
                    bits ^= 1 << bit;
                    let index = word * 64 + bit as usize;
                    if index == 0 {
                        break;
                    }
                    let Some(parent) = self.climb(profile, index) else {
                        continue;
                    };
                    if parent >> 6 == word {
                        bits |= 1 << (parent & 63);
                    } else {
                        self.met[parent >> 6] |= 1 << (parent & 63);
                    }
                }
            }
        }
        self.arrange(profile, &mut pace, stopped)
    }

    /// The points of one window of one track. `false` when it stopped.
    fn points(
        &mut self,
        selection: &Selection<'_>,
        samples: &[Sample],
        pace: &mut Pace,
        stopped: &impl Fn() -> bool,
    ) -> bool {
        self.unfiltered.samples += samples.len();
        // all points are kept without a filter. once the dense walk is
        // certain there is no need to keep marking paths in the bitmap.
        let filtered = selection.filtered();
        if !filtered {
            self.samples = self.unfiltered.samples;
        }
        let sparse = self.samples < self.paths.len() / 2;
        for some in samples.chunks(STRIDE) {
            if pace.due(some.len()) && stopped() {
                return false;
            }
            if filtered {
                for sample in some {
                    self.unfiltered.weight += sample.weight;
                    if selection.keeps(sample.path) {
                        let path = sample.path.index();
                        self.paths[path].own += sample.weight;
                        self.met[path >> 6] |= 1 << (path & 63);
                        self.samples += 1;
                    }
                }
            } else {
                for sample in some {
                    let path = sample.path.index();
                    self.unfiltered.weight += sample.weight;
                    self.paths[path].own += sample.weight;
                    if sparse {
                        self.met[path >> 6] |= 1 << (path & 63);
                    }
                }
            }
        }
        true
    }

    /// Clear what the last rebuild wrote: one path at a time while
    /// that is less work than all of them at once. `false` when it
    /// stopped.
    fn forget(&mut self, profile: &Profile, pace: &mut Pace, stopped: &impl Fn() -> bool) -> bool {
        let n = profile.path_count();
        if self.paths.len() == n && self.touched.len() < n / 8 {
            for some in self.touched.chunks(STRIDE) {
                if pace.due(some.len()) && stopped() {
                    return false;
                }
                for &path in some {
                    self.paths[path.index()] = Cost::default();
                    self.kids[path.index()] = (0, 0);
                }
            }
            self.paths[PathId::ROOT.index()] = Cost::default();
            self.kids[PathId::ROOT.index()] = (0, 0);
        } else if !blank(&mut self.paths, n, Cost::default(), pace, stopped)
            || !blank(&mut self.kids, n, (0, 0), pace, stopped)
        {
            return false;
        }
        if self.symbols.len() == profile.symbols().len() {
            for some in self.functions.chunks(STRIDE) {
                if pace.due(some.len()) && stopped() {
                    return false;
                }
                for function in some {
                    self.symbols[function.index()] = Function::default();
                }
            }
        } else {
            let (len, none) = (profile.symbols().len(), Function::default());
            if !blank(&mut self.symbols, len, none, pace, stopped) {
                return false;
            }
        }
        self.touched.clear();
        self.functions.clear();
        self.met.clear();
        self.met.resize(n.div_ceil(64), 0);
        self.samples = 0;
        self.marks = 0;
        self.depth = 0;
        self.unfiltered = Unfiltered::default();
        true
    }

    /// The children of every path with a cost, and the functions, in
    /// their orders. `false` when it stopped.
    fn arrange(&mut self, profile: &Profile, pace: &mut Pace, stopped: &impl Fn() -> bool) -> bool {
        // the root first and then up the ids: where the children of
        // each path go. the count becomes the cursor.
        let root = &mut self.kids[PathId::ROOT.index()];
        let mut next = std::mem::take(&mut root.1);
        root.0 = 0;
        for some in self.touched.rchunks(STRIDE) {
            if pace.due(some.len()) && stopped() {
                return false;
            }
            for path in some.iter().rev() {
                let (start, count) = &mut self.kids[path.index()];
                *start = next;
                next += std::mem::take(count);
            }
        }
        let len = next as usize;
        if !blank(&mut self.children, len, PathId::ROOT, pace, stopped) {
            return false;
        }
        for some in self.touched.rchunks(STRIDE) {
            if pace.due(some.len()) && stopped() {
                return false;
            }
            for &path in some.iter().rev() {
                let (start, count) = &mut self.kids[profile.parent(path).index()];
                self.children[(*start + *count) as usize] = path;
                *count += 1;
            }
        }
        // the children of a path, heaviest first, then by id. the
        // work of a sort follows the children, so they are counted
        // with the path.
        let paths = &self.paths;
        for path in [PathId::ROOT].iter().chain(&self.touched) {
            let (start, count) = self.kids[path.index()];
            if pace.due(1 + count as usize) && stopped() {
                return false;
            }
            if count > 1 {
                self.children[start as usize..][..count as usize].sort_unstable_by(|a, b| {
                    let (a_total, b_total) = (paths[a.index()].total, paths[b.index()].total);
                    b_total.cmp(&a_total).then(a.cmp(b))
                });
            }
        }
        if stopped() {
            return false;
        }
        // by own cost, then by total, largest first, then by id. the
        // functions with an own cost are then at the head, which is
        // what `hot` counts.
        let symbols = &self.symbols;
        self.functions.sort_unstable_by_key(|f| {
            let cost = symbols[f.index()].cost;
            (Reverse(cost.own), Reverse(cost.total), *f)
        });
        self.hot = self
            .functions
            .partition_point(|f| symbols[f.index()].cost.own != 0);
        true
    }

    /// The total of a path is final: hand it to the parent and to the
    /// function. Gives the parent of a path that has a cost.
    #[inline]
    fn climb(&mut self, profile: &Profile, index: usize) -> Option<usize> {
        let cost = &mut self.paths[index];
        cost.total += cost.own;
        let Cost { own, total } = *cost;
        if total == 0 {
            return None;
        }
        let path = PathId::from_index(index);
        let node = profile.frame(path)?;
        let parent = node.parent.index();
        self.paths[parent].total += total;
        self.kids[parent].1 += 1;
        self.depth = self.depth.max(node.depth);
        // of the paths that end in one function only
        // the outermost on each stack add to the function's total.
        let function = &mut self.symbols[node.symbol.index()];
        function.cost.own += own;
        if node.outermost {
            if function.cost.total == 0 {
                self.functions.push(node.symbol);
            }
            function.cost.total += total;
        }
        // ids go down, so of two equals the one seen first stays.
        if (own, total) >= (function.most.own, function.most.total) {
            function.site = path;
            function.most = Cost { own, total };
        }
        self.touched.push(path);
        Some(parent)
    }

    /// the weight of the whole selection.
    #[inline]
    pub fn total(&self) -> u64 {
        self.paths.first().map_or(0, |root| root.total)
    }

    /// How many samples contribute.
    pub fn samples(&self) -> usize {
        self.samples
    }

    /// How many marks lie in the windows.
    pub fn marks(&self) -> usize {
        self.marks
    }

    pub fn unfiltered(&self) -> Unfiltered {
        self.unfiltered
    }

    /// The deepest path with a cost, in frames.
    pub fn depth(&self) -> u16 {
        self.depth
    }

    /// The cost of a path. A path that these costs do not know, as
    /// every path is before the first rebuild, has none.
    #[inline]
    pub fn path(&self, path: PathId) -> Cost {
        self.paths.get(path.index()).copied().unwrap_or_default()
    }

    /// the callees of a path that have a cost, heaviest first.
    #[inline]
    pub fn children(&self, path: PathId) -> &[PathId] {
        let Some(&(start, count)) = self.kids.get(path.index()) else {
            return &[];
        };
        &self.children[start as usize..][..count as usize]
    }

    /// Whether a rebuild finished, so the paths with cost can be used in
    /// place of a full scan. A callback may have unwound after writing
    /// partial own costs but before arranging the child table.
    pub fn paths_complete(&self) -> bool {
        self.complete
    }

    /// How many paths have a cost.
    pub fn path_count(&self) -> usize {
        self.children.len()
    }

    /// Every non-root physical path with a cost, in an unspecified order.
    pub fn active_paths(&self) -> impl ExactSizeIterator<Item = PathId> + '_ {
        self.children.iter().copied()
    }

    /// The paths where cost was observed directly.
    pub fn leaves(&self) -> impl Iterator<Item = PathId> + '_ {
        self.children
            .iter()
            .copied()
            .filter(|&path| self.path(path).own != 0)
    }

    /// The cost of a function, with the same answer as [`Costs::path`]
    /// for one that is not known.
    #[inline]
    pub fn function(&self, symbol: SymbolId) -> Cost {
        self.symbols
            .get(symbol.index())
            .map_or(Cost::default(), |function| function.cost)
    }

    /// where "go to this function" leads: of the paths that
    /// end in it and have a cost, the one with the largest own cost,
    /// then the largest total, then the smallest id.
    pub fn site(&self, function: SymbolId) -> Option<PathId> {
        let site = self.symbols.get(function.index())?.site;
        (site != PathId::ROOT).then_some(site)
    }

    /// every function with a cost, in default order.
    #[inline]
    pub fn functions(&self) -> &[SymbolId] {
        &self.functions
    }

    /// Every function with a cost, in the order asked for.
    pub fn functions_by(&self, profile: &Profile, sort: Sort) -> Vec<SymbolId> {
        self.function_prefix(profile, sort, self.functions(), self.functions.len())
    }

    /// The first `limit` of `functions` in the order asked for, without
    /// ordering the rest: what a table of a few rows needs of many
    /// functions. `functions` is [`Costs::functions`] or
    /// [`Costs::hot`].
    pub fn function_prefix(
        &self,
        profile: &Profile,
        sort: Sort,
        functions: &[SymbolId],
        limit: usize,
    ) -> Vec<SymbolId> {
        let mut functions = functions.to_vec();
        match sort {
            Sort::Own => functions.truncate(limit),
            Sort::Total => sort_prefix(&mut functions, limit, |&id| {
                let cost = self.function(id);
                (Reverse(cost.total), Reverse(cost.own), id)
            }),
            Sort::Name => sort_prefix(&mut functions, limit, |&id| {
                let symbol = profile.symbol(id);
                (&symbol.name, &symbol.module, &symbol.file, symbol.line, id)
            }),
        }
        functions
    }

    /// The functions with a cost of their own, in the same order.
    #[inline]
    pub fn hot(&self) -> &[SymbolId] {
        &self.functions[..self.hot]
    }

    /// costs per group of functions, where `group_of` gives a
    /// group below `groups` for every function that has a cost. A
    /// group's total counts a stack once, however many of its functions
    /// the stack holds. With one function per group this is
    /// [`Costs::function`].
    pub fn by_group(&self, profile: &Profile, group_of: &[u32], groups: usize) -> Vec<Cost> {
        self.by_group_with(profile, groups, |symbol| group_of[symbol.index()] as usize)
    }

    /// The same cumulative grouping with a lookup supplied by the caller.
    /// Only symbols with a cost are looked up, and each result must be below
    /// `groups`. This permits a sparse index for narrow selections.
    pub fn by_group_with(
        &self,
        profile: &Profile,
        groups: usize,
        group_of: impl Fn(SymbolId) -> usize,
    ) -> Vec<Cost> {
        self.by_path_group(groups, |path| {
            group_of(profile.leaf(path).expect("not the root"))
        })
    }

    /// Cumulative grouping by physical path, for sampled frame locations.
    /// The lookup is called once for each non-root active path.
    pub fn by_path_group(&self, groups: usize, group_of: impl Fn(PathId) -> usize) -> Vec<Cost> {
        self.fold_path_groups::<false>(groups, group_of)
    }

    /// Group IDs may be interned as paths are visited; the next new ID
    /// must be the number of groups already encountered. This avoids a
    /// separate discovery pass for source-site queries.
    pub fn by_growing_path_group(&self, group_of: impl FnMut(PathId) -> usize) -> Vec<Cost> {
        self.fold_path_groups::<true>(0, group_of)
    }

    fn fold_path_groups<const GROW: bool>(
        &self,
        groups: usize,
        mut group_of: impl FnMut(PathId) -> usize,
    ) -> Vec<Cost> {
        let mut costs = vec![Cost::default(); groups];
        let mut active = vec![0u32; groups];
        // The root has no group. Keep the group on the stack so a
        // sparse lookup is not repeated on exit.
        let root = usize::MAX;
        let mut walk = vec![(PathId::ROOT, 0, root)];
        while let Some(&mut (path, ref mut next, group)) = walk.last_mut() {
            if let Some(&child) = self.children(path).get(*next) {
                *next += 1;
                let group = group_of(child);
                if GROW && group == costs.len() {
                    costs.push(Cost::default());
                    active.push(0);
                }
                let cost = self.paths[child.index()];
                if active[group] == 0 {
                    costs[group].total += cost.total;
                }
                costs[group].own += cost.own;
                active[group] += 1;
                walk.push((child, 0, group));
            } else {
                walk.pop();
                if group != root {
                    active[group] -= 1;
                }
            }
        }
        costs
    }
}

/// Make `items` `len` times `item`. `false` when it stopped. Memory that
/// is written for the first time is slow: at the limits this is 12 ms
/// of the first rebuild.
fn blank<T: Copy>(
    items: &mut Vec<T>,
    len: usize,
    item: T,
    pace: &mut Pace,
    stopped: &impl Fn() -> bool,
) -> bool {
    items.clear();
    items.reserve(len);
    while items.len() < len {
        let some = STRIDE.min(len - items.len());
        if pace.due(some) && stopped() {
            return false;
        }
        items.resize(items.len() + some, item);
    }
    true
}

fn sort_prefix<T, K: Ord>(items: &mut Vec<T>, limit: usize, key: impl Fn(&T) -> K) {
    if limit < items.len() {
        items.select_nth_unstable_by_key(limit, &key);
        items.truncate(limit);
    }
    items.sort_unstable_by_key(key);
}

#[cfg(test)]
mod tests {
    use super::*;
    use evp_model::{Builder, SymbolRef, TrackSpec, Unit};
    use std::cell::Cell;

    #[test]
    fn warm_sparse_clear_can_stop_in_both_path_and_function_passes() {
        let mut builder = Builder::new("sparse");
        let track = builder
            .track(TrackSpec::new("samples", Kind::Points, Unit::Time))
            .unwrap();
        // A single stride of selected leaves and some more; enough
        // unused paths to choose the sparse clearing path next time.
        for i in 0..40_000 {
            let symbol = builder.symbol(SymbolRef::new(&format!("f{i}"))).unwrap();
            let path = builder.push(PathId::ROOT, symbol).unwrap();
            if i < STRIDE + 100 {
                builder.point(track, i as u64, 1, path).unwrap();
            }
        }
        let profile = builder.finish().unwrap();
        let selection = Selection::new(&profile, &[track], None).unwrap();
        // The first question is in the path pass, and the second in
        // the function pass; neither warm pass should skip the question.
        for stop_on in [1, 2] {
            let mut costs = Costs::of(&selection);
            assert!(costs.touched.len() < profile.path_count() / 8);
            assert!(costs.touched.len() > STRIDE && costs.functions.len() > STRIDE);
            let polls = Cell::new(0);
            assert!(!costs.forget(&profile, &mut Pace::default(), &|| {
                polls.set(polls.get() + 1);
                polls.get() == stop_on
            }));
            assert_eq!(polls.get(), stop_on);
        }
    }
}
