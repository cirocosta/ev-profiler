//! Costs against a count that is made the slow way, one sample at a
//! time. The costs are computed by passes that skip
//! what a selection does not touch and that keep their allocations
//! from one selection to the next: this is where a stale number or a
//! skipped path would show.

use evp_analysis::{Cost, Costs, Selection};
use evp_model::{Builder, Kind, PathId, Profile, SymbolId, SymbolRef, TrackId, TrackSpec, Unit};
use std::cmp::Reverse;
use std::ops::Range;

/// A small generator of numbers that is the same on every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn index(&mut self, n: usize) -> usize {
        usize::try_from(self.below(n as u64)).unwrap()
    }
}

struct Recording {
    profile: Profile,
    tracks: Vec<TrackId>,
    paths: Vec<PathId>,
    ticks: u64,
}

/// Points on two tracks, one a tick, over a tree of call paths in
/// which functions recur on a stack.
fn recording(numbers: &mut Numbers, functions: u64, paths: usize, ticks: u64) -> Recording {
    let mut builder = Builder::new("test");
    let tracks: Vec<TrackId> = ["a", "b"]
        .iter()
        .map(|name| {
            builder
                .track(TrackSpec::new(name, Kind::Points, Unit::Time))
                .unwrap()
        })
        .collect();
    let mut made = vec![PathId::ROOT];
    while made.len() < paths {
        // near parents make deep stacks, far ones wide trees.
        let back = numbers.index(8).min(made.len() - 1);
        let parent = if numbers.below(4) == 0 {
            made[numbers.index(made.len())]
        } else {
            made[made.len() - 1 - back]
        };
        let name = format!("f{}", numbers.below(functions));
        let symbol = builder.symbol(SymbolRef::new(&name)).unwrap();
        let path = builder.push(parent, symbol).unwrap();
        if !made.contains(&path) {
            made.push(path);
        }
    }
    for at in 0..ticks {
        let track = tracks[numbers.index(2)];
        // samples that follow each other are often on near paths, and
        // some paths are never sampled.
        let path = made[1 + numbers.index(made.len() * 3 / 4)];
        builder
            .point(track, at, 1 + numbers.below(5), path)
            .unwrap();
        // an instant now and then, on either track.
        if numbers.below(7) == 0 {
            let label = builder.symbol(SymbolRef::new("f0")).unwrap();
            builder.mark(tracks[numbers.index(2)], at, label).unwrap();
        }
    }
    Recording {
        profile: builder.finish().unwrap(),
        tracks,
        paths: made,
        ticks,
    }
}

