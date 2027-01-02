//! Building a profile: symbols, paths, tracks, the clock and limits.
// fixtures name a builder, a track, a profile and symbols with one letter.
#![allow(clippy::many_single_char_names)]

use evp_model::{
    BuildError, Builder, Kind, Limit, Limits, PathId, SymbolRef, ThreadCpu, TrackSpec, Unit,
};

fn sym(name: &str) -> SymbolRef<'_> {
    SymbolRef::new(name)
}

fn limit<T>(limit: Limit, max: u64) -> Result<T, BuildError> {
    Err(BuildError::Limit { limit, max })
}

fn track(name: &str, kind: Kind, unit: Unit) -> TrackSpec<'_> {
    TrackSpec::new(name, kind, unit)
}

#[test]
fn every_field_identifies_a_symbol() {
    let mut b = Builder::new("test");
    let plain = b.symbol(sym("visit")).unwrap();
    let variants = [
        sym("visit").module("app"),
        sym("visit").file("tree.rs", 0),
        sym("visit").file("tree.rs", 19),
        sym("visit").module("app").file("tree.rs", 19),
    ];
    let mut ids = vec![plain];
    for variant in variants {
        let id = b.symbol(variant).unwrap();
        assert!(!ids.contains(&id), "{variant:?}");
        assert_eq!(b.symbol(variant).unwrap(), id);
        ids.push(id);
    }
    assert_eq!(b.symbol(sym("visit")).unwrap(), plain);
}

#[test]
fn a_name_is_required_and_the_rest_may_be_unknown() {
    let mut b = Builder::new("test");
    for name in ["", " ", "\t\n"] {
        assert_eq!(b.symbol(sym(name)), Err(BuildError::EmptyName));
    }
    let id = b.symbol(sym("f")).unwrap();
    let path = b.path(&[id]).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, path).unwrap();
    let p = b.finish().unwrap();
    let symbol = p.symbol(id);
    assert_eq!(
        (&*symbol.name, &*symbol.module, &*symbol.file, symbol.line),
        ("f", "", "", 0)
    );
}

#[test]
fn a_discriminator_separates_equal_symbols_within_one_import() {
    let mut b = Builder::new("test");
    let a = b.symbol_in(sym("run").file("main.rs", 1), Some(1)).unwrap();
    let z = b.symbol_in(sym("run").file("main.rs", 1), Some(2)).unwrap();
    let none = b.symbol(sym("run").file("main.rs", 1)).unwrap();
    assert_ne!(a, z);
    assert_ne!(a, none);
    assert_eq!(
        b.symbol_in(sym("run").file("main.rs", 1), Some(2)).unwrap(),
        z
    );
}

#[test]
fn paths_are_interned_and_keep_recursion() {
    let mut b = Builder::new("test");
    let a = b.symbol(sym("a")).unwrap();
    let z = b.symbol(sym("z")).unwrap();
    let aa = b.path(&[a, a]).unwrap();
    let one = b.path(&[a]).unwrap();
    assert_ne!(aa, one);
    assert!(aa > one);
    assert_eq!(b.push(one, a).unwrap(), aa);
    assert_eq!(b.path(&[a, a]).unwrap(), aa);
    let az = b.path(&[a, z]).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, aa).unwrap();
    b.add(t, 1, az).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.frames(aa), [a, a]);
    assert_eq!(p.frames(az), [a, z]);
    assert_eq!(p.callers(az).collect::<Vec<_>>(), [z, a]);
    assert_eq!(
        (p.depth(PathId::ROOT), p.depth(one), p.depth(aa)),
        (0, 1, 2)
    );
    assert_eq!(p.parent(aa), one);
    assert_eq!(p.parent(one), PathId::ROOT);
    assert_eq!(p.leaf(PathId::ROOT), None);
    assert_eq!(p.frames(PathId::ROOT), []);
}

#[test]
fn path_depth_is_limited() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let deepest = b.path(&[f; 1024]).unwrap();
    assert_eq!(
        b.push(deepest, f),
        Err(BuildError::Limit {
            limit: Limit::Depth,
            max: 1024
        })
    );
}

