use evp_model::{Builder, Kind, SymbolRef, TrackSpec, Unit};
use evp_query::{AskedRange, PickError, RowLimit, Tracks, mark_rows};

fn mixed() -> evp_model::Profile {
    let mut b = Builder::new("marks");
    let first = b.symbol(SymbolRef::new("first").module("go.log")).unwrap();
    let second = b.symbol(SymbolRef::new("second")).unwrap();
    let third = b.symbol(SymbolRef::new("third").module("other")).unwrap();
    let path = b.path(&[first]).unwrap();
    let cpu = b
        .track(TrackSpec::new("cpu timed", Kind::Points, Unit::Samples))
        .unwrap();
    let intervals = b
        .track(TrackSpec::new("events", Kind::Intervals, Unit::Time))
        .unwrap();
    let aggregate = b
        .track(TrackSpec::new(
            "cpu aggregate",
            Kind::Aggregate,
            Unit::Count,
        ))
        .unwrap();
    let empty = b
        .track(TrackSpec::new("empty marks", Kind::Points, Unit::Time))
        .unwrap();
    b.point(cpu, 1100, 1, path).unwrap();
    b.point(empty, 1100, 1, path).unwrap();
    b.add(aggregate, 1, path).unwrap();
    // Intentionally insert out of time order, with stable same-time labels.
    b.mark(cpu, 1005, third).unwrap();
    b.mark(cpu, 1000, first).unwrap();
    b.mark(cpu, 1000, second).unwrap();
    b.mark(intervals, 1000, third).unwrap();
    b.mark(intervals, 1007, second).unwrap();
    b.finish().unwrap()
}

#[test]
fn marks_merge_mixed_clocks_with_stable_ties_and_explicit_scope() {
    let p = mixed();
    assert_eq!(p.origin(), 1000);
    let all = mark_rows(&p, &Tracks::Default, None, RowLimit::NONE).unwrap();
    assert_eq!(all.tracks, [1, 2, 4]);
    assert_eq!(all.range_ns, [0, 101]);
    assert_eq!(all.total, 5);
    let rows: Vec<_> = all
        .rows
        .iter()
        .map(|m| (m.at_ns, m.track, m.name, m.module))
        .collect();
    assert_eq!(
        rows,
        [
            (0, 1, "first", "go.log"),
            (0, 1, "second", ""),
            (0, 2, "third", "other"),
            (5, 1, "third", "other"),
            (7, 2, "second", ""),
        ]
    );
    assert_eq!(
        all,
        mark_rows(&p, &Tracks::All, None, RowLimit::NONE).unwrap()
    );
    let reordered = mark_rows(&p, &Tracks::Numbers(vec![2, 1, 2]), None, RowLimit::new(3)).unwrap();
    assert_eq!(reordered.tracks, [1, 2]);
    assert_eq!(reordered.total, all.total);
    assert_eq!(reordered.rows, all.rows[..3]);
    let prefix = mark_rows(&p, &Tracks::Prefix("events".into()), None, RowLimit::NONE).unwrap();
    assert_eq!(prefix.tracks, [2]);
    assert_eq!(prefix.total, 2);
}