/// What was asked of one selection.
#[derive(Debug)]
struct Asked {
    tracks: Vec<TrackId>,
    windows: Vec<Range<u64>>,
    focus: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
struct Counted {
    samples: usize,
    total: u64,
    depth: u16,
    paths: Vec<Cost>,
    children: Vec<Vec<PathId>>,
    functions: Vec<(SymbolId, Cost, Option<PathId>)>,
    hot: usize,
    /// the samples and the weight before the filter, and the marks.
    unfiltered: (usize, u64),
    marks: usize,
    /// the paths with a cost of their own, by id.
    leaves: Vec<PathId>,
}

fn has_frame(profile: &Profile, path: PathId, name: &str) -> bool {
    profile
        .frames(path)
        .into_iter()
        .any(|symbol| *profile.symbol(symbol).name == *name)
}

/// The costs of paths and of functions, their orders, and the site of
/// each function, the slow way.
fn count(recording: &Recording, asked: &Asked) -> Counted {
    let profile = &recording.profile;
    let n = profile.path_count();
    let mut counted = Counted {
        paths: vec![Cost::default(); n],
        children: vec![Vec::new(); n],
        ..Counted::default()
    };
    let inside = |at: u64| asked.windows.iter().any(|window| window.contains(&at));
    for &track in &asked.tracks {
        let track = profile.track(track);
        counted.marks += track.marks().iter().filter(|mark| inside(mark.at)).count();
        for sample in track.samples() {
            // count every sample against all requested windows, without
            // using the optimized extent or sample-range searches.
            let weight = if track.kind() == Kind::Points {
                if inside(sample.at) { sample.weight } else { 0 }
            } else {
                asked
                    .windows
                    .iter()
                    .map(|window| {
                        (sample.at + sample.weight)
                            .min(window.end)
                            .saturating_sub(sample.at.max(window.start))
                    })
                    .sum()
            };
            if weight == 0 {
                continue;
            }
            // a filter says which stacks are asked about, not what the
            // windows hold.
            counted.unfiltered.0 += 1;
            counted.unfiltered.1 += weight;
            if let Some(name) = &asked.focus
                && !has_frame(profile, sample.path, name)
            {
                continue;
            }
            counted.samples += 1;
            counted.paths[sample.path.index()].own += weight;
        }
    }
    // a total is the own cost and the totals of the callees.
    for path in profile.path_ids().rev() {
        counted.paths[path.index()].total += counted.paths[path.index()].own;
        let total = counted.paths[path.index()].total;
        if total != 0 {
            let parent = profile.parent(path);
            counted.paths[parent.index()].total += total;
            counted.children[parent.index()].push(path);
            counted.depth = counted.depth.max(profile.depth(path));
        }
    }
    counted.total = counted.paths[0].total;
    counted.leaves = profile
        .path_ids()
        .filter(|path| counted.paths[path.index()].own != 0)
        .collect();
    // heaviest child first, then by id.
    for children in &mut counted.children {
        children.sort_by_key(|path| (Reverse(counted.paths[path.index()].total), *path));
    }
    // a function's total takes each stack once.
    for function in profile.symbol_ids() {
        let mut cost = Cost::default();
        let mut site: Option<(u64, u64, Reverse<PathId>)> = None;
        for path in profile.path_ids() {
            let Cost { own, total } = counted.paths[path.index()];
            if total == 0 || profile.leaf(path) != Some(function) {
                continue;
            }
            cost.own += own;
            let callers = profile.frames(profile.parent(path));
            if !callers.contains(&function) {
                cost.total += total;
            }
            // the site of a function: the largest own cost, then the
            // largest total, then the smallest id.
            site = site.max(Some((own, total, Reverse(path))));
        }
        if cost.total != 0 {
            let site = site.map(|(_, _, Reverse(path))| path);
            counted.functions.push((function, cost, site));
        }
    }
    // by own cost, then by total, largest first, then by id.
    counted
        .functions
        .sort_by_key(|&(function, cost, _)| (Reverse(cost.own), Reverse(cost.total), function));
    counted.hot = counted
        .functions
        .iter()
        .filter(|(_, cost, _)| cost.own != 0)
        .count();
    counted
}

/// The same answers as the costs give them.
fn read(recording: &Recording, costs: &Costs) -> Counted {
    let profile = &recording.profile;
    let all = || std::iter::once(PathId::ROOT).chain(profile.path_ids());
    Counted {
        samples: costs.samples(),
        total: costs.total(),
        depth: costs.depth(),
        paths: all()
            .map(|path| {
                let mut cost = costs.path(path);
                // the root has no own cost to speak of.
                if path == PathId::ROOT {
                    cost.own = 0;
                }
                cost
            })
            .collect(),
        children: all().map(|path| costs.children(path).to_vec()).collect(),
        functions: costs
            .functions()
            .iter()
            .map(|&function| (function, costs.function(function), costs.site(function)))
            .collect(),
        hot: costs.hot().len(),
        unfiltered: (costs.unfiltered().samples, costs.unfiltered().weight),
        marks: costs.marks(),
        leaves: {
            let mut leaves: Vec<PathId> = costs.leaves().collect();
            leaves.sort_unstable();
            leaves
        },
    }
}

fn select<'p>(recording: &'p Recording, asked: &Asked) -> Selection<'p> {
    let profile = &recording.profile;
    let selection = Selection::new(profile, &asked.tracks, None)
        .unwrap()
        .within(&asked.windows)
        .unwrap();
    match &asked.focus {
        Some(name) => selection.focus(|symbol| *symbol.name == **name),
        None => selection,
    }
}

fn only(window: Range<u64>) -> Vec<Range<u64>> {
    vec![window]
}

