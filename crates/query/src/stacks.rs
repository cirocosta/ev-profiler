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
    let (count, leaves) = if limit.rows() <= 64 && costs.path_count() >= 8192 {
        short_leaves(costs, limit.rows())
    } else {
        let mut leaves: Vec<_> = costs.leaves().collect();
        let order = |path: &PathId| (Reverse(costs.path(*path).own), *path);
        let count = leaves.len();
        if limit.rows() < count {
            // only the rows that are shown need to be in order.
            leaves.select_nth_unstable_by_key(limit.rows(), order);
            leaves.truncate(limit.rows());
        }
        leaves.sort_unstable_by_key(order);
        (count, leaves)
    };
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

/// A short answer over many paths needs no buffer for every leaf.
#[inline(never)] // Keep the existing small and full ranking code separate.
fn short_leaves(costs: &Costs, limit: usize) -> (usize, Vec<PathId>) {
    debug_assert!((1..=64).contains(&limit));
    let mut count = 0;
    // Batch selection avoids a heap replacement per leaf in rising order.
    // This size amortizes selection while retaining at most 1024 ranks.
    let capacity = (16 * limit).max(256);
    let mut best = Vec::with_capacity(capacity);
    let mut cutoff = None;
    for path in costs.active_paths() {
        let own = costs.path(path).own;
        if own == 0 {
            continue;
        }
        count += 1;
        let rank = (Reverse(own), path);
        if cutoff.is_some_and(|worst| rank >= worst) {
            continue;
        }
        best.push(rank);
        if best.len() == capacity {
            let (_, worst, _) = best.select_nth_unstable(limit - 1);
            cutoff = Some(*worst);
            best.truncate(limit);
        }
    }
    if best.len() > limit {
        best.select_nth_unstable(limit);
        best.truncate(limit);
    }
    best.sort_unstable();
    let leaves = best.into_iter().map(|(_, path)| path).collect();
    (count, leaves)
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
    fn short_stack_ranking_keeps_count_and_id_ties() {
        use evp_analysis::Selection;
        use evp_model::{Builder, Kind, SymbolRef, TrackSpec, Unit};

        let mut builder = Builder::new("stacks");
        let track = builder
            .track(TrackSpec::new("work", Kind::Aggregate, Unit::Samples))
            .unwrap();
        let root = builder.symbol(SymbolRef::new("root")).unwrap();
        let parent = builder.push(PathId::ROOT, root).unwrap();
        for index in 0..9000u64 {
            let symbol = builder
                .symbol(SymbolRef::new(&format!("leaf{index}")))
                .unwrap();
            let path = builder.push(parent, symbol).unwrap();
            builder.add(track, 1 + index % 11, path).unwrap();
        }
        let profile = builder.finish().unwrap();
        let costs = Costs::of(&Selection::new(&profile, &[track], None).unwrap());
        let mut expected: Vec<_> = costs.leaves().collect();
        expected.sort_unstable_by_key(|&path| (Reverse(costs.path(path).own), path));
        assert_eq!(expected.len(), 9000);
        for limit in [1, 10, 64] {
            assert_eq!(
                short_leaves(&costs, limit),
                (expected.len(), expected[..limit].to_vec())
            );
            let answer = stacks(&profile, &costs, RowLimit::new(limit), 0);
            assert_eq!((answer.count, answer.rows.len()), (expected.len(), limit));
            assert!(
                answer
                    .rows
                    .iter()
                    .all(|row| row.frames.is_empty() && row.omitted == 2)
            );
        }
        let full = stacks(&profile, &costs, RowLimit::NONE, 0);
        assert_eq!(
            (full.count, full.rows.len()),
            (expected.len(), expected.len())
        );
        assert_eq!(short_leaves(&Costs::default(), 10), (0, Vec::new()));
    }

    #[test]
    fn short_stack_ranking_replaces_batches_in_rising_order() {
        use evp_analysis::Selection;
        use evp_model::{Builder, Kind, SymbolRef, TrackSpec, Unit};

        let mut builder = Builder::new("stacks");
        let track = builder
            .track(TrackSpec::new("work", Kind::Aggregate, Unit::Samples))
            .unwrap();
        let leaf = builder.symbol(SymbolRef::new("leaf")).unwrap();
        // One own-cost leaf per parent, so the active child table visits
        // those leaves in increasing ID (and increasing weight) order.
        for index in 1..=9000u64 {
            let symbol = builder
                .symbol(SymbolRef::new(&format!("parent{index}")))
                .unwrap();
            let parent = builder.push(PathId::ROOT, symbol).unwrap();
            let path = builder.push(parent, leaf).unwrap();
            builder.add(track, index, path).unwrap();
        }
        let profile = builder.finish().unwrap();
        let costs = Costs::of(&Selection::new(&profile, &[track], None).unwrap());
        let mut expected: Vec<_> = costs.leaves().collect();
        assert_eq!(expected.len(), 9000);
        assert!(
            expected
                .windows(2)
                .all(|pair| { costs.path(pair[0]).own < costs.path(pair[1]).own })
        );
        expected.reverse();
        for limit in [1, 10, 64] {
            assert_eq!(
                short_leaves(&costs, limit),
                (expected.len(), expected[..limit].to_vec())
            );
        }
    }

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