#[test]
fn unknown_ids_are_refused() {
    let mut other = Builder::new("other");
    for name in ["a", "b", "c"] {
        other.symbol(sym(name)).unwrap();
    }
    let stranger = other.symbol(sym("d")).unwrap();
    let ab = {
        let a = other.symbol(sym("a")).unwrap();
        let b = other.symbol(sym("b")).unwrap();
        other.path(&[a, b]).unwrap()
    };
    let foreign_track = {
        other
            .track(track("0", Kind::Points, Unit::Samples))
            .unwrap();
        other
            .track(track("1", Kind::Points, Unit::Samples))
            .unwrap()
    };
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Samples)).unwrap();
    assert_eq!(
        b.push(PathId::ROOT, stranger),
        Err(BuildError::Unknown("symbol"))
    );
    assert_eq!(b.push(ab, f), Err(BuildError::Unknown("call path")));
    assert_eq!(b.point(t, 0, 1, ab), Err(BuildError::Unknown("call path")));
    assert_eq!(
        b.point(foreign_track, 0, 1, path),
        Err(BuildError::Unknown("track"))
    );
    assert_eq!(b.mark(t, 0, stranger), Err(BuildError::Unknown("symbol")));
    assert_eq!(
        b.mark(foreign_track, 0, f),
        Err(BuildError::Unknown("track"))
    );
}

#[test]
fn intervals_measure_time_and_tracks_have_names() {
    let mut b = Builder::new("test");
    for unit in [Unit::Samples, Unit::Bytes, Unit::Count] {
        assert_eq!(
            b.track(track("t", Kind::Intervals, unit)),
            Err(BuildError::IntervalsNeedTime)
        );
    }
    assert_eq!(
        b.track(track(" ", Kind::Points, Unit::Time)),
        Err(BuildError::EmptyName)
    );
}

#[test]
fn a_track_keeps_what_the_format_says_about_its_thread() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let spec = track("worker", Kind::Points, Unit::Samples)
        .event("cycles:u")
        .thread(Some(7), Some(9))
        .process("app");
    let t = b.track(spec).unwrap();
    b.point(t, 0, 1, path).unwrap();
    let p = b.finish().unwrap();
    let t = &p.tracks()[0];
    assert_eq!(t.name(), "worker");
    assert_eq!(t.event(), Some("cycles:u"));
    assert_eq!((t.thread().pid, t.thread().tid), (Some(7), Some(9)));
    assert_eq!(&*t.thread().process, "app");
}

#[test]
fn samples_need_a_path_a_weight_and_a_total_that_fits() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let count = b.track(track("n", Kind::Aggregate, Unit::Count)).unwrap();
    let spans = b.track(track("t", Kind::Intervals, Unit::Time)).unwrap();
    assert_eq!(b.add(count, 1, PathId::ROOT), Err(BuildError::NoPath));
    assert_eq!(b.add(count, 0, path), Err(BuildError::NoWeight));
    assert_eq!(b.interval(spans, 1..1, path), Err(BuildError::NoWeight));
    #[allow(clippy::reversed_empty_ranges)]
    let reversed = 2..1;
    assert_eq!(b.interval(spans, reversed, path), Err(BuildError::Reversed));
    assert_eq!(
        b.interval(count, 0..1, path),
        Err(BuildError::WrongKind {
            track: Kind::Aggregate,
            sample: Kind::Intervals
        })
    );
    b.add(count, u64::MAX, path).unwrap();
    assert_eq!(b.add(count, 1, path), Err(BuildError::TotalOverflow));
}

#[test]
fn marks_need_a_clock() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let folded = b.track(track("n", Kind::Aggregate, Unit::Count)).unwrap();
    assert_eq!(b.mark(folded, 0, f), Err(BuildError::MarkWithoutClock));
}

#[test]
fn thread_cpu_deltas_move_with_their_samples() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Samples)).unwrap();
    for (at, weight) in [(30, 3), (10, 1), (20, 2), (10, 4)] {
        b.point(t, at, weight, path).unwrap();
    }
    let cpu = ThreadCpu {
        deltas_ns: vec![Some(300), None, Some(0), Some(400)],
        raw_ns: 900,
        missing: 1,
    };
    b.thread_cpu(t, cpu.clone()).unwrap();
    assert!(matches!(
        b.thread_cpu(t, cpu.clone()),
        Err(BuildError::ThreadCpu(_))
    ));
    let folded = b.track(track("n", Kind::Aggregate, Unit::Count)).unwrap();
    assert!(matches!(
        b.thread_cpu(folded, cpu),
        Err(BuildError::ThreadCpu(_))
    ));
    let p = b.finish().unwrap();
    let t = &p.tracks()[0];
    let weights: Vec<_> = t.samples().iter().map(|s| s.weight).collect();
    assert_eq!(weights, [1, 4, 2, 3]);
    let cpu = t.cpu().unwrap();
    assert_eq!(cpu.deltas_ns, [None, Some(400), Some(0), Some(300)]);
    assert_eq!(
        (cpu.attributed_ns(), cpu.raw_ns, cpu.missing),
        (700, 900, 1)
    );
}