#[test]
fn mark_ranges_are_half_open_clipped_and_never_weighted() {
    let p = mixed();
    let range = |start, end| Some(AskedRange { start, end });
    let first = mark_rows(&p, &Tracks::Default, range(None, Some(5)), RowLimit::NONE).unwrap();
    assert_eq!((first.total, first.range_ns), (3, [0, 5]));
    let rest = mark_rows(
        &p,
        &Tracks::Default,
        range(Some(5), Some(1000)),
        RowLimit::NONE,
    )
    .unwrap();
    assert_eq!((rest.total, rest.range_ns), (2, [5, 101]));
    let empty = mark_rows(&p, &Tracks::Default, range(Some(8), None), RowLimit::NONE).unwrap();
    assert_eq!(empty.total, 0);
    assert_eq!(empty.rows, []);
    assert!(matches!(
        mark_rows(&p, &Tracks::Numbers(vec![]), None, RowLimit::NONE),
        Err(PickError::Select(evp_analysis::SelectError::NoTracks))
    ));
    let unmarked = mark_rows(&p, &Tracks::Numbers(vec![4]), None, RowLimit::NONE).unwrap();
    assert_eq!(unmarked.total, 0);
    for invalid in [
        range(Some(101), None),
        range(Some(5), Some(5)),
        range(Some(9), Some(7)),
    ] {
        assert!(matches!(
            mark_rows(&p, &Tracks::All, invalid, RowLimit::NONE),
            Err(PickError::Outside { .. })
        ));
    }
    for tracks in [Tracks::Numbers(vec![3]), Tracks::Prefix("cpu".into())] {
        assert!(matches!(
            mark_rows(&p, &tracks, None, RowLimit::NONE),
            Err(PickError::NoClock { track: Some(3), .. })
        ));
    }
    assert!(matches!(
        mark_rows(&p, &Tracks::Numbers(vec![99]), None, RowLimit::NONE),
        Err(PickError::Track { .. })
    ));
    assert!(matches!(
        mark_rows(&p, &Tracks::Prefix("absent".into()), None, RowLimit::NONE),
        Err(PickError::TrackPrefix { .. })
    ));
}

#[test]
fn a_mark_only_capture_is_clocked_but_aggregate_only_is_not() {
    let mut b = Builder::new("marks");
    let symbol = b.symbol(SymbolRef::new("only")).unwrap();
    let track = b
        .track(TrackSpec::new("only", Kind::Intervals, Unit::Time))
        .unwrap();
    b.mark(track, 100, symbol).unwrap();
    let p = b.finish().unwrap();
    let rows = mark_rows(&p, &Tracks::Default, None, RowLimit::NONE).unwrap();
    assert_eq!(rows.range_ns, [0, 1]);
    assert_eq!(rows.rows[0].at_ns, 0);
    let mut b = Builder::new("aggregate");
    let sym = b.symbol(SymbolRef::new("work")).unwrap();
    let path = b.path(&[sym]).unwrap();
    let track = b
        .track(TrackSpec::new("aggregate", Kind::Aggregate, Unit::Count))
        .unwrap();
    b.add(track, 1, path).unwrap();
    let p = b.finish().unwrap();
    assert!(matches!(
        mark_rows(&p, &Tracks::Default, None, RowLimit::NONE),
        Err(PickError::NoClock { track: None, .. })
    ));
}

#[test]
fn bounded_mark_prefix_matches_a_full_sort_across_many_tracks() {
    let mut b = Builder::new("benchmark");
    let symbol = b.symbol(SymbolRef::new("point")).unwrap();
    let mut random = 123u64;
    for i in 0..128 {
        let track = b
            .track(TrackSpec::new(
                &format!("t{i}"),
                Kind::Intervals,
                Unit::Time,
            ))
            .unwrap();
        for _ in 0..257 {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            b.mark(track, random % 4096, symbol).unwrap();
        }
    }
    let p = b.finish().unwrap();
    let full = mark_rows(&p, &Tracks::All, None, RowLimit::NONE).unwrap();
    let mut reference: Vec<_> = p
        .track_ids()
        .flat_map(|id| {
            p.track(id)
                .marks()
                .iter()
                .enumerate()
                .map(move |(idx, m)| (m.at, id.number(), idx))
        })
        .collect();
    reference.sort_unstable();
    assert_eq!(full.total, reference.len());
    for (row, expected) in full.rows.iter().zip(&reference) {
        assert_eq!((row.at_ns, row.track), (expected.0, expected.1));
    }
    for count in [1, 20, 500, full.total + 1] {
        let bounded = mark_rows(&p, &Tracks::All, None, RowLimit::new(count)).unwrap();
        assert_eq!(bounded.total, full.total);
        assert_eq!(bounded.rows, full.rows[..count.min(full.total)]);
    }
}

