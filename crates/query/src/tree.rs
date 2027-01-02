//! The call tree from the outermost callers down, and from one
//! function up to its callers.

use super::{DiffCost, Function, RowLimit};
use evp_analysis::{Callers, Cost, Costs};
use evp_model::{LogicalPathId, PathId, Profile, Symbol};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;

/// How far a tree is printed.
#[derive(Clone, Copy, Debug)]
pub struct Cut {
    /// rows below this weight are left out.
    pub min_weight: u64,
    /// levels, counted from 1.
    pub depth: usize,
    /// rows in all.
    pub limit: RowLimit,
}

impl Cut {
    fn full(&self, rows: usize) -> bool {
        self.limit.reached(rows)
    }
}

/// Children of a row that are not listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omitted {
    pub count: usize,
    pub weight: u64,
}

impl Omitted {
    fn add(&mut self, weight: u64) {
        self.count += 1;
        self.weight += weight;
    }
}

/// What `tree` answers. Rows are in depth-first order, so the parent of
/// a row is the nearest row above it with a smaller depth. The
/// selection total is not a row.
#[derive(Clone, Debug, Serialize)]
pub struct Tree<'a> {
    pub min_weight: u64,
    pub depth: usize,
    /// how many paths have a cost.
    pub count: usize,
    /// root frames that are not listed.
    pub omitted: Omitted,
    pub rows: Vec<TreeRow<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TreeRow<'a> {
    #[serde(flatten)]
    pub function: Function<'a>,
    pub depth: usize,
    pub own: u64,
    pub total: u64,
    pub omitted: Omitted,
}

/// the call tree in depth-first order, heaviest child first.
pub fn tree<'a>(profile: &'a Profile, costs: &Costs, cut: Cut) -> Tree<'a> {
    if profile.has_logical_aliases()
        && costs
            .active_paths()
            .any(|path| profile.logical_path(path).index() != path.index())
    {
        return logical_tree(profile, costs, cut);
    }
    let mut tree = Tree {
        min_weight: cut.min_weight,
        depth: cut.depth,
        count: costs.path_count(),
        omitted: Omitted::default(),
        rows: Vec::new(),
    };
    // each entry: a listed path, its row, and its next child to visit.
    let mut walk = vec![(evp_model::PathId::ROOT, None::<usize>, 0)];
    while let Some(&mut (path, row, ref mut next)) = walk.last_mut() {
        let Some(&child) = costs.children(path).get(*next) else {
            walk.pop();
            continue;
        };
        *next += 1;
        let cost = costs.path(child);
        let depth = walk.len() - 1;
        if cost.total < cut.min_weight || depth >= cut.depth || cut.full(tree.rows.len()) {
            match row {
                Some(row) => tree.rows[row].omitted.add(cost.total),
                None => tree.omitted.add(cost.total),
            }
            continue;
        }
        let symbol = profile.leaf(child).expect("not the root");
        walk.push((child, Some(tree.rows.len()), 0));
        tree.rows.push(TreeRow {
            function: profile.symbol(symbol).into(),
            depth,
            own: cost.own,
            total: cost.total,
            omitted: Omitted::default(),
        });
    }
    tree
}

/// Count distinct logical paths without building a projected cost tree.
/// Narrow sets sort just their IDs; broad ones use one bit per physical path.
fn distinct_logical(profile: &Profile, count: usize, paths: impl Iterator<Item = PathId>) -> usize {
    if count.saturating_mul(64) < profile.path_count() {
        let mut ids: Vec<_> = paths.map(|path| profile.logical_path(path)).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    } else {
        let mut seen = vec![0u64; profile.path_count().div_ceil(64)];
        let mut count = 0;
        for path in paths {
            let id = profile.logical_path(path).index();
            let bit = 1u64 << (id % 64);
            let word = &mut seen[id / 64];
            count += usize::from(*word & bit == 0);
            *word |= bit;
        }
        count
    }
}

/// Immediate children of a logical row that cannot be displayed. No
/// sibling sort or materialization is needed just to count omissions.
fn omitted_children(profile: &Profile, costs: &Costs, parents: &[PathId]) -> Omitted {
    let children = || {
        parents
            .iter()
            .flat_map(|&p| costs.children(p).iter().copied())
    };
    let mut omitted = Omitted::default();
    let mut alias = false;
    for path in children() {
        omitted.add(costs.path(path).total);
        alias |= profile.logical_path(path).index() != path.index();
    }
    if alias {
        omitted.count = distinct_logical(profile, omitted.count, children());
    }
    omitted
}

