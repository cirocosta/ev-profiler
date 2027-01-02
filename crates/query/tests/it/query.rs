//! Picking a selection and the answers that are printed.
// fixtures name a builder, tracks, a profile and symbols with one letter.
#![allow(clippy::many_single_char_names)]

use evp_analysis::{Cost, Costs, SelectError, Sort};
use evp_model::{Builder, Kind, Profile, SymbolRef, TrackSpec, Unit};
use evp_query::RowLimit;
use evp_query::{
    AskedRange, ClockFor, Cut, DiffCost, DiffError, DiffSort, EmptySide, GroupBy, Omitted, Pick,
    PickError, Picked, Recording, SelectionSummary, Side, Skip, Status, Tracks, callers,
    default_track, diff, folded, functions, groups, pick, share_change, tree,
};

fn track(name: &str, kind: Kind, unit: Unit) -> TrackSpec<'_> {
    TrackSpec::new(name, kind, unit)
}

/// Stacks as `a;b;c` with a weight, on one aggregate track.
fn stacks(lines: &[(&str, u64)]) -> Profile {
    let mut b = Builder::new("test");
    let t = b
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    for &(stack, weight) in lines {
        let mut path = evp_model::PathId::ROOT;
        for frame in stack.split(';') {
            let (name, module) = frame.split_once('@').unwrap_or((frame, ""));
            let symbol = b.symbol(SymbolRef::new(name).module(module)).unwrap();
            path = b.push(path, symbol).unwrap();
        }
        b.add(t, weight, path).unwrap();
    }
    b.finish().unwrap()
}

/// Two threads on a clock, a busier third of another unit, and one
/// track without a clock.
fn threads() -> Profile {
    let mut b = Builder::new("test");
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let g = b.symbol(SymbolRef::new("g")).unwrap();
    let pf = b.path(&[f]).unwrap();
    let pg = b.path(&[f, g]).unwrap();
    let one = b.track(track("one", Kind::Points, Unit::Time)).unwrap();
    let two = b.track(track("two", Kind::Points, Unit::Time)).unwrap();
    let heap = b
        .track(track("heap", Kind::Aggregate, Unit::Bytes))
        .unwrap();
    let wall = b.track(track("wall", Kind::Intervals, Unit::Time)).unwrap();
    b.point(one, 100, 5, pf).unwrap();
    b.point(one, 110, 7, pg).unwrap();
    b.point(two, 105, 3, pg).unwrap();
    b.point(two, 120, 4, pg).unwrap();
    b.point(two, 130, 1, pf).unwrap();
    b.mark(two, 125, f).unwrap();
    for _ in 0..4 {
        b.add(heap, 64, pg).unwrap();
    }
    b.interval(wall, 100..104, pf).unwrap();
    b.finish().unwrap()
}

fn numbers(picked: &Picked<'_>) -> Vec<usize> {
    picked
        .selection
        .track_ids()
        .iter()
        .map(|id| id.index() + 1)
        .collect()
}

fn with(tracks: Tracks) -> Pick<'static> {
    Pick {
        tracks,
        ..Pick::default()
    }
}

#[test]
fn tracks_by_default_by_number_and_all() {
    let p = threads();
    // the most samples. no format preference here.
    let picked = pick(&p, &Pick::default()).unwrap();
    assert_eq!(numbers(&picked), [3]);
    assert!(picked.default && picked.compatible.is_empty());
    // several, once each, in the order given.
    let picked = pick(&p, &with(Tracks::Numbers(vec![2, 1, 2]))).unwrap();
    assert_eq!(numbers(&picked), [2, 1]);
    assert!(!picked.default);
    // the tracks that measure the same and were not selected.
    let picked = pick(&p, &with(Tracks::Numbers(vec![1]))).unwrap();
    assert_eq!(
        picked
            .compatible
            .iter()
            .map(|id| id.index() + 1)
            .collect::<Vec<_>>(),
        [2]
    );
    // a number that no track of the recording has.
    for number in [0, 5] {
        let error = pick(&p, &with(Tracks::Numbers(vec![1, number]))).unwrap_err();
        assert_eq!(error, PickError::Track { number, count: 4 });
        assert_eq!(
            error.to_string(),
            format!("there is no track {number}: the recording has tracks 1 to 4")
        );
    }
    // the model refuses tracks that do not add up.
    let error = pick(&p, &with(Tracks::Numbers(vec![1, 3]))).unwrap_err();
    assert_eq!(
        error,
        PickError::Select(SelectError::Incompatible { first: 0, other: 2 })
    );
    assert_eq!(
        pick(&p, &with(Tracks::Numbers(vec![]))).unwrap_err(),
        PickError::Select(SelectError::NoTracks)
    );
}

#[test]
fn the_format_s_preference_wins_and_all_follows_it() {
    let mut b = Builder::new("test");
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let busy = b
        .track(track("busy", Kind::Aggregate, Unit::Count))
        .unwrap();
    let one = b.track(track("one", Kind::Aggregate, Unit::Bytes)).unwrap();
    let two = b.track(track("two", Kind::Aggregate, Unit::Bytes)).unwrap();
    for _ in 0..3 {
        b.add(busy, 1, path).unwrap();
    }
    b.add(one, 10, path).unwrap();
    b.add(two, 20, path).unwrap();
    b.prefer(two);
    let p = b.finish().unwrap();
    assert_eq!(
        default_track(&p, false).map(evp_model::TrackId::index),
        Some(2)
    );
    assert_eq!(numbers(&pick(&p, &Pick::default()).unwrap()), [3]);
    let all = pick(&p, &with(Tracks::All)).unwrap();
    assert_eq!(numbers(&all), [2, 3]);
    assert_eq!(Costs::of(&all.selection).total(), 30);
}

#[test]
fn a_range_is_on_the_clock_and_needs_one() {
    let p = threads();
    let ranged = |(start, end), tracks| {
        pick(
            &p,
            &Pick {
                tracks,
                range: Some(AskedRange { start, end }),
                ..Pick::default()
            },
        )
    };
    // the busiest track with a clock, not the heap.
    let picked = ranged((Some(5), None), Tracks::Default).unwrap();
    assert_eq!(numbers(&picked), [2]);
    // the end is clipped to the recording.
    assert_eq!(*picked.selection.range(), 5..31);
    assert_eq!(Costs::of(&picked.selection).total(), 8);
    let picked = ranged((None, Some(6)), Tracks::All).unwrap();
    assert_eq!(
        (numbers(&picked), picked.selection.range().clone()),
        (vec![1, 2], 0..6)
    );
    assert_eq!(Costs::of(&picked.selection).total(), 8);
    for range in [(Some(31), None), (Some(9), Some(9)), (Some(9), Some(2))] {
        let error = ranged(range, Tracks::Default).unwrap_err();
        assert_eq!(error, PickError::Outside { duration: 31 }, "{range:?}");
    }
    // a track without a clock takes no range.
    let error = ranged((None, Some(6)), Tracks::Numbers(vec![3])).unwrap_err();
    let needs = ClockFor::Range;
    assert_eq!(
        error,
        PickError::NoClock {
            needs,
            track: Some(3)
        }
    );
    assert_eq!(
        error.to_string(),
        "a range needs a clock. Track 3 holds weights without timestamps"
    );
    let flat = stacks(&[("a", 1)]);
    let error = pick(
        &flat,
        &Pick {
            range: Some(AskedRange {
                start: None,
                end: None,
            }),
            ..Pick::default()
        },
    )
    .unwrap_err();
    assert_eq!(error, PickError::NoClock { needs, track: None });
}

#[test]
fn the_recording_and_the_selection_as_values() {
    let p = threads();
    let asked = Pick {
        tracks: Tracks::Numbers(vec![2]),
        range: Some(AskedRange {
            start: Some(4),
            end: Some(26),
        }),
        ignore: Some("g"),
        ..Pick::default()
    };
    let picked = pick(&p, &asked).unwrap();
    let costs = Costs::of(&picked.selection);
    let recording = serde_json::to_value(Recording::of(&p, "run.txt")).unwrap();
    assert_eq!(
        recording,
        serde_json::json!({
            "path": "run.txt", "format": "test", "origin_ns": "100", "duration_ns": 31,
            "functions": 2, "preferred": null, "notes": [],
            "tracks": [
                {"number": 1, "name": "one", "kind": "points", "unit": "time", "event": null,
                 "process": null, "pid": null, "tid": null, "samples": 2, "marks": 0,
                 "weight": 12, "extent_ns": [0, 11], "cpu": null},
                {"number": 2, "name": "two", "kind": "points", "unit": "time", "event": null,
                 "process": null, "pid": null, "tid": null, "samples": 3, "marks": 1,
                 "weight": 8, "extent_ns": [5, 31], "cpu": null},
                {"number": 3, "name": "heap", "kind": "aggregate", "unit": "bytes", "event": null,
                 "process": null, "pid": null, "tid": null, "samples": 4, "marks": 0,
                 "weight": 256, "extent_ns": null, "cpu": null},
                {"number": 4, "name": "wall", "kind": "intervals", "unit": "time", "event": null,
                 "process": null, "pid": null, "tid": null, "samples": 1, "marks": 0,
                 "weight": 4, "extent_ns": [0, 4], "cpu": null},
            ],
        })
    );
    let selected = serde_json::to_value(SelectionSummary::of(&picked, &asked, &costs)).unwrap();
    assert_eq!(
        selected,
        serde_json::json!({
            "tracks": [2], "compatible": [1], "kind": "points", "unit": "time", "event": null,
            "range": [4, 26], "explicit": true, "samples": 0, "marks": 1, "weight": 0,
            "filter": {"focus": null, "ignore": "g", "samples": 2, "weight": 7},
            "during": null, "windows": null,
        })
    );
    // a recording without a clock has no length, and its range is weight.
    let flat = stacks(&[("a;b", 3), ("a", 2)]);
    assert_eq!(Recording::of(&flat, "-").duration_ns, 0);
    let picked = pick(&flat, &Pick::default()).unwrap();
    let selected = SelectionSummary::of(&picked, &Pick::default(), &Costs::of(&picked.selection));
    assert_eq!(
        (selected.range, selected.explicit, selected.weight),
        ([0, 5], false, 5)
    );
    assert!(selected.filter.is_none() && selected.default);
}

#[test]
fn skipped_frames_are_named_in_the_selection_and_gone_from_the_answers() {
    let p = stacks(&[
        ("main@app;take@app;lock@libc.so;wait@[kernel]", 5),
        ("main@app;take@app;wait@[kernel]", 2),
        ("main@app;take@app", 1),
        ("wait@[kernel]", 1),
        ("main@app;copy@libc.so;main@app", 1),
    ]);
    let skip = [
        Skip::Module("[kernel]".into()),
        Skip::Function("lock".into()),
        Skip::Function("copy".into()),
    ];
    let asked = Pick {
        // a filter sees what is skipped.
        focus: Some("wait"),
        skip: &skip,
        ..Pick::default()
    };
    let picked = pick(&p, &asked).unwrap();
    let costs = Costs::of(&picked.selection);
    let selected = SelectionSummary::of(&picked, &asked, &costs);
    assert_eq!(
        serde_json::to_value(selected.skip).unwrap(),
        serde_json::json!({
            "frames": [{"module": "[kernel]"}, {"function": "lock"}, {"function": "copy"}],
            "functions": 3, "weight": 8,
        })
    );
    assert_eq!((selected.weight, selected.filter.unwrap().weight), (8, 10));
    let rows = |pick: &Pick<'_>| {
        let picked = evp_query::pick(&p, pick).unwrap();
        let costs = Costs::of(&picked.selection);
        let all = Cut {
            min_weight: 0,
            depth: 64,
            limit: RowLimit::NONE,
        };
        tree(picked.selection.table(), &costs, all)
            .rows
            .iter()
            .map(|r| (r.depth, r.function.name.to_owned(), r.own, r.total))
            .collect::<Vec<_>>()
    };
    let row = |depth, name: &str, own, total| (depth, name.to_owned(), own, total);
    assert_eq!(
        rows(&asked),
        [
            row(0, "main", 0, 7),
            row(1, "take", 7, 7),
            row(0, "[skipped]", 1, 1)
        ]
    );
    // without the filter a callback is next to what it was called for.
    assert_eq!(
        rows(&Pick {
            focus: None,
            ..asked
        }),
        [
            row(0, "main", 0, 9),
            row(1, "take", 8, 8),
            row(1, "main", 1, 1),
            row(0, "[skipped]", 1, 1)
        ]
    );
}

/// One stack of each kind: left as it is, shortened, and left out as a
/// whole. The sites say where the two frames of the program were seen.
fn partly_skipped(sites: bool) -> Profile {
    let mut b = Builder::new("test");
    let t = b
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    let main = b.symbol(SymbolRef::new("main").module("app")).unwrap();
    let bare = b.symbol(SymbolRef::new("bare")).unwrap();
    let idle = b
        .symbol(SymbolRef::new("idle").module("[kernel]").file("idle.c", 9))
        .unwrap();
    if sites {
        b.sampled_sites();
    }
    let in_main = if sites {
        b.push_site(evp_model::PathId::ROOT, main, "main.c", 3)
            .unwrap()
    } else {
        b.push(evp_model::PathId::ROOT, main).unwrap()
    };
    let in_bare = b.push(evp_model::PathId::ROOT, bare).unwrap();
    let main_idle = b.push(in_main, idle).unwrap();
    let alone = b.push(evp_model::PathId::ROOT, idle).unwrap();
    for (path, weight) in [(in_main, 1), (main_idle, 2), (in_bare, 4), (alone, 8)] {
        b.add(t, weight, path).unwrap();
    }
    b.finish().unwrap()
}

