//! Spans as the builder takes them and as a profile keeps them.

use evp_model::{
    BuildError, Builder, Kind, Limit, Limits, PathId, Profile, SymbolId, SymbolRef, TrackId,
    TrackSpec, Unit,
};
use std::ops::Range;

fn symbol(b: &mut Builder, name: &str) -> SymbolId {
    b.symbol(SymbolRef::new(name)).unwrap()
}

fn intervals(b: &mut Builder, name: &str) -> TrackId {
    b.track(TrackSpec::new(name, Kind::Intervals, Unit::Time))
        .unwrap()
}

/// The names on a path, outermost first.
fn names(p: &Profile, path: PathId) -> Vec<&str> {
    let frames = p.frames(path);
    frames
        .iter()
        .map(|&symbol| &*p.symbol(symbol).name)
        .collect()
}

/// The samples of the first track: where, how long, and the path.
fn samples(p: &Profile) -> Vec<(Range<u64>, Vec<&str>)> {
    p.tracks()[0]
        .samples()
        .iter()
        .map(|s| (s.at..s.at + s.weight, names(p, s.path)))
        .collect()
}

#[test]
fn a_span_needs_a_range_and_a_track_of_intervals() {
    let mut b = Builder::new("test");
    let f = symbol(&mut b, "f");
    let path = b.path(&[f]).unwrap();
    let track = intervals(&mut b, "spans");
    assert_eq!(b.span(track, 5..5, f, None), Err(BuildError::NoWeight));
    #[allow(clippy::reversed_empty_ranges)]
    let reversed = b.span(track, 9..2, f, None);
    assert_eq!(reversed, Err(BuildError::Reversed));
    let points = b
        .track(TrackSpec::new("points", Kind::Points, Unit::Time))
        .unwrap();
    assert_eq!(
        b.span(points, 0..5, f, None),
        Err(BuildError::WrongKind {
            track: Kind::Points,
            sample: Kind::Intervals
        })
    );
    // a track takes spans or samples, whichever came first.
    b.span(track, 0..5, f, None).unwrap();
    let mixed = BuildError::SpansAndSamples {
        track: "spans".to_owned(),
    };
    assert_eq!(b.interval(track, 5..9, path), Err(mixed));
    let slices = intervals(&mut b, "slices");
    b.interval(slices, 0..5, path).unwrap();
    assert_eq!(
        b.span(slices, 5..9, f, None).unwrap_err().to_string(),
        "track \"slices\" was given spans and samples"
    );
}

#[test]
fn spans_nest_and_the_innermost_owns_each_tick() {
    let mut b = Builder::new("test");
    let [frame, build, paint, text] =
        ["frame", "build", "paint", "text"].map(|n| symbol(&mut b, n));
    let track = intervals(&mut b, "spans");
    // not in order: the builder puts them in order.
    for (range, name, label) in [
        (40..90, paint, None),
        (10..100, frame, Some("serial=1")),
        (50..60, text, None),
        (10..40, build, None),
        (70..90, text, None),
        (100..120, frame, Some("serial=2")),
    ] {
        b.span(track, range, name, label).unwrap();
    }
    let p = b.finish().unwrap();
    // the first tick of the recording is 0.
    assert_eq!(p.origin(), 10);
    let spans: Vec<_> = p.tracks()[0]
        .spans()
        .iter()
        .map(|s| {
            (
                s.range(),
                names(&p, s.path),
                s.depth,
                s.label.map(|label| p.label(label)),
            )
        })
        .collect();
    assert_eq!(
        spans,
        [
            (0..90, vec!["frame"], 0, Some("serial=1")),
            (0..30, vec!["frame", "build"], 1, None),
            (30..80, vec!["frame", "paint"], 1, None),
            (40..50, vec!["frame", "paint", "text"], 2, None),
            (60..80, vec!["frame", "paint", "text"], 2, None),
            (90..110, vec!["frame"], 0, Some("serial=2")),
        ]
    );
    // a sample for each stretch that no span inside covers.
    assert_eq!(
        samples(&p),
        [
            (0..30, vec!["frame", "build"]),
            (30..40, vec!["frame", "paint"]),
            (40..50, vec!["frame", "paint", "text"]),
            (50..60, vec!["frame", "paint"]),
            (60..80, vec!["frame", "paint", "text"]),
            (80..90, vec!["frame"]),
            (90..110, vec!["frame"]),
        ]
    );
    // every tick of an outermost span is in one sample.
    assert_eq!(p.tracks()[0].total(), 110);
}

#[test]
fn of_two_with_one_range_the_first_given_is_the_outer() {
    let mut b = Builder::new("test");
    let [outer, inner] = ["outer", "inner"].map(|n| symbol(&mut b, n));
    let track = intervals(&mut b, "spans");
    b.span(track, 0..10, outer, None).unwrap();
    b.span(track, 0..10, inner, None).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(samples(&p), [(0..10, vec!["outer", "inner"])]);
    let depths: Vec<u32> = p.tracks()[0].spans().iter().map(|s| s.depth).collect();
    assert_eq!(depths, [0, 1]);
}

