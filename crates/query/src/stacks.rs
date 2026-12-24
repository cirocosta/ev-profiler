//! Whole call paths by their own cost, as rows and as folded stacks.

use super::{Function, REPLACEMENT, RowLimit, unsafe_to_print};
use evp_analysis::Costs;
use evp_model::Profile;
use serde::Serialize;
use std::cmp::Reverse;
use std::io;

/// What `stacks` answers: the call paths with the largest own cost.
#[derive(Clone, Debug, Serialize)]
pub struct Stacks<'a> {
    /// how many call paths have a cost of their own.
    pub count: usize,
    pub rows: Vec<StackRow<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StackRow<'a> {
    pub own: u64,
    /// from the leaf outward.
    pub frames: Vec<Function<'a>>,
    /// frames further out that are not listed.
    pub omitted: usize,
}

/// the call paths with the largest own cost, heaviest first,
/// each as at most `depth` frames from the leaf outward. A `limit` of
/// 0 is none.
pub fn stacks<'a>(
    profile: &'a Profile,
    costs: &Costs,
    limit: RowLimit,
    depth: usize,
) -> Stacks<'a> {
    let mut leaves: Vec<_> = costs.leaves().collect();
    let order = |path: &evp_model::PathId| (Reverse(costs.path(*path).own), *path);
    let count = leaves.len();
    if limit.rows() < count {
        // only the rows that are shown need to be in order.
        leaves.select_nth_unstable_by_key(limit.rows(), order);
        leaves.truncate(limit.rows());
    }
    leaves.sort_unstable_by_key(order);
    Stacks {
        count,
        rows: leaves
            .into_iter()
            .map(|path| StackRow {
                own: costs.path(path).own,
                frames: std::iter::successors(Some(path), |&path| Some(profile.parent(path)))
                    .take_while(|&path| path != evp_model::PathId::ROOT)
                    .take(depth)
                    .map(|path| {
                        Function::at_site(profile, profile.frame_site(path).expect("not root"))
                    })
                    .collect(),
                omitted: usize::from(profile.depth(path)).saturating_sub(depth),
            })
            .collect(),
    }
}

/// the selection as folded stacks, one line per call path
/// with an own cost, in path order.
pub fn folded(profile: &Profile, costs: &Costs, out: &mut impl io::Write) -> io::Result<()> {
    let mut frames = Vec::new();
    let mut line = String::new();
    for path in profile.path_ids() {
        let own = costs.path(path).own;
        if own == 0 {
            continue;
        }
        frames.clear();
        frames.extend(profile.callers(path));
        line.clear();
        for (i, &symbol) in frames.iter().rev().enumerate() {
            if i != 0 {
                line.push(';');
            }
            // a frame must not split the line where the format does,
            // and must not reach a terminal with what would redraw it.
            for (word_index, word) in profile.symbol(symbol).name.split_whitespace().enumerate() {
                if word_index != 0 {
                    line.push(' ');
                }
                line.extend(word.chars().map(|c| match c {
                    ';' => ':',
                    c if unsafe_to_print(c) => REPLACEMENT,
                    c => c,
                }));
            }
        }
        writeln!(out, "{line} {own}")?;
    }
    Ok(())
}