#[test]
fn a_delta_column_must_match_its_samples() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Samples)).unwrap();
    b.point(t, 0, 1, path).unwrap();
    b.thread_cpu(t, ThreadCpu::default()).unwrap();
    assert!(matches!(b.finish(), Err(BuildError::ThreadCpu(_))));
}

#[test]
fn empty_tracks_are_dropped_and_an_empty_profile_is_an_error() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    b.track(track("empty", Kind::Points, Unit::Samples))
        .unwrap();
    let marks = b
        .track(track("marks", Kind::Points, Unit::Samples))
        .unwrap();
    let used = b
        .track(track("used", Kind::Aggregate, Unit::Count))
        .unwrap();
    b.mark(marks, 5, f).unwrap();
    b.add(used, 1, path).unwrap();
    let p = b.finish().unwrap();
    let names: Vec<_> = p.tracks().iter().map(evp_model::Track::name).collect();
    assert_eq!(names, ["marks", "used"]);

    let mut b = Builder::new("test");
    b.track(track("empty", Kind::Points, Unit::Samples))
        .unwrap();
    assert_eq!(b.finish().unwrap_err(), BuildError::Empty);
}

#[test]
fn timed_tracks_share_a_rebased_clock() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let cpu = b.track(track("cpu", Kind::Points, Unit::Samples)).unwrap();
    let work = b.track(track("work", Kind::Intervals, Unit::Time)).unwrap();
    let bytes = b
        .track(track("bytes", Kind::Aggregate, Unit::Bytes))
        .unwrap();
    let marks = b
        .track(track("marks", Kind::Points, Unit::Samples))
        .unwrap();
    let base = u64::MAX - 42;
    b.point(cpu, base + 7, 2, path).unwrap();
    b.point(cpu, base + 3, 1, path).unwrap();
    b.interval(work, base + 6..base + 20, path).unwrap();
    b.interval(work, base + 1..base + 6, path).unwrap();
    b.add(bytes, 8, path).unwrap();
    b.add(bytes, 5, path).unwrap();
    b.mark(marks, base, f).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.origin(), i128::from(base));
    assert_eq!(p.duration(), 20);
    let [cpu, work, bytes, marks] = p.tracks() else {
        panic!()
    };
    assert_eq!(cpu.samples()[0].at, 3);
    assert_eq!(cpu.total(), 3);
    assert_eq!(work.samples()[0].at, 1);
    assert_eq!(work.total(), 19);
    // an aggregate is positioned by the weight before it.
    assert_eq!(bytes.samples()[1].at, 8);
    assert_eq!(bytes.total(), 13);
    assert_eq!(marks.marks()[0].at, 0);
    assert_eq!(p.domain(cpu), 0..20);
    assert_eq!(p.domain(work), 0..20);
    assert_eq!(p.domain(bytes), 0..13);
}

#[test]
fn equal_positions_keep_input_order() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Samples)).unwrap();
    for (at, weight) in [(5, 1), (2, 2), (5, 3), (2, 4), (5, 5)] {
        b.point(t, at, weight, path).unwrap();
    }
    b.mark(t, 9, f).unwrap();
    b.mark(t, 4, f).unwrap();
    let p = b.finish().unwrap();
    let t = &p.tracks()[0];
    let rows: Vec<_> = t.samples().iter().map(|s| (s.at, s.weight)).collect();
    assert_eq!(rows, [(0, 2), (0, 4), (3, 1), (3, 3), (3, 5)]);
    assert_eq!(t.marks().iter().map(|m| m.at).collect::<Vec<_>>(), [2, 7]);
}

#[test]
fn a_declared_tick_extends_the_clock_without_a_cost() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Time)).unwrap();
    b.clock(100);
    b.clock(180);
    b.clock(90);
    b.point(t, 103, 500, path).unwrap();
    b.point(t, 140, 300, path).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.origin(), 90);
    assert_eq!(p.duration(), 91);
    assert_eq!(p.tracks()[0].extent(), 13..51);
    assert_eq!(p.tracks()[0].total(), 800);
}

#[test]
fn intervals_on_one_track_do_not_overlap() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b
        .track(track("spans", Kind::Intervals, Unit::Time))
        .unwrap();
    b.interval(t, 14..22, path).unwrap();
    b.interval(t, 21..23, path).unwrap();
    assert_eq!(
        b.finish().unwrap_err(),
        BuildError::Overlap {
            track: "spans".into(),
            at: 7
        }
    );
}