#[test]
fn stacks_that_were_skipped_as_a_whole_are_a_group_of_their_own() {
    let skip = [Skip::Module("[kernel]".into())];
    let asked = Pick {
        skip: &skip,
        ..Pick::default()
    };
    for sites in [false, true] {
        let p = partly_skipped(sites);
        let picked = pick(&p, &asked).unwrap();
        let costs = Costs::of(&picked.selection);
        for by in [
            GroupBy::Module,
            GroupBy::File,
            GroupBy::Line,
            GroupBy::ObservedLine,
            GroupBy::Origin,
            GroupBy::Inline,
        ] {
            let all = groups(
                picked.selection.table(),
                &costs,
                by,
                Sort::Own,
                RowLimit::NONE,
            );
            let first = &all.rows[0];
            assert_eq!(
                (
                    first.name,
                    first.line,
                    first.functions,
                    first.own,
                    first.total
                ),
                ("[skipped]", None, 1, 8, 8),
                "{by:?} {sites}"
            );
            assert_eq!(all.count, all.rows.len());
            let rest: u64 = all.rows[1..].iter().map(|row| row.own).sum();
            assert_eq!(rest, 7, "{by:?} {sites}");
            assert!(all.rows[1..].iter().all(|row| row.name != "[skipped]"));
            // what was left out was not unknown.
            let json = serde_json::to_value(&all).unwrap();
            if matches!(by, GroupBy::Line | GroupBy::ObservedLine) {
                let seen = if sites { 3 } else { 0 };
                assert_eq!(
                    json["source_line_evidence"],
                    serde_json::json!({
                        "observed": seen, "symbol": 0, "unknown": 7 - seen, "skipped": 8, "moved": 2,
                    })
                );
            }
            if by == GroupBy::Inline {
                assert_eq!(
                    json["inline_evidence"],
                    serde_json::json!({
                        "leaf_recorded_inline": 0, "leaf_unknown": 7,
                        "stack_with_recorded_inline": 0, "stack_with_unknown": 7,
                        "skipped": 8, "moved": 2,
                    })
                );
            }
        }
    }
}

#[test]
fn a_comparison_does_not_call_skipped_stacks_unknown() {
    let skip = [Skip::Module("[kernel]".into())];
    let asked = Pick {
        skip: &skip,
        ..Pick::default()
    };
    let nothing = Pick {
        focus: Some("main"),
        ..asked.clone()
    };
    for sites in [false, true] {
        let p = partly_skipped(sites);
        let before = pick(&p, &nothing).unwrap();
        let after = pick(&p, &asked).unwrap();
        let (costs_b, costs_a) = (Costs::of(&before.selection), Costs::of(&after.selection));
        for by in [
            GroupBy::Module,
            GroupBy::File,
            GroupBy::ObservedLine,
            GroupBy::Origin,
        ] {
            let answer = evp_query::diff_by(
                Side {
                    selection: &before.selection,
                    costs: &costs_b,
                    occurrences: None,
                },
                Side {
                    selection: &after.selection,
                    costs: &costs_a,
                    occurrences: None,
                },
                &[],
                DiffSort::Weight,
                DiffCost::Own,
                RowLimit::NONE,
                Some(by),
            )
            .unwrap();
            let first = &answer.rows[0];
            assert_eq!(
                (first.name, first.line, first.before.own, first.after.own),
                ("[skipped]", None, 0, 8),
                "{by:?} {sites}"
            );
            let unknown = answer.unknown.map_or(0, |unknown| unknown.after.own);
            // `bare` has no module, and only `main` was seen on a line.
            let expected = match by {
                GroupBy::Origin => 0,
                GroupBy::Module => 4,
                _ if sites => 4,
                _ => 7,
            };
            assert_eq!(unknown, expected, "{by:?} {sites}");
        }
    }
}

fn work() -> Profile {
    stacks(&[
        ("main;parse;read", 40),
        ("main;parse", 10),
        ("main;render;draw", 30),
        ("main;render;read", 15),
        ("main", 4),
        ("idle", 1),
    ])
}

#[test]
fn functions_in_an_order_with_the_count_of_all() {
    let p = work();
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    let rows = |sort, own_only, limit| {
        let list = functions(&p, &costs, sort, own_only, RowLimit::new(limit));
        let rows: Vec<_> = list
            .rows
            .iter()
            .map(|r| (r.function.name, r.own, r.total))
            .collect();
        (list.count, rows)
    };
    assert_eq!(
        rows(Sort::Own, true, 3),
        (
            5,
            vec![("read", 55, 55), ("draw", 30, 30), ("parse", 10, 50)]
        )
    );
    // `render` only calls others: it is a function with a cost, not a hot one.
    assert_eq!(rows(Sort::Own, false, 0).0, 6);
    assert_eq!(
        rows(Sort::Total, false, 2),
        (6, vec![("main", 4, 99), ("read", 55, 55)])
    );
    assert_eq!(
        rows(Sort::Name, true, 2),
        (5, vec![("draw", 30, 30), ("idle", 1, 1)])
    );
    let json =
        serde_json::to_value(functions(&p, &costs, Sort::Own, true, RowLimit::new(1))).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"sort": "own", "count": 5, "rows": [
            {"name": "read", "module": "", "file": "", "line": 0, "own": 55, "total": 55}
        ]})
    );
}

#[test]
fn the_tree_is_cut_by_weight_depth_and_rows_and_says_what_it_left() {
    let p = work();
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    let rows = |cut| {
        let tree = tree(&p, &costs, cut);
        assert_eq!(tree.count, 7);
        let rows: Vec<_> = tree
            .rows
            .iter()
            .map(|r| {
                (
                    r.depth,
                    r.function.name,
                    r.own,
                    r.total,
                    r.omitted.count,
                    r.omitted.weight,
                )
            })
            .collect();
        (rows, tree.omitted)
    };
    let all = Cut {
        min_weight: 0,
        depth: 64,
        limit: RowLimit::new(0),
    };
    assert_eq!(
        rows(all),
        (
            vec![
                (0, "main", 4, 99, 0, 0),
                (1, "parse", 10, 50, 0, 0),
                (2, "read", 40, 40, 0, 0),
                (1, "render", 0, 45, 0, 0),
                (2, "draw", 30, 30, 0, 0),
                (2, "read", 15, 15, 0, 0),
                (0, "idle", 1, 1, 0, 0),
            ],
            Omitted::default()
        )
    );
    assert_eq!(
        rows(Cut {
            min_weight: 30,
            ..all
        }),
        (
            vec![
                (0, "main", 4, 99, 0, 0),
                (1, "parse", 10, 50, 0, 0),
                (2, "read", 40, 40, 0, 0),
                (1, "render", 0, 45, 1, 15),
                (2, "draw", 30, 30, 0, 0),
            ],
            Omitted {
                count: 1,
                weight: 1
            }
        )
    );
    assert_eq!(
        rows(Cut { depth: 1, ..all }),
        (
            vec![(0, "main", 4, 99, 2, 95), (0, "idle", 1, 1, 0, 0)],
            Omitted::default()
        )
    );
    assert_eq!(
        rows(Cut {
            limit: RowLimit::new(3),
            ..all
        }),
        (
            vec![
                (0, "main", 4, 99, 1, 45),
                (1, "parse", 10, 50, 0, 0),
                (2, "read", 40, 40, 0, 0),
            ],
            Omitted {
                count: 1,
                weight: 1
            }
        )
    );
}

#[test]
fn callers_start_at_hot_functions_and_walk_outward() {
    let p = work();
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    let rows = |function: &str, cut| {
        let out = callers(&p, &costs, |s| s.name.contains(function), cut);
        let rows: Vec<_> = out
            .rows
            .iter()
            .map(|r| {
                (
                    r.depth,
                    r.function.name,
                    r.weight,
                    r.omitted.count,
                    r.omitted.weight,
                )
            })
            .collect();
        (rows, out.omitted)
    };
    let all = Cut {
        min_weight: 0,
        depth: 8,
        limit: RowLimit::new(0),
    };
    assert_eq!(
        rows("read", all),
        (
            vec![
                (0, "read", 55, 0, 0),
                (1, "parse", 40, 0, 0),
                (2, "main", 40, 0, 0),
                (1, "render", 15, 0, 0),
                (2, "main", 15, 0, 0),
            ],
            evp_query::CallerOmitted::default()
        )
    );
    assert_eq!(
        rows(
            "read",
            Cut {
                min_weight: 20,
                depth: 2,
                limit: RowLimit::new(0)
            }
        ),
        (
            vec![(0, "read", 55, 1, 15), (1, "parse", 40, 1, 40)],
            evp_query::CallerOmitted::default()
        )
    );
    let (hot, left) = rows(
        "",
        Cut {
            limit: RowLimit::new(2),
            ..all
        },
    );
    assert_eq!(hot, [(0, "read", 55, 1, 15), (1, "parse", 40, 1, 40)]);
    assert_eq!(
        left,
        evp_query::CallerOmitted {
            count: 4,
            weight: 45
        }
    );
    assert_eq!(rows("nothing", all).0, []);
}

#[test]
fn functions_add_up_by_module_and_a_stack_counts_once() {
    use evp_model::PathId;
    use evp_query::{GroupBy, groups};
    let mut b = Builder::new("test");
    let mut symbol = |name, module, file| {
        b.symbol(SymbolRef::new(name).module(module).file(file, 1))
            .unwrap()
    };
    let main = symbol("main", "app", "main.rs");
    let draw = symbol("draw", "app", "ui.rs");
    let blit = symbol("blit", "libgpu", "");
    let wait = symbol("wait", "", "");
    let t = b
        .track(TrackSpec::new("t", Kind::Aggregate, Unit::Samples))
        .unwrap();
    // main > draw > blit > draw: app is on the stack three times.
    let mut path = PathId::ROOT;
    for frame in [main, draw, blit, draw] {
        path = b.push(path, frame).unwrap();
    }
    b.add(t, 10, path).unwrap();
    let blit_only = b.push(PathId::ROOT, blit).unwrap();
    b.add(t, 5, blit_only).unwrap();
    let waiting = b.push(PathId::ROOT, wait).unwrap();
    b.add(t, 1, waiting).unwrap();
    let p = b.finish().unwrap();
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    let rows = |by, sort, limit| {
        let out = groups(&p, &costs, by, sort, limit);
        let rows: Vec<_> = out
            .rows
            .iter()
            .map(|r| (r.name, r.functions, r.own, r.total))
            .collect();
        (out.count, rows)
    };
    assert_eq!(
        rows(GroupBy::Module, Sort::Own, RowLimit::new(0)),
        (
            3,
            vec![("app", 2, 10, 10), ("libgpu", 1, 5, 15), ("", 1, 1, 1)]
        )
    );
    assert_eq!(
        rows(GroupBy::Module, Sort::Total, RowLimit::new(1)),
        (3, vec![("libgpu", 1, 5, 15)])
    );
    assert_eq!(
        rows(GroupBy::File, Sort::Name, RowLimit::new(0)),
        (
            3,
            vec![("", 2, 6, 16), ("main.rs", 1, 0, 10), ("ui.rs", 1, 10, 10)]
        )
    );
}

#[test]
fn grouped_costs_ignore_names_outside_a_narrow_selection() {
    use evp_query::{GroupBy, groups};

    let mut builder = Builder::new("narrow groups");
    let track = builder
        .track(TrackSpec::new("clock", Kind::Points, Unit::Time))
        .unwrap();
    for n in 0..256_u64 {
        let name = format!("unused-{n}");
        let id = builder
            .symbol(SymbolRef::new(&name).module(&name).file(&name, 1))
            .unwrap();
        let path = builder.path(&[id]).unwrap();
        builder.point(track, n * 100, 1, path).unwrap();
    }
    let root = builder
        .symbol(SymbolRef::new("root").module("app").file("app.rs", 1))
        .unwrap();
    let leaf = builder
        .symbol(SymbolRef::new("leaf").module("app").file("app.rs", 2))
        .unwrap();
    let lib = builder
        .symbol(SymbolRef::new("lib").module("lib").file("lib.rs", 1))
        .unwrap();
    let recursive = builder.path(&[root, lib, root, leaf]).unwrap();
    let lib_only = builder.path(&[lib]).unwrap();
    builder.point(track, 30_000, 7, recursive).unwrap();
    builder.point(track, 30_100, 3, lib_only).unwrap();
    // The highest symbol and its path are also outside the chosen range.
    let after = builder
        .symbol(SymbolRef::new("after").module("after").file("after.rs", 1))
        .unwrap();
    let path = builder.path(&[after]).unwrap();
    builder.point(track, 40_000, 1, path).unwrap();
    let profile = builder.finish().unwrap();

    let select = |start, end| {
        pick(
            &profile,
            &Pick {
                range: Some(AskedRange {
                    start: Some(start),
                    end: Some(end),
                }),
                ..Pick::default()
            },
        )
        .unwrap()
        .selection
    };
    let costs = Costs::of(&select(30_000, 31_000));
    assert_eq!(costs.functions().len(), 3);
    for (by, app, lib) in [
        (GroupBy::Module, "app", "lib"),
        (GroupBy::File, "app.rs", "lib.rs"),
    ] {
        let rows = |sort, limit| {
            let out = groups(&profile, &costs, by, sort, limit);
            let rows = out
                .rows
                .iter()
                .map(|r| (r.name, r.functions, r.own, r.total))
                .collect::<Vec<_>>();
            (out.count, rows)
        };
        assert_eq!(
            rows(Sort::Own, RowLimit::new(0)),
            (2, vec![(app, 2, 7, 7), (lib, 1, 3, 10)])
        );
        assert_eq!(
            rows(Sort::Total, RowLimit::new(1)),
            (2, vec![(lib, 1, 3, 10)])
        );
        assert_eq!(
            rows(Sort::Name, RowLimit::new(0)),
            (2, vec![(app, 2, 7, 7), (lib, 1, 3, 10)])
        );

        let empty = Costs::of(&select(32_000, 33_000));
        let out = groups(&profile, &empty, by, Sort::Total, RowLimit::new(1));
        assert_eq!(out.count, 0);
        assert_eq!(out.rows, []);
    }
}

