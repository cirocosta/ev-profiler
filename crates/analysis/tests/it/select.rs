//! Selections and their costs.
// fixtures name a builder, a track, a profile and symbols with one letter.
#![allow(clippy::many_single_char_names)]

use evp_analysis::{Cost, Costs, SelectError, Selection, Sort};
use evp_model::{Builder, Kind, PathId, Profile, SymbolId, SymbolRef, TrackId, TrackSpec, Unit};
use std::ops::Range;

fn sym(name: &str) -> SymbolRef<'_> {
    SymbolRef::new(name)
}

fn track(name: &str, kind: Kind, unit: Unit) -> TrackSpec<'_> {
    TrackSpec::new(name, kind, unit)
}

fn ids(p: &Profile) -> Vec<TrackId> {
    p.track_ids().collect()
}

fn costs(p: &Profile, track: usize, range: Range<u64>) -> Costs {
    Costs::of(&Selection::new(p, &[ids(p)[track]], Some(range)).unwrap())
}

/// Three exclusive spans: `a > a` on [0, 15), `a > z` on [15, 21) and
/// `z > a` on [31, 47), after rebasing on tick 10.
fn recursive() -> (Profile, [SymbolId; 2], [PathId; 3]) {
    let mut b = Builder::new("test");
    let a = b.symbol(sym("a")).unwrap();
    let z = b.symbol(sym("z")).unwrap();
    let aa = b.path(&[a, a]).unwrap();
    let az = b.path(&[a, z]).unwrap();
    let za = b.path(&[z, a]).unwrap();
    let t = b.track(track("work", Kind::Intervals, Unit::Time)).unwrap();
    b.interval(t, 10..25, aa).unwrap();
    b.interval(t, 25..31, az).unwrap();
    b.interval(t, 41..57, za).unwrap();
    (b.finish().unwrap(), [a, z], [aa, az, za])
}

#[test]
fn recursion_and_a_partial_range() {
    let (p, [a, z], [aa, az, za]) = recursive();
    assert_eq!(p.tracks()[0].extent(), 0..47);
    let c = costs(&p, 0, 5..32);
    assert_eq!(c.total(), 17);
    assert_eq!(c.depth(), 2);
    assert_eq!(c.samples(), 3);
    assert_eq!(c.hot(), [a, z]);
    assert_eq!(c.functions(), [a, z]);
    // `a > a` counts once for a.
    assert_eq!(c.function(a), Cost { own: 11, total: 17 });
    assert_eq!(c.function(z), Cost { own: 6, total: 7 });
    // heaviest first.
    let roots = c.children(PathId::ROOT);
    assert_eq!(roots.len(), 2);
    assert_eq!(c.children(roots[0]), [aa, az]);
    assert_eq!(c.children(roots[1]), [za]);
    assert_eq!(c.path(roots[0]), Cost { own: 0, total: 16 });
    assert_eq!(c.path(roots[1]), Cost { own: 0, total: 1 });
    assert_eq!(c.path(aa), Cost { own: 10, total: 10 });
    assert_eq!(c.path_count(), 5);
    assert_eq!(c.leaves().collect::<Vec<_>>(), [aa, az, za]);
}

#[test]
fn every_range_sums_to_the_ticks_it_covers() {
    let (p, ..) = recursive();
    assert_eq!(costs(&p, 0, 21..31).total(), 0);
    for start in 0..47 {
        for end in start + 1..=47 {
            let c = costs(&p, 0, start..end);
            let covered = (start..end).filter(|tick| !(21..31).contains(tick)).count() as u64;
            assert_eq!(c.total(), covered, "{start}..{end}");
            let own: u64 = c.hot().iter().map(|&f| c.function(f).own).sum();
            assert_eq!(own, covered, "{start}..{end}");
            let leaves: u64 = c.leaves().map(|path| c.path(path).own).sum();
            assert_eq!(leaves, covered, "{start}..{end}");
        }
    }
}

#[test]
fn a_point_counts_whole_and_only_at_its_tick() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("frame")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("samples", Kind::Points, Unit::Time)).unwrap();
    b.point(t, 100, 5000, path).unwrap();
    b.point(t, 110, 3000, path).unwrap();
    b.point(t, 110, 4000, path).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.tracks()[0].extent(), 0..11);
    assert_eq!(costs(&p, 0, 0..10).total(), 5000);
    let boundary = costs(&p, 0, 10..11);
    assert_eq!((boundary.total(), boundary.samples()), (7000, 2));
    assert_eq!(costs(&p, 0, 1..10).total(), 0);
}