/// Manual query-only control: compare a bounded chronological merge against
/// collecting every point and sorting it, on the same immutable profile.
#[test]
#[ignore = "manual scale comparison; prints timings, no machine-dependent assertions"]
fn mark_prefix_scale_comparison() {
    use evp_query::MarkRow;
    use std::hint::black_box;
    use std::time::Instant;
    fn reference(p: &evp_model::Profile, limit: usize) -> Vec<MarkRow<'_>> {
        let mut points: Vec<_> = p
            .track_ids()
            .flat_map(|id| {
                p.track(id)
                    .marks()
                    .iter()
                    .enumerate()
                    .map(move |(index, m)| (m.at, id, index))
            })
            .collect();
        points.sort_unstable();
        points
            .into_iter()
            .take(limit)
            .map(|(at, id, index)| {
                let label = p.symbol(p.track(id).marks()[index].label);
                MarkRow {
                    at_ns: at,
                    track: id.number(),
                    name: &label.name,
                    module: &label.module,
                    go_task_id: p
                        .go_mark_task_id(&p.track(id).marks()[index])
                        .map(evp_query::GoTaskId),
                }
            })
            .collect()
    }
    for track_count in [1, 128] {
        let mut builder = Builder::new("scale-marks");
        let symbol = builder
            .symbol(SymbolRef::new("event").module("go.log"))
            .unwrap();
        let mut random = 123u64;
        for i in 0..track_count {
            let id = builder
                .track(TrackSpec::new(
                    &format!("t{i}"),
                    Kind::Intervals,
                    Unit::Time,
                ))
                .unwrap();
            for _ in 0..(500_000 / track_count) {
                random = random
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                builder.mark(id, random % 10_000_000, symbol).unwrap();
            }
        }
        let p = builder.finish().unwrap();
        let total = p.tracks().iter().map(|t| t.marks().len()).sum::<usize>();
        for limit in [20, total] {
            let query = || {
                mark_rows(&p, &Tracks::Default, None, RowLimit::new(limit))
                    .unwrap()
                    .rows
            };
            assert_eq!(query(), reference(&p, limit));
            let mut a = Vec::new();
            let mut b = Vec::new();
            for run in 0..10 {
                let mut timed = |reference_first: bool| {
                    let t = Instant::now();
                    if reference_first {
                        black_box(reference(&p, limit));
                        a.push(t.elapsed().as_nanos());
                    } else {
                        black_box(query());
                        b.push(t.elapsed().as_nanos());
                    }
                };
                if run % 2 == 0 {
                    timed(true);
                    timed(false);
                } else {
                    timed(false);
                    timed(true);
                }
            }
            a.sort_unstable();
            b.sort_unstable();
            println!(
                "tracks={track_count}, total={total}, limit={limit}: collect_sort_ns={} query_ns={}",
                u128::midpoint(a[4], a[5]),
                u128::midpoint(b[4], b[5])
            );
        }
    }
}