#[test]
fn the_heaviest_stacks_from_the_leaf_outward() {
    let p = work();
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    let rows = |limit, depth| {
        let out = evp_query::stacks(&p, &costs, RowLimit::new(limit), depth);
        assert_eq!(out.count, 6);
        out.rows
            .iter()
            .map(|row| {
                let frames: Vec<_> = row.frames.iter().map(|f| f.name).collect();
                (row.own, frames.join(" < "), row.omitted)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rows(3, 8),
        [
            (40, "read < parse < main".to_owned(), 0),
            (30, "draw < render < main".to_owned(), 0),
            (15, "read < render < main".to_owned(), 0),
        ]
    );
    assert_eq!(rows(1, 2), [(40, "read < parse".to_owned(), 1)]);
    let all = rows(0, 1);
    assert_eq!(all.len(), 6);
    assert_eq!(
        all[3..],
        [
            (10, "parse".to_owned(), 1),
            (4, "main".to_owned(), 0),
            (1, "idle".to_owned(), 0)
        ]
    );
}

#[test]
fn folded_output_reads_back_as_folded_stacks() {
    let p = stacks(&[
        ("main;a b;x;y", 3),
        ("main", 2),
        ("main;a b;x;y", 4),
        ("tab\tbed  name", 1),
    ]);
    let mut b = Builder::new("test");
    let odd = b.symbol(SymbolRef::new("semi;colon")).unwrap();
    let path = b.path(&[odd]).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 9, path).unwrap();
    let q = b.finish().unwrap();
    let text = |p: &Profile| {
        let costs = Costs::of(&pick(p, &Pick::default()).unwrap().selection);
        let mut out = Vec::new();
        folded(p, &costs, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    assert_eq!(text(&p), "main 2\nmain;a b;x;y 7\ntab bed name 1\n");
    assert_eq!(text(&q), "semi:colon 9\n");
    // the output goes to a terminal as often as to a file: a name must
    // not color it, move the cursor or turn the line around.
    let mut b = Builder::new("test");
    let hostile = b
        .symbol(SymbolRef::new(
            "esc\u{1b}[31m\u{9b}x\u{7f}\u{202e}y\u{2066}z",
        ))
        .unwrap();
    let path = b.path(&[hostile]).unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 1, path).unwrap();
    assert_eq!(
        text(&b.finish().unwrap()),
        "esc\u{fffd}[31m\u{fffd}x\u{fffd}\u{fffd}y\u{fffd}z 1\n"
    );
}

#[test]
fn folded_sparse_selection_keeps_path_order_and_own_cost() {
    use std::fmt::Write as _;

    struct Broken;
    impl std::io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut b = Builder::new("test");
    let all = b
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    let few = b
        .track(track("few", Kind::Aggregate, Unit::Samples))
        .unwrap();
    let root = b.symbol(SymbolRef::new("root")).unwrap();
    let parent = b.path(&[root]).unwrap();
    b.add(few, 3, parent).unwrap();
    let mut dense = String::new();
    for i in 0..1024 {
        let name = format!("leaf{i:03}");
        let symbol = b.symbol(SymbolRef::new(&name)).unwrap();
        let path = b.push(parent, symbol).unwrap();
        b.add(all, 1, path).unwrap();
        writeln!(dense, "root;{name} 1").unwrap();
        if i == 5 {
            b.add(few, 1, path).unwrap();
        } else if i == 200 {
            b.add(few, 99, path).unwrap();
        }
    }
    let profile = b.finish().unwrap();
    let export = |track| {
        let costs = Costs::of(&evp_analysis::Selection::track(&profile, track));
        let mut out = Vec::new();
        folded(&profile, &costs, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    // Sparse order must be path ID order, not weight order; a path with
    // its own cost is still emitted if a selected sample calls through it.
    assert_eq!(export(few), "root 3\nroot;leaf005 1\nroot;leaf200 99\n");
    assert_eq!(export(all), dense);

    for track in [all, few] {
        let costs = Costs::of(&evp_analysis::Selection::track(&profile, track));
        assert_eq!(
            folded(&profile, &costs, &mut Broken).unwrap_err().kind(),
            std::io::ErrorKind::BrokenPipe
        );
    }

    let mut out = Vec::new();
    folded(&profile, &Costs::default(), &mut out).unwrap();
    assert_eq!(out, [] as [u8; 0]);
}

#[test]
fn folded_ignores_costs_beyond_the_profile() {
    let mut b = Builder::new("test");
    let t = b
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    for i in 0..1024 {
        let name = format!("path{i}");
        let symbol = b.symbol(SymbolRef::new(&name)).unwrap();
        let path = b.path(&[symbol]).unwrap();
        b.add(t, 1, path).unwrap();
    }
    let profile = b.finish().unwrap();

    let mut b = Builder::new("other");
    let t = b
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    for i in 0..1025 {
        let name = format!("other{i}");
        let symbol = b.symbol(SymbolRef::new(&name)).unwrap();
        let path = b.path(&[symbol]).unwrap();
        if i == 5 {
            b.add(t, 7, path).unwrap();
        } else if i == 1024 {
            b.add(t, 1, path).unwrap();
        }
    }
    let other = b.finish().unwrap();
    let costs = Costs::of(&evp_analysis::Selection::track(&other, t));
    let mut out = Vec::new();
    folded(&profile, &costs, &mut out).unwrap();
    // Shared IDs keep the names from the supplied profile, not the
    // recording whose Costs we were given; extra IDs are ignored.
    assert_eq!(out, b"path5 7\n");
}

#[test]
fn folded_keeps_own_costs_if_a_rebuild_callback_panics() {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let mut b = Builder::new("test");
    let t = b
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    let leaf = b.symbol(SymbolRef::new("leaf")).unwrap();
    let leaf = b.path(&[leaf]).unwrap();
    let retry = b
        .track(track("retry", Kind::Aggregate, Unit::Samples))
        .unwrap();
    let next = b.symbol(SymbolRef::new("next")).unwrap();
    let next = b.path(&[next]).unwrap();
    b.add(retry, 1, next).unwrap();
    for i in 0..1022 {
        let sym = b.symbol(SymbolRef::new(&format!("other{i}"))).unwrap();
        b.path(&[sym]).unwrap();
    }
    for _ in 0..8192 {
        b.add(t, 1, leaf).unwrap();
    }
    let profile = b.finish().unwrap();
    let selection = evp_analysis::Selection::track(&profile, t);
    let mut costs = Costs::default();
    let calls = Cell::new(0);
    let result = catch_unwind(AssertUnwindSafe(|| {
        costs.rebuild_unless(&selection, || {
            calls.set(calls.get() + 1);
            assert_ne!(calls.get(), 2, "interrupt after accumulating one chunk");
            false
        })
    }));
    assert!(result.is_err());
    assert_eq!(costs.path(leaf).own, 4096);
    assert_eq!(costs.path_count(), 0);
    let mut out = Vec::new();
    folded(&profile, &costs, &mut out).unwrap();
    assert_eq!(out, b"leaf 4096\n");

    // A successful rebuild on the same object must not retain the
    // incomplete own costs from the callback that unwound.
    costs.rebuild(&evp_analysis::Selection::track(&profile, retry));
    assert_eq!(costs.path(leaf).own, 0);
    out.clear();
    folded(&profile, &costs, &mut out).unwrap();
    assert_eq!(out, b"next 1\n");
}

fn side<'a>(picked: &'a Picked<'a>, costs: &'a Costs) -> Side<'a> {
    Side {
        selection: &picked.selection,
        costs,
        occurrences: None,
    }
}

fn diff_recording(after: bool) -> Profile {
    use evp_model::SymbolOrigin;

    let mut b = Builder::new("comparison");
    let t = b
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    for i in (0..192).rev() {
        let name = format!("f{:03}", i % 96);
        let module = format!("m{:03}", i / 2);
        let file = format!("f{:03}.rs", i / 3);
        let module = if i % 4 == 0 {
            if after { "app" } else { "old" }
        } else if i % 4 == 1 {
            if after { "app" } else { "other" }
        } else {
            &module
        };
        let symbol = b
            .symbol(SymbolRef::new(&name).module(module).file(&file, 1))
            .unwrap();
        let caller = b.symbol(SymbolRef::new("caller")).unwrap();
        let path = b.path(&[caller, symbol]).unwrap();
        // Equal ranks, and share cross-products much larger than u64.
        let weight = (1_u64 << 40) * (1 + u64::try_from(i % 7).unwrap());
        let weight = if after && i % 3 != 0 {
            weight + (1_u64 << 40)
        } else {
            weight
        };
        b.add(t, weight, path).unwrap();
    }
    for (name, module, origin) in [
        ("0x1", "app", SymbolOrigin::Absolute),
        ("0x1", "app", SymbolOrigin::Named),
        (
            if after {
                "+0x10 (build bbb)"
            } else {
                "+0x10 (build aaa)"
            },
            "lib",
            SymbolOrigin::BuildOffset,
        ),
        ("missing", "", SymbolOrigin::Named),
        (
            if after { "new" } else { "gone" },
            "app",
            SymbolOrigin::Named,
        ),
    ] {
        let symbol = b
            .symbol(SymbolRef {
                origin,
                ..SymbolRef::new(name).module(module)
            })
            .unwrap();
        let path = b.path(&[symbol]).unwrap();
        b.add(t, 1, path).unwrap();
    }
    b.finish().unwrap()
}

#[test]
fn limited_diff_is_the_exact_prefix_of_the_full_answer() {
    use evp_query::{GroupBy, diff_by};

    let (before, after) = (diff_recording(false), diff_recording(true));
    let (pb, pa) = (
        pick(&before, &Pick::default()).unwrap(),
        pick(&after, &Pick::default()).unwrap(),
    );
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let aliases = [("old".into(), "app".into()), ("other".into(), "app".into())];
    for by in [None, Some(GroupBy::File), Some(GroupBy::Module)] {
        let aliases = if by == Some(GroupBy::File) {
            &[][..]
        } else {
            &aliases[..]
        };
        for sort in [DiffSort::Share, DiffSort::Weight] {
            for cost in [DiffCost::Own, DiffCost::Total] {
                let compare = |limit| {
                    diff_by(
                        side(&pb, &cb),
                        side(&pa, &ca),
                        aliases,
                        sort,
                        cost,
                        RowLimit::new(limit),
                        by,
                    )
                    .unwrap()
                };
                let full = compare(0);
                let rank = |row: &evp_query::DiffRow<'_>| {
                    let (before, after) = (cost.of(row.before), cost.of(row.after));
                    match sort {
                        DiffSort::Weight => u128::from(before.abs_diff(after)),
                        DiffSort::Share => {
                            let b = u128::from(before) * u128::from(ca.total());
                            let a = u128::from(after) * u128::from(cb.total());
                            b.abs_diff(a)
                        }
                    }
                };
                for pair in full.rows.windows(2) {
                    let (left, right) = (&pair[0], &pair[1]);
                    let order = rank(right).cmp(&rank(left)).then_with(|| {
                        (left.name, left.module, left.origin).cmp(&(
                            right.name,
                            right.module,
                            right.origin,
                        ))
                    });
                    assert_eq!(order, std::cmp::Ordering::Less);
                }
                let count = full.rows.len();
                assert!(count > 20);
                if by.is_none() {
                    assert_eq!(full.raw_addresses.unwrap().get(), 1);
                    assert_eq!(full.other_builds.unwrap().get(), 2);
                } else {
                    assert!(full.unknown.is_some());
                }
                let full = serde_json::to_value(full).unwrap();
                for limit in [
                    1,
                    10,
                    20,
                    count / 2,
                    count / 2 + 1,
                    count - 1,
                    count,
                    count + 1,
                    0,
                ] {
                    let mut expected = full.clone();
                    if limit > 0 {
                        expected["rows"].as_array_mut().unwrap().truncate(limit);
                    }
                    assert_eq!(
                        serde_json::to_value(compare(limit)).unwrap(),
                        expected,
                        "{by:?} {sort:?} {cost:?} {limit}"
                    );
                }
            }
        }
    }
}

#[test]
fn tiny_diff_prefixes_keep_ties_and_empty_answers() {
    let before = stacks(&[("c", 1), ("b", 1), ("a", 1)]);
    let pb = pick(&before, &Pick::default()).unwrap();
    let cb = Costs::of(&pb.selection);
    for count in 0..=3 {
        let mut entries = [("c", 1), ("b", 1), ("a", 1)];
        for entry in entries.iter_mut().take(count) {
            entry.1 += 1;
        }
        let after = stacks(&entries);
        let pa = pick(&after, &Pick::default()).unwrap();
        let ca = Costs::of(&pa.selection);
        let expected: Vec<_> = entries[..count].iter().rev().map(|entry| entry.0).collect();
        for limit in [1, 2, 3, 0] {
            let answer = diff(
                side(&pb, &cb),
                side(&pa, &ca),
                &[],
                DiffSort::Weight,
                DiffCost::Own,
                RowLimit::new(limit),
            )
            .unwrap();
            let take = if limit == 0 { count } else { count.min(limit) };
            assert_eq!(answer.changed, count);
            assert_eq!(answer.unchanged, 3 - count);
            assert_eq!(
                answer.rows.iter().map(|row| row.name).collect::<Vec<_>>(),
                expected[..take],
            );
            assert!(answer.rows.iter().all(|row| row.status == Status::Changed));
        }
    }
}

#[test]
fn a_module_total_counts_a_stack_once_after_aliases_merge_frames() {
    use evp_query::{GroupBy, diff_by};

    let before = stacks(&[
        ("a@old;b@other;a@old;c@lib", 7),
        ("d@old", 3),
        ("unknown", 4),
    ]);
    let after = stacks(&[("a@app;b@app", 12), ("unknown", 4)]);
    let pb = pick(&before, &Pick::default()).unwrap();
    let pa = pick(&after, &Pick::default()).unwrap();
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let aliases = [("old".into(), "app".into()), ("other".into(), "app".into())];
    let compare = |by, limit| {
        diff_by(
            side(&pb, &cb),
            side(&pa, &ca),
            &aliases,
            DiffSort::Weight,
            DiffCost::Total,
            RowLimit::new(limit),
            Some(by),
        )
    };
    let d = compare(GroupBy::Module, 0).unwrap();
    assert_eq!((d.changed, d.unchanged), (2, 1));
    assert_eq!(d.rows[0].name, "lib");
    assert_eq!(d.rows[0].status, Status::Gone);
    assert_eq!(d.rows[1].name, "app");
    assert_eq!(d.rows[1].before, Cost { own: 3, total: 10 });
    assert_eq!(d.rows[1].after, Cost { own: 12, total: 12 });
    let limited = compare(GroupBy::Module, 1).unwrap();
    assert_eq!(limited.rows, d.rows[..1]);
    assert_eq!(limited.unknown.unwrap().before, Cost { own: 4, total: 4 });
    assert_eq!(limited.unknown, d.unknown);
    assert_eq!((limited.changed, limited.unchanged), (2, 1));
    assert_eq!(compare(GroupBy::File, 0).unwrap_err(), DiffError::FileAlias);
}

#[test]
fn grouped_comparisons_distinguish_missing_and_literal_unknown_modules() {
    use evp_query::{GroupBy, diff_by};

    let before = stacks(&[("a", 2), ("b@(unknown)", 1)]);
    let after = stacks(&[("a", 1), ("b@(unknown)", 2)]);
    let pb = pick(&before, &Pick::default()).unwrap();
    let pa = pick(&after, &Pick::default()).unwrap();
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let d = diff_by(
        side(&pb, &cb),
        side(&pa, &ca),
        &[],
        DiffSort::Share,
        DiffCost::Own,
        RowLimit::new(0),
        Some(GroupBy::Module),
    )
    .unwrap();
    assert_eq!(d.changed, 2);
    assert_eq!([d.rows[0].name, d.rows[1].name], ["", "(unknown)"]);
    assert_eq!(d.unknown.unwrap().before.own, 2);
    assert_eq!(d.unknown.unwrap().after.own, 1);
}

#[test]
fn missing_modules_in_callers_count_once_even_beyond_the_row_limit() {
    use evp_query::{GroupBy, diff_by};

    let before = stacks(&[("a;b;c@app", 2), ("d@app", 8)]);
    let after = stacks(&[("c@app", 100)]);
    let pb = pick(&before, &Pick::default()).unwrap();
    let pa = pick(&after, &Pick::default()).unwrap();
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let compare = |b, a| {
        diff_by(
            b,
            a,
            &[],
            DiffSort::Weight,
            DiffCost::Total,
            RowLimit::new(1),
            Some(GroupBy::Module),
        )
        .unwrap()
    };
    let d = compare(side(&pb, &cb), side(&pa, &ca));
    assert_eq!(d.changed, 2);
    assert_eq!(d.rows[0].name, "app");
    assert_eq!(d.unknown.unwrap().before, Cost { own: 0, total: 2 });
    assert_eq!(d.unknown.unwrap().after, Cost { own: 0, total: 0 });
    assert!(compare(side(&pa, &ca), side(&pa, &ca)).unknown.is_none());
}

#[test]
fn diff_functions_match_by_name_and_module_and_order_by_change() {
    let before = stacks(&[
        ("main@app;parse@app", 20),
        ("main@app;sort@app", 60),
        ("main@app;old@app", 10),
        ("main@app;same@app", 10),
    ]);
    let after = stacks(&[
        ("main@app;parse@app", 50),
        ("main@app;sort@app", 110),
        ("main@app;cache@app", 20),
        ("main@app;same@app", 20),
    ]);
    let (pb, pa) = (
        pick(&before, &Pick::default()).unwrap(),
        pick(&after, &Pick::default()).unwrap(),
    );
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let run = |sort, limit| {
        let out = diff(
            side(&pb, &cb),
            side(&pa, &ca),
            &[],
            sort,
            DiffCost::Own,
            limit,
        )
        .unwrap();
        let rows: Vec<_> = out
            .rows
            .iter()
            .map(|r| (r.name, r.before.own, r.after.own, r.status))
            .collect();
        (out.changed, out.unchanged, rows)
    };
    // shares before and after: parse 20 > 25, sort 60 > 55, old 10 > 0,
    // cache 0 > 10, same 10 > 10, main 0 > 0.
    assert_eq!(
        run(DiffSort::Share, RowLimit::new(0)),
        (
            4,
            2,
            vec![
                ("cache", 0, 20, Status::New),
                ("old", 10, 0, Status::Gone),
                ("parse", 20, 50, Status::Changed),
                ("sort", 60, 110, Status::Changed),
            ]
        )
    );
    // by weight, `same` did change and `sort` leads.
    assert_eq!(
        run(DiffSort::Weight, RowLimit::new(2)),
        (
            5,
            1,
            vec![
                ("sort", 60, 110, Status::Changed),
                ("parse", 20, 50, Status::Changed)
            ]
        )
    );
    let change = share_change(60, 100, 110, 200);
    assert_eq!((change.grew, change.size), (false, 1000));
    assert_eq!(
        share_change(u64::MAX, u64::MAX, 0, u64::MAX).size,
        u128::from(u64::MAX).pow(2)
    );
    let json = serde_json::to_value(
        diff(
            side(&pb, &cb),
            side(&pa, &ca),
            &[],
            DiffSort::Share,
            DiffCost::Own,
            RowLimit::new(1),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        json,
        serde_json::json!({"sort": "share", "cost": "own", "aliases": [], "changed": 4, "unchanged": 2, "rows": [
            {"name": "cache", "module": "app", "before": {"own": 0, "total": 0},
             "after": {"own": 20, "total": 20}, "status": "new"}
        ]})
    );
}

#[test]
fn diff_total_cost_shows_a_function_that_has_no_own_cost() {
    // `prepare` has no frame of its own on either side: what it costs
    // is in what it calls. by own cost it did not change.
    let before = stacks(&[
        ("main@app;paint@app;prepare@app;blend@app", 45),
        ("main@app;paint@app;fill@app", 146),
    ]);
    let after = stacks(&[
        ("main@app;paint@app;prepare@app;blend@app", 9),
        ("main@app;paint@app;fill@app", 105),
    ]);
    let (pb, pa) = (
        pick(&before, &Pick::default()).unwrap(),
        pick(&after, &Pick::default()).unwrap(),
    );
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let run = |sort, cost: DiffCost| {
        let out = diff(
            side(&pb, &cb),
            side(&pa, &ca),
            &[],
            sort,
            cost,
            RowLimit::new(0),
        )
        .unwrap();
        assert_eq!(out.cost, cost);
        let rows: Vec<_> = out
            .rows
            .iter()
            .map(|r| (r.name, cost.of(r.before), cost.of(r.after)))
            .collect();
        (out.changed, out.unchanged, rows)
    };
    assert_eq!(
        run(DiffSort::Weight, DiffCost::Own),
        (2, 3, vec![("fill", 146, 105), ("blend", 45, 9)])
    );
    // by total cost every function above a change shows it: the rows
    // overlap and do not add up to the change of the selection.
    assert_eq!(
        run(DiffSort::Weight, DiffCost::Total),
        (
            5,
            0,
            vec![
                ("main", 191, 114),
                ("paint", 191, 114),
                ("fill", 146, 105),
                ("blend", 45, 9),
                ("prepare", 45, 9),
            ]
        )
    );
    // the share of a total: `main` and `paint` are all of both
    // selections and did not change. 45/191 against 9/114, and
    // 146/191 against 105/114, differ by the same 3411/(191*114).
    assert_eq!(
        run(DiffSort::Share, DiffCost::Total),
        (
            3,
            2,
            vec![("blend", 45, 9), ("fill", 146, 105), ("prepare", 45, 9)]
        )
    );
    assert_eq!(share_change(45, 191, 9, 114).size, 3411);
    let json = serde_json::to_value(
        diff(
            side(&pb, &cb),
            side(&pa, &ca),
            &[],
            DiffSort::Share,
            DiffCost::Total,
            RowLimit::new(0),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(json["cost"], "total");
    assert_eq!(
        json["rows"][2],
        serde_json::json!({"name": "prepare", "module": "app", "before": {"own": 0, "total": 45},
            "after": {"own": 0, "total": 9}, "status": "changed"})
    );
}

#[test]
fn a_function_that_is_an_address_says_so_wherever_it_is_listed() {
    // a caller named `0x42` by its author, an address that no symbol
    // was found for, and an offset in a build.
    let mut b = Builder::new("test");
    let t = b.track(track("t", Kind::Aggregate, Unit::Samples)).unwrap();
    let literal = b.symbol(SymbolRef::new("0x42").module("app")).unwrap();
    let origin = |name, origin| SymbolRef {
        origin,
        ..SymbolRef::new(name).module("app")
    };
    let absolute = b
        .symbol(origin("0x42", evp_model::SymbolOrigin::Absolute))
        .unwrap();
    let offset = b
        .symbol(origin(
            "+0x10 (build ab12)",
            evp_model::SymbolOrigin::BuildOffset,
        ))
        .unwrap();
    let path = b.path(&[literal, absolute, offset]).unwrap();
    b.add(t, 1, path).unwrap();
    let p = b.finish().unwrap();
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    let want = serde_json::json!([null, "absolute", "build_offset"]);
    let addresses = |rows: &serde_json::Value| -> serde_json::Value {
        let mut rows: Vec<_> = rows.as_array().unwrap().iter().collect();
        // the literal name, then the address of that name, then the offset.
        rows.sort_by_key(|row| {
            (
                row["name"].as_str().unwrap().starts_with('+'),
                row.get("address").is_some(),
            )
        });
        rows.iter()
            .map(|row| row.get("address").cloned().unwrap_or_default())
            .collect()
    };
    let listed =
        serde_json::to_value(functions(&p, &costs, Sort::Name, false, RowLimit::NONE)).unwrap();
    assert_eq!(addresses(&listed["rows"]), want);
    let cut = evp_query::Cut {
        min_weight: 0,
        depth: 8,
        limit: RowLimit::NONE,
    };
    let tree = serde_json::to_value(evp_query::tree(&p, &costs, cut)).unwrap();
    assert_eq!(addresses(&tree["rows"]), want);
    let callers = serde_json::to_value(evp_query::callers(&p, &costs, |_| true, cut)).unwrap();
    assert!(
        callers["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row.get("address") == Some(&"absolute".into()))
    );
    let stacks = serde_json::to_value(evp_query::stacks(&p, &costs, RowLimit::NONE, 8)).unwrap();
    assert_eq!(addresses(&stacks["rows"][0]["frames"]), want);
}

#[test]
fn diff_counts_address_groups_before_limits_and_keeps_literal_names_apart() {
    let mut b = Builder::new("test");
    let t = b.track(track("t", Kind::Aggregate, Unit::Samples)).unwrap();
    for name in ["0x1", "0x2"] {
        let symbol = b
            .symbol(SymbolRef {
                origin: evp_model::SymbolOrigin::Absolute,
                ..SymbolRef::new(name).module("app")
            })
            .unwrap();
        let path = b.path(&[symbol]).unwrap();
        b.add(t, 1, path).unwrap();
    }
    let before = b.finish().unwrap();
    let after = stacks(&[("0x1@renamed", 2)]);
    let pb = pick(&before, &Pick::default()).unwrap();
    let pa = pick(&after, &Pick::default()).unwrap();
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let aliases = [("app".into(), "renamed".into())];
    let out = diff(
        side(&pb, &cb),
        side(&pa, &ca),
        &aliases,
        DiffSort::Share,
        DiffCost::Own,
        RowLimit::new(1),
    )
    .unwrap();
    assert_eq!(out.raw_addresses.unwrap().get(), 2);
    assert_eq!(out.changed, 3);
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.rows[0].status, Status::New);

    let same = diff(
        side(&pb, &cb),
        side(&pb, &cb),
        &[],
        DiffSort::Share,
        DiffCost::Own,
        RowLimit::new(0),
    )
    .unwrap();
    assert_eq!(same.raw_addresses.unwrap().get(), 2);
    assert_eq!(same.unchanged, 2);
    assert_eq!(same.rows, []);
}

#[test]
fn diff_says_how_many_offsets_are_in_a_build_that_the_other_side_lacks() {
    // one sample of weight 1 for each (module, name), all offsets in a build.
    let recording = |frames: &[(&str, &str)]| {
        let mut b = Builder::new("test");
        let t = b.track(track("t", Kind::Aggregate, Unit::Samples)).unwrap();
        for &(module, name) in frames {
            let symbol = b
                .symbol(SymbolRef {
                    origin: evp_model::SymbolOrigin::BuildOffset,
                    ..SymbolRef::new(name).module(module)
                })
                .unwrap();
            let path = b.path(&[symbol]).unwrap();
            b.add(t, 1, path).unwrap();
        }
        b.finish().unwrap()
    };
    let other_builds = |before: &[(&str, &str)], after: &[(&str, &str)], aliases: &[_]| {
        let (before, after) = (recording(before), recording(after));
        let pb = pick(&before, &Pick::default()).unwrap();
        let pa = pick(&after, &Pick::default()).unwrap();
        let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
        let out = diff(
            side(&pb, &cb),
            side(&pa, &ca),
            aliases,
            DiffSort::Weight,
            DiffCost::Own,
            // counted whatever the limit shows.
            RowLimit::new(1),
        )
        .unwrap();
        out.other_builds.map(std::num::NonZeroUsize::get)
    };
    let old = [
        ("lib", "+0x10 (build aaa)"),
        ("lib", "+0x20 (build aaa)"),
        ("app", "+0x10 (build ccc)"),
    ];
    // the library is another build on the other side: its two offsets
    // here and its two there say nothing about each other.
    let rebuilt = [
        ("lib", "+0x10 (build bbb)"),
        ("lib", "+0x30 (build bbb)"),
        ("app", "+0x10 (build ccc)"),
    ];
    assert_eq!(other_builds(&old, &rebuilt, &[]), Some(4));
    // one build on both sides: an offset on one side alone is a
    // location that was sampled on one side alone.
    let same = [("lib", "+0x10 (build aaa)"), ("app", "+0x10 (build ccc)")];
    assert_eq!(other_builds(&old, &same, &[]), None);
    // a module that one side does not have at all is not another build.
    assert_eq!(
        other_builds(&old, &[("app", "+0x10 (build ccc)")], &[]),
        None
    );
    // an alias makes two names one module, and then the builds differ.
    let renamed = [("lib2", "+0x10 (build bbb)"), ("app", "+0x10 (build ccc)")];
    assert_eq!(other_builds(&old, &renamed, &[]), None);
    let aliases = [("lib".into(), "lib2".into())];
    assert_eq!(other_builds(&old, &renamed, &aliases), Some(3));
}

#[test]
fn diff_lines_do_not_split_a_function_and_an_alias_joins_modules() {
    // one function seen at two lines, and once under itself.
    let mut b = Builder::new("test");
    let early = b
        .symbol(SymbolRef::new("work").module("app-1.0").file("w.rs", 10))
        .unwrap();
    let late = b
        .symbol(SymbolRef::new("work").module("app-1.0").file("w.rs", 20))
        .unwrap();
    let t = b.track(track("t", Kind::Aggregate, Unit::Samples)).unwrap();
    let nested = b.path(&[early, late]).unwrap();
    let alone = b.path(&[late]).unwrap();
    b.add(t, 6, nested).unwrap();
    b.add(t, 4, alone).unwrap();
    let before = b.finish().unwrap();
    let after = stacks(&[("work@app-2.0", 30), ("other@app-2.0", 10)]);
    let (pb, pa) = (
        pick(&before, &Pick::default()).unwrap(),
        pick(&after, &Pick::default()).unwrap(),
    );
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let run = |aliases| {
        diff(
            side(&pb, &cb),
            side(&pa, &ca),
            aliases,
            DiffSort::Share,
            DiffCost::Own,
            RowLimit::new(0),
        )
    };
    let aliases = [("app-1.0".to_owned(), "app-2.0".to_owned())];
    let out = run(&aliases).unwrap();
    // the stack `work > work` counts once in the total.
    assert_eq!(
        out.rows
            .iter()
            .map(|r| (r.name, r.module, r.before, r.after, r.status))
            .collect::<Vec<_>>(),
        [
            (
                "other",
                "app-2.0",
                Cost::default(),
                Cost { own: 10, total: 10 },
                Status::New
            ),
            (
                "work",
                "app-2.0",
                Cost { own: 10, total: 10 },
                Cost { own: 30, total: 30 },
                Status::Changed
            ),
        ]
    );
    // without the alias the two are strangers.
    let statuses: Vec<_> = run(&[])
        .unwrap()
        .rows
        .iter()
        .map(|r| (r.module, r.status))
        .collect();
    assert_eq!(
        statuses,
        [
            ("app-1.0", Status::Gone),
            ("app-2.0", Status::New),
            ("app-2.0", Status::New)
        ]
    );
    let unknown = [("nope".to_owned(), "app-2.0".to_owned())];
    assert_eq!(
        run(&unknown).unwrap_err(),
        DiffError::NoModule("nope".to_owned())
    );
}

#[test]
fn named_group_evidence_counts_active_model_symbols_even_if_unchanged_or_limited() {
    use evp_query::{CoalescedNamedGroups, CoalescedSymbols, GroupBy, diff_by};
    let profile = |after: bool| {
        let mut b = Builder::new("test");
        let chosen = b
            .track(track("chosen", Kind::Aggregate, Unit::Samples))
            .unwrap();
        let ignored = b
            .track(track("ignored", Kind::Aggregate, Unit::Samples))
            .unwrap();
        let rows = [
            ("work", "one.rs", 3, if after { 20 } else { 80 }, chosen),
            ("work", "two.rs", 3, if after { 80 } else { 20 }, chosen),
            ("changed", "same.rs", 1, if after { 9 } else { 1 }, chosen),
            ("changed", "same.rs", 2, u64::from(!after), chosen),
            ("bigger", "bigger.rs", 1, if after { 30 } else { 1 }, chosen),
            ("hidden", "one.rs", 3, 10, ignored),
            ("hidden", "two.rs", 3, 10, ignored),
        ];
        for (name, file, line, weight, t) in rows {
            let sym = b
                .symbol(SymbolRef::new(name).module("app").file(file, line))
                .unwrap();
            let path = b.path(&[sym]).unwrap();
            if weight > 0 {
                b.add(t, weight, path).unwrap();
            }
        }
        b.finish().unwrap()
    };
    let before = profile(false);
    let after = profile(true);
    let pb = pick(&before, &with(Tracks::Numbers(vec![1]))).unwrap();
    let pa = pick(&after, &with(Tracks::Numbers(vec![1]))).unwrap();
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let run = |limit, by| {
        diff_by(
            side(&pb, &cb),
            side(&pa, &ca),
            &[],
            DiffSort::Weight,
            DiffCost::Own,
            limit,
            by,
        )
        .unwrap()
    };
    for limit in [RowLimit::new(1), RowLimit::NONE] {
        let out = run(limit, None);
        assert_eq!(out.unchanged, 1); // work: the 100-unit sum was unchanged
        assert_eq!(
            out.coalesced_named_groups,
            Some(CoalescedNamedGroups {
                before: 2,
                after: 1
            })
        );
        assert_eq!(out.rows[0].name, "bigger");
        assert!(out.rows[0].coalesced_symbols.is_none());
        if limit == RowLimit::NONE {
            assert_eq!(out.rows[1].name, "changed");
            assert_eq!(
                out.rows[1].coalesced_symbols,
                Some(CoalescedSymbols {
                    before: true,
                    after: false
                })
            );
            assert_eq!((out.rows[1].before.own, out.rows[1].after.own), (2, 9));
        }
    }
    for by in [GroupBy::Module, GroupBy::File] {
        let out = run(RowLimit::NONE, Some(by));
        assert!(out.coalesced_named_groups.is_none());
        assert!(out.rows.iter().all(|r| r.coalesced_symbols.is_none()));
    }
}

#[test]
fn alias_can_coalesce_names_but_repeated_paths_do_not() {
    use evp_query::{CoalescedNamedGroups, CoalescedSymbols};
    let before = stacks(&[
        ("root;work@old", 20),
        ("root;work@new", 10),
        ("other;work@new", 5),
    ]);
    let after = stacks(&[("root;work@new", 40)]);
    let pb = pick(&before, &Pick::default()).unwrap();
    let pa = pick(&after, &Pick::default()).unwrap();
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let aliases = [("old".to_owned(), "new".to_owned())];
    let run = |aliases| {
        diff(
            side(&pb, &cb),
            side(&pa, &ca),
            aliases,
            DiffSort::Weight,
            DiffCost::Total,
            RowLimit::NONE,
        )
        .unwrap()
    };
    assert!(run(&[]).coalesced_named_groups.is_none());
    let comparison = run(&aliases);
    assert_eq!(
        comparison.coalesced_named_groups,
        Some(CoalescedNamedGroups {
            before: 1,
            after: 0
        })
    );
    let row = comparison.rows.iter().find(|r| r.name == "work").unwrap();
    assert_eq!((row.before.total, row.after.total), (35, 40));
    assert_eq!(
        row.coalesced_symbols,
        Some(CoalescedSymbols {
            before: true,
            after: false
        })
    );
}

#[test]
fn named_group_evidence_distinguishes_physical_sites_addresses_and_inclusive_symbols() {
    use evp_model::{PathId, SymbolOrigin};
    use evp_query::CoalescedNamedGroups;
    let mut b = Builder::new("test");
    let t = b
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    let sampled = b
        .symbol(SymbolRef::new("sampled").file("sampled.rs", 1))
        .unwrap();
    for line in [2, 3] {
        let path = b
            .push_site(PathId::ROOT, sampled, "sampled.rs", line)
            .unwrap();
        b.add(t, 5, path).unwrap();
    }
    let leaf = b.symbol(SymbolRef::new("leaf")).unwrap();
    for file in ["one.rs", "two.rs"] {
        let parent = b.symbol(SymbolRef::new("parent").file(file, 1)).unwrap();
        let path = b.path(&[parent, leaf]).unwrap();
        b.add(t, 10, path).unwrap();
        let address = b
            .symbol(SymbolRef {
                origin: SymbolOrigin::Absolute,
                ..SymbolRef::new("0xff").module("app").file(file, 2)
            })
            .unwrap();
        let path = b.path(&[address]).unwrap();
        b.add(t, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    let picked = pick(&p, &Pick::default()).unwrap();
    let costs = Costs::of(&picked.selection);
    for cost in [DiffCost::Own, DiffCost::Total] {
        let answer = diff(
            side(&picked, &costs),
            side(&picked, &costs),
            &[],
            DiffSort::Weight,
            cost,
            RowLimit::NONE,
        )
        .unwrap();
        // Only the two inclusive-only parent symbols share a named key.
        // Multiple sites of sampled and distinct address symbols do not count.
        assert_eq!(
            answer.coalesced_named_groups,
            Some(CoalescedNamedGroups {
                before: 1,
                after: 1
            })
        );
        assert_eq!(answer.raw_addresses.unwrap().get(), 1);
        assert_eq!(answer.changed, 0);
    }
}

fn name_origin_fixture() -> Profile {
    use evp_model::SymbolOrigin;
    let mut b = Builder::new("test");
    // This literal name looks like an address but is a named symbol.
    let named = b.symbol(SymbolRef::new("0x42")).unwrap();
    let absolute = b
        .symbol(SymbolRef {
            origin: SymbolOrigin::Absolute,
            ..SymbolRef::new("0x42")
        })
        .unwrap();
    let offset = b
        .symbol(SymbolRef {
            origin: SymbolOrigin::BuildOffset,
            ..SymbolRef::new("+0x42 (build abc)")
        })
        .unwrap();
    let sentinel = b.symbol(SymbolRef::new("[no stack]")).unwrap();
    let chosen = b
        .track(track("chosen", Kind::Aggregate, Unit::Samples))
        .unwrap();
    let ignored = b
        .track(track("ignored", Kind::Aggregate, Unit::Samples))
        .unwrap();
    for (symbols, weight) in [
        (&[named, absolute, named][..], 7),
        (&[named, absolute][..], 5),
        (&[named, offset][..], 3),
        (&[named][..], 2),
        (&[sentinel][..], 1),
    ] {
        let path = b.path(symbols).unwrap();
        b.add(chosen, weight, path).unwrap();
    }
    let ignored_path = b.path(&[absolute]).unwrap();
    b.add(ignored, 99, ignored_path).unwrap();
    b.finish().unwrap()
}

#[test]
fn name_origin_groups_partition_own_weight_and_deduplicate_inclusive_paths() {
    use evp_query::{GroupBy, groups};
    let profile = name_origin_fixture();
    let picked = pick(&profile, &with(Tracks::Numbers(vec![1]))).unwrap();
    let costs = Costs::of(&picked.selection);
    let out = groups(&profile, &costs, GroupBy::Origin, Sort::Own, RowLimit::NONE);
    assert_eq!(out.count, 3);
    assert_eq!(
        out.rows
            .iter()
            .map(|r| (r.name, r.own, r.total, r.functions))
            .collect::<Vec<_>>(),
        [
            ("named", 10, 18, 2),
            ("absolute", 5, 12, 1),
            ("build_offset", 3, 3, 1)
        ]
    );
    assert_eq!(out.rows.iter().map(|r| r.own).sum::<u64>(), 18);
    assert!(out.source_line_evidence.is_none());
    let limited = groups(
        &profile,
        &costs,
        GroupBy::Origin,
        Sort::Own,
        RowLimit::new(1),
    );
    assert_eq!(
        (limited.count, limited.rows.len(), limited.rows[0].name),
        (3, 1, "named")
    );
}

#[test]
fn name_origin_comparison_preserves_own_and_inclusive_cost() {
    use evp_query::{GroupBy, diff_by};
    let profile = name_origin_fixture();
    let picked = pick(&profile, &with(Tracks::Numbers(vec![1]))).unwrap();
    let costs = Costs::of(&picked.selection);
    let after = stacks(&[("named_after", 18)]);
    let pa = pick(&after, &Pick::default()).unwrap();
    let ca = Costs::of(&pa.selection);
    let answer = diff_by(
        side(&picked, &costs),
        side(&pa, &ca),
        &[],
        DiffSort::Weight,
        DiffCost::Own,
        RowLimit::NONE,
        Some(GroupBy::Origin),
    )
    .unwrap();
    assert_eq!(
        answer
            .rows
            .iter()
            .map(|r| (r.name, r.before.own, r.after.own))
            .collect::<Vec<_>>(),
        [
            ("named", 10, 18),
            ("absolute", 5, 0),
            ("build_offset", 3, 0)
        ]
    );
    assert!(answer.coalesced_named_groups.is_none());
    assert!(answer.raw_addresses.is_none());
    assert!(answer.unknown.is_none());
    let inclusive = diff_by(
        side(&picked, &costs),
        side(&pa, &ca),
        &[],
        DiffSort::Weight,
        DiffCost::Total,
        RowLimit::NONE,
        Some(GroupBy::Origin),
    )
    .unwrap();
    assert_eq!(inclusive.unchanged, 1); // named: 18 on both sides
    assert_eq!(
        inclusive
            .rows
            .iter()
            .map(|r| (r.name, r.before.total, r.after.total))
            .collect::<Vec<_>>(),
        [("absolute", 12, 0), ("build_offset", 3, 0)]
    );
    let aliases = [("app".into(), "new".into())];
    assert_eq!(
        diff_by(
            side(&picked, &costs),
            side(&pa, &ca),
            &aliases,
            DiffSort::Weight,
            DiffCost::Own,
            RowLimit::NONE,
            Some(GroupBy::Origin)
        )
        .unwrap_err(),
        DiffError::OriginAlias
    );
}

#[test]
fn diff_what_cannot_be_compared() {
    let p = threads();
    let flat = stacks(&[("f", 1)]);
    let one = pick(&p, &with(Tracks::Numbers(vec![1]))).unwrap();
    let heap = pick(&p, &with(Tracks::Numbers(vec![3]))).unwrap();
    let wall = pick(&p, &with(Tracks::Numbers(vec![4]))).unwrap();
    let samples = pick(&flat, &Pick::default()).unwrap();
    let costs = |picked: &Picked<'_>| Costs::of(&picked.selection);
    let (c1, ch, cw, cs) = (costs(&one), costs(&heap), costs(&wall), costs(&samples));
    let error = diff(
        side(&one, &c1),
        side(&heap, &ch),
        &[],
        DiffSort::Share,
        DiffCost::Own,
        RowLimit::new(0),
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the selections measure different things: time before, bytes after"
    );
    assert!(
        diff(
            side(&one, &c1),
            side(&samples, &cs),
            &[],
            DiffSort::Weight,
            DiffCost::Own,
            RowLimit::new(0)
        )
        .is_err()
    );
    // kinds may differ.
    let out = diff(
        side(&one, &c1),
        side(&wall, &cw),
        &[],
        DiffSort::Weight,
        DiffCost::Own,
        RowLimit::new(0),
    )
    .unwrap();
    assert_eq!(out.changed, 2);
    // an empty selection has no shares: it compares by weight only.
    let asked = Pick {
        tracks: Tracks::Numbers(vec![1]),
        focus: Some("nothing"),
        ..Pick::default()
    };
    let empty = pick(&p, &asked).unwrap();
    let ce = costs(&empty);
    let run = |sort| {
        diff(
            side(&empty, &ce),
            side(&one, &c1),
            &[],
            sort,
            DiffCost::Own,
            RowLimit::new(0),
        )
    };
    let error = run(DiffSort::Share).unwrap_err();
    assert_eq!(error, DiffError::Empty(EmptySide::Before));
    assert_eq!(
        error.to_string(),
        "the selection of BEFORE holds no samples: there is no share to compare. \
         --sort weight compares the weights"
    );
    assert_eq!(run(DiffSort::Weight).unwrap().changed, 2);
}

#[test]
fn limited_functions_match_prefix_of_full_order_with_ties() {
    let profile = stacks(&[
        ("root;only_caller;read@z", 10),
        ("root;read@a", 10),
        ("root;parse", 10),
        ("root;parse;read@b", 10),
        ("root;read@a;read@b", 5),
    ]);
    let costs = Costs::of(&pick(&profile, &Pick::default()).unwrap().selection);
    for sort in [Sort::Own, Sort::Total, Sort::Name] {
        for own_only in [false, true] {
            let full = functions(&profile, &costs, sort, own_only, evp_query::RowLimit::NONE);
            assert_eq!(full.count, if own_only { 4 } else { 6 });
            for limit in 1..=full.count + 1 {
                let prefix = functions(
                    &profile,
                    &costs,
                    sort,
                    own_only,
                    evp_query::RowLimit::new(limit),
                );
                assert_eq!(prefix.count, full.count);
                assert_eq!(prefix.rows, full.rows[..limit.min(full.count)]);
            }
        }
    }
}

#[test]
fn the_range_of_a_clock_that_ends_at_the_last_tick_is_that_range() {
    // only several tracks without a clock have no range in common. a
    // clock may end at the largest number too.
    let mut b = Builder::new("test");
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    let t = b.track(track("t", Kind::Points, Unit::Samples)).unwrap();
    b.point(t, 0, 3, path).unwrap();
    b.point(t, u64::MAX - 1, 4, path).unwrap();
    let p = b.finish().unwrap();
    let asked = Pick::default();
    let picked = pick(&p, &asked).unwrap();
    let costs = Costs::of(&picked.selection);
    let summary = SelectionSummary::of(&picked, &asked, &costs);
    assert_eq!(summary.range, [0, u64::MAX]);
}

#[test]
fn diff_a_function_is_new_only_when_it_had_no_cost_at_all() {
    // `f` only called others before, and has a cost of its own after.
    // by own cost it went from nothing to something, and it is not new.
    let before = stacks(&[("main;f;g", 5), ("main;h", 5)]);
    let after = stacks(&[("main;f;g", 2), ("main;f", 3), ("main;h", 5)]);
    let (pb, pa) = (
        pick(&before, &Pick::default()).unwrap(),
        pick(&after, &Pick::default()).unwrap(),
    );
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let out = diff(
        side(&pb, &cb),
        side(&pa, &ca),
        &[],
        DiffSort::Weight,
        DiffCost::Own,
        RowLimit::new(0),
    )
    .unwrap();
    let rows: Vec<_> = out
        .rows
        .iter()
        .map(|r| (r.name, r.before.own, r.after.own, r.status))
        .collect();
    assert_eq!(
        rows,
        [("f", 0, 3, Status::Changed), ("g", 5, 2, Status::Changed)]
    );
}

#[test]
fn diff_rows_that_tie_go_by_name_and_then_by_module() {
    let before = stacks(&[("a@zlib", 1), ("b@app", 1), ("b@zlib", 1), ("rest", 7)]);
    let after = stacks(&[("a@zlib", 2), ("b@app", 2), ("b@zlib", 2), ("rest", 4)]);
    let (pb, pa) = (
        pick(&before, &Pick::default()).unwrap(),
        pick(&after, &Pick::default()).unwrap(),
    );
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let out = diff(
        side(&pb, &cb),
        side(&pa, &ca),
        &[],
        DiffSort::Share,
        DiffCost::Own,
        RowLimit::new(0),
    )
    .unwrap();
    let rows: Vec<_> = out.rows.iter().map(|r| (r.name, r.module)).collect();
    assert_eq!(
        rows,
        [("rest", ""), ("a", "zlib"), ("b", "app"), ("b", "zlib")]
    );
}

#[test]
fn diff_an_alias_renames_a_module_of_the_first_side_only() {
    // after the rename another function lives in a module that has
    // the old name. it is not the function of before.
    let before = stacks(&[("work@old", 10)]);
    let after = stacks(&[("work@old", 10), ("work@new", 10)]);
    let (pb, pa) = (
        pick(&before, &Pick::default()).unwrap(),
        pick(&after, &Pick::default()).unwrap(),
    );
    let (cb, ca) = (Costs::of(&pb.selection), Costs::of(&pa.selection));
    let aliases = [("old".to_owned(), "new".to_owned())];
    let out = diff(
        side(&pb, &cb),
        side(&pa, &ca),
        &aliases,
        DiffSort::Weight,
        DiffCost::Own,
        RowLimit::new(0),
    )
    .unwrap();
    let rows: Vec<_> = out
        .rows
        .iter()
        .map(|r| (r.name, r.module, r.before.own, r.after.own, r.status))
        .collect();
    // `work` of `new` is the one of before and did not change.
    assert_eq!(rows, [("work", "old", 0, 10, Status::New)]);
    assert_eq!((out.changed, out.unchanged), (1, 1));
}

#[test]
fn observed_and_definition_files_share_one_cumulative_group() {
    use evp_model::PathId;
    use evp_query::{GroupBy, groups, stacks};
    let mut b = Builder::new("mixed locations");
    let f = b.symbol(SymbolRef::new("f").file("same.rs", 7)).unwrap();
    let g = b.symbol(SymbolRef::new("g").file("other.rs", 3)).unwrap();
    let definition = b.push(PathId::ROOT, f).unwrap();
    let observed = b.push_site(definition, g, "same.rs", 10).unwrap();
    let f_site = b.push_site(PathId::ROOT, f, "same.rs", 8).unwrap();
    let g_definition = b.push(PathId::ROOT, g).unwrap();
    let t = b.track(track("all", Kind::Aggregate, Unit::Count)).unwrap();
    for (path, weight) in [(observed, 4), (f_site, 2), (g_definition, 1)] {
        b.add(t, weight, path).unwrap();
    }
    let p = b.finish().unwrap();
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    let files = groups(&p, &costs, GroupBy::File, Sort::Own, RowLimit::NONE);
    assert_eq!(files.count, 2);
    assert_eq!(
        (
            files.rows[0].name,
            files.rows[0].own,
            files.rows[0].total,
            files.rows[0].functions
        ),
        ("same.rs", 6, 6, 2)
    );
    assert_eq!(
        (
            files.rows[1].name,
            files.rows[1].own,
            files.rows[1].total,
            files.rows[1].functions
        ),
        ("other.rs", 1, 1, 1)
    );
    let lines = groups(&p, &costs, GroupBy::Line, Sort::Name, RowLimit::NONE);
    for limit in [RowLimit::NONE, RowLimit::new(1)] {
        assert_eq!(
            groups(&p, &costs, GroupBy::Line, Sort::Name, limit).source_line_evidence,
            Some(evp_query::SourceLineEvidence {
                observed: 6,
                symbol: 1,
                unknown: 0,
                skipped: 0,
                moved: 0
            }),
        );
    }
    assert!(files.source_line_evidence.is_none());
    let locations = lines
        .rows
        .iter()
        .map(|row| (row.name, row.line, row.own, row.total))
        .collect::<Vec<_>>();
    assert_eq!(
        locations,
        [
            ("other.rs", Some(3), 1, 1),
            ("same.rs", Some(7), 0, 4),
            ("same.rs", Some(8), 2, 2),
            ("same.rs", Some(10), 4, 4),
        ]
    );
    let physical = stacks(&p, &costs, RowLimit::NONE, 8);
    assert_eq!(
        (
            physical.rows[0].frames[0].file,
            physical.rows[0].frames[0].line
        ),
        ("same.rs", 10)
    );
    assert_eq!(
        (
            physical.rows[0].frames[1].file,
            physical.rows[0].frames[1].line
        ),
        ("same.rs", 7)
    );
    let json = serde_json::to_value(&physical).unwrap();
    assert_eq!(
        json["rows"][0]["frames"][0]["source_line_origin"],
        "observed"
    );
    assert_eq!(json["rows"][0]["frames"][1]["source_line_origin"], "symbol");
    let logical = serde_json::to_value(evp_query::functions(
        &p,
        &costs,
        Sort::Own,
        false,
        RowLimit::NONE,
    ))
    .unwrap();
    assert!(
        logical["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("source_line_origin").is_none())
    );
}

#[test]
fn line_evidence_partitions_own_weight_with_same_line_and_unknown_sites() {
    use evp_model::PathId;
    use evp_query::{GroupBy, SourceLineEvidence, groups};
    for physical in [false, true] {
        let mut b = Builder::new("evidence");
        let f = b
            .symbol(SymbolRef::new("known-hot").file("same.rs", 7))
            .unwrap();
        let unknown_file = b.symbol(SymbolRef::new("no-file").file("", 9)).unwrap();
        let unknown_line = b
            .symbol(SymbolRef::new("no-line").file("same.rs", 0))
            .unwrap();
        let parent = b.push(PathId::ROOT, f).unwrap();
        let recursive = if physical {
            b.push_site(parent, f, "same.rs", 7).unwrap()
        } else {
            b.push(parent, f).unwrap()
        };
        let a = b.push(PathId::ROOT, unknown_file).unwrap();
        let z = b.push(recursive, unknown_line).unwrap();
        let first = b.track(track("first", Kind::Points, Unit::Bytes)).unwrap();
        let second = b.track(track("second", Kind::Points, Unit::Bytes)).unwrap();
        for (t, time, path, weight) in [
            (first, 0, parent, 2),
            (first, 1, recursive, 3),
            (first, 2, a, 5),
            (first, 3, z, 7),
            (second, 4, recursive, 11),
        ] {
            b.point(t, time, weight, path).unwrap();
        }
        let p = b.finish().unwrap();
        let expect = |observed, symbol, unknown| {
            if physical {
                SourceLineEvidence {
                    observed,
                    symbol,
                    unknown,
                    skipped: 0,
                    moved: 0,
                }
            } else {
                SourceLineEvidence {
                    observed: 0,
                    symbol: observed + symbol,
                    unknown,
                    skipped: 0,
                    moved: 0,
                }
            }
        };
        for (asked, wanted) in [
            (
                Pick {
                    tracks: Tracks::All,
                    ..Pick::default()
                },
                expect(14, 2, 12),
            ),
            (
                Pick {
                    tracks: Tracks::Numbers(vec![1]),
                    ..Pick::default()
                },
                expect(3, 2, 12),
            ),
            (
                Pick {
                    tracks: Tracks::All,
                    focus: Some("known-hot"),
                    ..Pick::default()
                },
                expect(14, 2, 7),
            ),
            (
                Pick {
                    tracks: Tracks::All,
                    focus: Some("absent"),
                    ..Pick::default()
                },
                expect(0, 0, 0),
            ),
        ] {
            let costs = Costs::of(&pick(&p, &asked).unwrap().selection);
            for sort in [Sort::Own, Sort::Total, Sort::Name] {
                for limit in [RowLimit::NONE, RowLimit::new(1)] {
                    let out = groups(&p, &costs, GroupBy::Line, sort, limit);
                    assert_eq!(out.source_line_evidence, Some(wanted));
                    assert_eq!(
                        costs.total(),
                        wanted.observed + wanted.symbol + wanted.unknown
                    );
                }
            }
        }
    }
}

#[test]
fn a_cut_logical_row_counts_omitted_children_once_across_sites() {
    use evp_model::PathId;
    let mut b = Builder::new("aliased root");
    b.sampled_sites();
    let root = b.symbol(SymbolRef::new("root")).unwrap();
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let g = b.symbol(SymbolRef::new("g")).unwrap();
    let t = b.track(track("all", Kind::Aggregate, Unit::Count)).unwrap();
    for (line, weight) in [(1, 1), (2, 2)] {
        let r = b.push_site(PathId::ROOT, root, "root.rs", line).unwrap();
        let left = b.push(r, f).unwrap();
        let right = b.push(r, g).unwrap();
        b.add(t, weight, left).unwrap();
        b.add(t, weight + 2, right).unwrap();
    }
    let p = b.finish().unwrap();
    let c = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    for (depth, limit) in [(1, RowLimit::NONE), (64, RowLimit::new(1))] {
        let out = tree(
            &p,
            &c,
            Cut {
                min_weight: 1,
                depth,
                limit,
            },
        );
        assert_eq!(out.count, 3);
        assert_eq!(out.rows.len(), 1);
        assert_eq!(out.rows[0].total, 10);
        assert_eq!(
            out.rows[0].omitted,
            Omitted {
                count: 2,
                weight: 10
            }
        );
    }
    let cut = |min_weight| {
        tree(
            &p,
            &c,
            Cut {
                min_weight,
                depth: 64,
                limit: RowLimit::NONE,
            },
        )
    };
    let omitted = cut(8);
    assert_eq!(omitted.rows.len(), 1);
    assert_eq!(
        omitted.rows[0].omitted,
        Omitted {
            count: 2,
            weight: 10
        }
    );
    // Each physical g child is below five, but their logical total is seven.
    let shown = cut(5);
    assert_eq!(shown.rows.len(), 2);
    assert_eq!(shown.rows[1].function.name, "g");
    assert_eq!(shown.rows[1].total, 7);
    assert_eq!(
        shown.rows[0].omitted,
        Omitted {
            count: 1,
            weight: 3
        }
    );
}

#[test]
fn minimum_cut_deduplicates_noncanonical_children_without_an_active_representative() {
    use evp_model::PathId;
    let mut b = Builder::new("selected aliases");
    b.sampled_sites();
    let root = b.symbol(SymbolRef::new("root")).unwrap();
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let g = b.symbol(SymbolRef::new("g")).unwrap();
    let other = b
        .track(track("other", Kind::Aggregate, Unit::Count))
        .unwrap();
    let selected = b
        .track(track("selected", Kind::Aggregate, Unit::Count))
        .unwrap();
    let first = b.push_site(PathId::ROOT, root, "r.rs", 1).unwrap();
    let canonical = b.push(first, f).unwrap();
    b.add(other, 1, canonical).unwrap();
    for (line, weight) in [(2, 2), (3, 3)] {
        let r = b.push_site(PathId::ROOT, root, "r.rs", line).unwrap();
        let f_path = b.push(r, f).unwrap();
        b.add(selected, weight, f_path).unwrap();
        if line == 2 {
            let singleton = b.push(r, g).unwrap();
            b.add(selected, 1, singleton).unwrap();
        }
    }
    let p = b.finish().unwrap();
    let picked = pick(
        &p,
        &Pick {
            tracks: Tracks::Numbers(vec![2]),
            ..Pick::default()
        },
    )
    .unwrap();
    let c = Costs::of(&picked.selection);
    let answer = |min_weight| {
        tree(
            &p,
            &c,
            Cut {
                min_weight,
                depth: 64,
                limit: RowLimit::NONE,
            },
        )
    };
    let omitted = answer(6);
    assert_eq!(omitted.count, 3);
    assert_eq!(omitted.rows.len(), 1);
    assert_eq!(
        omitted.rows[0].omitted,
        Omitted {
            count: 2,
            weight: 6
        }
    );
    let shown = answer(5);
    assert_eq!(shown.rows.len(), 2);
    assert_eq!(shown.rows[1].function.name, "f");
    assert_eq!(shown.rows[1].total, 5);
    assert_eq!(
        shown.rows[0].omitted,
        Omitted {
            count: 1,
            weight: 1
        }
    );
}

#[test]
fn literal_track_prefix_preserves_order_and_rejects_incompatible_measurements() {
    let mut builder = Builder::new("test");
    let symbol = builder.symbol(SymbolRef::new("work")).unwrap();
    let path = builder.path(&[symbol]).unwrap();
    for (name, kind, unit, event) in [
        ("worker, α 1", Kind::Points, Unit::Time, "clock"),
        ("worker-other", Kind::Points, Unit::Time, "clock"),
        ("worker, α 2", Kind::Points, Unit::Time, "clock"),
        ("worker bytes", Kind::Points, Unit::Bytes, "clock"),
        ("worker interval", Kind::Intervals, Unit::Time, "clock"),
        ("worker event", Kind::Points, Unit::Time, "cycles"),
    ] {
        let id = builder.track(track(name, kind, unit).event(event)).unwrap();
        if kind == Kind::Intervals {
            builder.interval(id, 100..110, path).unwrap();
        } else {
            builder.point(id, 100, 2, path).unwrap();
        }
    }
    let profile = builder.finish().unwrap();
    let asked = with(Tracks::Prefix("worker, α ".into()));
    let picked = pick(&profile, &asked).unwrap();
    assert_eq!(numbers(&picked), [1, 3]);
    assert!(!picked.default);
    assert_eq!(Costs::of(&picked.selection).total(), 4);
    assert_eq!(
        picked
            .compatible
            .iter()
            .map(|id| id.number())
            .collect::<Vec<_>>(),
        [2]
    );
    for prefix in ["", "Worker", "α", "worker, β"] {
        assert_eq!(
            pick(&profile, &with(Tracks::Prefix(prefix.into()))).unwrap_err(),
            PickError::TrackPrefix {
                prefix: prefix.into()
            },
        );
    }
    assert_eq!(
        pick(&profile, &with(Tracks::Prefix("worker".into()))).unwrap_err(),
        PickError::Select(SelectError::Incompatible { first: 0, other: 3 }),
    );
    let error = pick(&profile, &with(Tracks::Prefix("worker ".into()))).unwrap_err();
    assert_eq!(
        error,
        PickError::Select(SelectError::Incompatible { first: 3, other: 4 }),
    );
    assert_eq!(
        error.to_string(),
        "tracks 4 and 5 differ in kind, unit or event and cannot be added",
    );
}

#[test]
fn large_track_complements_keep_recording_order_with_explicit_selection_order() {
    let mut b = Builder::new("test");
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    for i in 0..520 {
        let other = i % 65 == 64;
        let label = if other {
            "other"
        } else if i % 2 == 0 {
            "selected"
        } else {
            "rest"
        };
        let name = format!("{label}-{i}");
        let unit = if other { Unit::Bytes } else { Unit::Time };
        let id = b.track(track(&name, Kind::Points, unit)).unwrap();
        b.point(id, 0, 1, path).unwrap();
        if i == 1 {
            b.prefer(id);
        }
    }
    let p = b.finish().unwrap();
    let eligible: Vec<_> = (1..=520).filter(|i| i % 65 != 0).collect();
    let selected: Vec<_> = eligible.iter().copied().filter(|i| i % 2 == 1).collect();
    let reversed: Vec<_> = selected.iter().rev().copied().collect();
    let cases = [
        (Tracks::Prefix("selected-".into()), selected.clone()),
        (Tracks::Numbers(selected.clone()), selected.clone()),
        (
            Tracks::Numbers(
                reversed
                    .iter()
                    .copied()
                    .chain([selected[0], selected[1]])
                    .collect(),
            ),
            reversed,
        ),
        (
            Tracks::Numbers(selected[..127].to_vec()),
            selected[..127].to_vec(),
        ),
        (
            Tracks::Numbers(selected[..128].to_vec()),
            selected[..128].to_vec(),
        ),
        (
            Tracks::Numbers(eligible.iter().copied().filter(|i| i % 2 == 0).collect()),
            eligible.iter().copied().filter(|i| i % 2 == 0).collect(),
        ),
    ];
    for (selector, expected) in cases {
        let got = pick(&p, &with(selector)).unwrap();
        assert_eq!(numbers(&got), expected);
        let compatible: Vec<_> = eligible
            .iter()
            .copied()
            .filter(|id| !expected.contains(id))
            .collect();
        assert_eq!(
            got.compatible
                .iter()
                .map(|id| id.number())
                .collect::<Vec<_>>(),
            compatible
        );
    }
    let all = pick(&p, &with(Tracks::All)).unwrap();
    assert_eq!(numbers(&all), eligible);
    assert_eq!(all.compatible, []);
}

#[test]
fn explicit_selection_of_every_track_has_no_compatible_complement() {
    let mut b = Builder::new("test");
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    for i in 0..130 {
        let id = b
            .track(track(&i.to_string(), Kind::Points, Unit::Time))
            .unwrap();
        b.point(id, 0, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    let chosen: Vec<_> = (1..=130).rev().collect();
    let got = pick(&p, &with(Tracks::Numbers(chosen.clone()))).unwrap();
    assert_eq!(numbers(&got), chosen);
    assert_eq!(got.compatible, []);
}

#[test]
fn large_numbered_selection_deduplicates_first_occurrences_and_reports_first_bad_number() {
    let mut b = Builder::new("test");
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    for i in 0..600 {
        let id = b
            .track(track(&i.to_string(), Kind::Points, Unit::Time))
            .unwrap();
        b.point(id, 0, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    for unique in [1, 127, 128, 129, 255, 256, 512, 600] {
        let expected: Vec<_> = (1..=unique).rev().collect();
        let repeated: Vec<_> = expected
            .iter()
            .flat_map(|&n| [n, n])
            .chain(expected.iter().copied())
            .collect();
        let got = pick(&p, &with(Tracks::Numbers(repeated.clone()))).unwrap();
        assert_eq!(numbers(&got), expected);
        assert_eq!(
            got.compatible
                .iter()
                .map(|id| id.number())
                .collect::<Vec<_>>(),
            ((unique + 1)..=600).collect::<Vec<_>>()
        );
        for position in [0, repeated.len() / 2, repeated.len()] {
            let mut bad = repeated.clone();
            bad.insert(position, 601);
            bad.push(0);
            assert_eq!(
                pick(&p, &with(Tracks::Numbers(bad))).unwrap_err(),
                PickError::Track {
                    number: 601,
                    count: 600
                }
            );
        }
    }
    // The element immediately after the prefix break is a distinct ID,
    // not a duplicate. A lost iterator item changes the answer.
    let distinct: Vec<_> = (1..=300).collect();
    let got = pick(&p, &with(Tracks::Numbers(distinct.clone()))).unwrap();
    assert_eq!(numbers(&got), distinct);
    let repeated = vec![4; 8192];
    let got = pick(&p, &with(Tracks::Numbers(repeated))).unwrap();
    assert_eq!(numbers(&got), [4]);
}

#[test]
fn numbered_selection_density_boundary_and_last_bit_keep_order() {
    // 8256 / 64 = 129 unique tracks needed before a bitset fits the prefix.
    let count = 8256;
    let mut b = Builder::with_limits(
        "test",
        evp_model::Limits {
            tracks: count,
            ..Default::default()
        },
    );
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let path = b.path(&[f]).unwrap();
    for i in 0..count {
        let id = b
            .track(track(&i.to_string(), Kind::Points, Unit::Time))
            .unwrap();
        b.point(id, 0, 1, path).unwrap();
    }
    let p = b.finish().unwrap();
    let mut bad_after_prefix: Vec<_> = (1..=129).chain([0, count + 1]).collect();
    bad_after_prefix.extend(1..=256);
    assert_eq!(
        pick(&p, &with(Tracks::Numbers(bad_after_prefix))).unwrap_err(),
        PickError::Track { number: 0, count }
    );
    for unique in [128, 129, 130] {
        let mut expected: Vec<_> = (1..=unique).collect();
        let mut request: Vec<_> = expected.iter().flat_map(|&id| [id, id]).collect();
        if unique >= 129 {
            // First sighting at the final bit of a full word happens
            // after the prefix, and the next sighting must be ignored.
            request.extend([count, count, 129, 1]);
            expected.push(count);
        }
        let got = pick(&p, &with(Tracks::Numbers(request.clone()))).unwrap();
        assert_eq!(numbers(&got), expected);
        assert_eq!(got.compatible.len(), count - expected.len());
        request.extend([0, count + 1]);
        assert_eq!(
            pick(&p, &with(Tracks::Numbers(request))).unwrap_err(),
            PickError::Track { number: 0, count }
        );
    }
}

#[test]
fn numbered_selection_small_input_and_profile_guards_keep_order() {
    for count in [127, 128] {
        let mut b = Builder::new("test");
        let f = b.symbol(SymbolRef::new("f")).unwrap();
        let path = b.path(&[f]).unwrap();
        for i in 0..count {
            let id = b
                .track(track(&i.to_string(), Kind::Points, Unit::Time))
                .unwrap();
            b.point(id, 0, 1, path).unwrap();
        }
        let p = b.finish().unwrap();
        for input_len in [255, 256] {
            let requested: Vec<_> = (0..input_len).map(|i| count - i % count).collect();
            let got = pick(&p, &with(Tracks::Numbers(requested))).unwrap();
            assert_eq!(numbers(&got), (1..=count).rev().collect::<Vec<_>>());
            assert_eq!(got.compatible, []);
        }
    }
}

#[test]
fn adaptive_stack_prefix_matches_the_unlimited_order() {
    for (leaves, shape) in [
        (511, 0),
        (512, 0),
        (5000, 0),
        (5000, 1),
        (5000, 2),
        (5000, 3),
    ] {
        let mut builder = Builder::new("prefix");
        let track_id = builder
            .track(track("all", Kind::Aggregate, Unit::Samples))
            .unwrap();
        let root = builder.symbol(SymbolRef::new("root")).unwrap();
        let root = builder.path(&[root]).unwrap();
        for i in 0..leaves {
            let parent = builder
                .symbol(SymbolRef::new(&format!("parent-{i}")))
                .unwrap();
            let leaf = builder
                .symbol(SymbolRef::new(&format!("leaf-{i}")))
                .unwrap();
            let at = builder.push(root, parent).unwrap();
            let at = builder.push(at, leaf).unwrap();
            let weight = match shape {
                0 => 1 + i % 7,
                1 => 1 + i,
                2 => leaves - i,
                _ if i < leaves / 2 => leaves / 2 - i,
                _ => i + 1,
            };
            builder.add(track_id, weight, at).unwrap();
        }
        let profile = builder.finish().unwrap();
        let costs = Costs::of(&pick(&profile, &Pick::default()).unwrap().selection);
        for depth in [0, 1, 3] {
            let all = evp_query::stacks(&profile, &costs, RowLimit::NONE, depth);
            assert_eq!(all.count, usize::try_from(leaves).unwrap());
            for limit in [1, 2, 20, 63, 64, 65] {
                let prefix = evp_query::stacks(&profile, &costs, RowLimit::new(limit), depth);
                assert_eq!(prefix.count, all.count);
                assert_eq!(
                    prefix.rows,
                    all.rows[..limit],
                    "leaves={leaves}, shape={shape}, limit={limit}, depth={depth}"
                );
            }
        }
    }
}

#[test]
fn a_large_path_tree_can_have_fewer_leaves_than_the_prefix() {
    let mut builder = Builder::new("narrow");
    let track_id = builder
        .track(track("all", Kind::Aggregate, Unit::Samples))
        .unwrap();
    for i in 0..16 {
        let mut path = evp_model::PathId::ROOT;
        for j in 0..128 {
            let symbol = builder
                .symbol(SymbolRef::new(&format!("frame-{i}-{j}")))
                .unwrap();
            path = builder.push(path, symbol).unwrap();
        }
        builder.add(track_id, i + 1, path).unwrap();
    }
    let profile = builder.finish().unwrap();
    let costs = Costs::of(&pick(&profile, &Pick::default()).unwrap().selection);
    assert!(costs.path_count() >= 1024);
    let all = evp_query::stacks(&profile, &costs, RowLimit::NONE, 12);
    let prefix = evp_query::stacks(&profile, &costs, RowLimit::new(64), 12);
    assert_eq!(prefix.count, 16);
    assert_eq!(prefix.rows, all.rows);
}

#[test]
fn recorded_inline_groups_partition_own_and_deduplicate_inclusive_stacks() {
    use evp_model::PathId;
    use evp_query::{GroupBy, InlineEvidence, groups};

    let mut b = Builder::new("inline evidence");
    let root = b.symbol(SymbolRef::new("root")).unwrap();
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let g = b.symbol(SymbolRef::new("g")).unwrap();
    let t = b.track(track("all", Kind::Aggregate, Unit::Count)).unwrap();
    let outer = b.push(PathId::ROOT, root).unwrap();
    // One function can have both marked and unknown physical contexts.
    let marked = b.frame_id_with_inline(f, "", 0, true).unwrap();
    let unmarked = b.frame_id(f, "", 0).unwrap();
    let mf = b.push_frame(outer, marked).unwrap();
    let recursive = b.push_frame(mf, marked).unwrap();
    let unknown_leaf = b.push(mf, g).unwrap();
    let unknown_only = b.push_frame(outer, unmarked).unwrap();
    let marked_only = b.push_frame(PathId::ROOT, marked).unwrap();
    for (path, weight) in [
        (recursive, 5),
        (unknown_leaf, 7),
        (unknown_only, 11),
        (marked_only, 13),
    ] {
        b.add(t, weight, path).unwrap();
    }
    let p = b.finish().unwrap();
    let full = InlineEvidence {
        leaf_recorded_inline: 18,
        leaf_unknown: 18,
        stack_with_recorded_inline: 25,
        stack_with_unknown: 23,
        skipped: 0,
        moved: 0,
    };
    let selected = InlineEvidence {
        leaf_recorded_inline: 5,
        leaf_unknown: 18,
        stack_with_recorded_inline: 12,
        stack_with_unknown: 23,
        skipped: 0,
        moved: 0,
    };
    for (focus, evidence) in [
        (None, full),
        (Some("root"), selected),
        (Some("absent"), InlineEvidence::default()),
    ] {
        let picked = pick(
            &p,
            &Pick {
                focus,
                ..Pick::default()
            },
        )
        .unwrap();
        let costs = Costs::of(&picked.selection);
        let all = groups(&p, &costs, GroupBy::Inline, Sort::Name, RowLimit::NONE);
        assert_eq!(all.inline_evidence, Some(evidence));
        assert_eq!(all.source_line_evidence, None);
        assert_eq!(
            costs.total(),
            evidence.leaf_recorded_inline + evidence.leaf_unknown
        );
        if costs.total() != 0 {
            assert_eq!(all.count, 2);
            assert_eq!(all.rows[0].name, "recorded_inline");
            assert_eq!(
                (all.rows[0].own, all.rows[0].total, all.rows[0].functions),
                (
                    evidence.leaf_recorded_inline,
                    evidence.stack_with_recorded_inline,
                    1
                )
            );
            assert_eq!(all.rows[1].name, "unknown");
            assert_eq!(
                (all.rows[1].own, all.rows[1].total, all.rows[1].functions),
                (evidence.leaf_unknown, evidence.stack_with_unknown, 3)
            );
        } else {
            assert_eq!(all.rows, [] as [evp_query::GroupRow<'_>; 0]);
        }
        for sort in [Sort::Own, Sort::Total, Sort::Name] {
            for limit in [RowLimit::NONE, RowLimit::new(1)] {
                let out = groups(&p, &costs, GroupBy::Inline, sort, limit);
                assert_eq!(out.inline_evidence, Some(evidence));
            }
        }
        for by in [
            GroupBy::Module,
            GroupBy::File,
            GroupBy::Line,
            GroupBy::Origin,
        ] {
            let out = groups(&p, &costs, by, Sort::Own, RowLimit::NONE);
            assert_eq!(out.inline_evidence, None);
        }
    }
}

#[test]
fn inline_groups_without_physical_sites_are_unknown() {
    use evp_query::{GroupBy, InlineEvidence, groups};

    let p = stacks(&[("a;b", 3), ("a", 2)]);
    assert!(!p.has_sampled_sites());
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    let out = groups(&p, &costs, GroupBy::Inline, Sort::Own, RowLimit::NONE);
    assert_eq!(
        out.inline_evidence,
        Some(InlineEvidence {
            leaf_recorded_inline: 0,
            leaf_unknown: 5,
            stack_with_recorded_inline: 0,
            stack_with_unknown: 5,
            skipped: 0,
            moved: 0
        })
    );
    assert_eq!(out.count, 1);
    assert_eq!(out.rows[0].name, "unknown");
    assert_eq!(
        (out.rows[0].own, out.rows[0].total, out.rows[0].functions),
        (5, 5, 2)
    );
}

#[test]
fn sparse_inline_groups_count_each_symbol_once_in_each_physical_class() {
    use evp_model::PathId;
    use evp_query::{GroupBy, InlineEvidence, groups};

    let mut b = Builder::new("inline evidence");
    for i in 0..64 {
        b.symbol(SymbolRef::new(&format!("unused{i}"))).unwrap();
    }
    let f = b.symbol(SymbolRef::new("f")).unwrap();
    let marked = b.frame_id_with_inline(f, "", 0, true).unwrap();
    let root = b.push_frame(PathId::ROOT, marked).unwrap();
    let unknown = b.push(root, f).unwrap();
    let t = b.track(track("all", Kind::Aggregate, Unit::Count)).unwrap();
    b.add(t, 3, unknown).unwrap();
    b.add(t, 5, root).unwrap();
    let p = b.finish().unwrap();
    let costs = Costs::of(&pick(&p, &Pick::default()).unwrap().selection);
    assert_eq!(costs.functions().len(), 1);
    let out = groups(&p, &costs, GroupBy::Inline, Sort::Name, RowLimit::NONE);
    assert_eq!(
        out.inline_evidence,
        Some(InlineEvidence {
            leaf_recorded_inline: 5,
            leaf_unknown: 3,
            stack_with_recorded_inline: 8,
            stack_with_unknown: 3,
            skipped: 0,
            moved: 0
        })
    );
    assert_eq!(out.rows.len(), 2);
    assert_eq!(out.rows[0].functions, 1);
    assert_eq!(out.rows[1].functions, 1);
}

#[test]
fn observed_line_does_not_widen_diff_rows() {
    // The new optional line fits the former row layout: do not grow
    // the ordinary ranking/serialization result.
    #[allow(dead_code)]
    struct PriorDiffRow<'a> {
        name: &'a str,
        module: &'a str,
        origin: evp_model::SymbolOrigin,
        before: Cost,
        after: Cost,
        status: Status,
        coalesced_symbols: Option<evp_query::CoalescedSymbols>,
    }
    assert_eq!(
        std::mem::size_of::<evp_query::DiffRow<'_>>(),
        std::mem::size_of::<PriorDiffRow<'_>>()
    );
}

#[test]
#[allow(clippy::too_many_lines)] // One fixture exercises the same comparison across result forms.
fn observed_line_comparison_keeps_unobserved_cost_and_real_inclusive_weight() {
    use evp_model::PathId;
    use evp_query::{GroupBy, diff_by, groups};
    let profile = |line, fallback_weight| {
        let mut b = Builder::new("observed lines");
        let t = b
            .track(track("all", Kind::Aggregate, Unit::Samples))
            .unwrap();
        let f = b.symbol(SymbolRef::new("work").file("same.rs", 7)).unwrap();
        let parent = b.symbol(SymbolRef::new("caller")).unwrap();
        let p = b.push_site(PathId::ROOT, parent, "same.rs", 7).unwrap();
        let q = b.push_site(p, f, "same.rs", line).unwrap();
        b.add(t, 8, q).unwrap();
        // A definition with the exact same display file and line is not
        // observed evidence, nor is a frame with no source location.
        let fallback = b.push(PathId::ROOT, f).unwrap();
        b.add(t, fallback_weight, fallback).unwrap();
        let missing = b.push(PathId::ROOT, parent).unwrap();
        b.add(t, 1, missing).unwrap();
        b.finish().unwrap()
    };
    let before = profile(7, 3);
    let after = profile(9, 3);
    let pb = pick(&before, &Pick::default()).unwrap();
    let pa = pick(&after, &Pick::default()).unwrap();
    let cb = Costs::of(&pb.selection);
    let ca = Costs::of(&pa.selection);
    let compare = |limit, cost, aliases| {
        diff_by(
            side(&pb, &cb),
            side(&pa, &ca),
            aliases,
            DiffSort::Share,
            cost,
            limit,
            Some(GroupBy::ObservedLine),
        )
    };
    let answer = compare(RowLimit::NONE, DiffCost::Own, &[]).unwrap();
    assert_eq!((answer.changed, answer.unchanged), (2, 1));
    let unknown = answer.unknown.unwrap();
    assert_eq!((unknown.before.own, unknown.after.own), (4, 4));
    assert_eq!(
        answer
            .rows
            .iter()
            .map(|r| (
                r.name,
                r.line.map(std::num::NonZeroU32::get),
                r.before,
                r.after,
            ))
            .collect::<Vec<_>>(),
        [
            (
                "same.rs",
                Some(7),
                Cost { own: 8, total: 8 },
                Cost { own: 0, total: 8 }
            ),
            (
                "same.rs",
                Some(9),
                Cost { own: 0, total: 0 },
                Cost { own: 8, total: 8 }
            ),
        ]
    );
    let limited = compare(RowLimit::new(1), DiffCost::Own, &[]).unwrap();
    assert_eq!(limited.rows, answer.rows[..1]);
    assert_eq!(limited.unknown, answer.unknown);
    assert_eq!((limited.changed, limited.unchanged), (2, 1));
    assert_eq!(
        compare(RowLimit::NONE, DiffCost::Total, &[]).unwrap_err(),
        DiffError::ObservedLineCost
    );
    assert_eq!(
        compare(RowLimit::NONE, DiffCost::Own, &[("a".into(), "b".into())]).unwrap_err(),
        DiffError::ObservedLineAlias
    );
    let same = diff(
        side(&pb, &cb),
        side(&pa, &ca),
        &[],
        DiffSort::Share,
        DiffCost::Own,
        RowLimit::NONE,
    )
    .unwrap();
    assert_eq!(same.changed, 0);
    let grouped = groups(
        &before,
        &cb,
        GroupBy::ObservedLine,
        Sort::Name,
        RowLimit::NONE,
    );
    assert_eq!(
        grouped
            .rows
            .iter()
            .map(|r| (r.name, r.line, r.own, r.total))
            .collect::<Vec<_>>(),
        [("", Some(0), 4, 4), ("same.rs", Some(7), 8, 8)]
    );
    assert_eq!(
        grouped.source_line_evidence,
        Some(evp_query::SourceLineEvidence {
            observed: 8,
            symbol: 3,
            unknown: 1,
            skipped: 0,
            moved: 0
        })
    );

    // All three groups change; a near-full limit must still trim the
    // fully sorted result (the small-prefix selection branch is skipped).
    let after = profile(9, 4);
    let selected = pick(&after, &Pick::default()).unwrap();
    let costs = Costs::of(&selected.selection);
    let compare = |limit| {
        diff_by(
            side(&pb, &cb),
            side(&selected, &costs),
            &[],
            DiffSort::Weight,
            DiffCost::Own,
            limit,
            Some(GroupBy::ObservedLine),
        )
        .unwrap()
    };
    let all = compare(RowLimit::NONE);
    let prefix = compare(RowLimit::new(2));
    assert_eq!((all.changed, all.unchanged), (3, 0));
    assert_eq!(all.rows.len(), 3);
    assert_eq!((prefix.changed, prefix.unchanged), (3, 0));
    assert_eq!(prefix.rows, all.rows[..2]);
    assert_eq!(prefix.unknown, all.unknown);

    // A profile without any physical sites must not treat definition
    // metadata as evidence, and can still be compared by weight.
    let no_sites = stacks(&[("work", 12)]);
    let p = pick(&no_sites, &Pick::default()).unwrap();
    let c = Costs::of(&p.selection);
    let grouped = groups(
        &no_sites,
        &c,
        GroupBy::ObservedLine,
        Sort::Own,
        RowLimit::NONE,
    );
    assert_eq!((grouped.rows[0].name, grouped.rows[0].own), ("", 12));
    let answer = diff_by(
        side(&p, &c),
        side(&pa, &ca),
        &[],
        DiffSort::Weight,
        DiffCost::Own,
        RowLimit::NONE,
        Some(GroupBy::ObservedLine),
    )
    .unwrap();
    assert_eq!(
        (answer.unknown.unwrap().before.own, answer.rows.len()),
        (12, 2)
    );
}

/// Exact observed coordinates can be shared by otherwise distinct stacks.
/// A definition fallback may have the same file/line, and an ancestor may
/// have the coordinate even when the actual leaf does not.
fn observed_leaf_fixture() -> Profile {
    use evp_model::PathId;
    let mut b = Builder::new("leaf selection");
    let t = b.track(track("all", Kind::Aggregate, Unit::Bytes)).unwrap();
    let file = "project:module/main.go";
    let work = b.symbol(SymbolRef::new("work").file(file, 7)).unwrap();
    let caller_one = b.symbol(SymbolRef::new("callerOne")).unwrap();
    let caller_two = b.symbol(SymbolRef::new("callerTwo")).unwrap();
    let other = b.symbol(SymbolRef::new("other")).unwrap();
    let one = b.push(PathId::ROOT, caller_one).unwrap();
    let two = b.push(PathId::ROOT, caller_two).unwrap();
    let one_site = b.push_site(one, work, file, 7).unwrap();
    let two_site = b.push_site(two, work, file, 7).unwrap();
    let other_line = b.push_site(two, work, file, 9).unwrap();
    let other_file = b.push_site(two, work, "other/main.go", 7).unwrap();
    let fallback = b.push(two, work).unwrap();
    let ancestor_only = b.push(one_site, other).unwrap();
    for (path, own) in [
        (one_site, 9),
        (two_site, 2),
        (other_line, 3),
        (other_file, 6),
        (fallback, 4),
        (ancestor_only, 5),
    ] {
        b.add(t, own, path).unwrap();
    }
    b.finish().unwrap()
}

#[test]
fn full_stack_rows_are_an_exact_observed_leaf_oracle() {
    use evp_query::SourceLineOrigin;
    let p = observed_leaf_fixture();
    let picked = pick(
        &p,
        &Pick {
            focus: Some("work"),
            ..Pick::default()
        },
    )
    .unwrap();
    let costs = Costs::of(&picked.selection);
    let full = evp_query::stacks(&p, &costs, RowLimit::NONE, 8);
    assert_eq!(costs.total(), 29);
    assert_eq!(full.count, 6);
    // A post-filter on the full stack rows is the existing reference:
    // inspect only the leaf, only a positive observed coordinate.
    let selected: Vec<_> = full
        .rows
        .iter()
        .filter(|row| {
            row.frames.first().is_some_and(|leaf| {
                leaf.source_line_origin == Some(SourceLineOrigin::Observed)
                    && leaf.file == "project:module/main.go"
                    && leaf.line == 7
            })
        })
        .collect();
    assert_eq!(selected.iter().map(|row| row.own).sum::<u64>(), 11);
    assert_eq!(
        selected
            .iter()
            .map(|row| (row.frames[1].name, row.own))
            .collect::<Vec<_>>(),
        [("callerOne", 9), ("callerTwo", 2)]
    );
}