#[test]
fn ranges_lie_on_one_clock_and_never_come_from_a_weight() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("leaf")).unwrap();
    let path = b.path(&[f]).unwrap();
    let cpu = b.track(track("cpu", Kind::Points, Unit::Time)).unwrap();
    let wall = b.track(track("wall", Kind::Intervals, Unit::Time)).unwrap();
    let folded = b
        .track(track("folded", Kind::Aggregate, Unit::Time))
        .unwrap();
    b.point(cpu, 112, 92, path).unwrap();
    b.interval(wall, 100..110, path).unwrap();
    b.mark(wall, 110, f).unwrap();
    b.mark(wall, 120, f).unwrap();
    b.add(folded, 100_000, path).unwrap();
    let p = b.finish().unwrap();
    let [cpu, wall, folded] = ids(&p)[..] else {
        panic!()
    };
    assert_eq!(p.origin(), 100);
    // the whole clock, also for a track that starts late.
    assert_eq!(Selection::track(&p, cpu).range(), &(0..21));
    assert_eq!(Selection::track(&p, wall).range(), &(0..21));
    assert_eq!(Selection::track(&p, folded).range(), &(0..100_000));
    // clipped at the end, refused when nothing is left.
    let clipped = Selection::new(&p, &[cpu], Some(11..100)).unwrap();
    assert_eq!(clipped.range(), &(11..21));
    assert_eq!(
        Selection::new(&p, &[wall], Some(21..30)).unwrap_err(),
        SelectError::Outside { end: 21 }
    );
    #[allow(clippy::reversed_empty_ranges)]
    let reversed = 9..3;
    assert!(Selection::new(&p, &[wall], Some(reversed)).is_err());
    assert!(Selection::new(&p, &[wall], Some(4..4)).is_err());
    // the point's 92 ns of weight do not stretch it over [12, 104).
    let before = costs(&p, 0, 5..12);
    assert_eq!(
        (before.samples(), before.marks(), before.total()),
        (0, 0, 0)
    );
    let at = costs(&p, 0, 12..13);
    assert_eq!((at.samples(), at.marks(), at.total()), (1, 0, 92));
    let spans = costs(&p, 1, 5..12);
    assert_eq!((spans.samples(), spans.marks(), spans.total()), (1, 1, 5));
    // an aggregate's range is in weight.
    let part = Selection::new(&p, &[folded], Some(50..200_000)).unwrap();
    assert_eq!(part.range(), &(50..100_000));
    assert_eq!(Costs::of(&part).total(), 99_950);
}

#[test]
fn several_tracks_add_up_when_they_measure_the_same_thing() {
    let mut b = Builder::new("test");
    let run = b.symbol(sym("run")).unwrap();
    let rank = b.symbol(sym("rank")).unwrap();
    let sort = b.symbol(sym("sort")).unwrap();
    let ranked = b.path(&[run, rank]).unwrap();
    let sorted = b.path(&[run, sort]).unwrap();
    let second = b.track(track("second", Kind::Points, Unit::Time)).unwrap();
    let first = b.track(track("first", Kind::Points, Unit::Time)).unwrap();
    b.clock(100);
    b.point(first, 103, 500, ranked).unwrap();
    b.point(first, 110, 7, ranked).unwrap();
    b.mark(first, 111, run).unwrap();
    b.point(second, 111, 19, sorted).unwrap();
    b.point(second, 140, 300, ranked).unwrap();
    // the two overlap in time. that is fine.
    b.point(second, 105, 1, sorted).unwrap();
    let p = b.finish().unwrap();
    let [second, first] = ids(&p)[..] else {
        panic!()
    };
    let both = Selection::new(&p, &[first, second], None).unwrap();
    assert_eq!(both.range(), &(0..41));
    assert_eq!(
        (both.kind(), both.unit(), both.event()),
        (Kind::Points, Unit::Time, None)
    );
    let c = Costs::of(&both);
    assert_eq!((c.total(), c.samples(), c.marks()), (827, 5, 1));
    assert_eq!(c.function(rank).own, 807);
    assert_eq!(c.function(sort).own, 20);
    assert_eq!(c.function(run), Cost { own: 0, total: 827 });
    // order of the tracks does not matter.
    let swapped = Costs::of(&Selection::new(&p, &[second, first], None).unwrap());
    assert_eq!(swapped.total(), 827);
    let part = Costs::of(&Selection::new(&p, &[first, second], Some(10..40)).unwrap());
    assert_eq!((part.total(), part.samples(), part.marks()), (26, 2, 1));
}

