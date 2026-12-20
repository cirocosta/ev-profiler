//! The bottom-up view. Rule ids are from docs/spec/model.md.
// fixtures name a builder, a track, a profile and symbols with one letter.
#![allow(clippy::many_single_char_names)]

use evp_analysis::{Caller, Callers, Costs, Selection};
use evp_model::{Builder, Kind, PathId, Profile, SymbolId, SymbolRef, TrackSpec, Unit};
use std::ops::Range;

fn sym(name: &str) -> SymbolRef<'_> {
    SymbolRef::new(name)
}

fn track(name: &str, kind: Kind, unit: Unit) -> TrackSpec<'_> {
    TrackSpec::new(name, kind, unit)
}

fn costs(p: &Profile, range: Option<Range<u64>>) -> Costs {
    let track = p.track_ids().next().unwrap();
    Costs::of(&Selection::new(p, &[track], range).unwrap())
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

/// Every row, expanded all the way, parents before their callers.
fn flatten(p: &Profile, c: &Costs) -> Vec<Caller> {
    fn visit(p: &Profile, c: &Costs, tree: &mut Callers, rows: Vec<Caller>, out: &mut Vec<Caller>) {
        for row in rows {
            out.push(row.clone());
            if row.expandable {
                let next = tree.expand(p, c, &row);
                assert_ne!(next, []);
                visit(p, c, tree, next, out);
            } else {
                assert_eq!(tree.expand(p, c, &row), []);
            }
        }
    }
    let (mut tree, roots) = Callers::new(p, c);
    let mut out = Vec::new();
    visit(p, c, &mut tree, roots, &mut out);
    out
}

fn shape(rows: &[Caller]) -> Vec<(usize, SymbolId, u64)> {
    rows.iter().map(|r| (r.depth, r.symbol, r.weight)).collect()
}

#[test]
fn call_1_to_5_rows_group_leaves_by_the_next_caller_out() {
    let (p, [a, b, c, f, g], [heavy, light, recursive, child, ..]) = mixed();
    let all = costs(&p, None);
    let rows = flatten(&p, &all);
    assert_eq!(
        shape(&rows),
        [
            (0, f, 31),
            (1, b, 16),
            (2, a, 10),
            (2, c, 6),
            (1, c, 9),
            // CALL-5: f calls itself. the row carries only that leaf.
            (1, f, 4),
            (2, b, 4),
            (3, a, 4),
            (0, g, 11),
            (1, f, 11),
            (2, b, 11),
            (3, a, 11),
        ]
    );
    // CALL-3: the bare `F` path adds no row. 16 + 9 + 4 is 2 short of 31.
    let parent = p.parent(heavy);
    assert_eq!((rows[0].path, rows[0].leaf), (heavy, heavy));
    assert_eq!((rows[1].path, rows[1].leaf), (parent, heavy));
    assert_eq!(rows[3].leaf, light);
    assert_eq!((rows[5].path, rows[5].leaf), (heavy, recursive));
    assert_eq!((rows[6].path, rows[6].leaf), (parent, recursive));
    assert_eq!((rows[9].path, rows[9].leaf), (heavy, child));
    // a row can go further out only while some site has a caller left.
    let expandable: Vec<_> = rows.iter().map(|r| r.expandable).collect();
    let (y, n) = (true, false);
    assert_eq!(expandable, [y, y, n, n, n, y, y, n, y, y, y, n]);
}

#[test]
fn call_2_a_range_narrows_the_rows_and_an_empty_one_has_none() {
    let (p, [_, b, _, f, _], _) = mixed();
    let cut = costs(&p, Some(1..2));
    let rows = flatten(&p, &cut);
    assert_eq!(shape(&rows)[..2], [(0, f, 6), (1, b, 6)]);
    let none = costs(&p, Some(2..3));
    assert_eq!(none.total(), 4);
    let filtered = {
        let track = p.track_ids().next().unwrap();
        Costs::of(&Selection::track(&p, track).focus(|_| false))
    };
    let (_, roots) = Callers::new(&p, &filtered);
    assert_eq!(roots, []);
}

#[test]
fn call_3_a_path_that_ends_at_the_row_keeps_its_weight_on_the_row() {
    let mut b = Builder::new("test");
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    let work = b.symbol(sym("work")).unwrap();
    let entry = b.symbol(sym("entry")).unwrap();
    let terminal = b.path(&[work]).unwrap();
    let nested = b.path(&[entry, work]).unwrap();
    b.add(t, 100, terminal).unwrap();
    b.add(t, 20, nested).unwrap();
    b.add(t, 10, nested).unwrap();
    let p = b.finish().unwrap();
    let c = costs(&p, Some(50..125));
    let (mut tree, roots) = Callers::new(&p, &c);
    assert_eq!(roots.len(), 1);
    assert_eq!((roots[0].path, roots[0].weight), (terminal, 75));
    assert!(roots[0].expandable);
    let next = tree.expand(&p, &c, &roots[0]);
    assert_eq!(next.len(), 1);
    assert_eq!(
        (next[0].symbol, next[0].leaf, next[0].weight),
        (entry, nested, 25)
    );
}

#[test]
fn expanding_again_restores_a_row_whatever_was_expanded_below_it() {
    let (p, ..) = mixed();
    let c = costs(&p, None);
    let (mut tree, roots) = Callers::new(&p, &c);
    let first = tree.expand(&p, &c, &roots[0]);
    // go two levels further under each child, in an odd order.
    for row in first.iter().rev() {
        for deeper in tree.expand(&p, &c, row) {
            tree.expand(&p, &c, &deeper);
        }
    }
    let other = tree.expand(&p, &c, &roots[1]);
    assert_eq!(tree.expand(&p, &c, &roots[0]), first);
    assert_eq!(tree.expand(&p, &c, &roots[1]), other);
    assert_eq!(flatten(&p, &c), flatten(&p, &c));
}

#[test]
fn a_deep_recursion_adds_one_row_per_level() {
    const DEPTH: usize = 1024;
    let mut b = Builder::new("deep");
    let t = b.track(track("t", Kind::Aggregate, Unit::Samples)).unwrap();
    let f = b.symbol(sym("visit")).unwrap();
    let mut site = PathId::ROOT;
    for _ in 0..DEPTH {
        site = b.push(site, f).unwrap();
        b.add(t, 1, site).unwrap();
    }
    let p = b.finish().unwrap();
    let c = costs(&p, None);
    assert_eq!(c.function(f).total, DEPTH as u64);
    let (mut tree, mut rows) = Callers::new(&p, &c);
    for depth in 0..DEPTH {
        assert_eq!(rows.len(), 1);
        let row = rows.pop().unwrap();
        assert_eq!((row.depth, row.symbol), (depth, f));
        assert_eq!(row.weight, (DEPTH - depth) as u64);
        assert_eq!(row.expandable, depth + 1 < DEPTH);
        rows = tree.expand(&p, &c, &row);
    }
    assert_eq!(rows, []);
}

#[test]
fn call_4_a_wide_level_groups_by_symbol_and_orders_by_weight() {
    const WIDTH: usize = 4096;
    let mut b = Builder::new("wide");
    let t = b.track(track("t", Kind::Aggregate, Unit::Count)).unwrap();
    let root = b.symbol(sym("entry")).unwrap();
    let leaf = b.symbol(sym("work")).unwrap();
    let mut callers = Vec::new();
    for i in (0..WIDTH).rev() {
        let module = format!("{i:04}");
        let caller = b.symbol(sym("caller").module(&module)).unwrap();
        callers.push(caller);
        let site = b.path(&[root, caller, leaf]).unwrap();
        b.add(t, i as u64 + 1, site).unwrap();
    }
    let p = b.finish().unwrap();
    let c = costs(&p, None);
    let (mut tree, roots) = Callers::new(&p, &c);
    assert_eq!(roots.len(), 1);
    let level = tree.expand(&p, &c, &roots[0]);
    assert_eq!(level.len(), WIDTH);
    for (i, row) in level.iter().enumerate() {
        assert_eq!(row.symbol, callers[i]);
        assert_eq!(row.weight, (WIDTH - i) as u64);
    }
    let top = tree.expand(&p, &c, &level[0]);
    assert_eq!(top.len(), 1);
    assert_eq!(
        (top[0].symbol, top[0].weight, top[0].expandable),
        (root, WIDTH as u64, false)
    );
}