/// From everything to one tick: whole clocks, tenths, single ticks,
/// several windows apart.
fn ask(numbers: &mut Numbers, recording: &Recording) -> Asked {
    let ticks = recording.ticks;
    let tracks = match numbers.below(3) {
        0 => vec![recording.tracks[0]],
        1 => vec![recording.tracks[1]],
        _ => recording.tracks.clone(),
    };
    let windows = match numbers.below(6) {
        0 | 1 => only(0..ticks),
        2 => {
            let start = numbers.below(ticks);
            only(start..(start + 1 + ticks / 10).min(ticks))
        }
        3 => {
            let start = numbers.below(ticks);
            only(start..start + 1)
        }
        4 => {
            let start = numbers.below(ticks - 1);
            only(start..start + 1 + numbers.below(3).min(ticks - start - 1))
        }
        _ => {
            let mut windows = Vec::new();
            let mut at = numbers.below(ticks / 4 + 1);
            while at < ticks && windows.len() < 6 {
                let end = (at + 1 + numbers.below(4)).min(ticks);
                windows.push(at..end);
                at = end + 1 + numbers.below(ticks / 4 + 1);
            }
            windows
        }
    };
    let focus = (numbers.below(4) == 0).then(|| format!("f{}", numbers.below(12)));
    Asked {
        tracks,
        windows,
        focus,
    }
}

#[test]
fn costs_agree_with_a_count_one_sample_at_a_time() {
    let mut numbers = Numbers(0x9E37_79B9_7F4A_7C15);
    // a small tree, where one word of paths holds most of them, and
    // trees of several words. the last has as many paths as the one
    // before it: costs kept from one are used on the other.
    let recordings = [
        recording(&mut numbers, 5, 40, 60),
        recording(&mut numbers, 12, 700, 500),
        recording(&mut numbers, 40, 3000, 9000),
        recording(&mut numbers, 30, 3000, 300),
    ];
    assert_eq!(
        recordings[2].profile.path_count(),
        recordings[3].profile.path_count()
    );
    assert!(recordings.iter().all(|r| r.paths.len() > 1));
    let mut kept = Costs::default();
    let (mut sparse, mut dense) = (0, 0);
    for round in 0..600 {
        let recording = &recordings[numbers.index(4)];
        let asked = ask(&mut numbers, recording);
        let expected = count(recording, &asked);
        let selection = select(recording, &asked);
        kept.rebuild(&selection);
        assert_eq!(read(recording, &kept), expected, "{round}: kept, {asked:?}");
        let fresh = Costs::of(&selection);
        assert_eq!(
            read(recording, &fresh),
            expected,
            "{round}: fresh, {asked:?}"
        );
        // the coverage counts the windows that hold a sample of any
        // track, and takes the rest from the costs or counts it itself.
        let coverage = selection.coverage();
        assert_eq!(
            selection.coverage_with_totals(Some(kept.unfiltered())),
            coverage,
            "{round}: {asked:?}"
        );
        let sampled = |window: &&Range<u64>| {
            asked.tracks.iter().any(|&track| {
                let samples = recording.profile.track(track).samples();
                samples.iter().any(|sample| window.contains(&sample.at))
            })
        };
        assert_eq!(
            (coverage.sampled, coverage.samples, coverage.weight),
            (
                selection.windows().iter().filter(sampled).count(),
                expected.unfiltered.0,
                expected.unfiltered.1
            ),
            "{round}: {asked:?}"
        );
        let paths = recording.profile.path_count();
        sparse += usize::from(expected.samples * 8 < paths);
        dense += usize::from(expected.samples * 2 >= paths);
    }
    // both ways through the paths were taken, many times each.
    assert!(sparse > 100 && dense > 50, "{sparse} {dense}");
}

#[test]
fn nothing_selected_costs_nothing_whatever_came_before() {
    let mut numbers = Numbers(0x2545_F491_4F6C_DD1D);
    let recording = recording(&mut numbers, 12, 700, 500);
    let mut kept = Costs::of(&Selection::new(&recording.profile, &recording.tracks, None).unwrap());
    assert_ne!(kept.total(), 0);
    // an aggregate track would have no clock: these have one, and the
    // tick after the last sample holds nothing.
    let asked = Asked {
        tracks: recording.tracks.clone(),
        windows: only(recording.ticks - 1..recording.ticks),
        focus: Some("no such function".to_owned()),
    };
    kept.rebuild(&select(&recording, &asked));
    assert_eq!(read(&recording, &kept), count(&recording, &asked));
    assert_eq!((kept.total(), kept.samples()), (0, 0));
    assert_eq!(kept.functions(), []);
    assert_eq!(kept.children(PathId::ROOT), []);

    // A broad range can also have no cost after filtering.
    let asked = Asked {
        windows: only(0..recording.ticks),
        ..asked
    };
    kept.rebuild(&select(&recording, &asked));
    assert!(kept.unfiltered().samples >= recording.profile.path_count() / 2);
    assert_eq!(read(&recording, &kept), count(&recording, &asked));
}

