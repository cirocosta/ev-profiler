//! Selections narrowed to windows, their coverage, and the occurrences
//! of spans that windows come from.
// a list of windows that holds one window is what is meant.
#![allow(clippy::single_range_in_vec_init)]

use evp_analysis::{Costs, Coverage, SelectError, Selection};
use evp_analysis::{spans::Choice, spans::Occurrence, spans::occurrences};
use evp_model::{Builder, Kind, Profile, SymbolRef, TrackId, TrackSpec, Unit};
use evp_query::RowLimit;
use evp_query::{
    Anchor, AskedRange, ClockFor, DiffCost, DiffError, DiffSort, EmptySide, Occurrences, Pick,
    PickError, SelectionSummary, Side, SpanSource, Tracks, pick, span_names, span_rows,
};
use std::ops::Range;

/// A UI thread that draws frames and a worker, each with a track of
/// spans and a track of samples of 10 ticks each.
///
/// ```text
/// 1 ui spans      frame [100,200) "serial=1": build 30, paint 60, itself 10
///                 frame [300,420) "serial=2": build 10, paint 90, itself 20
///                 frame [500,520) "serial=3": paint 20, all of it
///                 frame [520,560): build 40, and touches the one before
///                 marks "vsync" at 100, 300, 500
/// 2 ui samples    0 idle; 105..125 build_fn; 135..185 paint_fast;
///                 195, 250 idle; 305 build_fn; 315..395 paint_slow;
///                 405, 415 idle. nothing after 415.
/// 3 worker samples   140, 350, 610 work
/// 4 worker spans     paint [600,650)
/// 5 heap             no clock
/// ```
fn frames() -> Profile {
    let mut b = Builder::new("test");
    let name = |b: &mut Builder, text: &str| b.symbol(SymbolRef::new(text)).unwrap();
    let frame = name(&mut b, "frame");
    let build = name(&mut b, "build");
    let paint = name(&mut b, "paint");
    let main = name(&mut b, "main");
    let vsync = name(&mut b, "vsync");
    let fns =
        ["idle", "build_fn", "paint_fast", "paint_slow", "work"].map(|text| name(&mut b, text));
    let [idle, build_fn, paint_fast, paint_slow, work] = fns.map(|f| b.path(&[main, f]).unwrap());

    let spec = |name, kind, tid| TrackSpec::new(name, kind, Unit::Time).thread(Some(7), Some(tid));
    let ui_spans = b.track(spec("ui spans", Kind::Intervals, 70)).unwrap();
    let ui = b.track(spec("ui samples", Kind::Points, 70)).unwrap();
    let worker = b.track(spec("worker samples", Kind::Points, 71)).unwrap();
    let worker_spans = b.track(spec("worker spans", Kind::Intervals, 71)).unwrap();
    let heap = b
        .track(TrackSpec::new("heap", Kind::Aggregate, Unit::Bytes))
        .unwrap();

    for (range, symbol, label) in [
        (100..200, frame, Some("serial=1")),
        (100..130, build, None),
        (130..190, paint, None),
        (300..420, frame, Some("serial=2")),
        (300..310, build, None),
        (310..400, paint, None),
        (500..520, frame, Some("serial=3")),
        (500..520, paint, None),
        (520..560, frame, None),
        (520..560, build, None),
    ] {
        b.span(ui_spans, range, symbol, label).unwrap();
    }
    for at in [100, 300, 500] {
        b.mark(ui_spans, at, vsync).unwrap();
    }
    let mut sample = |at, path| b.point(ui, at, 10, path).unwrap();
    sample(0, idle);
    (105..=125).step_by(10).for_each(|at| sample(at, build_fn));
    (135..=185)
        .step_by(10)
        .for_each(|at| sample(at, paint_fast));
    sample(195, idle);
    sample(250, idle);
    sample(305, build_fn);
    (315..=395)
        .step_by(10)
        .for_each(|at| sample(at, paint_slow));
    sample(405, idle);
    sample(415, idle);
    for at in [140, 350, 610] {
        b.point(worker, at, 10, work).unwrap();
    }
    b.span(worker_spans, 600..650, paint, None).unwrap();
    b.add(heap, 64, idle).unwrap();
    b.finish().unwrap()
}

fn id(p: &Profile, number: usize) -> TrackId {
    p.track_ids().nth(number - 1).unwrap()
}

fn named(p: &Profile, tracks: &[usize], name: &str) -> Vec<Occurrence> {
    let tracks: Vec<TrackId> = tracks.iter().map(|&n| id(p, n)).collect();
    occurrences(p, &tracks, name)
}

fn ranges(found: &[Occurrence]) -> Vec<(usize, usize, Range<u64>)> {
    found
        .iter()
        .map(|o| (o.number, o.track.index() + 1, o.range.clone()))
        .collect()
}

fn own(p: &Profile, costs: &Costs, name: &str) -> u64 {
    let symbol = p
        .symbol_ids()
        .find(|&id| *p.symbol(id).name == *name)
        .unwrap();
    costs.function(symbol).own
}

#[test]
fn an_occurrence_is_a_span_of_the_name() {
    let p = frames();
    assert_eq!(
        ranges(&named(&p, &[1, 2, 3, 4, 5], "frame")),
        // the third and the fourth frame touch and are two.
        [
            (1, 1, 100..200),
            (2, 1, 300..420),
            (3, 1, 500..520),
            (4, 1, 520..560)
        ]
    );
    // numbered by start over all the tracks that were asked.
    assert_eq!(
        ranges(&named(&p, &[4, 1], "paint")),
        [
            (1, 1, 130..190),
            (2, 1, 310..400),
            (3, 1, 500..520),
            (4, 4, 600..650)
        ]
    );
    assert_eq!(ranges(&named(&p, &[4], "paint")), [(1, 4, 600..650)]);
    // tracks of points hold no spans, and a name of a function is not one.
    assert_eq!(named(&p, &[2, 3, 5], "paint"), []);
    assert_eq!(named(&p, &[1, 2, 3, 4, 5], "paint_slow"), []);
}

#[test]
fn a_span_inside_one_of_its_name_is_not_an_occurrence() {
    let mut b = Builder::new("test");
    let visit = b.symbol(SymbolRef::new("visit")).unwrap();
    // the same name from another module is the same name.
    let other = SymbolRef {
        module: "other",
        ..SymbolRef::new("visit")
    };
    let other = b.symbol(other).unwrap();
    let leaf = b.symbol(SymbolRef::new("leaf")).unwrap();
    let track = b
        .track(TrackSpec::new("spans", Kind::Intervals, Unit::Time))
        .unwrap();
    for (range, symbol) in [
        (0..100, visit),
        (10..40, other),
        (20..30, visit),
        (50..60, leaf),
        (100..130, other),
        (200..210, leaf),
    ] {
        b.span(track, range, symbol, None).unwrap();
    }
    let p = b.finish().unwrap();
    assert_eq!(
        ranges(&named(&p, &[1], "visit")),
        [(1, 1, 0..100), (2, 1, 100..130)]
    );
    assert_eq!(
        ranges(&named(&p, &[1], "leaf")),
        [(1, 1, 50..60), (2, 1, 200..210)]
    );
    // the list of names counts the same occurrences: one row for the
    // name.
    let names = span_names(&p, RowLimit::NONE);
    let rows: Vec<_> = names
        .names
        .iter()
        .map(|n| {
            (
                n.name,
                n.occurrences,
                n.time_ns,
                n.shortest_ns,
                n.longest_ns,
            )
        })
        .collect();
    assert_eq!(rows, [("visit", 2, 130, 30, 100), ("leaf", 2, 20, 10, 10)]);
}

#[test]
fn samples_that_name_a_span_on_their_paths_are_not_occurrences() {
    let mut b = Builder::new("test");
    let paint = b.symbol(SymbolRef::new("paint")).unwrap();
    let path = b.path(&[paint]).unwrap();
    let track = b
        .track(TrackSpec::new("slices", Kind::Intervals, Unit::Time))
        .unwrap();
    b.interval(track, 0..10, path).unwrap();
    b.interval(track, 10..20, path).unwrap();
    let p = b.finish().unwrap();
    assert_eq!(named(&p, &[1], "paint"), []);
    assert_eq!(span_names(&p, RowLimit::NONE).total, 0);
    let asked = during("paint", Tracks::Default, Choice::default());
    assert_eq!(
        pick(&p, &asked).unwrap_err(),
        PickError::NoSpan {
            name: "paint".into()
        }
    );
}

