//! Whole call paths by their own cost, as rows and as folded stacks.

use super::{Function, REPLACEMENT, RowLimit, unsafe_to_print};
use evp_analysis::Costs;
use evp_model::{PathId, Profile};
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
    const BATCH: usize = 1024;
    const MAX_TAKE: usize = 64;
    const _: () = assert!(MAX_TAKE < BATCH);
    let order = |path: &evp_model::PathId| (Reverse(costs.path(*path).own), *path);
    let take = limit.rows();
    // Small answers can retain a bounded prefix between batches. For small
    // trees and larger answers the original partition remains simpler.
    let (mut leaves, count) = if take <= MAX_TAKE && costs.path_count() >= BATCH {
        // A large tree can still have very few leaves; start with only the prefix.
        let mut ranks = Vec::with_capacity(take.next_power_of_two());
        let mut cutoff = None;
        let mut count = 0;
        let mut last_batch = 0;
        let mut remaining = costs.leaves().fuse();
        for path in remaining.by_ref() {
            count += 1;
            let rank = order(&path);
            if cutoff.is_none_or(|cutoff| rank < cutoff) {
                ranks.push(rank);
                if ranks.len() == BATCH {
                    let dense = cutoff.is_some() && count - last_batch < 2 * (BATCH - take);
                    let (_, first_discarded, _) = ranks.select_nth_unstable(take);
                    cutoff = Some(*first_discarded);
                    ranks.truncate(take);
                    last_batch = count;
                    if dense {
                        // Frequent replacements favor the stock partition. No
                        // discarded rank can be in the answer, so only retain
                        // the current prefix and the unvisited leaves.
                        break;
                    }
                }
            }
        }
        if ranks.len() > take {
            ranks.select_nth_unstable(take);
            ranks.truncate(take);
        }
        // Keep the fallback's geometric path-buffer growth aligned with
        // the stock collect, rather than starting at a non-power-of-two rank count.
        let mut leaves = Vec::with_capacity(if ranks.is_empty() {
            0
        } else {
            ranks.len().next_power_of_two()
        });
        leaves.extend(ranks.into_iter().map(|(_, path)| path));
        let retained = leaves.len();
        leaves.extend(remaining);
        count += leaves.len() - retained;
        (leaves, count)
    } else {
        let leaves: Vec<_> = costs.leaves().collect();
        let count = leaves.len();
        (leaves, count)
    };
    if take < leaves.len() {
        leaves.select_nth_unstable_by_key(take, order);
        leaves.truncate(take);
    }
    leaves.sort_unstable_by_key(order);
    Stacks {
        count,
        rows: leaves
            .into_iter()
            .map(|path| {
                let frames = usize::from(profile.depth(path));
                // a walk to the root does not say how long it is, and a
                // vector that grows with it is copied several times.
                let mut listed = Vec::with_capacity(frames.min(depth));
                listed.extend(
                    std::iter::successors(Some(path), |&path| Some(profile.parent(path)))
                        .take_while(|&path| path != evp_model::PathId::ROOT)
                        .take(depth)
                        .map(|path| {
                            Function::at_site(profile, profile.frame_site(path).expect("not root"))
                        }),
                );
                StackRow {
                    own: costs.path(path).own,
                    frames: listed,
                    omitted: frames.saturating_sub(depth),
                }
            })
            .collect(),
    }
}

/// the selection as folded stacks, one line per call path
/// with an own cost, in path order.
pub fn folded(profile: &Profile, costs: &Costs, out: &mut impl io::Write) -> io::Result<()> {
    // A tiny selection has a sorted export much cheaper than walking the
    // entire profile. The cost-bearing count also bounds temporary storage.
    let path_count = profile.path_count();
    if costs.paths_complete() && costs.path_count() < path_count / 128 {
        let mut leaves: Vec<_> = costs
            .leaves()
            .filter(|path| path.index() < path_count)
            .collect();
        leaves.sort_unstable();
        return folded_paths(profile, costs, leaves, out);
    }
    folded_paths(profile, costs, profile.path_ids(), out)
}

fn folded_paths(
    profile: &Profile,
    costs: &Costs,
    paths: impl IntoIterator<Item = PathId>,
    out: &mut impl io::Write,
) -> io::Result<()> {
    let mut frames = Vec::new();
    let mut line = String::new();
    for path in paths {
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
            append_name(&mut line, &profile.symbol(symbol).name);
        }
        // A folded reader skips comments and strips a file-leading BOM.
        // Keep a root name from being mistaken for either marker.
        if line.starts_with('#') {
            line.replace_range(..1, "\u{FFFD}");
        } else if line.starts_with('\u{FEFF}') {
            line.replace_range(..'\u{FEFF}'.len_utf8(), "\u{FFFD}");
        }
        writeln!(out, "{line} {own}")?;
    }
    Ok(())
}

/// A frame must not split the line or reach a terminal with controls.
/// Names made entirely of printable, non-separator ASCII need no decoding.
fn append_name(line: &mut String, name: &str) {
    // The first non-inert byte is a UTF-8 boundary: all prior bytes are ASCII.
    let prefix = name
        .bytes()
        .position(|b| b <= b' ' || b >= 0x7f || b == b';')
        .unwrap_or(name.len());
    line.push_str(&name[..prefix]);
    let suffix = &name[prefix..];
    // A leading separator in the suffix follows an already copied word.
    // Otherwise its first word continues the prefix, with no space added.
    let mut separated = prefix != 0 && suffix.starts_with(char::is_whitespace);
    for word in suffix.split_whitespace() {
        if separated {
            line.push(' ');
        }
        separated = true;
        line.extend(word.chars().map(|c| match c {
            ';' => ':',
            c if unsafe_to_print(c) => REPLACEMENT,
            c => c,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_name_fast_path_preserves_all_ascii_and_unicode_fallback() {
        let check = |name: &str| {
            let expected = name
                .split_whitespace()
                .map(|word| {
                    word.chars()
                        .map(|c| match c {
                            ';' => ':',
                            c if unsafe_to_print(c) => REPLACEMENT,
                            c => c,
                        })
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join(" ");
            let mut line = String::from("prefix;");
            append_name(&mut line, name);
            assert_eq!(line, format!("prefix;{expected}"), "{name:?}");
        };
        for b in 0..=127 {
            check(&format!("prefix{}suffix", char::from(b)));
            check(&char::from(b).to_string());
        }
        for name in [
            "",
            "std::test::work",
            "a  b",
            "雪\u{202e}x",
            "a\u{00a0}b",
            "\u{1b}[31m",
            "semi;colon",
            "prefix  ",
            "prefix 雪    suffix",
            "prefix雪 suffix",
            "prefix;  \u{202e} suffix",
            "prefix\u{00a0}",
            "  雪\u{00a0}x",
            "prefix\u{7f}",
        ] {
            check(name);
        }
    }
}