#[test]
fn a_message_holds_the_start_of_a_long_track_name() {
    // a name is text of the recording, and may be as long as a label.
    let long = "é".repeat(30_000);
    let short = format!("{}...", "é".repeat(80));
    for (error, expected) in [
        (
            BuildError::Overlap {
                track: long.clone(),
                at: 7,
            },
            format!("intervals overlap on track \"{short}\" at 7 ns from its start"),
        ),
        (
            BuildError::Crossing {
                track: long.clone(),
                at: 7,
            },
            format!("a span that starts at 7 ns crosses the one around it on track \"{short}\""),
        ),
        (
            BuildError::SpansAndSamples {
                track: long.clone(),
            },
            format!("track \"{short}\" was given spans and samples"),
        ),
    ] {
        assert_eq!(error.to_string(), expected);
    }
    // a name of 80 characters is whole.
    let whole = BuildError::SpansAndSamples {
        track: "n".repeat(80),
    };
    assert_eq!(
        whole.to_string(),
        format!("track \"{}\" was given spans and samples", "n".repeat(80))
    );
}

#[test]
fn touching_intervals_are_not_an_overlap() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b
        .track(track("spans", Kind::Intervals, Unit::Time))
        .unwrap();
    b.interval(t, 4..12, path).unwrap();
    b.interval(t, 12..13, path).unwrap();
    assert_eq!(b.finish().unwrap().duration(), 9);
}

#[test]
fn the_last_tick_is_a_valid_origin_but_not_a_valid_offset() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Samples)).unwrap();
    b.point(t, u64::MAX, 1, path).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.origin(), i128::from(u64::MAX));
    assert_eq!(p.domain(&p.tracks()[0]), 0..1);

    for mark in [false, true] {
        let mut b = Builder::new("test");
        let f = b.symbol(sym("f")).unwrap();
        let path = b.path(&[f]).unwrap();
        let t = b.track(track("t", Kind::Points, Unit::Samples)).unwrap();
        b.point(t, 0, 1, path).unwrap();
        if mark {
            b.mark(t, u64::MAX, f).unwrap();
        } else {
            b.point(t, u64::MAX, 1, path).unwrap();
        }
        assert_eq!(b.finish().unwrap_err(), BuildError::ClockOverflow);
    }

    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Samples)).unwrap();
    b.point(t, 0, 1, path).unwrap();
    b.clock(u64::MAX);
    assert_eq!(b.finish().unwrap_err(), BuildError::ClockOverflow);
}

#[test]
fn each_table_has_a_ceiling_that_names_itself() {
    let limits = Limits {
        records: 3,
        spans: 2,
        symbols: 2,
        paths: 3,
        depth: 2,
        tracks: 2,
        label_bytes: 8,
        text_bytes: 20,
    };
    let mut b = Builder::with_limits("test", limits);
    assert_eq!(b.symbol(sym("123456789")), limit(Limit::LabelBytes, 8));
    assert_eq!(
        b.symbol(sym("1234").module("56").file("789", 1)),
        limit(Limit::LabelBytes, 8)
    );
    let a = b.symbol(sym("aaaa")).unwrap();
    let z = b.symbol(sym("zzzz")).unwrap();
    assert_eq!(b.symbol(sym("c")), limit(Limit::Symbols, 2));
    assert_eq!(b.symbol(sym("aaaa")), Ok(a));
    let az = b.path(&[a, z]).unwrap();
    assert_eq!(b.push(az, a), limit(Limit::Depth, 2));
    let za = b.push(PathId::ROOT, z).unwrap();
    assert_eq!(b.push(za, a), limit(Limit::Paths, 3));
    let t = b
        .track(track("12345678", Kind::Points, Unit::Samples))
        .unwrap();
    assert_eq!(
        b.track(track("123456789", Kind::Points, Unit::Samples)),
        limit(Limit::LabelBytes, 8)
    );
    // 8 bytes of symbols and 8 of track names are spent. 4 are left.
    assert_eq!(
        b.track(track("12345", Kind::Points, Unit::Samples)),
        limit(Limit::TextBytes, 20)
    );
    b.track(track("1234", Kind::Points, Unit::Samples)).unwrap();
    assert_eq!(
        b.track(track("x", Kind::Points, Unit::Samples)),
        limit(Limit::Tracks, 2)
    );
    b.point(t, 0, 1, az).unwrap();
    b.mark(t, 0, a).unwrap();
    b.point(t, 1, 1, az).unwrap();
    assert_eq!(b.point(t, 2, 1, az), limit(Limit::Records, 3));
    assert_eq!(b.mark(t, 2, a), limit(Limit::Records, 3));
    assert_eq!(
        BuildError::Limit {
            limit: Limit::Records,
            max: 3
        }
        .to_string(),
        "the recording exceeds 3 samples and marks"
    );
}