/// Return the omission summary if no logical child reaches the
/// minimum. First check physical weights, then add aliases only when
/// needed. In the common case of an eligible child no list is allocated.
fn below_minimum(
    profile: &Profile,
    costs: &Costs,
    parents: &[PathId],
    min: u64,
) -> Option<Omitted> {
    let children = || {
        parents
            .iter()
            .flat_map(|&p| costs.children(p).iter().copied())
    };
    let mut omitted = Omitted::default();
    // Singleton physical children already have their complete weight.
    // Track only noncanonical children (at most the number of aliases),
    // not every child of a wide, fully omitted sibling set.
    let mut aliases = HashMap::<LogicalPathId, u64>::new();
    for path in children() {
        let weight = costs.path(path).total;
        if weight >= min {
            return None;
        }
        omitted.add(weight);
        let logical = profile.logical_path(path);
        if logical.index() != path.index() {
            let total = aliases.entry(logical).or_default();
            if *total != 0 {
                omitted.count -= 1;
            }
            *total += weight;
            if *total >= min {
                return None;
            }
        }
    }
    if !aliases.is_empty() {
        // An alias may appear before or after its canonical physical
        // representative in the active children. Include that
        // representative exactly once, only if it is selected here.
        for path in children() {
            let logical = profile.logical_path(path);
            if logical.index() == path.index()
                && let Some(total) = aliases.get_mut(&logical)
            {
                *total += costs.path(path).total;
                omitted.count -= 1;
                if *total >= min {
                    return None;
                }
            }
        }
    }
    Some(omitted)
}

#[derive(Clone, Copy)]
struct LogicalChild {
    path: LogicalPathId,
    cost: Cost,
    start: usize,
    end: usize,
}

struct LogicalChildren {
    physical: Vec<PathId>,
    rows: Vec<LogicalChild>,
}

impl LogicalChildren {
    /// Merge only the next sibling set of a listed logical parent. The
    /// physical children at this depth are disjoint stacks, so inclusive
    /// weights add. All source sites are retained for the next expansion.
    fn of(profile: &Profile, costs: &Costs, parents: &[PathId]) -> Self {
        let count = parents.iter().map(|&p| costs.children(p).len()).sum();
        let mut physical = Vec::with_capacity(count);
        for &parent in parents {
            physical.extend_from_slice(costs.children(parent));
        }
        physical.sort_unstable_by_key(|&path| profile.logical_path(path));
        let mut rows = Vec::new();
        let mut start = 0;
        for group in physical.chunk_by(|a, b| profile.logical_path(*a) == profile.logical_path(*b))
        {
            let end = start + group.len();
            let mut cost = Cost::default();
            for &path in group {
                let weight = costs.path(path);
                cost.own += weight.own;
                cost.total += weight.total;
            }
            rows.push(LogicalChild {
                path: profile.logical_path(group[0]),
                cost,
                start,
                end,
            });
            start = end;
        }
        rows.sort_unstable_by_key(|row| (Reverse(row.cost.total), row.path));
        Self { physical, rows }
    }

    fn expand(&self, profile: &Profile, costs: &Costs, child: LogicalChild) -> Self {
        Self::of(profile, costs, &self.physical[child.start..child.end])
    }
}

fn logical_tree<'a>(profile: &'a Profile, costs: &Costs, cut: Cut) -> Tree<'a> {
    let mut tree = Tree {
        min_weight: cut.min_weight,
        depth: cut.depth,
        count: distinct_logical(profile, costs.path_count(), costs.active_paths()),
        omitted: Omitted::default(),
        rows: Vec::new(),
    };
    // Only expand visible rows, plus their immediate children to account
    // for omissions. Do not materialize a full projected cost tree.
    if cut.depth == 0 || cut.full(0) {
        tree.omitted = omitted_children(profile, costs, &[PathId::ROOT]);
        return tree;
    }
    if let Some(omitted) = below_minimum(profile, costs, &[PathId::ROOT], cut.min_weight) {
        tree.omitted = omitted;
        return tree;
    }
    let roots = LogicalChildren::of(profile, costs, &[PathId::ROOT]);
    let mut walk = vec![(roots, None::<usize>, 0)];
    while !walk.is_empty() {
        let depth = walk.len() - 1;
        let &mut (ref siblings, parent, ref mut next) = walk.last_mut().expect("not empty");
        let Some(&child) = siblings.rows.get(*next) else {
            walk.pop();
            continue;
        };
        *next += 1;
        if child.cost.total < cut.min_weight || depth >= cut.depth || cut.full(tree.rows.len()) {
            match parent {
                Some(row) => tree.rows[row].omitted.add(child.cost.total),
                None => tree.omitted.add(child.cost.total),
            }
            continue;
        }
        let symbol = profile.logical_leaf(child.path).expect("not the root");
        let index = tree.rows.len();
        let mut omitted = Omitted::default();
        let parents = &siblings.physical[child.start..child.end];
        let further = if depth + 1 >= cut.depth || cut.full(index + 1) {
            omitted = omitted_children(profile, costs, parents);
            None
        } else if let Some(summary) = below_minimum(profile, costs, parents, cut.min_weight) {
            omitted = summary;
            None
        } else {
            Some(siblings.expand(profile, costs, child))
        };
        tree.rows.push(TreeRow {
            function: profile.symbol(symbol).into(),
            depth,
            own: child.cost.own,
            total: child.cost.total,
            omitted,
        });
        if let Some(further) = further.filter(|set| !set.rows.is_empty()) {
            walk.push((further, Some(index), 0));
        }
    }
    tree
}