#[test]
fn what_cannot_be_selected_together() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("run")).unwrap();
    let path = b.path(&[f]).unwrap();
    let perf = |name, event| track(name, Kind::Points, Unit::Samples).event(event);
    let a = b.track(perf("a", "cycles:u")).unwrap();
    b.point(a, 0, 1, path).unwrap();
    let same = b.track(perf("b", "cycles:u")).unwrap();
    b.point(same, 5, 1, path).unwrap();
    let kernel = b.track(perf("c", "cycles:k")).unwrap();
    b.point(kernel, 6, 1, path).unwrap();
    let huge = b.track(perf("d", "cycles:u")).unwrap();
    b.point(huge, 7, u64::MAX, path).unwrap();
    let plain = b.track(track("e", Kind::Points, Unit::Samples)).unwrap();
    b.point(plain, 8, 1, path).unwrap();
    let bytes = b.track(track("f", Kind::Points, Unit::Bytes)).unwrap();
    b.point(bytes, 9, 1, path).unwrap();
    let spans = b.track(track("g", Kind::Intervals, Unit::Time)).unwrap();
    b.interval(spans, 10..11, path).unwrap();
    let folded = b.track(track("h", Kind::Aggregate, Unit::Samples)).unwrap();
    b.add(folded, 3, path).unwrap();
    let more = b.track(track("i", Kind::Aggregate, Unit::Samples)).unwrap();
    b.add(more, 4, path).unwrap();
    let p = b.finish().unwrap();
    let t = ids(&p);
    let select = |tracks: &[usize], range| {
        let tracks: Vec<_> = tracks.iter().map(|&i| t[i]).collect();
        Selection::new(&p, &tracks, range)
    };
    assert_eq!(select(&[], None).unwrap_err(), SelectError::NoTracks);
    assert_eq!(Costs::of(&select(&[0, 1], None).unwrap()).total(), 2);
    for other in [2, 4, 5, 6, 7] {
        assert_eq!(
            select(&[0, other], None).unwrap_err(),
            SelectError::Incompatible { first: 0, other },
            "{other}"
        );
    }
    assert_eq!(select(&[0, 3], None).unwrap_err(), SelectError::Overflow);
    assert_eq!(
        select(&[1, 0, 1], None).unwrap_err(),
        SelectError::Repeated { index: 1 }
    );
    // aggregates add up in full, and only in full.
    assert_eq!(Costs::of(&select(&[7, 8], None).unwrap()).total(), 7);
    assert_eq!(
        select(&[7, 8], Some(0..2)).unwrap_err(),
        SelectError::RangeOverAggregates
    );
    let other = {
        let mut b = Builder::new("other");
        let f = b.symbol(sym("f")).unwrap();
        let path = b.path(&[f]).unwrap();
        for i in 0..12 {
            let t = b
                .track(track(&i.to_string(), Kind::Aggregate, Unit::Count))
                .unwrap();
            b.add(t, 1, path).unwrap();
        }
        b.finish().unwrap()
    };
    let stranger = other.track_ids().last().unwrap();
    assert_eq!(
        Selection::new(&p, &[stranger], None).unwrap_err(),
        SelectError::UnknownTrack {
            index: 11,
            count: 9
        }
    );
    assert_eq!(
        SelectError::UnknownTrack {
            index: 11,
            count: 9
        }
        .to_string(),
        "no track 12: the recording has 9"
    );
}

/// Six sites over five functions, one sample each at ticks 0 to 5.
fn mixed() -> (Profile, [SymbolId; 5], [PathId; 6]) {
    let mut b = Builder::new("mixed");
    let t = b.track(track("ui", Kind::Points, Unit::Time)).unwrap();
    let symbols = ["A", "B", "C", "F", "G"].map(|name| b.symbol(sym(name)).unwrap());
    let [a, b_, c, f, g] = symbols;
    let sites = [
        b.path(&[a, b_, f]).unwrap(),
        b.path(&[c, b_, f]).unwrap(),
        b.path(&[a, b_, f, f]).unwrap(),
        b.path(&[a, b_, f, g]).unwrap(),
        b.path(&[c, f]).unwrap(),
        b.path(&[f]).unwrap(),
    ];
    for (at, (site, weight)) in sites.into_iter().zip([10, 6, 4, 11, 9, 2]).enumerate() {
        b.point(t, at as u64, weight, site).unwrap();
    }
    (b.finish().unwrap(), symbols, sites)
}

#[test]
fn the_function_list_and_its_orders() {
    let (p, [a, b, c, f, g], _) = mixed();
    let all = costs(&p, 0, 0..6);
    assert_eq!(all.function(f), Cost { own: 31, total: 42 });
    assert_eq!(all.functions(), [f, g, b, a, c]);
    assert_eq!(all.hot(), [f, g]);
    assert_eq!(all.functions_by(&p, Sort::Own), [f, g, b, a, c]);
    assert_eq!(all.functions_by(&p, Sort::Total), [f, b, a, c, g]);
    assert_eq!(all.functions_by(&p, Sort::Name), [a, b, c, f, g]);
    let cut = costs(&p, 0, 1..2);
    assert_eq!(cut.functions_by(&p, Sort::Name), [b, c, f]);
    assert_eq!(cut.hot(), [f]);
}