#[test]
fn task_filter_counts_all_and_preserves_global_order_and_bounds() {
    use evp_query::mark_rows_for_task;
    let mut b = Builder::new("go");
    let symbol = b.symbol(SymbolRef::new("phase").module("go.log")).unwrap();
    let a = b
        .track(TrackSpec::new("one", Kind::Intervals, Unit::Time))
        .unwrap();
    let c = b
        .track(TrackSpec::new("two", Kind::Points, Unit::Samples))
        .unwrap();
    for (track, at, task) in [
        (a, 10, 1),
        (c, 10, 1),
        (a, 12, 2),
        (c, 12, 1),
        (a, 13, 1),
        (a, 14, u64::MAX),
        (c, 14, 0),
    ] {
        let mark = b.go_task_mark(at, symbol, task).unwrap();
        b.mark_value(track, mark).unwrap();
    }
    b.mark(c, 11, symbol).unwrap();
    let p = b.finish().unwrap();
    let a = mark_rows_for_task(
        &p,
        &Tracks::Numbers(vec![2, 1, 2]),
        None,
        RowLimit::new(2),
        1,
    )
    .unwrap();
    assert_eq!(a.go_task.as_deref(), Some("1"));
    assert_eq!(a.tracks, [1, 2]);
    assert_eq!(a.total, 4);
    assert_eq!(
        a.rows
            .iter()
            .map(|r| (r.at_ns, r.track))
            .collect::<Vec<_>>(),
        [(0, 1), (0, 2)]
    );
    let full = mark_rows_for_task(&p, &Tracks::All, None, RowLimit::NONE, 1).unwrap();
    assert_eq!(
        full.rows
            .iter()
            .map(|r| (r.at_ns, r.track))
            .collect::<Vec<_>>(),
        [(0, 1), (0, 2), (2, 2), (3, 1)]
    );
    let range = mark_rows_for_task(
        &p,
        &Tracks::All,
        Some(AskedRange {
            start: Some(2),
            end: Some(3),
        }),
        RowLimit::NONE,
        1,
    )
    .unwrap();
    assert_eq!(range.total, 1);
    assert_eq!((range.rows[0].at_ns, range.rows[0].track), (2, 2));
    for task in [0, u64::MAX] {
        let result = mark_rows_for_task(&p, &Tracks::All, None, RowLimit::NONE, task).unwrap();
        assert_eq!(result.total, 1);
        assert_eq!(result.rows[0].go_task_id.unwrap().0, &task);
    }
    let missing = mark_rows_for_task(&p, &Tracks::Default, None, RowLimit::NONE, 99).unwrap();
    assert_eq!(missing.go_task.as_deref(), Some("99"));
    assert_eq!(missing.total, 0);
    assert_eq!(missing.rows, []);
    let outside = mark_rows_for_task(
        &p,
        &Tracks::Numbers(vec![2]),
        Some(AskedRange {
            start: Some(3),
            end: Some(4),
        }),
        RowLimit::NONE,
        1,
    )
    .unwrap();
    assert_eq!(outside.total, 0);
    let ordinary = mixed();
    let missing = mark_rows_for_task(&ordinary, &Tracks::Default, None, RowLimit::NONE, 1).unwrap();
    assert_eq!(missing.total, 0);
    assert!(matches!(
        mark_rows_for_task(
            &ordinary,
            &Tracks::Numbers(vec![3]),
            None,
            RowLimit::NONE,
            1
        ),
        Err(PickError::NoClock { .. })
    ));
}

#[test]
fn task_filter_bounded_prefix_equals_full_reference_across_dense_and_sparse_marks() {
    use evp_query::mark_rows_for_task;
    let mut b = Builder::new("go");
    let symbol = b.symbol(SymbolRef::new("phase")).unwrap();
    let mut random = 123u64;
    for i in 0..64 {
        let track = b
            .track(TrackSpec::new(
                &format!("t{i}"),
                Kind::Intervals,
                Unit::Time,
            ))
            .unwrap();
        for j in 0..513 {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let task = if j == 512 {
                u64::MAX
            } else if j % 31 == 0 {
                2
            } else {
                1
            };
            let mark = b.go_task_mark(random % 1_000_000, symbol, task).unwrap();
            b.mark_value(track, mark).unwrap();
        }
    }
    let p = b.finish().unwrap();
    let all = mark_rows(&p, &Tracks::All, None, RowLimit::NONE).unwrap();
    for task in [1, 2, u64::MAX, 0] {
        let expected: Vec<_> = all
            .rows
            .iter()
            .filter(|m| m.go_task_id.is_some_and(|id| *id.0 == task))
            .cloned()
            .collect();
        for limit in [1, 20, usize::MAX] {
            let filtered =
                mark_rows_for_task(&p, &Tracks::Default, None, RowLimit::new(limit), task).unwrap();
            assert_eq!(filtered.total, expected.len());
            assert_eq!(filtered.rows, expected[..limit.min(expected.len())]);
        }
    }
}