#[test]
fn the_label_of_an_occurrence_is_the_label_of_its_span() {
    let p = frames();
    let label = |o: &Occurrence| o.label.map(|label| p.label(label).to_owned());
    let frames: Vec<_> = named(&p, &[1], "frame").iter().map(label).collect();
    assert_eq!(
        frames,
        [Some("serial=1"), Some("serial=2"), Some("serial=3"), None].map(|l| l.map(str::to_owned))
    );
    // the third paint starts where its frame does and where a mark
    // stands. neither says anything of the paint.
    let paints: Vec<_> = named(&p, &[1], "paint").iter().map(label).collect();
    assert_eq!(paints, [None, None, None]);
}

#[test]
fn a_choice_keeps_by_number_length_label_and_rank() {
    let p = frames();
    let chosen = |choice: Choice| -> Vec<usize> {
        let kept = choice.of(&p, named(&p, &[1, 4], "paint"));
        kept.iter().map(|o| o.number).collect()
    };
    assert_eq!(chosen(Choice::default()), [1, 2, 3, 4]);
    assert!(Choice::default().is_all());
    let longer = |ticks| Choice {
        longer: Some(ticks),
        ..Choice::default()
    };
    // at least: an occurrence of exactly that length stays.
    assert_eq!(chosen(longer(60)), [1, 2]);
    assert_eq!(chosen(longer(61)), [2]);
    assert_eq!(chosen(longer(1000)), [] as [usize; 0]);
    let slowest = |count| Choice {
        slowest: Some(count),
        ..Choice::default()
    };
    // the longest, given back in order of start.
    assert_eq!(chosen(slowest(1)), [2]);
    assert_eq!(chosen(slowest(3)), [1, 2, 4]);
    assert_eq!(chosen(slowest(9)), [1, 2, 3, 4]);
    let numbers = Choice {
        numbers: Some(vec![4, 1, 9]),
        ..Choice::default()
    };
    assert_eq!(chosen(numbers.clone()), [1, 4]);
    // the rank is taken among what the others leave.
    let both = Choice {
        slowest: Some(1),
        ..numbers
    };
    assert_eq!(chosen(both), [1]);
    // paints have no label; frames have.
    let labelled = |text: &str| -> Vec<usize> {
        let choice = Choice {
            label: Some(text.to_owned()),
            ..Choice::default()
        };
        let kept = choice.of(&p, named(&p, &[1], "frame"));
        kept.iter().map(|o| o.number).collect()
    };
    assert_eq!(labelled("serial=3"), [3]);
    // the whole label, not a part of it.
    assert_eq!(labelled("serial"), [] as [usize; 0]);
    let label = Choice {
        label: Some("serial=3".to_owned()),
        ..Choice::default()
    };
    assert_eq!(chosen(label), [] as [usize; 0]);
}

#[test]
fn numbered_choices_match_linear_membership_and_keep_the_request() {
    let mut b = Builder::new("numbered");
    let frame = b.symbol(SymbolRef::new("frame")).unwrap();
    let track = b
        .track(TrackSpec::new("frames", Kind::Intervals, Unit::Time))
        .unwrap();
    for i in 0..64 {
        let label = if i % 3 == 0 { "keep" } else { "other" };
        b.span(track, i * 20..i * 20 + 1 + i % 9, frame, Some(label))
            .unwrap();
    }
    let p = b.finish().unwrap();
    let all = occurrences(&p, &[track], "frame");
    // exercise both sides of the linear threshold, sorted, reversed and
    // permuted requests with duplicates. The independent oracle always
    // uses ordinary linear membership and a complete sort.
    for count in [0, 1, 16, 17, 64, 128] {
        let mut sorted: Vec<_> = (0..count).map(|i| 1 + (i * 17) % 64).collect();
        sorted.sort_unstable();
        let mut reversed = sorted.clone();
        reversed.reverse();
        let permuted: Vec<_> = (0..count).map(|i| 1 + (i * 17) % 64).collect();
        for numbers in [sorted, reversed, permuted] {
            for (label, longer, slowest) in [(None, None, None), (Some("keep"), Some(3), Some(4))] {
                let choice = Choice {
                    numbers: Some(numbers.clone()),
                    longer,
                    label: label.map(str::to_owned),
                    slowest,
                };
                let mut expected: Vec<_> = all
                    .iter()
                    .filter(|o| {
                        numbers.contains(&o.number)
                            && longer.is_none_or(|len| o.ticks() >= len)
                            && label
                                .is_none_or(|label| o.label.is_some_and(|id| p.label(id) == label))
                    })
                    .cloned()
                    .collect();
                if let Some(count) = slowest {
                    expected.sort_by_key(|o| (std::cmp::Reverse(o.ticks()), o.number));
                    expected.truncate(count);
                    expected.sort_by_key(|o| o.number);
                }
                assert_eq!(choice.of(&p, all.clone()), expected);
                assert_eq!(choice.numbers.as_deref(), Some(numbers.as_slice()));
            }
        }
    }

    let numbers: Vec<_> = (0..20).map(|i| 64 - i % 8).collect();
    let asked = during(
        "frame",
        Tracks::Default,
        Choice {
            numbers: Some(numbers.clone()),
            ..Choice::default()
        },
    );
    let picked = pick(&p, &asked).unwrap();
    let summary = SelectionSummary::of(&picked, &asked, &Costs::of(&picked.selection));
    assert_eq!(summary.during.unwrap().numbers, Some(numbers));
    let mut invalid: Vec<_> = (1..=20).collect();
    invalid[3] = 99;
    invalid[5] = 65; // sorting the request would change the reported first error.
    let asked = during(
        "frame",
        Tracks::Default,
        Choice {
            numbers: Some(invalid),
            ..Choice::default()
        },
    );
    assert_eq!(
        pick(&p, &asked).unwrap_err(),
        PickError::NoSuchOccurrence {
            name: "frame".into(),
            number: 99,
            found: 64,
        }
    );
}

#[test]
fn the_slowest_are_those_a_full_sort_would_keep() {
    let mut b = Builder::new("paints");
    let paint = b.symbol(SymbolRef::new("paint")).unwrap();
    // both tracks have the same spans, so every length has ties.
    let tracks = ["a", "b"].map(|name| {
        b.track(TrackSpec::new(name, Kind::Intervals, Unit::Time))
            .unwrap()
    });
    for i in 0..64 {
        for track in tracks {
            b.span(track, i * 100..i * 100 + 4 + i % 7, paint, None)
                .unwrap();
        }
    }
    let p = b.finish().unwrap();
    let all = occurrences(&p, &tracks, "paint");
    for count in [0, 1, 20, 127, 128, 129] {
        let mut sorted = all.clone();
        sorted.sort_by_key(|o| (std::cmp::Reverse(o.ticks()), o.number));
        sorted.truncate(count);
        sorted.sort_by_key(|o| o.number);
        let choice = Choice {
            slowest: Some(count),
            ..Choice::default()
        };
        assert_eq!(choice.of(&p, all.clone()), sorted, "{count}");
    }
}

#[test]
fn windows_are_cut_ordered_and_merged_where_they_overlap() {
    let p = frames();
    let ui = id(&p, 2);
    let whole = || Selection::track(&p, ui);
    assert_eq!(whole().windows(), [0..650]);
    assert!(!whole().narrowed());
    let within = |windows: &[Range<u64>]| whole().within(windows).map(|s| s.windows().to_vec());
    // out of order, overlapping, touching, empty and reversed.
    #[allow(clippy::reversed_empty_ranges)]
    let asked = [300..320, 100..150, 140..160, 160..170, 5..5, 9..2];
    assert_eq!(within(&asked).unwrap(), [100..160, 160..170, 300..320]);
    // cut at the end of the clock, and dropped beyond it.
    let narrowed = whole().within(&[640..700, 700..800, 900..901]).unwrap();
    assert_eq!(narrowed.windows(), [640..650]);
    assert!(narrowed.narrowed());
    assert_eq!(narrowed.coverage().outside, 2);
    assert_eq!(within(&[700..800]), Err(SelectError::NoWindow));
    assert_eq!(within(&[]), Err(SelectError::NoWindow));
    // a range bounds the windows, and so do earlier windows.
    let ranged = Selection::new(&p, &[ui], Some(120..320)).unwrap();
    let narrowed = ranged.within(&[100..130, 310..400, 500..520]).unwrap();
    assert_eq!(narrowed.windows(), [120..130, 310..320]);
    assert_eq!(narrowed.coverage().outside, 1);
    let twice = narrowed.within(&[0..125, 126..128, 315..600]).unwrap();
    assert_eq!(twice.windows(), [120..125, 126..128, 315..320]);
    // no clock, no windows.
    let heap = Selection::track(&p, id(&p, 5)).within(&[0..10]);
    assert_eq!(heap.unwrap_err(), SelectError::WindowsWithoutClock);
}