#[test]
fn focus_and_ignore_narrow_a_selection_by_its_paths() {
    let (p, [a, b, c, f, g], _) = mixed();
    let track = ids(&p)[0];
    let all = || Selection::track(&p, track);
    assert!(!all().filtered());
    let named = |name: &'static str| move |s: &evp_model::Symbol| &*s.name == name;

    let through_b = Costs::of(&all().focus(named("B")));
    assert_eq!((through_b.total(), through_b.samples()), (31, 4));
    assert_eq!(through_b.unfiltered().weight, 42);
    assert_eq!(through_b.unfiltered().samples, 6);
    assert_eq!(through_b.function(c), Cost { own: 0, total: 6 });
    assert_eq!(through_b.function(f), Cost { own: 20, total: 31 });

    let without_b = Costs::of(&all().ignore(named("B")));
    assert_eq!((without_b.total(), without_b.samples()), (11, 2));
    assert_eq!(without_b.function(b), Cost::default());
    assert_eq!(without_b.functions(), [f, c]);

    // a leaf matches as well as a caller.
    let leaf = Costs::of(&all().focus(named("G")));
    assert_eq!(leaf.total(), 11);
    assert_eq!(leaf.function(a), Cost { own: 0, total: 11 });

    // both together: through A, but not into G.
    let both = all().focus(named("A")).ignore(named("G"));
    assert!(both.filtered());
    let both = Costs::of(&both);
    assert_eq!((both.total(), both.samples()), (14, 2));
    assert_eq!(both.function(g), Cost::default());

    let none = Costs::of(&all().focus(named("missing")));
    assert_eq!((none.total(), none.samples(), none.path_count()), (0, 0, 0));
    assert_eq!(none.functions(), []);
    assert_eq!(none.unfiltered().weight, 42);
}

/// What `costs` hold of every function with a cost, by name.
fn by_name<'p>(table: &'p Profile, costs: &Costs) -> Vec<(&'p str, u64, u64)> {
    let mut rows: Vec<_> = costs
        .functions()
        .iter()
        .map(|&id| {
            let Cost { own, total } = costs.function(id);
            (&*table.symbol(id).name, own, total)
        })
        .collect();
    rows.sort_unstable();
    rows
}

#[test]
fn skipped_frames_leave_their_cost_to_what_called_them() {
    let (p, _, _) = mixed();
    let named = |name: &'static str| move |s: &evp_model::Symbol| &*s.name == name;
    // points, intervals and weights without a clock.
    for &track in &ids(&p) {
        let whole = Selection::track(&p, track);
        let before = Costs::of(&whole);
        assert_eq!((whole.skipped_functions(), before.skipped()), (0, 0));
        for name in ["A", "B", "C", "F", "G"] {
            let short = whole.clone().skip(named(name));
            let costs = Costs::of(&short);
            assert_eq!(
                (costs.total(), costs.samples(), costs.unfiltered()),
                (before.total(), before.samples(), before.unfiltered()),
                "{name}"
            );
            // the slow way: each sample goes to its innermost frame left.
            let mut own = std::collections::BTreeMap::<String, u64>::new();
            let mut moved = 0;
            for sample in p.track(track).samples() {
                let frames = p.frames(sample.path);
                let last = frames.iter().rev().map(|&id| &*p.symbol(id).name);
                let left = last.clone().find(|&frame| frame != name);
                *own.entry(left.unwrap_or("[skipped]").to_owned())
                    .or_default() += sample.weight;
                moved += if last.clone().next() == Some(name) {
                    sample.weight
                } else {
                    0
                };
            }
            let got: std::collections::BTreeMap<_, _> = by_name(short.table(), &costs)
                .into_iter()
                .filter(|&(_, own, _)| own != 0)
                .map(|(name, own, _)| (name.to_owned(), own))
                .collect();
            assert_eq!(got, own, "{name}");
            assert_eq!(costs.skipped(), moved, "{name}");
        }
    }
}

#[test]
fn filters_see_the_stacks_of_the_recording_whenever_frames_are_skipped() {
    let (p, _, _) = mixed();
    let track = ids(&p)[0];
    let all = || Selection::track(&p, track);
    let named = |name: &'static str| move |s: &evp_model::Symbol| &*s.name == name;
    let focused = Costs::of(&all().focus(named("G")));
    for selection in [
        all().focus(named("G")).skip(named("G")),
        all().skip(named("G")).focus(named("G")),
    ] {
        let costs = Costs::of(&selection);
        assert_eq!(costs.total(), focused.total());
        assert_eq!(costs.samples(), focused.samples());
        assert_eq!(costs.skipped(), focused.total());
        let rows = by_name(selection.table(), &costs);
        assert!(rows.iter().all(|&(name, _, _)| name != "G"), "{rows:?}");
    }
    // where nothing matches the paths are those of the recording.
    assert!(std::ptr::eq(
        all().skip(named("missing")).table(),
        &raw const p
    ));
    // costs that are computed again for other call paths keep nothing.
    let short = all().skip(named("F"));
    let mut costs = Costs::of(&all());
    costs.rebuild(&short);
    let fresh = Costs::of(&short);
    assert_eq!(
        by_name(short.table(), &costs),
        by_name(short.table(), &fresh)
    );
    costs.rebuild(&all());
    assert_eq!(by_name(&p, &costs), by_name(&p, &Costs::of(&all())));
    assert_eq!(costs.skipped(), 0);
}