/// Omitted starting functions can overlap in inclusive mode. Use a
/// wide sum here; every individual caller row still fits in u64.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CallerOmitted {
    pub count: usize,
    pub weight: u128,
}

impl CallerOmitted {
    fn add(&mut self, weight: u64) {
        self.count += 1;
        self.weight += u128::from(weight);
    }
}

// serde hands a reference to the field.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn own_cost(cost: &DiffCost) -> bool {
    *cost == DiffCost::Own
}

// serde hands a reference to the field.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn none(count: &usize) -> bool {
    *count == 0
}

/// What `callers` answers. A row of depth 0 is a starting function, and
/// the rows under it are its callers, the nearest first.
#[derive(Clone, Debug, Serialize)]
pub struct CallerRows<'a> {
    #[serde(skip_serializing_if = "own_cost")]
    pub cost: DiffCost,
    pub min_weight: u64,
    pub depth: usize,
    /// starting functions that are not listed.
    pub omitted: CallerOmitted,
    /// When own cost was asked for and no wanted function has any, how
    /// many of the wanted ones have inclusive cost. An empty answer
    /// would otherwise read as if the functions never ran.
    #[serde(skip_serializing_if = "none")]
    pub without_own_cost: usize,
    pub rows: Vec<CallerRow<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CallerRow<'a> {
    #[serde(flatten)]
    pub function: Function<'a>,
    pub depth: usize,
    pub weight: u64,
    pub omitted: Omitted,
}

/// functions with a cost of their own and, under each, the
/// chains of callers. `starts` says which functions may start a chain,
/// and is evaluated in an unspecified order.
pub fn callers<'a>(
    profile: &'a Profile,
    costs: &Costs,
    starts: impl Fn(&Symbol) -> bool,
    cut: Cut,
) -> CallerRows<'a> {
    callers_with_cost(profile, costs, starts, cut, DiffCost::Own)
}

/// Bottom-up callers for the selected self or inclusive cost.
pub fn callers_with_cost<'a>(
    profile: &'a Profile,
    costs: &Costs,
    starts: impl Fn(&Symbol) -> bool,
    cut: Cut,
    cost: DiffCost,
) -> CallerRows<'a> {
    let mut out = CallerRows {
        cost,
        min_weight: cut.min_weight,
        depth: cut.depth,
        omitted: CallerOmitted::default(),
        without_own_cost: 0,
        rows: Vec::new(),
    };
    let (mut callers, roots) = match cost {
        DiffCost::Own => Callers::matching(profile, costs, &starts),
        DiffCost::Total => Callers::matching_total(profile, costs, &starts),
    };
    if roots.is_empty() && cost == DiffCost::Own {
        let only_call = costs.functions().iter();
        out.without_own_cost = only_call.filter(|&&id| starts(profile.symbol(id))).count();
    }
    // each entry: sibling rows, the row they sit under, the next one.
    let mut walk = vec![(roots, None::<usize>, 0)];
    while let Some(&mut (ref siblings, parent, ref mut next)) = walk.last_mut() {
        let Some(row) = siblings.get(*next).cloned() else {
            walk.pop();
            continue;
        };
        *next += 1;
        if row.weight < cut.min_weight || row.depth >= cut.depth || cut.full(out.rows.len()) {
            match parent {
                Some(parent) => out.rows[parent].omitted.add(row.weight),
                None => out.omitted.add(row.weight),
            }
            continue;
        }
        let index = out.rows.len();
        out.rows.push(CallerRow {
            function: profile.symbol(row.symbol).into(),
            depth: row.depth,
            weight: row.weight,
            omitted: Omitted::default(),
        });
        if row.expandable {
            let further = callers.expand(profile, costs, &row);
            walk.push((further, Some(index), 0));
        }
    }
    out
}