#[test]
fn observed_span_frames_follow_stable_nesting_without_extra_root_paths() {
    let mut b = Builder::new("sites");
    let f = symbol(&mut b, "f");
    let root = symbol(&mut b, "root");
    let first = b.frame_id(f, "f.go", 6).unwrap();
    let second = b.frame_id(f, "f.go", 8).unwrap();
    let track = intervals(&mut b, "sites");
    // Out of order, including equal ranges; one unlocated parent and two
    // occurrences of the same logical symbol with different physical sites.
    b.span_frame(track, 20..30, second, Some("later")).unwrap();
    b.span(track, 0..30, root, None).unwrap();
    b.span_frame(track, 0..10, first, Some("earlier")).unwrap();
    b.span_frame(track, 0..10, second, None).unwrap();
    let plain = intervals(&mut b, "plain");
    b.span(plain, 0..15, f, None).unwrap();
    let p = b.finish().unwrap();
    let spans = p.tracks()[0].spans();
    assert_eq!(
        spans.iter().map(|s| s.depth).collect::<Vec<_>>(),
        [0, 1, 2, 1]
    );
    assert_eq!(
        spans
            .iter()
            .map(|s| p.frame_location(s.path))
            .collect::<Vec<_>>(),
        [
            Some(("", 0)),
            Some(("f.go", 6)),
            Some(("f.go", 8)),
            Some(("f.go", 8))
        ]
    );
    assert_eq!(p.tracks()[0].total(), 30);
    assert_eq!(p.tracks()[1].total(), 15);
    assert_eq!(
        p.frame_location(p.tracks()[1].spans()[0].path),
        Some(("", 0))
    );
    assert_eq!(p.path_count(), 6); // root + four nested physical paths + one plain
    assert_eq!(p.symbols().len(), 2);
    assert_eq!(p.label(spans[1].label.unwrap()), "earlier");
    assert_eq!(p.label(spans[3].label.unwrap()), "later");
}

#[test]
fn located_spans_obey_crossing_and_record_limits() {
    for crossing in [false, true] {
        let mut b = Builder::with_limits(
            "located",
            Limits {
                records: 1,
                ..Limits::default()
            },
        );
        let f = symbol(&mut b, "f");
        let frame = b.frame_id(f, "f.go", 3).unwrap();
        let t = intervals(&mut b, "located");
        assert_eq!(
            b.span_frame(t, 0..0, frame, None),
            Err(BuildError::NoWeight)
        );
        b.span_frame(t, 0..10, frame, None).unwrap();
        let range = if crossing { 5..15 } else { 10..15 };
        b.span_frame(t, range, frame, None).unwrap();
        let err = b.finish().unwrap_err();
        if crossing {
            assert_eq!(
                err,
                BuildError::Crossing {
                    track: "located".into(),
                    at: 5
                }
            );
        } else {
            assert!(matches!(
                err,
                BuildError::Limit {
                    limit: Limit::Records,
                    ..
                }
            ));
        }
    }
}

#[test]
fn a_span_that_crosses_another_is_refused() {
    let mut b = Builder::new("test");
    let f = symbol(&mut b, "f");
    let track = intervals(&mut b, "spans");
    b.span(track, 100..200, f, None).unwrap();
    b.span(track, 150..250, f, None).unwrap();
    let error = b.finish().unwrap_err();
    assert_eq!(
        error,
        BuildError::Crossing {
            track: "spans".to_owned(),
            at: 150
        }
    );
    assert_eq!(
        error.to_string(),
        "a span that starts at 150 ns crosses the one around it on track \"spans\""
    );
    // touching is not crossing.
    let mut b = Builder::new("test");
    let f = symbol(&mut b, "f");
    let track = intervals(&mut b, "spans");
    b.span(track, 100..200, f, None).unwrap();
    b.span(track, 200..250, f, None).unwrap();
    assert_eq!(b.finish().unwrap().tracks()[0].spans().len(), 2);
}

#[test]
fn labels_are_stored_once_and_are_not_symbols() {
    let mut b = Builder::new("test");
    let f = symbol(&mut b, "f");
    let track = intervals(&mut b, "spans");
    b.span(track, 0..10, f, Some("cause=input")).unwrap();
    b.span(track, 10..20, f, Some("cause=input")).unwrap();
    b.span(track, 20..30, f, Some("")).unwrap();
    let p = b.finish().unwrap();
    let spans = p.tracks()[0].spans();
    assert_eq!(spans[0].label, spans[1].label);
    assert_eq!(p.label(spans[0].label.unwrap()), "cause=input");
    // an empty text is a label too: the recording said it.
    assert_eq!(p.label(spans[2].label.unwrap()), "");
    assert_eq!(p.symbols().len(), 1);
}