#[test]
fn rebuilding_gives_the_same_answer_as_a_fresh_computation() {
    let (p, ..) = mixed();
    let (q, ..) = recursive();
    let mut reused = Costs::default();
    for (profile, range) in [(&p, 0..6), (&q, 5..32), (&p, 1..2), (&q, 0..47), (&p, 0..6)] {
        let selection = Selection::new(profile, &[ids(profile)[0]], Some(range)).unwrap();
        reused.rebuild(&selection);
        let fresh = Costs::of(&selection);
        assert_eq!(reused.total(), fresh.total());
        assert_eq!(reused.functions(), fresh.functions());
        assert_eq!(reused.hot(), fresh.hot());
        assert_eq!(reused.depth(), fresh.depth());
        for path in std::iter::once(PathId::ROOT).chain(profile.path_ids()) {
            assert_eq!(reused.path(path), fresh.path(path));
            assert_eq!(reused.children(path), fresh.children(path));
        }
    }
}

/// xorshift, with a fixed seed.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

#[test]
fn function_costs_agree_with_a_walk_of_the_tree() {
    // few functions and deep paths, so most paths recurse somewhere.
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut b = Builder::new("test");
    let symbols: Vec<_> = (0..12)
        .map(|i| b.symbol(SymbolRef::new(&format!("f{i}"))).unwrap())
        .collect();
    let mut paths = vec![PathId::ROOT];
    for _ in 0..4000 {
        let parent = paths[random.below(paths.len()).max(random.below(paths.len()))];
        let symbol = symbols[random.below(symbols.len())];
        paths.push(b.push(parent, symbol).unwrap());
    }
    let track = b
        .track(TrackSpec::new("t", Kind::Points, Unit::Samples))
        .unwrap();
    for at in 0..20_000u64 {
        let path = paths[1 + random.below(paths.len() - 1)];
        b.point(track, at, 1 + at % 5, path).unwrap();
    }
    let p = b.finish().unwrap();
    let identity: Vec<u32> = (0..12).collect();
    let track = &p.tracks()[0];
    let mut costs = Costs::default();
    for range in [0..20_000, 0..1, 500..9000, 19_990..20_000] {
        costs.rebuild(&Selection::new(&p, &ids(&p), Some(range.clone())).unwrap());
        let direct: Vec<_> = p.symbol_ids().map(|f| costs.function(f)).collect();
        // `by_group` walks the costed tree; the function costs do not.
        assert_eq!(direct, costs.by_group(&p, &identity, 12));
        // the slowest way: every sample, every frame of its path.
        let mut slow = vec![Cost::default(); 12];
        for &sample in &track.samples()[track.samples_in(&range)] {
            let frames = p.frames(sample.path);
            for (i, f) in frames.iter().enumerate() {
                if !frames[..i].contains(f) {
                    slow[f.index()].total += sample.weight;
                }
            }
            slow[frames.last().unwrap().index()].own += sample.weight;
        }
        assert_eq!(direct, slow);
        let listed = costs.functions();
        assert!(listed.iter().all(|f| costs.function(*f).total != 0));
        let costed = direct.iter().filter(|cost| cost.total != 0).count();
        assert_eq!(listed.len(), costed);
    }
}

#[test]
fn a_stretch_without_length_holds_nothing() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Intervals, Unit::Time)).unwrap();
    b.interval(t, 0..10, path).unwrap();
    let p = b.finish().unwrap();
    let selection = Selection::track(&p, t);
    let held = selection.held(&(5..5));
    assert_eq!((held.samples, held.weight), (0, 0));
    let held = selection.held(&(5..6));
    assert_eq!((held.samples, held.weight), (1, 1));
}

#[test]
fn the_time_of_a_span_name_on_many_tracks_stops_at_the_largest_number() {
    let mut b = Builder::new("test");
    let paint = b.symbol(sym("paint")).unwrap();
    for name in ["a", "b", "c"] {
        let t = b.track(track(name, Kind::Intervals, Unit::Time)).unwrap();
        b.span(t, 0..u64::MAX / 2, paint, None).unwrap();
    }
    let p = b.finish().unwrap();
    let names = evp_analysis::spans::names(&p);
    assert_eq!((names[0].occurrences, names[0].ticks), (3, u64::MAX));
}