#[test]
fn notes_past_the_limit_are_dropped() {
    let mut b = Builder::new("test");
    let f = b.symbol(sym("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, path).unwrap();
    b.note("x".repeat(4097));
    for i in 0..40 {
        b.note(format!("note {i}"));
    }
    let p = b.finish().unwrap();
    assert_eq!(p.notes().len(), 32);
    assert_eq!(p.notes()[0], "note 0");
    assert_eq!(p.format(), "test");
}

#[test]
fn the_preferred_track_survives_dropped_neighbours() {
    let build = |prefer: usize| {
        let mut b = Builder::new("test");
        let f = b.symbol(sym("f")).unwrap();
        let path = b.path(&[f]).unwrap();
        let tracks = ["empty", "first", "hollow", "second"]
            .map(|name| b.track(track(name, Kind::Aggregate, Unit::Count)).unwrap());
        b.add(tracks[1], 1, path).unwrap();
        b.add(tracks[3], 1, path).unwrap();
        b.prefer(tracks[prefer]);
        let p = b.finish().unwrap();
        p.preferred().map(|id| p.track(id).name().to_owned())
    };
    assert_eq!(build(1).as_deref(), Some("first"));
    assert_eq!(build(3).as_deref(), Some("second"));
    assert_eq!(build(0), None);
    assert_eq!(build(2), None);
}

#[test]
fn a_search_from_window_to_window_finds_what_a_search_of_the_track_finds() {
    // a generator of numbers that is the same on every run.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % n
    };
    for round in 0..200 {
        let kind = if round % 2 == 0 {
            Kind::Points
        } else {
            Kind::Intervals
        };
        let mut b = Builder::new("test");
        let f = b.symbol(SymbolRef::new("f")).unwrap();
        let path = b.path(&[f]).unwrap();
        let t = b.track(TrackSpec::new("t", kind, Unit::Time)).unwrap();
        // samples with gaps, runs that touch, and marks among them.
        let mut at = below(5);
        for _ in 0..below(40) {
            let weight = 1 + below(6);
            match kind {
                Kind::Points => b.point(t, at, weight, path).unwrap(),
                _ => b.interval(t, at..at + weight, path).unwrap(),
            }
            if below(3) == 0 {
                b.mark(t, at, f).unwrap();
            }
            at += if kind == Kind::Points { 0 } else { weight } + below(4) * below(4);
        }
        b.mark(t, at + below(9), f).unwrap();
        let p = b.finish().unwrap();
        let track = &p.tracks()[0];
        // windows in order: apart, touching, without length, and past
        // the end of everything.
        let (mut samples_from, mut marks_from) = (0, 0);
        let mut start = below(4);
        for _ in 0..30 {
            let window = start..start + below(7);
            let found = track.samples_from(samples_from, &window);
            let whole = track.samples_in(&window);
            if whole.is_empty() {
                assert!(found.is_empty(), "{window:?}: {found:?}");
            } else {
                assert_eq!(found, whole, "{kind:?} {window:?}");
            }
            samples_from = found.start;
            let found = track.marks_from(marks_from, &window);
            let whole = track.marks_in(&window);
            if whole.is_empty() {
                assert!(found.is_empty(), "{window:?}: {found:?}");
            } else {
                assert_eq!(found, whole, "marks in {window:?}");
            }
            marks_from = found.end;
            start = window.end + below(3) * below(5);
        }
        // a start past the end of the track finds nothing and stays in it.
        let past = track.samples().len() + 7;
        assert!(track.samples_from(past, &(0..u64::MAX)).is_empty());
        assert!(track.marks_from(past, &(0..u64::MAX)).is_empty());
    }
}

#[test]
fn sampled_frame_identity_is_distinct_from_logical_symbol() {
    let mut b = Builder::new("experimental");
    let work = b.symbol(sym("work").module("app")).unwrap();
    let driver = b.symbol(sym("driver").module("app")).unwrap();
    let before = b.frame_id(driver, "", 0).unwrap();
    let plain = b.push_frame(PathId::ROOT, before).unwrap();

    let a = b.frame_id(work, "work.rs", 10).unwrap();
    let b_site = b.frame_id(work, "work.rs", 11).unwrap();
    assert_ne!(a, b_site);
    assert_eq!(a, b.frame_id(work, "work.rs", 10).unwrap());
    assert_eq!(plain, b.push_frame(PathId::ROOT, before).unwrap());
    let left = b.push_frame(plain, a).unwrap();
    let right = b.push_frame(plain, b_site).unwrap();
    let recurse = b.push_frame(left, b_site).unwrap();
    assert_ne!(left, right);

    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, recurse).unwrap();
    b.add(t, 1, right).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.symbols().len(), 2);
    for path in [left, right, recurse] {
        assert_eq!(p.leaf(path), Some(work));
    }
    assert_eq!(p.frame_location(left), Some(("work.rs", 10)));
    assert_eq!(p.frame_location(right), Some(("work.rs", 11)));
    assert_eq!(p.frame_location(plain), Some(("", 0)));
    assert!(p.frame(left).unwrap().outermost);
    assert!(!p.frame(recurse).unwrap().outermost);
}