#[test]
fn spans_and_labels_have_ceilings() {
    let limits = Limits {
        spans: 2,
        label_bytes: 8,
        text_bytes: 12,
        ..Limits::default()
    };
    let mut b = Builder::with_limits("test", limits);
    let f = symbol(&mut b, "f");
    let track = intervals(&mut b, "t");
    let over = |limit, max| Err(BuildError::Limit { limit, max });
    assert_eq!(
        b.span(track, 0..1, f, Some("123456789")),
        over(Limit::LabelBytes, 8)
    );
    // 2 bytes of names are spent, and a label of 8 takes 8 more.
    b.span(track, 0..1, f, Some("12345678")).unwrap();
    assert_eq!(
        b.span(track, 1..2, f, Some("abc")),
        over(Limit::TextBytes, 12)
    );
    // the same text again costs nothing.
    b.span(track, 1..2, f, Some("12345678")).unwrap();
    assert_eq!(b.span(track, 2..3, f, None), over(Limit::Spans, 2));
}

#[test]
fn the_samples_of_spans_count_as_records() {
    let limits = Limits {
        records: 2,
        ..Limits::default()
    };
    let mut b = Builder::with_limits("test", limits);
    let f = symbol(&mut b, "f");
    let track = intervals(&mut b, "t");
    // the outer span gets two samples and the inner one a third.
    b.span(track, 0..30, f, None).unwrap();
    b.span(track, 10..20, f, None).unwrap();
    assert_eq!(
        b.finish().unwrap_err(),
        BuildError::Limit {
            limit: Limit::Records,
            max: 2
        }
    );
}

#[test]
fn nested_span_stack_is_empty_for_the_next_track() {
    let mut b = Builder::new("track-local spans");
    let [outer, inner, next] = ["outer", "inner", "next"].map(|n| symbol(&mut b, n));
    let first = intervals(&mut b, "first");
    let empty = intervals(&mut b, "empty");
    let second = intervals(&mut b, "second");
    let third = intervals(&mut b, "third");
    // The first track's deepest span ends later than every span
    // in the next track. No open parent or written time crosses tracks.
    b.span(first, 100..200, outer, None).unwrap();
    b.span(first, 100..180, inner, Some("nested")).unwrap();
    b.span(first, 110..170, outer, None).unwrap();
    b.mark(empty, 0, next).unwrap();
    b.span(second, 0..10, next, Some("first")).unwrap();
    b.span(second, 10..20, inner, None).unwrap();
    b.span(third, 150..250, next, None).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(p.tracks().len(), 4);
    assert_eq!(p.label(p.tracks()[0].spans()[1].label.unwrap()), "nested");
    assert_eq!(p.tracks()[3].spans()[0].depth, 0);
    assert_eq!(names(&p, p.tracks()[3].spans()[0].path), ["next"]);
    assert_eq!(p.tracks()[1].spans().len(), 0);
    assert_eq!(p.tracks()[2].total(), 20);
    let rows: Vec<_> = p.tracks()[2]
        .spans()
        .iter()
        .map(|s| {
            (
                s.range(),
                s.depth,
                names(&p, s.path),
                s.label.map(|id| p.label(id)),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (0..10, 0, vec!["next"], Some("first")),
            (10..20, 0, vec!["inner"], None)
        ]
    );
    let rows: Vec<_> = p.tracks()[2]
        .samples()
        .iter()
        .map(|s| (s.at..s.at + s.weight, names(&p, s.path)))
        .collect();
    assert_eq!(rows, [(0..10, vec!["next"]), (10..20, vec!["inner"])]);
}

#[test]
fn crossing_on_later_track_still_reports_that_tracks_identity() {
    let mut b = Builder::new("track-local spans");
    let f = symbol(&mut b, "f");
    let first = intervals(&mut b, "first");
    let second = intervals(&mut b, "second");
    b.span(first, 100..200, f, None).unwrap();
    b.span(first, 110..190, f, None).unwrap();
    b.span(second, 0..10, f, None).unwrap();
    b.span(second, 5..15, f, None).unwrap();
    assert_eq!(
        b.finish().unwrap_err(),
        BuildError::Crossing {
            track: "second".into(),
            at: 5
        }
    );
}

#[test]
fn source_less_inline_evidence_survives_derived_span_samples() {
    let mut b = Builder::new("sites");
    let f = symbol(&mut b, "f");
    let inline = b.frame_id_with_inline(f, "", 0, true).unwrap();
    let track = intervals(&mut b, "sites");
    b.span_frame(track, 0..10, inline, None).unwrap();
    b.span(track, 10..20, f, None).unwrap();
    let p = b.finish().unwrap();
    let samples = p.track(track).samples();
    assert_eq!(samples.len(), 2);
    let sites: Vec<_> = samples
        .iter()
        .map(|sample| p.site(p.frame_site(sample.path).unwrap()))
        .collect();
    assert!(sites[0].recorded_inlined);
    assert!(!sites[1].recorded_inlined);
    assert!(
        sites
            .iter()
            .all(|site| site.file.is_empty() && site.source_file.is_none())
    );
    assert_ne!(samples[0].path, samples[1].path);
    assert_eq!(
        p.logical_path(samples[0].path),
        p.logical_path(samples[1].path)
    );
    assert_eq!(p.track(track).total(), 20);
}