#[test]
fn windows_outside_add_up_over_every_narrowing() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Time)).unwrap();
    for at in 0..100 {
        b.point(t, at, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    // one window past the end of the clock.
    let once = Selection::track(&p, t).within(&[0..10, 200..210]).unwrap();
    assert_eq!(once.coverage().outside, 1);
    // and then one that the first narrowing left out.
    let twice = once.within(&[0..5, 50..60]).unwrap();
    let kept = twice.windows();
    assert_eq!((kept.len(), kept[0].clone()), (1, 0..5));
    assert_eq!(twice.coverage().outside, 2);
}

#[test]
fn functions_of_one_name_go_by_their_module() {
    let mut b = Builder::new("test");
    // stored in the other order than their modules sort.
    let late = b.symbol(sym("f").module("zlib")).unwrap();
    let early = b.symbol(sym("f").module("app")).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Samples)).unwrap();
    for symbol in [late, early] {
        let path = b.path(&[symbol]).unwrap();
        b.add(t, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    let costs = Costs::of(&Selection::track(&p, t));
    assert_eq!(costs.functions_by(&p, Sort::Name), [early, late]);
    assert_eq!(
        costs.function_prefix(&p, Sort::Name, costs.functions(), 1),
        [early]
    );
}

#[test]
fn a_selection_prints_what_was_selected_and_not_the_recording() {
    let mut b = Builder::new("test");
    let t = b.track(track("t", Kind::Points, Unit::Time)).unwrap();
    let mut path = PathId::ROOT;
    for i in 0..5000u32 {
        let f = b.symbol(sym(&format!("f{}", i % 300))).unwrap();
        path = if i % 50 == 0 {
            b.path(&[f]).unwrap()
        } else {
            b.push(path, f).unwrap()
        };
        b.point(t, u64::from(i), 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    let selection = Selection::track(&p, t)
        .within(&[10..20, 40..50])
        .unwrap()
        .focus(|symbol| &*symbol.name == "f7");
    assert_eq!(
        format!("{selection:?}"),
        "Selection { tracks: [TrackId(0)], range: 0..5000, windows: Some(2), outside: 0, \
         filtered: true, .. }"
    );
}

#[test]
fn normalized_windows_match_reference_for_first_and_repeated_narrowing() {
    // An independent, intentionally simple reference keeps touching
    // windows distinct and counts outside normalized windows, not inputs.
    fn reference(windows: &[Range<u64>], bounds: &[Range<u64>]) -> (Vec<Range<u64>>, usize) {
        let mut sorted: Vec<_> = windows.iter().filter(|w| !w.is_empty()).cloned().collect();
        sorted.sort_by_key(|w| (w.start, w.end));
        let mut normalized: Vec<Range<u64>> = Vec::new();
        for window in sorted {
            match normalized.last_mut() {
                Some(last) if window.start < last.end => last.end = last.end.max(window.end),
                _ => normalized.push(window),
            }
        }
        let mut out = Vec::new();
        let mut outside = 0;
        for window in normalized {
            let before = out.len();
            for bound in bounds {
                let overlap = window.start.max(bound.start)..window.end.min(bound.end);
                if !overlap.is_empty() {
                    out.push(overlap);
                }
            }
            outside += usize::from(before == out.len());
        }
        (out, outside)
    }
    fn assert_full_coverage(selection: &Selection<'_>, outside: usize) {
        let ticks = selection.windows().iter().map(|w| w.end - w.start).sum();
        assert_eq!(
            selection.coverage(),
            evp_analysis::Coverage {
                windows: selection.windows().len(),
                ticks,
                sampled: selection.windows().len(),
                samples: 1,
                weight: ticks,
                outside,
                ..Default::default()
            }
        );
    }
    let mut builder = Builder::new("test");
    let symbol = builder.symbol(sym("f")).unwrap();
    let path = builder.path(&[symbol]).unwrap();
    let track = builder
        .track(TrackSpec::new("work", Kind::Intervals, Unit::Time))
        .unwrap();
    builder.interval(track, 0..1000, path).unwrap();
    let profile = builder.finish().unwrap();
    let mut seed = 17u64;
    let mut random = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        seed >> 32
    };
    for n in [0, 1, 2, 16, 64, 512] {
        for _ in 0..60 {
            let mut windows = Vec::new();
            for _ in 0..n {
                let start = random() % 1800;
                let end = if random() % 4 == 0 {
                    start.saturating_sub(1)
                } else {
                    start + random() % 30
                };
                windows.push(start..end);
            }
            // Include duplicates and exact adjacency; random intervals are often outside.
            windows.extend([25..30, 30..35, 25..30, 1600..1610]);
            let scope = Selection::new(&profile, &[track], Some(20..700)).unwrap();
            let (expected, outside) = reference(&windows, scope.windows());
            let once = scope.within(&windows).unwrap();
            assert_eq!(once.windows(), expected);
            assert_full_coverage(&once, outside);
            let mut second: Vec<_> = (0..n)
                .map(|_| {
                    let start = random() % 1500;
                    start..start + random() % 35
                })
                .collect();
            second.extend([25..26, 34..35, 1600..1610]);
            let (expected_twice, outside_twice) = reference(&second, &expected);
            let twice = once.within(&second).unwrap();
            assert_eq!(twice.windows(), expected_twice);
            assert_full_coverage(&twice, outside + outside_twice);
        }
    }
}

#[test]
fn initial_narrowing_errors_and_exact_scope_boundaries() {
    let mut b = Builder::new("test");
    let symbol = b.symbol(sym("f")).unwrap();
    let path = b.path(&[symbol]).unwrap();
    let track = b
        .track(TrackSpec::new("work", Kind::Intervals, Unit::Time))
        .unwrap();
    b.interval(track, 0..1000, path).unwrap();
    let p = b.finish().unwrap();
    let ranged = || Selection::new(&p, &[track], Some(20..700)).unwrap();
    for windows in [
        vec![],
        vec![5..5, 40..40],
        vec![0..20, 700..701, 2000..u64::MAX],
    ] {
        assert_eq!(
            ranged().within(&windows).unwrap_err(),
            SelectError::NoWindow
        );
    }
    let wanted = [10..20, 19..21, 20..21, 699..700, 699..701, 700..710];
    let clipped = ranged().within(&wanted).unwrap();
    assert_eq!(clipped.windows(), [20..21, 699..700]);
    assert_eq!(clipped.coverage().outside, 0);
    let touching = ranged()
        .within(&[0..20, 20..40, 40..700, 700..701])
        .unwrap();
    assert_eq!(touching.windows(), [20..40, 40..700]);
    assert_eq!(touching.coverage().outside, 2);
    let unlimited = Selection::track(&p, track)
        .within(std::slice::from_ref(&(0..u64::MAX)))
        .unwrap();
    assert_eq!(unlimited.windows(), std::slice::from_ref(&(0..1000)));
    assert_eq!(unlimited.coverage().weight, 1000);
}

#[test]
fn ordered_runs_and_mark_only_clock_have_the_same_windows() {
    let mut b = Builder::new("test");
    let symbol = b.symbol(sym("f")).unwrap();
    let path = b.path(&[symbol]).unwrap();
    let track = b
        .track(TrackSpec::new("work", Kind::Intervals, Unit::Time))
        .unwrap();
    b.interval(track, 0..1000, path).unwrap();
    let p = b.finish().unwrap();
    let expected: Vec<_> = (0..128).map(|i| i * 4..i * 4 + 2).collect();
    let two_runs: Vec<_> = expected
        .iter()
        .step_by(2)
        .chain(expected.iter().skip(1).step_by(2))
        .cloned()
        .collect();
    let reverse: Vec<_> = expected.iter().rev().cloned().collect();
    for windows in [&expected, &two_runs, &reverse] {
        let selected = Selection::track(&p, track).within(windows).unwrap();
        assert_eq!(selected.windows(), expected);
        assert_eq!(selected.coverage().weight, 256);
        assert_eq!(selected.coverage().outside, 0);
    }

    let mut b = Builder::new("test");
    let mark = b.symbol(sym("mark")).unwrap();
    let marks = b
        .track(TrackSpec::new("marks", Kind::Points, Unit::Samples))
        .unwrap();
    b.mark(marks, 0, mark).unwrap();
    let p = b.finish().unwrap();
    let whole = Selection::track(&p, marks);
    assert_eq!(whole.range(), &(0..1));
    let selected = whole.within(std::slice::from_ref(&(0..2))).unwrap();
    assert_eq!(selected.windows(), std::slice::from_ref(&(0..1)));
    assert_eq!(selected.coverage().samples, 0);
    assert_eq!(selected.coverage().outside, 0);
}

#[test]
fn large_track_validation_keeps_order_and_first_error() {
    let make = |n: u64, special| {
        let mut b = Builder::new("test");
        let f = b.symbol(sym("f")).unwrap();
        let path = b.path(&[f]).unwrap();
        for i in 0..n {
            let id = b
                .track(track(&i.to_string(), Kind::Points, Unit::Samples))
                .unwrap();
            b.point(id, i, 1, path).unwrap();
        }
        if special {
            let huge = b.track(track("huge", Kind::Points, Unit::Samples)).unwrap();
            b.point(huge, 0, u64::MAX, path).unwrap();
            let other = b
                .track(track("other", Kind::Aggregate, Unit::Count))
                .unwrap();
            b.add(other, 1, path).unwrap();
        }
        b.finish().unwrap()
    };
    let p = make(600, true);
    let all = ids(&p);
    let stranger = make(604, false).track_ids().last().unwrap();
    for n in [127, 128, 255, 256, 257, 600] {
        let chosen: Vec<_> = all[..n].iter().rev().copied().collect();
        let got = Selection::new(&p, &chosen, None).unwrap();
        assert_eq!(got.track_ids(), chosen);
        assert_eq!(Costs::of(&got).total(), n as u64);
        for duplicate_at in [1, n - 1] {
            let mut repeated = chosen.clone();
            repeated[duplicate_at] = repeated[0];
            assert_eq!(
                Selection::new(&p, &repeated, None).unwrap_err(),
                SelectError::Repeated {
                    index: chosen[0].index()
                }
            );
        }
    }
    let chosen = all[..600].to_vec();
    for pos in [0, 1, 127, 128, 129, 255, 599] {
        let mut bad = chosen.clone();
        bad[pos] = stranger;
        assert_eq!(
            Selection::new(&p, &bad, None).unwrap_err(),
            SelectError::UnknownTrack {
                index: 603,
                count: 602
            }
        );
        if pos != 0 {
            bad[pos] = all[0];
            assert_eq!(
                Selection::new(&p, &bad, None).unwrap_err(),
                SelectError::Repeated { index: 0 }
            );
            bad[pos] = all[600];
            assert_eq!(
                Selection::new(&p, &bad, None).unwrap_err(),
                SelectError::Overflow
            );
            bad[pos] = all[601];
            assert_eq!(
                Selection::new(&p, &bad, None).unwrap_err(),
                SelectError::Incompatible {
                    first: 0,
                    other: 601
                }
            );
        }
    }
    // Both sightings are after the lazy prefix initialization. In
    // particular the second sighting must consult the bit inserted
    // by the first, not just those initialized from the prefix.
    for (first_pos, second_pos) in [(128, 129), (191, 192), (511, 599)] {
        let mut repeated = chosen.clone();
        repeated[second_pos] = repeated[first_pos];
        assert_eq!(
            Selection::new(&p, &repeated, None).unwrap_err(),
            SelectError::Repeated { index: first_pos }
        );
    }
    let mut multiple = chosen;
    multiple[130] = all[601];
    multiple[150] = stranger;
    multiple[160] = all[0];
    assert_eq!(
        Selection::new(&p, &multiple, None).unwrap_err(),
        SelectError::Incompatible {
            first: 0,
            other: 601
        }
    );
}

#[test]
fn span_names_index_is_first_seen_and_shared_across_symbol_identities() {
    let mut builder = Builder::new("names");
    let later = builder.symbol(sym("later")).unwrap();
    let paint_a = builder.symbol(sym("paint").module("a")).unwrap();
    let paint_b = builder.symbol(sym("paint").module("b")).unwrap();
    let sample = builder.symbol(sym("sample")).unwrap();
    let sampled = builder
        .track(track("samples", Kind::Points, Unit::Time))
        .unwrap();
    let first = builder
        .track(track("first", Kind::Intervals, Unit::Time))
        .unwrap();
    let middle = builder
        .track(track("middle", Kind::Points, Unit::Time))
        .unwrap();
    let second = builder
        .track(track("second", Kind::Intervals, Unit::Time))
        .unwrap();
    let path = builder.path(&[sample]).unwrap();
    builder.point(sampled, 0, 1, path).unwrap();
    builder.span(first, 0..10, paint_a, None).unwrap();
    builder.span(first, 2..4, paint_b, None).unwrap();
    builder.span(first, 12..17, later, None).unwrap();
    builder.point(middle, 1, 1, path).unwrap();
    builder.span(second, 0..3, paint_b, None).unwrap();
    builder.span(second, 4..7, paint_a, None).unwrap();
    let profile = builder.finish().unwrap();
    let names = evp_analysis::spans::names(&profile);
    assert_eq!(names.len(), 2);
    assert_eq!(names[0].name, "paint");
    assert_eq!(names[0].tracks, [first, second]);
    assert_eq!(
        (
            names[0].occurrences,
            names[0].ticks,
            names[0].shortest,
            names[0].longest
        ),
        (3, 16, 3, 10)
    );
    assert_eq!(names[1].name, "later");
    assert_eq!(names[1].tracks, [first]);
    assert_eq!(
        (
            names[1].occurrences,
            names[1].ticks,
            names[1].shortest,
            names[1].longest
        ),
        (1, 5, 5, 5)
    );
    let tracks: Vec<_> = profile.track_ids().collect();
    for name in names {
        let occurrences = evp_analysis::spans::occurrences(&profile, &tracks, name.name);
        assert_eq!(name.occurrences, occurrences.len());
        assert_eq!(
            name.ticks,
            occurrences
                .iter()
                .map(evp_analysis::spans::Occurrence::ticks)
                .sum::<u64>()
        );
    }
}