#[test]
fn costs_add_up_over_the_windows() {
    let p = frames();
    let paints: Vec<_> = named(&p, &[1], "paint")
        .into_iter()
        .map(|o| o.range)
        .collect();
    let narrowed = Selection::track(&p, id(&p, 2)).within(&paints).unwrap();
    let costs = Costs::of(&narrowed);
    assert_eq!((costs.samples(), costs.total()), (15, 150));
    assert_eq!(own(&p, &costs, "paint_fast"), 60);
    assert_eq!(own(&p, &costs, "paint_slow"), 90);
    assert_eq!(own(&p, &costs, "build_fn"), 0);
    assert_eq!(own(&p, &costs, "idle"), 0);
    // the filter applies inside the windows.
    let slow = narrowed.focus(|symbol| symbol.name.contains("slow"));
    let costs = Costs::of(&slow);
    assert_eq!((costs.samples(), costs.total()), (9, 90));
    assert_eq!(costs.unfiltered().samples, 15);
    // marks count where a window holds them.
    let spans = Selection::track(&p, id(&p, 1));
    let costs = Costs::of(&spans.within(&[90..110, 290..300, 500..501]).unwrap());
    assert_eq!(costs.marks(), 2);
}

#[test]
fn an_interval_in_two_windows_is_one_sample() {
    let p = frames();
    let spans = Selection::track(&p, id(&p, 1));
    // build [100,130), paint [130,190) and the frame's own [190,200).
    let narrowed = spans.within(&[120..140, 180..195]).unwrap();
    let costs = Costs::of(&narrowed);
    assert_eq!((costs.samples(), costs.total()), (3, 35));
    assert_eq!(own(&p, &costs, "build"), 10);
    assert_eq!(own(&p, &costs, "paint"), 20);
    assert_eq!(own(&p, &costs, "frame"), 5);
}

#[test]
fn what_the_tracks_hold_of_each_window() {
    let p = frames();
    let ui = Selection::track(&p, id(&p, 2));
    let held = |window| {
        let held = ui.held(&window);
        (held.samples, held.weight)
    };
    assert_eq!(held(130..190), (6, 60));
    assert_eq!(held(200..245), (0, 0));
    // a selection that is not narrowed is one window: its range.
    let whole = ui.coverage();
    assert_eq!((whole.windows, whole.ticks, whole.sampled), (1, 650, 1));
    // two paints with samples, a gap between samples, and two windows
    // after the last sample.
    let windows = [130..190, 310..400, 200..245, 500..520, 600..650];
    let coverage = ui.clone().within(&windows).unwrap().coverage();
    assert_eq!(
        coverage,
        Coverage {
            windows: 5,
            ticks: 60 + 90 + 45 + 20 + 50,
            sampled: 2,
            empty: 1,
            unrecorded: 2,
            outside: 0,
            samples: 15,
            weight: 150,
        }
    );
    // what a second track recorded counts.
    let both = Selection::new(&p, &[id(&p, 2), id(&p, 3)], None).unwrap();
    let coverage = both.within(&windows).unwrap().coverage();
    assert_eq!(
        (coverage.sampled, coverage.empty, coverage.unrecorded),
        (3, 2, 0)
    );
    assert_eq!((coverage.samples, coverage.weight), (18, 180));
    // the filter does not change what was recorded.
    let filtered = ui
        .within(&windows)
        .unwrap()
        .focus(|s| *s.name == *"nothing");
    assert_eq!(filtered.coverage().samples, 15);
}

fn during(name: &str, tracks: Tracks, choice: Choice) -> Pick<'_> {
    Pick {
        tracks,
        during: Some(name),
        choice,
        ..Pick::default()
    }
}

#[test]
fn the_spans_and_the_samples_of_one_thread() {
    let p = frames();
    let numbers = |ids: &[TrackId]| ids.iter().map(|id| id.index() + 1).collect::<Vec<_>>();
    let used = |picked: &evp_query::Picked<'_>| {
        let narrowed = picked.during.as_ref().unwrap();
        (narrowed.tracks.clone(), narrowed.found)
    };
    // no track is named: the samples of a thread that has the span,
    // and of two such threads the one with more samples.
    let picked = pick(&p, &during("paint", Tracks::Default, Choice::default())).unwrap();
    assert_eq!(numbers(picked.selection.track_ids()), [2]);
    assert_eq!(used(&picked), (vec![1], 3));
    assert_eq!(picked.selection.windows(), [130..190, 310..400, 500..520]);
    // the worker's samples go with the worker's spans.
    let worker = during("paint", Tracks::Numbers(vec![3]), Choice::default());
    let picked = pick(&p, &worker).unwrap();
    assert_eq!(used(&picked), (vec![4], 1));
    assert_eq!(picked.selection.windows(), [600..650]);
    assert_eq!(Costs::of(&picked.selection).total(), 10);
    // "frame" is on the UI thread only, so the worker's samples are
    // read against the UI thread's frames.
    let worker = during("frame", Tracks::Numbers(vec![3]), Choice::default());
    let picked = pick(&p, &worker).unwrap();
    assert_eq!(used(&picked), (vec![1], 4));
    assert_eq!(Costs::of(&picked.selection).total(), 20);
    // the spans themselves can be asked what they held.
    let spans = during("frame", Tracks::Numbers(vec![1]), Choice::default());
    let picked = pick(&p, &spans).unwrap();
    assert_eq!(Costs::of(&picked.selection).total(), 100 + 120 + 60);
    // a range bounds the windows.
    let ranged = Pick {
        range: Some(AskedRange {
            start: Some(150),
            end: Some(350),
        }),
        ..during("paint", Tracks::Default, Choice::default())
    };
    let picked = pick(&p, &ranged).unwrap();
    assert_eq!(picked.selection.windows(), [150..190, 310..350]);
    assert_eq!(picked.selection.coverage().outside, 1);
}

#[test]
fn the_choice_and_what_goes_wrong() {
    let p = frames();
    let slowest = Choice {
        slowest: Some(1),
        ..Choice::default()
    };
    let picked = pick(&p, &during("paint", Tracks::Default, slowest)).unwrap();
    let narrowed = picked.during.as_ref().unwrap();
    assert_eq!((narrowed.found, narrowed.chosen), (3, 1));
    let chosen = &narrowed.on_clock[0];
    assert_eq!(
        (chosen.number, chosen.track, chosen.range.clone()),
        (2, 1, 310..400)
    );
    assert_eq!(chosen.label, None);
    let costs = Costs::of(&picked.selection);
    assert_eq!(own(&p, &costs, "paint_slow"), 90);
    assert_eq!(costs.total(), 90);

    let error = pick(&p, &during("pain", Tracks::Default, Choice::default())).unwrap_err();
    assert_eq!(
        error,
        PickError::NoSpan {
            name: "pain".into()
        }
    );
    assert_eq!(
        error.to_string(),
        "no span is named \"pain\". The spans command lists the names"
    );
    let long = Choice {
        longer: Some(1000),
        ..Choice::default()
    };
    let error = pick(&p, &during("paint", Tracks::Default, long)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "none of the 3 occurrences of \"paint\" is chosen. The spans command lists them"
    );
    // a track without a clock has no windows.
    let heap = during("paint", Tracks::Numbers(vec![5]), Choice::default());
    let error = pick(&p, &heap).unwrap_err();
    assert_eq!(
        error,
        PickError::NoClock {
            needs: ClockFor::Span,
            track: Some(5)
        }
    );
    assert_eq!(
        error.to_string(),
        "a span needs a clock. Track 5 holds weights without timestamps"
    );
    // a number that no occurrence has.
    let numbered = Choice {
        numbers: Some(vec![2, 4]),
        ..Choice::default()
    };
    assert_eq!(
        pick(&p, &during("paint", Tracks::Default, numbered)).unwrap_err(),
        PickError::NoSuchOccurrence {
            name: "paint".into(),
            number: 4,
            found: 3
        }
    );
    // every window outside the range.
    let late = Pick {
        range: Some(AskedRange {
            start: Some(620),
            end: None,
        }),
        ..during("frame", Tracks::Default, Choice::default())
    };
    assert_eq!(
        pick(&p, &late).unwrap_err(),
        PickError::Select(SelectError::NoWindow)
    );
}