#[test]
fn point_windows_cross_the_dense_cutoff_and_back() {
    let mut builder = Builder::new("windows");
    builder.clock(0);
    let f = builder.symbol(SymbolRef::new("f")).unwrap();
    let g = builder.symbol(SymbolRef::new("g")).unwrap();
    let h = builder.symbol(SymbolRef::new("h")).unwrap();
    let caller = builder.path(&[f, f, f, f]).unwrap();
    let left = builder.push(caller, g).unwrap();
    let right = builder.push(caller, h).unwrap();
    let early = builder
        .track(TrackSpec::new("early", Kind::Points, Unit::Samples))
        .unwrap();
    let late = builder
        .track(TrackSpec::new("late", Kind::Points, Unit::Samples))
        .unwrap();
    builder.point(early, 10, 3, left).unwrap();
    builder.point(early, 10, 5, right).unwrap();
    builder.point(early, 11, 100, left).unwrap();
    builder.point(late, 30, 2, left).unwrap();
    builder.mark(late, 30, f).unwrap();
    let profile = builder.finish().unwrap();
    assert_eq!(profile.path_count() / 2, 3);
    let both = Selection::new(&profile, &[early, late], None)
        .unwrap()
        .within(&[10..11, 20..21, 30..31])
        .unwrap();
    let first = both.clone().within(&only(10..11)).unwrap();
    let mut costs = Costs::of(&first);
    assert_eq!(costs.children(caller), [right, left]);

    costs.rebuild(&both);
    assert_eq!((costs.samples(), costs.total(), costs.marks()), (3, 10, 1));
    // equal totals keep the original id order.
    assert_eq!(costs.children(caller), [left, right]);

    costs.rebuild(&both.focus(|symbol| &*symbol.name == "h"));
    assert_eq!((costs.samples(), costs.total(), costs.marks()), (1, 5, 1));
    assert_eq!(
        (costs.unfiltered().samples, costs.unfiltered().weight),
        (3, 10)
    );
    assert_eq!(costs.children(caller), [right]);
    assert_eq!(costs.path(left), Cost::default());

    costs.rebuild(&first);
    assert_eq!((costs.samples(), costs.total(), costs.marks()), (2, 8, 0));
    assert_eq!(costs.children(caller), [right, left]);
}

#[test]
fn staggered_track_extents_agree_with_all_sample_and_window_intersections() {
    for kind in [Kind::Points, Kind::Intervals] {
        let mut b = Builder::new("extent");
        b.clock(0);
        let f = b.symbol(SymbolRef::new("f")).unwrap();
        let g = b.symbol(SymbolRef::new("g")).unwrap();
        let fp = b.path(&[f]).unwrap();
        let gp = b.path(&[g]).unwrap();
        let [before, first, cross, after, marks, _empty] =
            ["before", "first", "cross", "after", "marks", "empty"]
                .map(|name| b.track(TrackSpec::new(name, kind, Unit::Time)).unwrap());
        if kind == Kind::Points {
            for (track, tick, path) in [
                (before, 99, fp),
                (first, 100, fp),
                (first, 149, gp),
                (first, 150, fp),
                (first, 200, gp),
                (cross, 249, gp),
                (cross, 250, fp),
                (cross, 300, fp),
                (cross, 349, gp),
                (cross, 350, fp),
                (after, 400, gp),
            ] {
                b.point(track, tick, 5, path).unwrap();
            }
        } else {
            for (track, range, symbol) in [
                (before, 50..100, f),
                (first, 100..150, f),
                (first, 150..200, g),
                (first, 200..250, g),
                (cross, 120..310, f), // one interval reaches three windows
                (cross, 310..350, g),
                (after, 350..400, f),
            ] {
                b.span(track, range, symbol, None).unwrap();
            }
        }
        for tick in [99, 100, 149, 150, 200, 249, 250, 300, 349, 350] {
            b.mark(marks, tick, f).unwrap();
        }
        // a mark after the last sample extends a track's extent.
        b.mark(first, 301, g).unwrap();
        b.clock(500);
        let profile = b.finish().unwrap();
        let recording = Recording {
            tracks: profile.track_ids().collect(),
            paths: profile.path_ids().collect(),
            ticks: profile.duration(),
            profile,
        };
        assert_eq!(recording.tracks.len(), 5); // empty input track was dropped.
        let mut costs = Costs::default();
        for windows in [
            vec![100..150, 200..250, 300..350],
            vec![100..150, 150..200, 200..201],
            vec![0..20, 410..480], // entirely outside all track extents
            only(0..500),          // single window fast path
            vec![0..100, 100..350, 350..500],
        ] {
            for focus in [None, Some("f".to_owned())] {
                let asked = Asked {
                    tracks: recording.tracks.clone(),
                    windows: windows.clone(),
                    focus,
                };
                costs.rebuild(&select(&recording, &asked));
                assert_eq!(
                    read(&recording, &costs),
                    count(&recording, &asked),
                    "{kind:?} {asked:?}"
                );
            }
        }
    }
}