#[test]
fn sampled_sites_preserve_definition_locations() {
    let mut b = Builder::new("mixed");
    let f = b.symbol(sym("f").file("f.rs", 7)).unwrap();
    let g = b.symbol(sym("g").file("g.rs", 3)).unwrap();
    let f_path = b.push(PathId::ROOT, f).unwrap();
    let observed = b.push_site(PathId::ROOT, g, "sample.rs", 9).unwrap();
    let unobserved = b.push(PathId::ROOT, g).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    for path in [f_path, observed, unobserved] {
        b.add(t, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    assert_eq!(p.frame_location(f_path), Some(("f.rs", 7)));
    assert_eq!(p.frame_location(observed), Some(("sample.rs", 9)));
    assert_eq!(p.frame_location(unobserved), Some(("g.rs", 3)));
}

#[test]
fn a_frame_at_another_line_has_the_same_function_and_file() {
    let mut b = Builder::with_limits(
        "limited",
        Limits {
            symbols: 4,
            text_bytes: 20,
            ..Limits::default()
        },
    );
    let f = b.symbol(sym("f").file("f.rs", 7)).unwrap();
    let plain = b.frame_id(f, "", 0).unwrap();
    // no frame has an observed file so far.
    assert!(matches!(
        b.frame_at_line(plain, 9, false),
        Err(BuildError::Unknown("frame"))
    ));
    let nine = b.frame_id(f, "sample.rs", 9).unwrap();
    assert_eq!(b.frame_at_line(nine, 9, false), Ok(nine));
    let ten = b.frame_at_line(nine, 10, false).unwrap();
    assert_eq!(b.frame_id(f, "sample.rs", 10), Ok(ten));
    let inlined = b.frame_at_line(ten, 9, true).unwrap();
    assert_eq!(b.frame_id_with_inline(f, "sample.rs", 9, true), Ok(inlined));
    // the same limit holds as for any other frame.
    assert_eq!(b.frame_at_line(nine, 11, false), limit(Limit::Symbols, 4));
    assert_eq!(b.frame_at_line(nine, 10, false), Ok(ten));
    let path = b.push_frame(PathId::ROOT, inlined).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, path).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.frame_location(path), Some(("sample.rs", 9)));
    assert!(p.site(p.frame_site(path).unwrap()).recorded_inlined);
}

#[test]
fn a_rejected_first_site_does_not_enable_the_table() {
    let mut b = Builder::with_limits(
        "limited",
        Limits {
            symbols: 1,
            ..Limits::default()
        },
    );
    let f = b.symbol(sym("f").file("f.rs", 7)).unwrap();
    let path = b.push(PathId::ROOT, f).unwrap();
    assert_eq!(b.frame_id(f, "sample.rs", 9), limit(Limit::Symbols, 1));
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, path).unwrap();
    let p = b.finish().unwrap();
    assert!(!p.has_sampled_sites());
    assert_eq!(p.frame_location(path), Some(("f.rs", 7)));
}

#[test]
fn rejected_site_paths_do_not_consume_frame_or_text_budgets() {
    let mut b = Builder::with_limits(
        "limited",
        Limits {
            symbols: 2,
            depth: 1,
            text_bytes: 6,
            ..Limits::default()
        },
    );
    let f = b.symbol(sym("f")).unwrap();
    let path = b.push(PathId::ROOT, f).unwrap();
    assert_eq!(b.push_site(path, f, "a.rs", 1), limit(Limit::Depth, 1));
    let observed = b.push_site(PathId::ROOT, f, "b.rs", 2).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, observed).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.frame_location(observed), Some(("b.rs", 2)));
}

