//! The call tree from the outermost callers down, and from one
//! function up to its callers.

use super::{Function, RowLimit};
use evp_analysis::{Callers, Costs};
use evp_model::{Profile, Symbol};
use serde::Serialize;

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

/// What `callers` answers. A row of depth 0 is a starting function, and
/// the rows under it are its callers, the nearest first.
#[derive(Clone, Debug, Serialize)]
pub struct CallerRows<'a> {
    pub min_weight: u64,
    pub depth: usize,
    /// starting functions that are not listed.
    pub omitted: Omitted,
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
/// and is evaluated once per hot symbol in an unspecified order.
pub fn callers<'a>(
    profile: &'a Profile,
    costs: &Costs,
    starts: impl Fn(&Symbol) -> bool,
    cut: Cut,
) -> CallerRows<'a> {
    let mut out = CallerRows {
        min_weight: cut.min_weight,
        depth: cut.depth,
        omitted: Omitted::default(),
        rows: Vec::new(),
    };
    let (mut callers, roots) = Callers::matching(profile, costs, starts);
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