#[test]
fn the_selection_says_what_narrowed_it() {
    let p = frames();
    let asked = during(
        "paint",
        Tracks::Default,
        Choice {
            longer: Some(30),
            ..Choice::default()
        },
    );
    let picked = pick(&p, &asked).unwrap();
    let costs = Costs::of(&picked.selection);
    let selected = SelectionSummary::of(&picked, &asked, &costs);
    let json = serde_json::to_value(&selected).unwrap();
    assert_eq!(
        json["during"],
        serde_json::json!({
            "name": "paint", "file": null, "anchor_ns": null,
            "tracks": [1], "other_thread": false, "occurrences": 3, "chosen": 2,
            "numbers": null, "longer_ns": 30, "label": null, "slowest": null,
        })
    );
    assert_eq!(
        json["windows"],
        serde_json::json!({
            "count": 2, "time_ns": 150, "sampled": 2, "empty": 0, "unrecorded": 0,
            "outside": 0, "samples": 15, "weight": 150,
            "ranges_ns": [[130, 190], [310, 400]],
        })
    );
    assert_eq!(json["range"], serde_json::json!([0, 650]));
    assert_eq!(json["explicit"], false);
    // nothing narrowed: both members are null.
    let plain = Pick::default();
    let picked = pick(&p, &plain).unwrap();
    let selected = SelectionSummary::of(&picked, &plain, &Costs::of(&picked.selection));
    let json = serde_json::to_value(&selected).unwrap();
    assert!(json["during"].is_null() && json["windows"].is_null());
}