#[test]
#[ignore = "manual task-filter scale comparison; no wall-time assertion"]
fn task_filter_scale_comparison() {
    use evp_query::{GoTaskId, MarkRow, mark_rows_for_task};
    use std::{hint::black_box, time::Instant};
    let mut b = Builder::new("task-scale");
    let symbol = b.symbol(SymbolRef::new("phase")).unwrap();
    let mut random = 123u64;
    for i in 0..128 {
        let track = b
            .track(TrackSpec::new(
                &format!("t{i}"),
                Kind::Intervals,
                Unit::Time,
            ))
            .unwrap();
        for j in 0..(500_000 / 128) {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let task = if j == 3905 { 2 } else { 1 };
            let mark = b.go_task_mark(random % 10_000_000, symbol, task).unwrap();
            b.mark_value(track, mark).unwrap();
        }
    }
    let p = b.finish().unwrap();
    for task in [1, 2, 3] {
        let reference =
            || {
                let mut matches = Vec::new();
                for id in p.track_ids() {
                    matches.extend(p.track(id).marks().iter().enumerate().filter_map(
                        |(idx, m)| (p.go_mark_task_id(m) == Some(&task)).then_some((m.at, id, idx)),
                    ));
                }
                let total = matches.len();
                matches.sort_unstable();
                let rows: Vec<_> = matches
                    .into_iter()
                    .take(20)
                    .map(|(at, id, i)| {
                        let mark = &p.track(id).marks()[i];
                        let label = p.symbol(mark.label);
                        MarkRow {
                            at_ns: at,
                            track: id.number(),
                            name: &label.name,
                            module: &label.module,
                            go_task_id: p.go_mark_task_id(mark).map(GoTaskId),
                        }
                    })
                    .collect();
                (total, rows)
            };
        let query = || mark_rows_for_task(&p, &Tracks::All, None, RowLimit::new(20), task).unwrap();
        let expected = reference();
        let actual = query();
        assert_eq!((actual.total, actual.rows), expected);
        let mut ref_ns = Vec::new();
        let mut query_ns = Vec::new();
        for i in 0..10 {
            let mut measure = |reference_first| {
                let t = Instant::now();
                if reference_first {
                    black_box(reference());
                    ref_ns.push(t.elapsed().as_nanos());
                } else {
                    black_box(query());
                    query_ns.push(t.elapsed().as_nanos());
                }
            };
            if i % 2 == 0 {
                measure(true);
                measure(false);
            } else {
                measure(false);
                measure(true);
            }
        }
        ref_ns.sort_unstable();
        query_ns.sort_unstable();
        println!(
            "task={task} matches={} collect_sort_ns={} query_ns={}",
            expected.0,
            u128::midpoint(ref_ns[4], ref_ns[5]),
            u128::midpoint(query_ns[4], query_ns[5])
        );
    }
    narrow_task_filter_bench(&p);
}

fn narrow_task_filter_bench(p: &evp_model::Profile) {
    use evp_query::mark_rows_for_task;
    use std::{hint::black_box, time::Instant};
    // A narrow range with no target should not scan the entire context
    // table. Measure the isolated cost of the rejected global precheck.
    let narrow = Some(AskedRange {
        start: Some(0),
        end: Some(1),
    });
    let tracks = Tracks::Numbers(vec![1]);
    let mut global_ns = Vec::new();
    let mut narrow_ns = Vec::new();
    for i in 0..20 {
        let mut measure = |global: bool| {
            let t = Instant::now();
            if global {
                black_box(p.contains_go_task_context(3));
            }
            black_box(mark_rows_for_task(p, &tracks, narrow, RowLimit::new(20), 3).unwrap());
            if global {
                global_ns.push(t.elapsed().as_nanos());
            } else {
                narrow_ns.push(t.elapsed().as_nanos());
            }
        };
        if i % 2 == 0 {
            measure(true);
            measure(false);
        } else {
            measure(false);
            measure(true);
        }
    }
    global_ns.sort_unstable();
    narrow_ns.sort_unstable();
    println!(
        "narrow absent with_global_precheck_ns={} selected_scope_ns={}",
        u128::midpoint(global_ns[9], global_ns[10]),
        u128::midpoint(narrow_ns[9], narrow_ns[10])
    );
}
