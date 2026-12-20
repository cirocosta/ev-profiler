//! The costs of a selection: per call path, per function, and the order
//! in which a call tree lists them. One pass over the selected samples
//! and one over the call paths, however the result is then viewed.

use crate::{PathId, Profile, Selection, SymbolId};
use std::cmp::Reverse;

/// `own` is what profilers call self cost: weight observed with this
/// path, or this function, as the leaf. `total` includes callees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Cost {
    pub own: u64,
    pub total: u64,
}

#[derive(Debug, Default)]
pub struct Costs {
    paths: Vec<Cost>,
    // the children of path i are children[start[i]..start[i + 1]].
    start: Vec<usize>,
    children: Vec<PathId>,
    symbols: Vec<Cost>,
    functions: Vec<SymbolId>,
    hot: usize,
    depth: u16,
    samples: usize,
    marks: usize,
    unfiltered: Unfiltered,
    // scratch for the walk that folds paths into functions.
    active: Vec<u32>,
    walk: Vec<(PathId, usize)>,
}

/// An order for the function list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    /// COST-7: own cost, then total, then id.
    #[default]
    Own,
    /// Total cost, then own, then id.
    Total,
    /// Name, then module, file, line and id.
    Name,
}

/// FILT-2: what the selection held before its filter.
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
    pub fn rebuild(&mut self, selection: &Selection<'_>) {
        let profile = selection.profile();
        let n = profile.path_count();
        let range = selection.range();
        self.paths.clear();
        self.paths.resize(n, Cost::default());
        self.samples = 0;
        self.marks = 0;
        self.unfiltered = Unfiltered::default();
        // COST-1
        for track in selection.tracks() {
            self.marks += track.marks_in(range).len();
            let inside = track.samples_in(range);
            self.unfiltered.samples += inside.len();
            for &sample in &track.samples()[inside] {
                let weight = track.weight_in(sample, range);
                self.unfiltered.weight += weight;
                if selection.keeps(sample.path) {
                    self.paths[sample.path.index()].own += weight;
                    self.samples += 1;
                }
            }
        }
        // COST-2: a child's id is above its parent's, so going down the
        // ids meets every child before its parent.
        self.start.clear();
        self.start.resize(n + 1, 0);
        self.depth = 0;
        for path in profile.path_ids().rev() {
            let cost = &mut self.paths[path.index()];
            cost.total += cost.own;
            let total = cost.total;
            if total != 0 {
                let parent = profile.parent(path).index();
                self.paths[parent].total += total;
                self.start[parent] += 1;
                self.depth = self.depth.max(profile.depth(path));
            }
        }
        for i in 1..=n {
            self.start[i] += self.start[i - 1];
        }
        self.children.clear();
        self.children.resize(self.start[n], PathId::ROOT);
        for path in profile.path_ids() {
            if self.paths[path.index()].total != 0 {
                let cursor = &mut self.start[profile.parent(path).index()];
                *cursor -= 1;
                self.children[*cursor] = path;
            }
        }
        // COST-4
        let paths = &self.paths;
        for edges in self.start.windows(2) {
            self.children[edges[0]..edges[1]].sort_unstable_by(|a, b| {
                let (a_total, b_total) = (paths[a.index()].total, paths[b.index()].total);
                b_total.cmp(&a_total).then(a.cmp(b))
            });
        }
        self.fold(profile);
    }

    /// COST-3: the weight of the whole selection.
    pub fn total(&self) -> u64 {
        self.paths.first().map_or(0, |root| root.total)
    }

    /// How many samples contribute.
    pub fn samples(&self) -> usize {
        self.samples
    }

    /// How many marks lie in the range.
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

    pub fn path(&self, path: PathId) -> Cost {
        self.paths[path.index()]
    }

    /// COST-4: the callees of a path that have a cost, heaviest first.
    pub fn children(&self, path: PathId) -> &[PathId] {
        &self.children[self.start[path.index()]..self.start[path.index() + 1]]
    }

    /// How many paths have a cost.
    pub fn path_count(&self) -> usize {
        self.children.len()
    }

    /// The paths where cost was observed directly.
    pub fn leaves(&self) -> impl Iterator<Item = PathId> + '_ {
        self.children
            .iter()
            .copied()
            .filter(|&path| self.path(path).own != 0)
    }

    pub fn function(&self, symbol: SymbolId) -> Cost {
        self.symbols[symbol.index()]
    }

    /// COST-7: every function with a cost, in default order.
    pub fn functions(&self) -> &[SymbolId] {
        &self.functions
    }

    /// Every function with a cost, in the order asked for.
    pub fn functions_by(&self, profile: &Profile, sort: Sort) -> Vec<SymbolId> {
        let mut functions = self.functions.clone();
        match sort {
            Sort::Own => {}
            Sort::Total => functions.sort_unstable_by_key(|&id| {
                let cost = self.function(id);
                (Reverse(cost.total), Reverse(cost.own), id)
            }),
            Sort::Name => functions.sort_unstable_by_key(|&id| {
                let symbol = profile.symbol(id);
                (&symbol.name, &symbol.module, &symbol.file, symbol.line, id)
            }),
        }
        functions
    }

    /// The functions with a cost of their own, in the same order.
    pub fn hot(&self) -> &[SymbolId] {
        &self.functions[..self.hot]
    }

    /// COST-10: costs per group of functions, where `group_of` gives a
    /// group below `groups` for every function that has a cost. A
    /// group's total counts a stack once, however many of its functions
    /// the stack holds. With one function per group this is
    /// [`Costs::function`].
    pub fn by_group(&self, profile: &Profile, group_of: &[u32], groups: usize) -> Vec<Cost> {
        let mut costs = vec![Cost::default(); groups];
        let mut active = vec![0u32; groups];
        let mut walk = vec![(PathId::ROOT, 0)];
        while let Some((path, next)) = walk.pop() {
            let group = |path| {
                let symbol: SymbolId = profile.leaf(path).expect("not the root");
                group_of[symbol.index()] as usize
            };
            if let Some(&child) = self.children(path).get(next) {
                walk.push((path, next + 1));
                let (group, cost) = (group(child), self.paths[child.index()]);
                if active[group] == 0 {
                    costs[group].total += cost.total;
                }
                costs[group].own += cost.own;
                active[group] += 1;
                walk.push((child, 0));
            } else if path != PathId::ROOT {
                active[group(path)] -= 1;
            }
        }
        costs
    }

    /// COST-5, COST-6: walk the costed tree depth first, counting how
    /// often each symbol is on the current path. A function's total only
    /// grows at its outermost occurrence.
    fn fold(&mut self, profile: &Profile) {
        self.symbols.clear();
        self.symbols
            .resize(profile.symbols().len(), Cost::default());
        self.functions.clear();
        self.active.clear();
        self.active.resize(profile.symbols().len(), 0);
        self.walk.clear();
        self.walk.push((PathId::ROOT, 0));
        while let Some((path, next)) = self.walk.pop() {
            if let Some(&child) = self.children(path).get(next) {
                self.walk.push((path, next + 1));
                let symbol = profile.leaf(child).expect("not the root");
                let cost = self.paths[child.index()];
                let function = &mut self.symbols[symbol.index()];
                if function.total == 0 {
                    self.functions.push(symbol);
                }
                if self.active[symbol.index()] == 0 {
                    function.total += cost.total;
                }
                function.own += cost.own;
                self.active[symbol.index()] += 1;
                self.walk.push((child, 0));
            } else if let Some(symbol) = profile.leaf(path) {
                self.active[symbol.index()] -= 1;
            }
        }
        let symbols = &self.symbols;
        self.functions.sort_unstable_by(|a, b| {
            let (a_cost, b_cost) = (symbols[a.index()], symbols[b.index()]);
            b_cost
                .own
                .cmp(&a_cost.own)
                .then(b_cost.total.cmp(&a_cost.total))
                .then(a.cmp(b))
        });
        self.hot = self
            .functions
            .partition_point(|f| symbols[f.index()].own != 0);
    }
}