#[test]
fn a_full_path_table_reuses_paths_without_charging_new_sites() {
    let mut b = Builder::with_limits(
        "limited",
        Limits {
            symbols: 2,
            paths: 1,
            ..Limits::default()
        },
    );
    let f = b.symbol(sym("f")).unwrap();
    let path = b.push(PathId::ROOT, f).unwrap();
    assert_eq!(
        b.push_site(PathId::ROOT, f, "a.rs", 1),
        limit(Limit::Paths, 1)
    );
    assert_eq!(b.push_site(PathId::ROOT, f, "", 0).unwrap(), path);
    b.frame_id(f, "b.rs", 2).unwrap();
}

#[test]
fn an_unused_seeded_frame_does_not_require_logical_path_projection() {
    let mut b = Builder::new("sampled");
    let f = b.symbol(sym("f")).unwrap();
    // Lazy activation reserves the previous identity frame even though
    // no path ever uses it.
    let observed = b.push_site(PathId::ROOT, f, "f.rs", 42).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, observed).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.site_count(), 2);
    assert!(!p.has_logical_aliases());
    assert_eq!(p.logical_path(observed).index(), observed.index());
}

#[test]
fn outermost_flags_agree_with_parent_walk_across_sites_and_deep_recursion() {
    for sites in [false, true] {
        let mut b = Builder::new("outermost");
        let symbols: Vec<_> = (0..130)
            .map(|i| b.symbol(sym(&format!("s{i}"))).unwrap())
            .collect();
        let mut paths = vec![PathId::ROOT];
        for i in 0..512 {
            let parent = if i % 5 == 0 {
                PathId::ROOT
            } else if i % 3 == 0 {
                paths[i / 2]
            } else {
                paths[i]
            };
            let symbol = symbols[[0, 63, 64, 65, 127, 128, 129][(i * 13) % 7]];
            let path = if sites {
                b.push_site(
                    parent,
                    symbol,
                    "sample.rs",
                    u32::try_from(i % 3 + 1).unwrap(),
                )
                .unwrap()
            } else {
                b.push(parent, symbol).unwrap()
            };
            paths.push(path);
        }
        let mut parent = PathId::ROOT;
        for i in 0..512 {
            parent = if sites {
                b.push_site(parent, symbols[64], "recursive.rs", i % 2 + 1)
                    .unwrap()
            } else {
                b.push(parent, symbols[64]).unwrap()
            };
            paths.push(parent);
        }
        let track = b
            .track(track("samples", Kind::Aggregate, Unit::Count))
            .unwrap();
        for &path in paths.iter().skip(1) {
            b.add(track, 1, path).unwrap();
        }
        let p = b.finish().unwrap();
        for id in p.path_ids() {
            let frame = p.frame(id).unwrap();
            let mut parent = frame.parent;
            let mut outermost = true;
            while let Some(above) = p.frame(parent) {
                if above.symbol == frame.symbol {
                    outermost = false;
                    break;
                }
                parent = above.parent;
            }
            assert_eq!(frame.outermost, outermost, "sites={sites} path={id:?}");
        }
    }
}

