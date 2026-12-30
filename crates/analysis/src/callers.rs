//! The bottom-up view: start where cost was observed and walk outward.
//! Each starting path with a cost is one site. A row covers a run of sites,
//! and expanding it sorts only that run, so sibling rows stay as they are.

use crate::Costs;
use evp_model::{PathId, Profile, Symbol, SymbolId};
use std::cmp::Reverse;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub symbol: SymbolId,
    /// the selected cost of the starting sites this row covers.
    pub weight: u64,
    /// 0 for a starting function, 1 for its caller.
    pub depth: usize,
    /// A concrete path ending in this row's caller and its heaviest
    /// starting site. In total mode the site may be an interior path.
    pub path: PathId,
    pub leaf: PathId,
    /// Whether any covered site has a caller further out.
    pub expandable: bool,
    sites: Range<usize>,
}

struct Site {
    // a sampled leaf in own mode, an outermost matching path in total mode.
    leaf: PathId,
    // the ancestor of the starting path that is `steps` frames out from it.
    at: PathId,
    steps: usize,
    // the last frame of `at`, which is what rows are grouped by. kept
    // here so that sorting reads the sites and not the call paths.
    symbol: Option<SymbolId>,
}

pub struct Callers {
    sites: Vec<Site>,
    inclusive: bool,
}

impl Callers {
    /// one row per function with a cost of its own.
    pub fn new(profile: &Profile, costs: &Costs) -> (Self, Vec<Caller>) {
        Self::from_sites(profile, costs, costs.leaves(), false)
    }

    /// Start only at matching hot functions. Their callers may be any function.
    /// The predicate is evaluated once per hot symbol in an unspecified order.
    pub fn matching(
        profile: &Profile,
        costs: &Costs,
        starts: impl Fn(&Symbol) -> bool,
    ) -> (Self, Vec<Caller>) {
        let mut wanted = vec![false; profile.symbols().len()];
        for &id in costs.hot() {
            wanted[id.index()] = starts(profile.symbol(id));
        }
        let leaves = costs
            .leaves()
            .filter(|&leaf| wanted[profile.leaf(leaf).expect("not the root").index()]);
        Self::from_sites(profile, costs, leaves, false)
    }

    /// Start at matching functions with inclusive cost. The outermost
    /// occurrence of each logical symbol owns its entire subtree, just
    /// as in `Costs::function`. Recursive occurrences add no extra weight.
    pub fn matching_total(
        profile: &Profile,
        costs: &Costs,
        starts: impl Fn(&Symbol) -> bool,
    ) -> (Self, Vec<Caller>) {
        let mut wanted = vec![false; profile.symbols().len()];
        for &id in costs.functions() {
            wanted[id.index()] = starts(profile.symbol(id));
        }
        let sites = costs.active_paths().filter(|&path| {
            profile
                .frame(path)
                .is_some_and(|frame| frame.outermost && wanted[frame.symbol.index()])
        });
        Self::from_sites(profile, costs, sites, true)
    }

    fn from_sites(
        profile: &Profile,
        costs: &Costs,
        paths: impl Iterator<Item = PathId>,
        inclusive: bool,
    ) -> (Self, Vec<Caller>) {
        let mut callers = Self {
            sites: paths
                .map(|leaf| Site {
                    leaf,
                    at: leaf,
                    steps: 0,
                    symbol: None,
                })
                .collect(),
            inclusive,
        };
        let all = 0..callers.sites.len();
        let rows = callers.group(profile, costs, all, 0);
        (callers, rows)
    }

    /// the rows one step further out from `row`. Rows returned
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
        if self.inclusive {
            self.group_cost::<true>(profile, costs, range, depth)
        } else {
            self.group_cost::<false>(profile, costs, range, depth)
        }
    }

    fn group_cost<const TOTAL: bool>(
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
        // Group membership is the symbol, not the order of its leaf sites.
        // The representative below explicitly breaks weight ties by leaf.
        sites.sort_unstable_by_key(|site| site.symbol);
        let mut rows = Vec::new();
        let mut first = range.start;
        for group in sites.chunk_by(|a, b| a.symbol == b.symbol) {
            let covered = first..first + group.len();
            first = covered.end;
            // these paths end here. their weight stays on the parent.
            let Some(symbol) = group[0].symbol else {
                continue;
            };
            let (head, rest) = group.split_first().expect("a group is not empty");
            let key = |site: &Site| {
                let cost = costs.path(site.leaf);
                if TOTAL {
                    (cost.total, cost.own, Reverse(site.leaf))
                } else {
                    (cost.own, cost.total, Reverse(site.leaf))
                }
            };
            let mut heaviest = head;
            let mut best = key(head);
            let mut weight = best.0;
            let mut expandable = profile.parent(head.at) != PathId::ROOT;
            for site in rest {
                let choice = key(site);
                // The first key field is the selected cost, not a tie-breaker.
                weight += choice.0;
                if choice >= best {
                    best = choice;
                    heaviest = site;
                }
                expandable = expandable || profile.parent(site.at) != PathId::ROOT;
            }
            rows.push(Caller {
                symbol,
                weight,
                depth,
                path: heaviest.at,
                leaf: heaviest.leaf,
                expandable,
                sites: covered,
            });
        }
        rows.sort_unstable_by_key(|row| (Reverse(row.weight), row.symbol));
        rows
    }
}
