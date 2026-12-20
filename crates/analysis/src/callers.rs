//! The bottom-up view: start where cost was observed and walk outward.
//! Each leaf path with a cost is one site. A row covers a run of sites,
//! and expanding it sorts only that run, so sibling rows stay as they are.

use crate::Costs;
use evp_model::{PathId, Profile, SymbolId};
use std::cmp::Reverse;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub symbol: SymbolId,
    /// CALL-2: the self cost of the leaves this row covers.
    pub weight: u64,
    /// 0 for a function with a cost of its own, 1 for its caller.
    pub depth: usize,
    /// A concrete path that ends in this row's caller, and the leaf below
    /// it. Of the row's sites, the one with the heaviest leaf.
    pub path: PathId,
    pub leaf: PathId,
    /// Whether any covered site has a caller further out.
    pub expandable: bool,
    sites: Range<usize>,
}

struct Site {
    leaf: PathId,
    // the ancestor of `leaf` that is `steps` frames out from it.
    at: PathId,
    steps: usize,
    // the last frame of `at`, which is what rows are grouped by. kept
    // here so that sorting reads the sites and not the call paths.
    symbol: Option<SymbolId>,
}

pub struct Callers {
    sites: Vec<Site>,
}

impl Callers {
    /// CALL-1: one row per function with a cost of its own.
    pub fn new(profile: &Profile, costs: &Costs) -> (Self, Vec<Caller>) {
        let mut callers = Self {
            sites: costs
                .leaves()
                .map(|leaf| Site {
                    leaf,
                    at: leaf,
                    steps: 0,
                    symbol: None,
                })
                .collect(),
        };
        let all = 0..callers.sites.len();
        let rows = callers.group(profile, costs, all, 0);
        (callers, rows)
    }

    /// CALL-2: the rows one step further out from `row`. Rows returned
    /// earlier from under `row` are no longer valid.
    pub fn expand(&mut self, profile: &Profile, costs: &Costs, row: &Caller) -> Vec<Caller> {
        self.group(profile, costs, row.sites.clone(), row.depth + 1)
    }

    fn group(
        &mut self,
        profile: &Profile,
        costs: &Costs,
        range: Range<usize>,
        depth: usize,
    ) -> Vec<Caller> {
        let sites = &mut self.sites[range.clone()];
        for site in sites.iter_mut() {
            // a row that was expanded before left its sites further out.
            if site.steps > depth {
                site.at = site.leaf;
                site.steps = 0;
            }
            while site.steps < depth {
                site.at = profile.parent(site.at);
                site.steps += 1;
            }
            site.symbol = profile.leaf(site.at);
        }
        sites.sort_unstable_by_key(|site| (site.symbol, site.leaf));
        let mut rows = Vec::new();
        let mut first = range.start;
        for group in sites.chunk_by(|a, b| a.symbol == b.symbol) {
            let covered = first..first + group.len();
            first = covered.end;
            // CALL-3: these paths end here. their weight stays on the parent.
            let Some(symbol) = group[0].symbol else {
                continue;
            };
            let heaviest = group
                .iter()
                .max_by_key(|site| {
                    let cost = costs.path(site.leaf);
                    (cost.own, cost.total, Reverse(site.leaf))
                })
                .expect("a group is not empty");
            rows.push(Caller {
                symbol,
                weight: group.iter().map(|site| costs.path(site.leaf).own).sum(),
                depth,
                path: heaviest.at,
                leaf: heaviest.leaf,
                expandable: group
                    .iter()
                    .any(|site| profile.parent(site.at) != PathId::ROOT),
                sites: covered,
            });
        }
        // CALL-4
        rows.sort_unstable_by_key(|row| (Reverse(row.weight), row.symbol));
        rows
    }
}