#[test]
fn outermost_flags_clear_only_when_the_first_logical_frame_leaves() {
    let mut b = Builder::new("nested aliases");
    let a = b.symbol(sym("a")).unwrap();
    let b_symbol = b.symbol(sym("b")).unwrap();
    let c = b.symbol(sym("c")).unwrap();
    let a_root = b.push_site(PathId::ROOT, a, "a.rs", 1).unwrap();
    let b_child = b.push_site(a_root, b_symbol, "b.rs", 1).unwrap();
    let a_nested = b.push_site(b_child, a, "alias.rs", 1).unwrap();
    let b_nested = b.push_site(a_nested, b_symbol, "other.rs", 1).unwrap();
    let a_sibling = b.push_site(a_root, a, "a.rs", 2).unwrap();
    let c_sibling = b.push(a_root, c).unwrap();
    let b_sibling = b.push(c_sibling, b_symbol).unwrap();
    let b_root = b.push(PathId::ROOT, b_symbol).unwrap();
    let a_child = b.push(b_root, a).unwrap();
    let cases = [
        (a_root, true),
        (b_child, true),
        (a_nested, false),
        (b_nested, false),
        (a_sibling, false),
        (c_sibling, true),
        (b_sibling, true),
        (b_root, true),
        (a_child, true),
    ];
    let track = b
        .track(track("samples", Kind::Aggregate, Unit::Count))
        .unwrap();
    for (path, _) in cases {
        b.add(track, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    for (path, expected) in cases {
        assert_eq!(p.frame(path).unwrap().outermost, expected, "{path:?}");
    }
}

#[test]
fn outermost_flags_for_marks_only_and_one_path() {
    for sample in [false, true] {
        let mut b = Builder::new("small");
        let symbol = b.symbol(sym("mark")).unwrap();
        let track = b.track(track("track", Kind::Points, Unit::Time)).unwrap();
        b.mark(track, 0, symbol).unwrap();
        if sample {
            let path = b.push(PathId::ROOT, symbol).unwrap();
            b.point(track, 0, 1, path).unwrap();
        }
        let p = b.finish().unwrap();
        assert_eq!(p.path_count(), if sample { 2 } else { 1 });
        assert!(p.frame(PathId::ROOT).is_none());
        for path in p.path_ids() {
            assert!(p.frame(path).unwrap().outermost);
        }
    }
}

#[test]
fn pprof_metadata_does_not_exceed_text_limits_or_extend_the_clock() {
    for (kind, unit, expected_kind, expected_unit) in [
        ("cpu", "time", Some("cpu"), None),
        ("longer", "ns", None, Some("ns")),
    ] {
        let mut b = Builder::with_limits(
            "pprof",
            Limits {
                label_bytes: 4,
                text_bytes: 5,
                ..Limits::default()
            },
        );
        let f = b.symbol(sym("f")).unwrap();
        let path = b.path(&[f]).unwrap();
        let t = b.track(track("t", Kind::Aggregate, Unit::Time)).unwrap();
        b.add(t, 1, path).unwrap();
        b.pprof_metadata(Some(-42), 50, 10, kind, unit);
        let profile = b.finish().unwrap();
        let metadata = profile.pprof().unwrap();
        assert_eq!(metadata.capture_time_unix_ns, Some(-42));
        assert_eq!(metadata.capture_duration_ns, Some(50));
        assert_eq!(metadata.period, Some(10));
        assert_eq!(metadata.period_type.as_deref(), expected_kind);
        assert_eq!(metadata.period_unit.as_deref(), expected_unit);
        assert_eq!(profile.duration(), 0);
        assert_eq!(profile.track(t).total(), 1);
    }
}

#[test]
fn go_mark_context_is_bounded_and_stays_attached_during_normalization() {
    let mut b = Builder::with_limits(
        "go",
        Limits {
            records: 2,
            ..Limits::default()
        },
    );
    let symbol = b.symbol(SymbolRef::new("phase")).unwrap();
    let track = b
        .track(TrackSpec::new("go", Kind::Intervals, Unit::Time))
        .unwrap();
    let late = b.go_task_mark(20, symbol, u64::MAX).unwrap();
    let early = b.go_task_mark(10, symbol, 0).unwrap();
    assert_eq!(b.go_task_mark(30, symbol, 3), limit(Limit::Records, 2));
    b.mark_value(track, late).unwrap();
    b.mark_value(track, early).unwrap();
    let p = b.finish().unwrap();
    let marks = p.tracks()[0].marks();
    assert_eq!(marks[0].at, 0);
    assert_eq!(p.go_mark_task_id(&marks[0]), Some(&0));
    assert_eq!(marks[1].at, 10);
    assert_eq!(p.go_mark_task_id(&marks[1]), Some(&u64::MAX));

    let mut b = Builder::new("ordinary");
    let symbol = b.symbol(SymbolRef::new("mark")).unwrap();
    let track = b
        .track(TrackSpec::new("clock", Kind::Intervals, Unit::Time))
        .unwrap();
    b.mark(track, 1, symbol).unwrap();
    assert_eq!(
        b.mark_value(track, late),
        Err(BuildError::Unknown("mark task"))
    );
    let p = b.finish().unwrap();
    assert_eq!(p.go_mark_task_id(&p.tracks()[0].marks()[0]), None);
}

#[test]
fn a_clock_that_starts_below_zero_keeps_its_origin() {
    let mut b = Builder::new("test");
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b
        .track(TrackSpec::new("t", Kind::Points, Unit::Time))
        .unwrap();
    b.clock_base(-100);
    b.point(t, 30, 1, path).unwrap();
    let p = b.finish().unwrap();
    assert_eq!((p.origin(), p.tracks()[0].samples()[0].at), (-70, 0));
}