#[test]
fn extra_empty_windows_do_not_change_cancellation_work() {
    let mut b = Builder::new("cancel extent");
    b.clock(0);
    b.clock(30_000);
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let track = b
        .track(TrackSpec::new("worker", Kind::Points, Unit::Time))
        .unwrap();
    for tick in 10_000..18_192 {
        b.point(track, tick, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    let selected = Selection::new(&p, &[track], None).unwrap();
    let alone = selected.clone().within(&only(10_000..18_192)).unwrap();
    let mut many: Vec<_> = (0..10_000).step_by(2).map(|i| i..i + 1).collect();
    many.push(10_000..18_192);
    many.extend((18_192..30_000).step_by(2).map(|i| i..i + 1));
    let many = selected.within(&many).unwrap();
    let mut calls = Vec::new();
    for selection in [&alone, &many] {
        let checks = std::cell::Cell::new(0);
        let mut costs = Costs::default();
        assert!(costs.rebuild_unless(selection, || {
            checks.set(checks.get() + 1);
            false
        }));
        assert_eq!(costs.total(), 8192);
        calls.push(checks.get());
        assert!(!costs.rebuild_unless(selection, || true));
        assert_never_built(&costs);
    }
    assert!(calls[0] >= 2);
    assert_eq!(calls[0], calls[1]);
}

/// what costs that were never built answer.
fn assert_never_built(costs: &Costs) {
    assert_eq!(
        (costs.total(), costs.samples(), costs.marks(), costs.depth()),
        (0, 0, 0, 0)
    );
    assert_eq!(costs.unfiltered().samples, 0);
    assert_eq!(costs.unfiltered().weight, 0);
    assert_eq!(costs.functions(), []);
    assert_eq!(costs.hot(), []);
    assert_eq!(costs.path_count(), 0);
    assert_eq!(costs.leaves().count(), 0);
    assert_eq!(costs.children(PathId::ROOT), []);
    assert_eq!(costs.path(PathId::ROOT), Cost::default());
}

#[test]
fn a_rebuild_that_is_stopped_leaves_costs_that_were_never_built() {
    let mut numbers = Numbers(0xD1B5_4A32_D192_ED03);
    let recording = recording(&mut numbers, 12, 3000, 40_000);
    let tracks = recording.tracks.clone();
    // everything, which walks every path; a filter over it; and a
    // narrow range, which follows the few paths that it holds.
    for asked in [
        Asked {
            tracks: tracks.clone(),
            windows: only(0..recording.ticks),
            focus: None,
        },
        Asked {
            tracks: tracks.clone(),
            windows: only(0..recording.ticks),
            focus: Some("f3".to_owned()),
        },
        Asked {
            tracks: tracks.clone(),
            windows: vec![100..160, 9000..9300, 30_000..30_010],
            focus: None,
        },
    ] {
        let selection = select(&recording, &asked);
        let want = count(&recording, &asked);
        let mut costs = Costs::default();
        // stop at the first time of asking, at the second, and so on,
        // until a rebuild is not asked that often: wherever it stops,
        // nothing of it is left.
        let mut stops = 0;
        loop {
            let asked_times = std::cell::Cell::new(0);
            let built = costs.rebuild_unless(&selection, || {
                asked_times.set(asked_times.get() + 1);
                asked_times.get() > stops
            });
            if built {
                break;
            }
            assert_never_built(&costs);
            stops += 1;
            // and the costs are as good as new for another selection.
            if stops % 3 == 0 {
                let other = ask(&mut numbers, &recording);
                costs.rebuild(&select(&recording, &other));
                assert_eq!(read(&recording, &costs), count(&recording, &other));
            }
        }
        assert_eq!(read(&recording, &costs), want);
        // a rebuild that is never asked to stop a second time would
        // not be stopped while a user drags.
        let whole = asked.windows == only(0..recording.ticks);
        assert!(stops >= if whole { 8 } else { 1 }, "{stops}");
    }
}

#[test]
fn costs_that_were_never_built_answer_as_an_empty_selection_does() {
    // `Costs::default()` and then `rebuild` is how a caller keeps the
    // allocations. Until the first rebuild every question has the
    // answer of a selection that holds nothing.
    let mut b = Builder::new("test");
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let costs = Costs::default();
    assert_eq!((costs.total(), costs.samples(), costs.depth()), (0, 0, 0));
    assert_eq!(costs.functions(), []);
    assert_eq!(costs.leaves().count(), 0);
    assert_eq!(costs.children(PathId::ROOT), []);
    assert_eq!(costs.children(path), []);
    assert_eq!(costs.path(PathId::ROOT), Cost::default());
    assert_eq!(costs.path(path), Cost::default());
    assert_eq!(costs.function(f), Cost::default());
}

#[test]
fn wide_sort_cancellation_and_reuse_match_fresh_costs() {
    use std::cell::Cell;
    let mut b = Builder::new("wide synthetic profile");
    let dense = b
        .track(TrackSpec::new("dense", Kind::Points, Unit::Samples))
        .unwrap();
    let sparse = b
        .track(TrackSpec::new("sparse", Kind::Points, Unit::Samples))
        .unwrap();
    let mut weights = Vec::new();
    let mut seed = 42u32;
    // Cross the platform's production wide-sort threshold on either host.
    let n = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        131_073
    } else {
        16_385
    };
    for i in 0..n {
        let symbol = b.symbol(SymbolRef::new(&format!("f{i}"))).unwrap();
        let path = b.push(PathId::ROOT, symbol).unwrap();
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let weight = u64::from(seed % 101) + 1;
        weights.push((path, symbol, weight));
        b.point(dense, i, weight, path).unwrap();
        if i % 4096 == 0 {
            b.point(sparse, i, weight, path).unwrap();
        }
    }
    let profile = b.finish().unwrap();
    let dense = Selection::track(&profile, dense);
    let sparse = Selection::track(&profile, sparse);
    let expected_sparse = Costs::of(&sparse);
    let mut expected = weights.clone();
    expected.sort_unstable_by_key(|(path, _, weight)| (Reverse(*weight), *path));
    let mut costs = Costs::default();
    let polls = Cell::new(0);
    assert!(costs.rebuild_unless(&dense, || {
        polls.set(polls.get() + 1);
        false
    }));
    assert_eq!(
        costs.children(PathId::ROOT),
        expected.iter().map(|r| r.0).collect::<Vec<_>>()
    );
    assert_eq!(
        costs.functions(),
        expected.iter().map(|r| r.1).collect::<Vec<_>>()
    );
    let total_polls = polls.get();
    // Kernel unit tests cancel at every internal poll. This full model
    // covers both wide sorts and the cleanup/reuse boundary.
    for stop_at in (1..=total_polls).step_by(64).chain([total_polls]) {
        let calls = Cell::new(0);
        assert!(!costs.rebuild_unless(&dense, || {
            calls.set(calls.get() + 1);
            calls.get() == stop_at
        }));
        assert_never_built(&costs);
        costs.rebuild(&sparse);
        assert_eq!(costs.functions(), expected_sparse.functions());
        assert_eq!(
            costs.children(PathId::ROOT),
            expected_sparse.children(PathId::ROOT)
        );
        assert_eq!(costs.total(), expected_sparse.total());
        costs.rebuild(&dense);
        assert_eq!(
            costs.children(PathId::ROOT),
            expected.iter().map(|r| r.0).collect::<Vec<_>>()
        );
        assert_eq!(
            costs.functions(),
            expected.iter().map(|r| r.1).collect::<Vec<_>>()
        );
    }
}