#[test]
fn the_names_of_the_spans() {
    let p = frames();
    let names = span_names(&p, RowLimit::new(10));
    let rows: Vec<_> = names
        .names
        .iter()
        .map(|n| {
            (
                n.name,
                n.occurrences,
                n.time_ns,
                n.shortest_ns,
                n.longest_ns,
                n.tracks.clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("frame", 4, 280, 20, 120, vec![1]),
            ("paint", 4, 220, 20, 90, vec![1, 4]),
            ("build", 3, 80, 10, 40, vec![1]),
        ]
    );
    assert_eq!(names.total, 3);
    // the same occurrences as `named` finds for each name.
    for row in &names.names {
        let found = named(&p, &[1, 4], row.name);
        assert_eq!(found.len(), row.occurrences, "{}", row.name);
        let ticks: u64 = found.iter().map(Occurrence::ticks).sum();
        assert_eq!(ticks, row.time_ns, "{}", row.name);
    }
    let limited = span_names(&p, RowLimit::new(1));
    assert_eq!((limited.names.len(), limited.total), (1, 3));
}

#[test]
fn limited_span_names_match_the_full_rank_with_ties() {
    let count = 256usize;
    let mut builder = Builder::new("span name ranking");
    let first = builder
        .track(TrackSpec::new("first", Kind::Intervals, Unit::Time))
        .unwrap();
    let second = builder
        .track(TrackSpec::new("second", Kind::Intervals, Unit::Time))
        .unwrap();
    // Reverse lexical insertion and many equal costs, including ties
    // at the row limit. Some names occur on both tracks.
    let mut expected = Vec::new();
    for index in (0..count).rev() {
        let name = format!("span-{index:03}");
        let symbol = builder.symbol(SymbolRef::new(&name)).unwrap();
        let start = u64::try_from(count - index).unwrap() * 32;
        let ticks = u64::try_from(index % 8 + 1).unwrap();
        builder
            .span(first, start..start + ticks, symbol, None)
            .unwrap();
        let mut tracks = vec![1];
        if index % 3 == 0 {
            builder
                .span(second, start..start + ticks, symbol, None)
                .unwrap();
            tracks.push(2);
        }
        let occurrences = tracks.len();
        let time = ticks * u64::try_from(occurrences).unwrap();
        expected.push((name, tracks, occurrences, time, ticks));
    }
    expected.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
    let profile = builder.finish().unwrap();
    for limit in [1, 3, 40, 255, 256, 257, 0] {
        let result = span_names(&profile, RowLimit::new(limit));
        let kept = if limit == 0 { count } else { limit.min(count) };
        assert_eq!(result.total, count);
        assert_eq!(result.names.len(), kept);
        for (row, (name, tracks, occurrences, time, ticks)) in
            result.names.iter().zip(&expected[..kept])
        {
            assert_eq!(row.name, name);
            assert_eq!(&row.tracks, tracks);
            assert_eq!(row.occurrences, *occurrences);
            assert_eq!(row.time_ns, *time);
            assert_eq!(row.shortest_ns, *ticks);
            assert_eq!(row.longest_ns, *ticks);
        }
    }
}

#[test]
fn the_occurrences_and_what_each_holds() {
    let p = frames();
    let asked = during("frame", Tracks::Default, Choice::default());
    let picked = pick(&p, &asked).unwrap();
    let list = span_rows(&picked, RowLimit::new(10));
    let rows: Vec<_> = list
        .rows
        .iter()
        .map(|r| {
            (
                r.number,
                r.track,
                r.range_ns,
                r.label.as_deref(),
                r.samples,
                r.weight,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (1, 1, [100, 200], Some("serial=1"), 10, 100),
            (2, 1, [300, 420], Some("serial=2"), 12, 120),
            (3, 1, [500, 520], Some("serial=3"), 0, 0),
            (4, 1, [520, 560], None, 0, 0),
        ]
    );
    let limited = span_rows(&picked, RowLimit::new(2));
    assert_eq!((limited.rows.len(), limited.total), (2, 4));
}

/// The spans of [`frames`] as a recording of their own, on a clock that
/// reads 1000 at the instant the samples' clock reads 40. Its own
/// first tick is 1060.
fn spans_alone() -> Profile {
    let mut b = Builder::new("test");
    let frame = b.symbol(SymbolRef::new("frame")).unwrap();
    let paint = b.symbol(SymbolRef::new("paint")).unwrap();
    let early = b.symbol(SymbolRef::new("early")).unwrap();
    let spec = TrackSpec::new("ui", Kind::Intervals, Unit::Time).thread(Some(7), Some(70));
    let ui = b.track(spec).unwrap();
    // 960 more than the ticks of `frames`: frame [100,200) is here
    // [1060,1160), and its paint [130,190) is [1090,1150).
    b.span(ui, 1060..1160, frame, Some("serial=1")).unwrap();
    for range in [1090..1150, 1270..1360, 1460..1480] {
        b.span(ui, range, paint, None).unwrap();
    }
    // long before the samples' clock begins, and across its start.
    b.span(ui, 100..200, early, None).unwrap();
    b.span(ui, 950..970, early, None).unwrap();
    b.finish().unwrap()
}

#[test]
fn spans_of_another_recording_line_up_by_one_instant() {
    let p = frames();
    let other = spans_alone();
    // the first tick of the spans is 100, so its ticks count from there.
    assert_eq!(other.origin(), 100);
    let source = SpanSource {
        profile: &other,
        path: "spans.json",
        anchor: Anchor {
            there_ns: 1000,
            here_ns: 40,
        },
    };
    let asked = |name, choice| Pick {
        spans: Some(source),
        ..during(name, Tracks::Default, choice)
    };
    // the samples of the thread that the other recording names.
    let paint = asked("paint", Choice::default());
    let picked = pick(&p, &paint).unwrap();
    assert_eq!(picked.selection.track_ids()[0].index() + 1, 2);
    assert_eq!(picked.selection.windows(), [130..190, 310..400, 500..520]);
    let costs = Costs::of(&picked.selection);
    assert_eq!((costs.samples(), costs.total()), (15, 150));
    assert_eq!(own(&p, &costs, "paint_slow"), 90);
    // the spans of the recording itself are not looked at: it has a
    // "paint" on the worker's thread, and the other recording has not.
    let narrowed = picked.during.as_ref().unwrap();
    assert_eq!((narrowed.tracks.clone(), narrowed.found), (vec![1], 3));
    let selected = serde_json::to_value(SelectionSummary::of(&picked, &paint, &costs)).unwrap();
    assert_eq!(selected["during"]["file"], "spans.json");
    assert_eq!(
        selected["during"]["anchor_ns"],
        serde_json::json!([1000, 40])
    );
    // labels come from the recording that has the spans.
    let frame = asked("frame", Choice::default());
    let picked = pick(&p, &frame).unwrap();
    let rows = span_rows(&picked, RowLimit::new(10));
    let row = &rows.rows[0];
    assert_eq!(
        (row.range_ns, row.label.as_deref()),
        ([100, 200], Some("serial=1"))
    );
    assert_eq!((row.samples, row.weight), (10, 100));

    // an occurrence across the first tick is cut there, and one that
    // ends before it is counted as outside.
    let early = asked("early", Choice::default());
    let picked = pick(&p, &early).unwrap();
    let narrowed = picked.during.as_ref().unwrap();
    assert_eq!(
        (narrowed.found, narrowed.chosen, narrowed.on_clock.len()),
        (2, 2, 1)
    );
    assert_eq!(picked.selection.windows(), [0..10]);
    let costs = Costs::of(&picked.selection);
    let selected = serde_json::to_value(SelectionSummary::of(&picked, &early, &costs)).unwrap();
    assert_eq!(selected["during"]["chosen"], 2);
    assert_eq!(selected["windows"]["count"], 1);
    assert_eq!(selected["windows"]["outside"], 1);
    // Rank by raw duration before applying the anchor: the longest early
    // occurrence is wholly outside, rather than picking the shorter one.
    let slowest = asked(
        "early",
        Choice {
            slowest: Some(1),
            ..Choice::default()
        },
    );
    assert_eq!(
        pick(&p, &slowest).unwrap_err(),
        PickError::Select(SelectError::NoWindow)
    );
    // another instant moves every window: 100 ticks later, the paints
    // fall on other samples.
    let late = Pick {
        spans: Some(SpanSource {
            anchor: Anchor {
                there_ns: 1000,
                here_ns: 140,
            },
            ..source
        }),
        ..during("paint", Tracks::Default, Choice::default())
    };
    let picked = pick(&p, &late).unwrap();
    assert_eq!(picked.selection.windows(), [230..290, 410..500, 600..620]);
    // every window before the clock: nothing to ask.
    let never = Pick {
        spans: Some(SpanSource {
            anchor: Anchor {
                there_ns: 5000,
                here_ns: 0,
            },
            ..source
        }),
        ..during("paint", Tracks::Default, Choice::default())
    };
    assert_eq!(
        pick(&p, &never).unwrap_err(),
        PickError::Select(SelectError::NoWindow)
    );
    // a name that only the recording itself has is not found.
    let missing = asked("build", Choice::default());
    assert_eq!(
        pick(&p, &missing).unwrap_err(),
        PickError::NoSpan {
            name: "build".into()
        }
    );
}

#[test]
fn a_mark_after_the_last_sample_is_not_recorded_time() {
    let mut b = Builder::new("test");
    let work = b.symbol(SymbolRef::new("work")).unwrap();
    let path = b.path(&[work]).unwrap();
    let spec = TrackSpec::new("samples", Kind::Points, Unit::Time);
    let track = b.track(spec).unwrap();
    b.point(track, 0, 1, path).unwrap();
    b.point(track, 10, 1, path).unwrap();
    // an event of the application, long after the sampler stopped.
    b.mark(track, 1000, work).unwrap();
    let profile = b.finish().unwrap();
    let coverage = |window: Range<u64>| {
        let selection = Selection::track(&profile, track).within(&[window]).unwrap();
        let coverage = selection.coverage();
        (coverage.sampled, coverage.empty, coverage.unrecorded)
    };
    assert_eq!(coverage(500..600), (0, 0, 1));
    assert_eq!(coverage(3..8), (0, 1, 0));
    assert_eq!(coverage(10..11), (1, 0, 0));
    assert_eq!(coverage(11..12), (0, 0, 1));
}

#[test]
fn an_interval_in_two_windows_is_one_sample_held() {
    let mut b = Builder::new("test");
    let work = b.symbol(SymbolRef::new("work")).unwrap();
    let path = b.path(&[work]).unwrap();
    let spec = TrackSpec::new("spans", Kind::Intervals, Unit::Time);
    let track = b.track(spec).unwrap();
    b.interval(track, 0..10, path).unwrap();
    b.interval(track, 10..12, path).unwrap();
    let profile = b.finish().unwrap();
    let selection = Selection::track(&profile, track)
        .within(&[0..3, 5..8, 9..11])
        .unwrap();
    // the first interval reaches into all three windows, and the
    // second into the last.
    assert_eq!(Costs::of(&selection).samples(), 2);
    let coverage = selection.coverage();
    assert_eq!((coverage.samples, coverage.weight), (2, 3 + 3 + 2));
    assert_eq!((coverage.windows, coverage.sampled), (3, 3));
}

#[test]
fn ties_among_the_threads_of_the_span_go_to_the_most_marks() {
    let mut b = Builder::new("test");
    let paint = b.symbol(SymbolRef::new("paint")).unwrap();
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let in_f = b.path(&[f]).unwrap();
    let spec = |name, kind, tid| TrackSpec::new(name, kind, Unit::Time).thread(Some(1), Some(tid));
    let one = b.track(spec("one", Kind::Points, 1)).unwrap();
    let two = b.track(spec("two", Kind::Points, 2)).unwrap();
    let spans_one = b.track(spec("spans one", Kind::Intervals, 1)).unwrap();
    let spans_two = b.track(spec("spans two", Kind::Intervals, 2)).unwrap();
    for track in [one, two] {
        b.point(track, 5, 1, in_f).unwrap();
    }
    b.mark(two, 6, paint).unwrap();
    for track in [spans_one, spans_two] {
        b.span(track, 0..10, paint, None).unwrap();
    }
    let p = b.finish().unwrap();
    // the default track without a span, and the same order with one.
    let plain = pick(&p, &Pick::default()).unwrap();
    assert_eq!(plain.selection.track_ids()[0].index() + 1, 2);
    let asked = during("paint", Tracks::Default, Choice::default());
    let picked = pick(&p, &asked).unwrap();
    assert_eq!(picked.selection.track_ids()[0].index() + 1, 2);
}

#[test]
fn occurrences_outside_the_range_are_counted_one_by_one() {
    let mut b = Builder::new("test");
    let paint = b.symbol(SymbolRef::new("paint")).unwrap();
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let in_f = b.path(&[f]).unwrap();
    let samples = b
        .track(TrackSpec::new("samples", Kind::Points, Unit::Time))
        .unwrap();
    // two tracks of spans whose paints overlap: as windows they are
    // one stretch, as occurrences they are two.
    for (name, range) in [("a", 100..160), ("b", 150..200)] {
        let track = b
            .track(TrackSpec::new(name, Kind::Intervals, Unit::Time))
            .unwrap();
        b.span(track, range, paint, None).unwrap();
        b.span(track, 300..310, paint, None).unwrap();
    }
    for at in (0..400).step_by(10) {
        b.point(samples, at, 1, in_f).unwrap();
    }
    let p = b.finish().unwrap();
    let asked = Pick {
        range: Some(AskedRange {
            start: Some(0),
            end: Some(50),
        }),
        tracks: Tracks::Numbers(vec![1]),
        ..during("paint", Tracks::Default, Choice::default())
    };
    // nothing reaches into the range.
    assert_eq!(
        pick(&p, &asked).unwrap_err(),
        PickError::Select(SelectError::NoWindow)
    );
    let asked = Pick {
        range: Some(AskedRange {
            start: Some(0),
            end: Some(155),
        }),
        ..asked
    };
    let picked = pick(&p, &asked).unwrap();
    let narrowed = picked.during.as_ref().unwrap();
    assert_eq!((narrowed.found, narrowed.chosen), (4, 4));
    // both of the overlapping two reach in, the later two do not.
    assert_eq!(narrowed.outside, 2);
    assert_eq!(picked.selection.windows(), [100..155]);
    let costs = Costs::of(&picked.selection);
    let selected = serde_json::to_value(SelectionSummary::of(&picked, &asked, &costs)).unwrap();
    assert_eq!(selected["windows"]["count"], 1);
    assert_eq!(selected["windows"]["outside"], 2);
}

#[test]
fn coverage_summary_retains_unfiltered_totals_across_split_intervals_and_gaps() {
    use evp_query::Picked;

    let mut builder = Builder::new("coverage");
    let track = builder
        .track(TrackSpec::new("main", Kind::Intervals, Unit::Time))
        .unwrap();
    let other = builder
        .track(TrackSpec::new("second", Kind::Intervals, Unit::Time))
        .unwrap();
    let work = builder.symbol(SymbolRef::new("work")).unwrap();
    let path = builder.path(&[work]).unwrap();
    builder.mark(track, 0, work).unwrap();
    builder.interval(track, 3..10, path).unwrap();
    builder.interval(other, 15..16, path).unwrap();
    let profile = builder.finish().unwrap();
    let selection = Selection::new(&profile, &[track, other], None)
        .unwrap()
        .within(&[0..2, 3..5, 7..9, 10..12, 15..16])
        .unwrap()
        .focus(|_| false);
    let picked = Picked {
        selection,
        compatible: vec![],
        default: false,
        during: None,
    };
    let asked = Pick {
        focus: Some("missing"),
        ..Pick::default()
    };
    let summary = SelectionSummary::of(&picked, &asked, &Costs::of(&picked.selection));
    assert_eq!((summary.samples, summary.weight), (0, 0));
    let windows = summary.windows.unwrap();
    assert_eq!(
        (
            windows.count,
            windows.sampled,
            windows.empty,
            windows.unrecorded
        ),
        (5, 3, 1, 1)
    );
    assert_eq!(
        (windows.time_ns, windows.samples, windows.weight),
        (9, 2, 5)
    );
}

#[test]
fn placed_labels_borrow_the_span_recording_until_rows_are_owned() {
    let rows = {
        let p = frames();
        let mut builder = Builder::new("external labels");
        let frame = builder.symbol(SymbolRef::new("frame")).unwrap();
        let track = builder
            .track(TrackSpec::new("ui", Kind::Intervals, Unit::Time).thread(Some(7), Some(70)))
            .unwrap();
        let repeated = "é frame";
        for (range, label) in [
            (0..10, Some(repeated)),
            (10..30, Some(repeated)),
            (40..50, Some("")),
            (60..70, None),
            (80..90, Some(repeated)),
            (100..110, Some("another")),
        ] {
            builder.span(track, range, frame, label).unwrap();
        }
        let source = builder.finish().unwrap();
        let asked = || Pick {
            spans: Some(SpanSource {
                profile: &source,
                path: "external",
                anchor: Anchor {
                    there_ns: 20,
                    here_ns: 0,
                },
            }),
            ..during("frame", Tracks::Default, Choice::default())
        };
        let picked = pick(&p, &asked()).unwrap();
        let narrowed = picked.during.as_ref().unwrap();
        assert_eq!(
            (narrowed.found, narrowed.chosen, narrowed.outside),
            (6, 6, 1)
        );
        let placed = &narrowed.on_clock;
        assert_eq!(
            placed
                .iter()
                .map(|row| (row.number, row.range.clone(), row.label))
                .collect::<Vec<_>>(),
            [
                (2, 0..10, Some(repeated)),
                (3, 20..30, Some("")),
                (4, 40..50, None),
                (5, 60..70, Some(repeated)),
                (6, 80..90, Some("another"))
            ]
        );
        // Repeated occurrences share the interned text even after clock clipping.
        let model_label = source.track(track).spans()[0].label.unwrap();
        for index in [0, 3] {
            assert_eq!(
                placed[index].label.unwrap().as_ptr(),
                source.label(model_label).as_ptr()
            );
        }
        let limited = span_rows(&picked, RowLimit::new(1));
        assert_eq!((limited.rows.len(), limited.total), (1, 5));
        let filtered = pick(
            &p,
            &Pick {
                choice: Choice {
                    label: Some(repeated.into()),
                    ..Choice::default()
                },
                ..asked()
            },
        )
        .unwrap();
        let filtered = span_rows(&filtered, RowLimit::NONE);
        assert_eq!(
            filtered
                .rows
                .iter()
                .map(|row| row.number)
                .collect::<Vec<_>>(),
            [2, 5]
        );
        // Emitted rows remain independent of both profiles and the pick.
        span_rows(&picked, RowLimit::NONE)
    };
    assert_eq!(rows.total, 5);
    assert_eq!(
        rows.rows
            .iter()
            .map(|row| row.label.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("é frame"),
            Some(""),
            None,
            Some("é frame"),
            Some("another")
        ]
    );
    assert_eq!(
        serde_json::to_value(rows).unwrap()["rows"][0]["label"],
        "é frame"
    );
}

fn wide_thread_profiles(
    preferred: usize,
    all_mismatch: bool,
    span_count: usize,
) -> (Profile, Profile) {
    let mut cpu = Builder::new("cpu");
    let work = cpu.symbol(SymbolRef::new("work")).unwrap();
    let path = cpu.path(&[work]).unwrap();
    let mut spans = Builder::new("spans");
    let paint = spans.symbol(SymbolRef::new("paint")).unwrap();
    for i in 0..640 {
        let tid = (i % 7 != 0).then_some(i as u64 + 1);
        let pid = (i % 3 != 0).then_some(7);
        let id = cpu
            .track(TrackSpec::new(&format!("cpu {i}"), Kind::Points, Unit::Time).thread(pid, tid))
            .unwrap();
        let samples = match i {
            116 => 4, // matching, busiest eligible point track
            117 => 8, // wrong PID, must not win
            _ => 1,
        };
        for _ in 0..samples {
            cpu.point(id, 5, 1, path).unwrap();
        }
        if i == preferred {
            cpu.prefer(id);
        }

        if i >= span_count {
            continue;
        }
        // Interleaved matches, different PID for the same numeric
        // TID, unknown TID and PID-less identities.
        let (span_process, span_thread) = if all_mismatch {
            (Some(99), Some(i as u64 + 1))
        } else {
            match i % 4 {
                0 => (pid, tid),
                1 => (Some(99), tid),
                2 => (pid, None),
                _ => (pid, Some(i as u64 + 1)),
            }
        };
        let id = spans
            .track(
                TrackSpec::new(&format!("span {i}"), Kind::Intervals, Unit::Time)
                    .thread(span_process, span_thread),
            )
            .unwrap();
        spans.span(id, 0..10, paint, None).unwrap();
    }
    // This matching interval track is busier than every point track,
    // but it cannot be admitted by the default sample selection.
    let interval = cpu
        .track(TrackSpec::new("not points", Kind::Intervals, Unit::Time).thread(Some(7), Some(117)))
        .unwrap();
    for tick in 0..16 {
        cpu.interval(interval, tick..tick + 1, path).unwrap();
    }
    if span_count >= 600 && !all_mismatch {
        // Many-to-one thread identity must retain both original span IDs.
        let extra = spans
            .track(
                TrackSpec::new("duplicate thread", Kind::Intervals, Unit::Time)
                    .thread(Some(7), Some(117)),
            )
            .unwrap();
        spans.span(extra, 0..10, paint, None).unwrap();
    }
    (cpu.finish().unwrap(), spans.finish().unwrap())
}

#[test]
fn large_thread_matching_preserves_identity_order_preference_and_no_match_fallback() {
    let same_thread = |a: &evp_model::Track, b: &evp_model::Track| {
        let (a, b) = (a.thread(), b.thread());
        a.tid.is_some() && a.tid == b.tid && a.pid == b.pid
    };
    for (preferred, all_mismatch, span_count) in [
        (4, false, 640),
        (5, false, 600),
        (4, true, 640),
        (5, false, 16),
        (5, false, 511),
        (5, false, 512),
    ] {
        let (cpu, spans) = wide_thread_profiles(preferred, all_mismatch, span_count);
        let span_profile = SpanSource {
            profile: &spans,
            path: "synthetic",
            anchor: Anchor {
                there_ns: 0,
                here_ns: 0,
            },
        };
        let has_match = |id| {
            spans
                .track_ids()
                .any(|span| same_thread(cpu.track(id), spans.track(span)))
        };
        let preferred = cpu.preferred().unwrap();
        let expected_default = if has_match(preferred) {
            preferred
        } else {
            cpu.track_ids()
                .filter(|&id| cpu.track(id).kind() == Kind::Points && has_match(id))
                .max_by_key(|&id| {
                    let track = cpu.track(id);
                    (
                        track.samples().len(),
                        track.marks().len(),
                        std::cmp::Reverse(id),
                    )
                })
                .unwrap_or(preferred)
        };
        for selector in [Tracks::Default, Tracks::All, Tracks::Numbers(vec![8, 1, 5])] {
            let expected_selected: Vec<_> = match &selector {
                Tracks::Default => vec![expected_default],
                Tracks::All => cpu
                    .track_ids()
                    .filter(|&id| cpu.track(id).kind() == Kind::Points)
                    .collect(),
                Tracks::Numbers(numbers) => numbers.iter().map(|&n| id(&cpu, n)).collect(),
                Tracks::Prefix(_) => unreachable!(),
            };
            let mut expected_spans: Vec<_> = spans
                .track_ids()
                .filter(|&span| {
                    expected_selected
                        .iter()
                        .any(|&cpu_id| same_thread(cpu.track(cpu_id), spans.track(span)))
                })
                .map(TrackId::number)
                .collect();
            if expected_spans.is_empty() {
                expected_spans = spans.track_ids().map(TrackId::number).collect();
            }
            let asked = Pick {
                tracks: selector,
                during: Some("paint"),
                spans: Some(span_profile),
                ..Default::default()
            };
            let picked = pick(&cpu, &asked).unwrap();
            assert_eq!(picked.selection.track_ids(), expected_selected);
            let narrowed = picked.during.unwrap();
            assert_eq!(narrowed.tracks, expected_spans);
            assert_eq!(narrowed.chosen, narrowed.tracks.len());
        }
    }
}

#[test]
fn dense_numbered_choices_preserve_order_labels_duration_and_unordered_input() {
    let mut b = Builder::new("dense choices");
    let frame = b.symbol(SymbolRef::new("frame")).unwrap();
    let track = b
        .track(TrackSpec::new("frames", Kind::Intervals, Unit::Time))
        .unwrap();
    for i in 0..1024 {
        b.span(
            track,
            i * 20..i * 20 + 1 + i % 9,
            frame,
            match i % 3 {
                0 => Some("keep"),
                1 => Some("other"),
                _ => None,
            },
        )
        .unwrap();
    }
    let p = b.finish().unwrap();
    let original = occurrences(&p, &[track], "frame");
    for count in [1, 16, 17, 127, 128, 255, 256, 512, 1024, 4096, 4097] {
        let mut requested: Vec<_> = (0..count).map(|i| 1 + (i * 137) % 1024).collect();
        requested[0] = 0;
        requested[count - 1] = 1025;
        let mut sorted = requested.clone();
        sorted.sort_unstable();
        let repeated = (0..count).map(|i| 1 + (i / 2) % 1024).collect::<Vec<_>>();
        for requested in [requested, sorted, repeated] {
            for order in 0..7 {
                let mut all = original.clone();
                match order {
                    1 => all.reverse(),
                    2 => all.retain(|o| o.number % 2 == 0),
                    3 => all.truncate(255),
                    4 => all.truncate(256),
                    5 => all.iter_mut().for_each(|o| o.number = o.number.div_ceil(2)),
                    6 => {
                        let end = all.len() - 1;
                        all.swap(end, end - 1);
                    }
                    _ => {}
                }
                for (longer, label, slowest) in [
                    (None, None, None),
                    (Some(4), None, None),
                    (None, Some("keep"), None),
                    (Some(4), Some("keep"), Some(17)),
                ] {
                    let choice = Choice {
                        numbers: Some(requested.clone()),
                        longer,
                        label: label.map(str::to_owned),
                        slowest,
                    };
                    let mut expected: Vec<_> = all
                        .iter()
                        .filter(|o| {
                            requested.contains(&o.number)
                                && longer.is_none_or(|ticks| o.ticks() >= ticks)
                                && label.is_none_or(|text| {
                                    o.label.is_some_and(|id| p.label(id) == text)
                                })
                        })
                        .cloned()
                        .collect();
                    if let Some(n) = slowest
                        && n < expected.len()
                    {
                        expected.sort_by_key(|o| (std::cmp::Reverse(o.ticks()), o.number));
                        expected.truncate(n);
                        expected.sort_by_key(|o| o.number);
                    }
                    assert_eq!(
                        choice.of(&p, all.clone()),
                        expected,
                        "count={count} order={order}"
                    );
                }
            }
        }
    }
}

#[test]
fn occurrence_join_numbering_preserves_stable_ties_and_repeated_tracks() {
    let mut builder = Builder::new("joins");
    let work = builder.symbol(SymbolRef::new("work")).unwrap();
    let other = builder.symbol(SymbolRef::new("other")).unwrap();
    let tracks = ["a", "empty for work", "b"].map(|name| {
        builder
            .track(TrackSpec::new(name, Kind::Intervals, Unit::Time))
            .unwrap()
    });
    let [a, gap, b] = tracks;
    builder.span(a, 0..3, work, None).unwrap();
    builder.span(a, 10..12, work, None).unwrap();
    builder.span(gap, 8..9, other, None).unwrap();
    builder.span(b, 10..15, work, None).unwrap();
    builder.span(b, 20..25, work, None).unwrap();
    let profile = builder.finish().unwrap();
    assert_eq!(
        ranges(&occurrences(&profile, &[a, gap, b], "work")),
        [(1, 1, 0..3), (2, 1, 10..12), (3, 3, 10..15), (4, 3, 20..25)]
    );
    assert_eq!(
        ranges(&occurrences(&profile, &[b, gap, a], "work")),
        [(1, 1, 0..3), (2, 3, 10..15), (3, 1, 10..12), (4, 3, 20..25)]
    );
    assert_eq!(
        ranges(&occurrences(&profile, &[a, b, a], "work")),
        [
            (1, 1, 0..3),
            (2, 1, 0..3),
            (3, 1, 10..12),
            (4, 3, 10..15),
            (5, 1, 10..12),
            (6, 3, 20..25)
        ]
    );
    assert_eq!(occurrences(&profile, &[], "work"), []);
    assert_eq!(occurrences(&profile, &tracks, "absent"), []);
}

/// Two threads whose stacks are exact intervals, each with a track of
/// spans. The worker has more stacks, and the spans of the main thread
/// give more samples than its stacks do.
fn exact_threads(points_too: bool, prefer: Option<&str>) -> Profile {
    let mut b = Builder::new("test");
    let [request, a, c] = ["request", "a", "c"].map(|n| b.symbol(SymbolRef::new(n)).unwrap());
    let [on_a, on_c] = [a, c].map(|f| b.path(&[f]).unwrap());
    let spec = |name, kind, tid| TrackSpec::new(name, kind, Unit::Time).thread(Some(7), Some(tid));
    let main = b.track(spec("main", Kind::Intervals, 70)).unwrap();
    let worker = b.track(spec("worker", Kind::Intervals, 71)).unwrap();
    let main_spans = b.track(spec("main spans", Kind::Intervals, 70)).unwrap();
    match prefer {
        Some("main") => b.prefer(main),
        Some("worker") => b.prefer(worker),
        _ => {}
    }
    b.interval(main, 0..10, on_a).unwrap();
    b.interval(main, 10..40, on_c).unwrap();
    for at in 0..9 {
        b.interval(worker, at * 4..at * 4 + 4, on_a).unwrap();
    }
    for at in 0..4 {
        b.span(main_spans, at * 10..at * 10 + 5, request, None)
            .unwrap();
    }
    if points_too {
        let points = b.track(spec("main points", Kind::Points, 70)).unwrap();
        b.point(points, 11, 1, on_c).unwrap();
    }
    b.finish().unwrap()
}

/// The process and the thread of a track, as far as they are known.
type Ids = (Option<u64>, Option<u64>);

/// A track of spans and one of samples, on the threads given.
fn apart(spans: Ids, samples: Ids) -> Profile {
    let mut b = Builder::new("test");
    let [request, work] = ["request", "work"].map(|n| b.symbol(SymbolRef::new(n)).unwrap());
    let path = b.path(&[work]).unwrap();
    let spec = |name, kind, (pid, tid)| TrackSpec::new(name, kind, Unit::Time).thread(pid, tid);
    let log = b.track(spec("log", Kind::Intervals, spans)).unwrap();
    let cpu = b.track(spec("cpu", Kind::Points, samples)).unwrap();
    b.span(log, 0..20, request, None).unwrap();
    for at in [0, 10, 20] {
        b.point(cpu, at, 10, path).unwrap();
    }
    b.finish().unwrap()
}

#[test]
fn a_default_track_of_another_thread_is_told() {
    let told = |p: &Profile, asked: &Pick<'_>| {
        let picked = pick(p, asked).unwrap();
        let selected = SelectionSummary::of(&picked, asked, &Costs::of(&picked.selection));
        assert_eq!(selected.tracks, [2]);
        selected.during.unwrap().other_thread
    };
    let request = |tracks| during("request", tracks, Choice::default());
    let default = request(Tracks::Default);
    let ids = |pid, tid| (Some(pid), Some(tid));
    for (spans, samples, other) in [
        (ids(7, 70), ids(7, 71), true),
        (ids(7, 70), ids(8, 70), true),
        ((None, Some(70)), ids(7, 71), true),
        (ids(7, 70), ids(7, 70), false),
        // two processes have no thread in common.
        ((Some(7), None), ids(8, 71), true),
        (ids(7, 70), (Some(8), None), true),
        ((Some(7), None), (Some(8), None), true),
        // they can be one thread.
        ((Some(7), None), (Some(7), None), false),
        ((None, Some(70)), ids(7, 70), false),
        ((Some(7), None), ids(7, 71), false),
        (ids(7, 70), (None, None), false),
        ((None, None), (None, None), false),
        // an id that a chrome event leaves out is read as 0.
        (ids(7, 0), ids(7, 71), false),
        (ids(7, 70), ids(7, 0), false),
        (ids(0, 70), ids(7, 70), false),
        ((Some(0), None), ids(7, 70), false),
    ] {
        let p = apart(spans, samples);
        assert_eq!(told(&p, &default), other, "{spans:?} {samples:?}");
        // the same when the spans are of another recording.
        let (log, cpu) = (apart(spans, (None, None)), apart((None, None), samples));
        let across = Pick {
            spans: Some(SpanSource {
                profile: &log,
                path: "log.json",
                anchor: Anchor {
                    there_ns: 0,
                    here_ns: 0,
                },
            }),
            ..default.clone()
        };
        assert_eq!(told(&cpu, &across), other, "{spans:?} {samples:?}");
    }
    // the user named the tracks.
    let p = apart(ids(7, 70), ids(7, 71));
    for tracks in [
        Tracks::All,
        Tracks::Numbers(vec![2]),
        Tracks::Prefix("cpu".into()),
    ] {
        assert!(!told(&p, &request(tracks)));
    }
}

#[test]
fn a_thread_with_exact_stacks_is_asked_for_them_and_not_for_its_spans() {
    let selected = |p: &Profile, name| {
        let picked = pick(p, &during(name, Tracks::Default, Choice::default())).unwrap();
        let tracks: Vec<_> = picked
            .selection
            .track_ids()
            .iter()
            .map(|t| t.number())
            .collect();
        (tracks, Costs::of(&picked.selection).total())
    };
    // without a span the worker is the default, and with one the
    // stacks of its thread are.
    let p = exact_threads(false, None);
    assert_eq!(evp_query::default_track(&p, true), Some(id(&p, 2)));
    assert_eq!(selected(&p, "request"), (vec![1], 20));
    // points of the thread still come first.
    let p = exact_threads(true, None);
    assert_eq!(selected(&p, "request"), (vec![4], 1));
    // unless the file prefers the exact ones, and they are of the thread.
    let p = exact_threads(true, Some("main"));
    assert_eq!(selected(&p, "request"), (vec![1], 20));
    let p = exact_threads(true, Some("worker"));
    assert_eq!(selected(&p, "request"), (vec![4], 1));
}

// ---- comparing per occurrence ----

/// Spans named `op` on a track for each list, all of one thread, and
/// samples at a tick with a weight.
fn ops(spans: &[&[Range<u64>]], samples: &[(u64, &str, u64)]) -> Profile {
    let mut b = Builder::new("test");
    let op = b.symbol(SymbolRef::new("op")).unwrap();
    let spec = |name, kind| TrackSpec::new(name, kind, Unit::Time).thread(Some(7), Some(70));
    let cpu = b.track(spec("cpu", Kind::Points)).unwrap();
    for spans in spans {
        let log = b.track(spec("log", Kind::Intervals)).unwrap();
        for span in *spans {
            b.span(log, span.clone(), op, None).unwrap();
        }
    }
    for &(at, name, weight) in samples {
        let symbol = b.symbol(SymbolRef::new(name)).unwrap();
        let path = b.path(&[symbol]).unwrap();
        b.point(cpu, at, weight, path).unwrap();
    }
    b.finish().unwrap()
}

/// The order of a comparison by weight, with the two own costs of each
/// row, and how many did not change.
type Compared = (Vec<(String, u64, u64)>, usize);

fn compared(before: &Profile, after: &Profile, each: bool) -> Result<Compared, DiffError> {
    let asked = during("op", Tracks::Default, Choice::default());
    let picked = [before, after].map(|p| pick(p, &asked).unwrap());
    let costs = [&picked[0], &picked[1]].map(|p| Costs::of(&p.selection));
    let side = |i: usize| Side {
        selection: &picked[i].selection,
        costs: &costs[i],
        occurrences: Occurrences::of(&picked[i]).filter(|_| each),
    };
    let (sort, cost) = (DiffSort::Weight, DiffCost::Own);
    let diff = evp_query::diff(side(0), side(1), &[], sort, cost, RowLimit::new(0))?;
    assert_eq!(diff.each.is_some(), each);
    let rows = diff.rows.iter();
    let rows = rows.map(|row| (row.name.to_owned(), row.before.own, row.after.own));
    Ok((rows.collect(), diff.unchanged))
}

#[test]
fn means_are_compared_exactly_and_the_rows_keep_the_sums() {
    let thirds = ops(
        &[&[0..10, 10..20, 20..30]],
        &[(0, "same", 2), (1, "wait", 1), (2, "gone", 4), (29, "x", 3)],
    );
    let half = ops(
        &[&[0..10, 10..28, 28..30, 30..40, 40..50, 50..60]],
        &[(0, "same", 4), (1, "wait", 20), (2, "new", 9), (59, "x", 6)],
    );
    let row = |name: &str, before, after| (name.to_owned(), before, after);
    // 20/6 - 1/3 = 18/6, 9/6, 4/3 = 8/6. 2/3 is 4/6, and 3/3 is 6/6.
    assert_eq!(
        compared(&thirds, &half, true).unwrap(),
        (
            vec![row("wait", 1, 20), row("new", 0, 9), row("gone", 4, 0)],
            2
        )
    );
    // the sums rank otherwise and nothing stays the same.
    let (sums, unchanged) = compared(&thirds, &half, false).unwrap();
    assert_eq!((sums.len(), unchanged), (5, 0));
    // means that a float cannot tell apart.
    let large = 1 << 61;
    let two = ops(&[&[0..10, 10..20]], &[(0, "f", large), (19, "f", large)]);
    let one = ops(&[&[0..10]], &[(0, "f", large + 1)]);
    assert_eq!(
        compared(&two, &one, true).unwrap(),
        (vec![row("f", 2 * large, large + 1)], 0)
    );
    let one = ops(&[&[0..10]], &[(0, "f", large)]);
    assert_eq!(compared(&two, &one, true).unwrap(), (vec![], 1));
}

#[test]
fn occurrences_are_counted_where_samples_were_recorded() {
    let counted = |spans: &[&[Range<u64>]], samples: &[u64], range| {
        let samples: Vec<_> = samples.iter().map(|&at| (at, "f", 1)).collect();
        let p = ops(spans, &samples);
        let asked = Pick {
            range,
            ..during("op", Tracks::Default, Choice::default())
        };
        let n = Occurrences::of(&pick(&p, &asked).unwrap()).unwrap();
        (n.counted, n.left_out, n.overlapping)
    };
    let all: [&[Range<u64>]; 1] = [&[0..5, 10..20, 20..30, 40..50, 60..70]];
    // the samples go from 12 to 45: the first and the last are left out.
    // 20..30 holds none and counts.
    assert_eq!(counted(&all, &[12, 45], None), (3, 2, 0));
    // the end of the last sample is the end of what was recorded.
    assert_eq!(counted(&all, &[12, 39], None), (2, 3, 0));
    let range = |start, end| {
        Some(AskedRange {
            start: Some(start),
            end: Some(end),
        })
    };
    assert_eq!(counted(&all, &[0, 69], range(15, 41)), (3, 2, 0));
    // on two tracks they can overlap. touching is not overlapping.
    let two: [&[Range<u64>]; 2] = [&[0..30, 40..50], &[10..20, 25..40]];
    assert_eq!(counted(&two, &[0, 49], None), (4, 0, 2));
    // no window holds a sample: there is no mean.
    let (a, b) = (
        ops(&[&[0..5]], &[(8, "f", 1)]),
        ops(&[&[0..5]], &[(2, "f", 1)]),
    );
    for (before, after, side) in [
        (&a, &b, EmptySide::Before),
        (&b, &a, EmptySide::After),
        (&a, &a, EmptySide::Both),
    ] {
        assert_eq!(
            compared(before, after, true).unwrap_err(),
            DiffError::NoOccurrence(side)
        );
        assert!(compared(before, after, false).is_ok());
    }
    // without a span there are none.
    let whole = Pick::default();
    assert_eq!(Occurrences::of(&pick(&b, &whole).unwrap()), None);
}
