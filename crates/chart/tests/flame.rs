//! The flame graph layout.

use evp_analysis::{Costs, Selection};
use evp_chart::{flame::Bar, flame::Drawn, flame::Flame};
use evp_model::{Builder, Kind, PathId, Profile, SymbolId, SymbolRef, TrackId, TrackSpec, Unit};
use std::ops::Range;

struct Fixture {
    builder: Builder,
    track: TrackId,
    at: u64,
}

impl Fixture {
    fn new(kind: Kind, unit: Unit) -> Self {
        let mut builder = Builder::new("test");
        let track = builder.track(TrackSpec::new("t", kind, unit)).unwrap();
        Self {
            builder,
            track,
            at: 0,
        }
    }

    fn path(&mut self, frames: &str) -> PathId {
        let mut path = PathId::ROOT;
        for name in frames.split(" > ") {
            let symbol = self.builder.symbol(SymbolRef::new(name)).unwrap();
            path = self.builder.push(path, symbol).unwrap();
        }
        path
    }

    /// An aggregate sample, or a point at the next tick.
    fn sample(&mut self, frames: &str, weight: u64) {
        let path = self.path(frames);
        if self.at == u64::MAX {
            self.builder.add(self.track, weight, path).unwrap();
        } else {
            self.builder
                .point(self.track, self.at, weight, path)
                .unwrap();
            self.at += 1;
        }
    }

    fn aggregate() -> Self {
        let mut fixture = Self::new(Kind::Aggregate, Unit::Samples);
        fixture.at = u64::MAX;
        fixture
    }
}

fn frames(profile: &Profile, path: PathId) -> String {
    let names: Vec<_> = profile
        .frames(path)
        .into_iter()
        .map(|symbol| &*profile.symbol(symbol).name)
        .collect();
    names.join(" > ")
}

fn flame(profile: &Profile, range: Option<Range<u64>>) -> (Costs, Flame) {
    let tracks: Vec<_> = profile.track_ids().collect();
    let costs = Costs::of(&Selection::new(profile, &tracks, range).unwrap());
    let flame = Flame::of(&costs);
    (costs, flame)
}

fn row(profile: &Profile, bars: &[Bar]) -> Vec<(String, u64, u64)> {
    bars.iter()
        .map(|bar| (frames(profile, bar.path), bar.offset, bar.end()))
        .collect()
}

fn bars(expected: &[(&str, u64, u64)]) -> Vec<(String, u64, u64)> {
    expected
        .iter()
        .map(|&(frames, offset, end)| (frames.to_owned(), offset, end))
        .collect()
}

fn symbol(profile: &Profile, name: &str) -> SymbolId {
    profile
        .symbol_ids()
        .find(|&id| *profile.symbol(id).name == *name)
        .unwrap()
}

fn site(profile: &Profile, costs: &Costs, name: &str) -> Option<String> {
    costs
        .site(symbol(profile, name))
        .map(|path| frames(profile, path))
}

/// `a` has a cost of its own beside what it calls, so the row under
/// it has a gap.
fn gap() -> Profile {
    let mut f = Fixture::aggregate();
    f.sample("a", 12);
    f.sample("a > a > c", 2);
    f.sample("b > c", 8);
    f.builder.finish().unwrap()
}

#[test]
fn rows_offsets_and_the_gap_of_own_cost() {
    let p = gap();
    let (_, flame) = flame(&p, None);
    assert_eq!((flame.total(), flame.rows()), (22, 3));
    assert_eq!(row(&p, flame.row(0)), bars(&[("a", 0, 14), ("b", 14, 22)]));
    assert_eq!(
        row(&p, flame.row(1)),
        bars(&[("a > a", 0, 2), ("b > c", 14, 22)])
    );
    assert_eq!(row(&p, flame.row(2)), bars(&[("a > a > c", 0, 2)]));
    assert_eq!(flame.row(3), []);
    // nothing under the own cost of `a`.
    assert_eq!(flame.bars_in(1, &(2..14)), []);
    assert_eq!(flame.bars_in(1, &(1..15)).len(), 2);
    assert_eq!(flame.bars_in(0, &(14..15)).len(), 1);
    assert_eq!(flame.bars_in(0, &(22..30)), []);
    assert_eq!(flame.bars_in(7, &(0..22)), []);
}

#[test]
fn a_function_has_one_site_and_every_path_is_found() {
    let p = gap();
    let (costs, flame) = flame(&p, None);
    assert_eq!(site(&p, &costs, "c").unwrap(), "b > c");
    assert_eq!(site(&p, &costs, "a").unwrap(), "a");
    // every bar is found again from its path alone.
    for r in 0..flame.rows() {
        for bar in flame.row(r) {
            assert_eq!(flame.locate(&p, bar.path), Some(*bar));
        }
    }
    assert_eq!(flame.locate(&p, PathId::ROOT), None);
    assert_eq!(costs.path_count(), 5);
}

#[test]
fn a_narrower_selection_moves_every_bar() {
    let p = gap();
    let (mut costs, mut narrow) = flame(&p, Some(12..15));
    assert_eq!(narrow.total(), 3);
    assert_eq!(row(&p, narrow.row(0)), bars(&[("a", 0, 2), ("b", 2, 3)]));
    assert_eq!(
        row(&p, narrow.row(1)),
        bars(&[("a > a", 0, 2), ("b > c", 2, 3)])
    );
    assert_eq!(site(&p, &costs, "c").unwrap(), "a > a > c");
    // a rebuild for another selection keeps nothing of the one before.
    let tracks: Vec<_> = p.track_ids().collect();
    costs.rebuild(&Selection::new(&p, &tracks, Some(0..12)).unwrap());
    narrow.rebuild(&costs);
    assert_eq!((narrow.total(), narrow.rows()), (12, 1));
    assert_eq!(site(&p, &costs, "c"), None);
    let c = p.path_ids().find(|&path| frames(&p, path) == "b > c");
    assert_eq!(narrow.locate(&p, c.unwrap()), None);
}

#[test]
fn siblings_that_tie_keep_the_order_of_their_ids() {
    let mut f = Fixture::new(Kind::Points, Unit::Samples);
    f.path("parent");
    f.path("parent > x");
    f.path("parent > y");
    f.sample("parent > y", 4);
    f.at = 2;
    f.sample("parent > x", 4);
    f.sample("parent", 3);
    let p = f.builder.finish().unwrap();
    let (_, all) = flame(&p, Some(0..4));
    assert_eq!(all.total(), 11);
    assert_eq!(
        row(&p, all.row(1)),
        bars(&[("parent > x", 0, 4), ("parent > y", 4, 8)])
    );
    let (costs, start) = flame(&p, Some(0..2));
    assert_eq!(row(&p, start.row(1)), bars(&[("parent > y", 0, 4)]));
    assert_eq!(site(&p, &costs, "x"), None);
    assert_eq!(site(&p, &costs, "y").unwrap(), "parent > y");
}

#[test]
fn a_mixed_tree() {
    let mut f = Fixture::new(Kind::Points, Unit::Time);
    f.sample("A > B > F", 10);
    f.sample("C > B > F", 6);
    f.sample("A > B > F > F", 4);
    f.sample("A > B > F > G", 11);
    f.sample("C > F", 9);
    f.sample("F", 2);
    let p = f.builder.finish().unwrap();
    let (costs, flame) = flame(&p, None);
    assert_eq!(flame.total(), 42);
    assert_eq!(
        row(&p, flame.row(0)),
        bars(&[("A", 0, 25), ("C", 25, 40), ("F", 40, 42)])
    );
    assert_eq!(
        row(&p, flame.row(1)),
        bars(&[("A > B", 0, 25), ("C > F", 25, 34), ("C > B", 34, 40)])
    );
    assert_eq!(
        row(&p, flame.row(2)),
        bars(&[("A > B > F", 0, 25), ("C > B > F", 34, 40)])
    );
    assert_eq!(
        row(&p, flame.row(3)),
        bars(&[("A > B > F > G", 0, 11), ("A > B > F > F", 11, 15)])
    );
    assert_eq!(site(&p, &costs, "F").unwrap(), "A > B > F");
    assert_eq!(site(&p, &costs, "B").unwrap(), "A > B");
    // the first hot function is where the view starts.
    assert_eq!(&*p.symbol(costs.hot()[0]).name, "F");
    assert_eq!(flame.first_row(), 0);
}

#[test]
fn callers_that_every_stack_shares_are_skipped() {
    let mut f = Fixture::aggregate();
    f.sample("d1 > d2", 10);
    f.sample("d1 > d2 > d3", 5);
    f.sample("d1 > d2 > d3 > d4", 385);
    f.sample("d1 > d2 > d3 > d4 > d5", 600);
    let p = f.builder.finish().unwrap();
    let (_, flame) = flame(&p, None);
    let widest: Vec<_> = (0..5).map(|r| flame.row(r)[0].total).collect();
    assert_eq!(widest, [1000, 1000, 990, 985, 600]);
    assert_eq!(flame.first_row(), 2);
    // one shared caller is not worth a skip.
    let (_, short) = self::flame(&gap(), Some(0..12));
    assert_eq!(short.first_row(), 0);
    // a row is shared when its widest bar is above 98 parts in 100. at
    // 98 it is not.
    for (widest, first_row) in [(98, 1), (99, 2)] {
        let mut f = Fixture::aggregate();
        f.sample("r > s > t > a", widest);
        f.sample("r > s > t", 100 - widest);
        let p = f.builder.finish().unwrap();
        let (_, edge) = self::flame(&p, None);
        assert_eq!(edge.first_row(), first_row, "{widest} of 100");
    }
}

#[test]
fn bars_on_pixels() {
    let p = gap();
    let (_, flame) = flame(&p, None);
    let mut out = Vec::new();
    let mut draw = |r, shown: Range<u64>, width| {
        let after = flame.draw(r, &shown, width, &mut out);
        let bars: Vec<_> = out
            .iter()
            .map(|d: &Drawn| (frames(&p, d.bar.path), d.left, d.right))
            .collect();
        (bars, after)
    };
    let px = |expected: &[(&str, u32, u32)]| -> Vec<(String, u32, u32)> {
        expected
            .iter()
            .map(|&(frames, left, right)| (frames.to_owned(), left, right))
            .collect()
    };
    assert_eq!(
        draw(0, 0..22, 220),
        (px(&[("a", 0, 140), ("b", 140, 220)]), 0)
    );
    assert_eq!(draw(1, 0..22, 220).0[0], ("a > a".to_owned(), 0, 20));
    // zoomed to `a`: `b` is outside.
    assert_eq!(draw(0, 0..14, 1272), (px(&[("a", 0, 1272)]), 0));
    assert_eq!(draw(1, 0..14, 1272), (px(&[("a > a", 0, 182)]), 0));
    // two columns for 22 units: `b` gets the second.
    assert_eq!(draw(0, 0..22, 2), (px(&[("a", 0, 1), ("b", 1, 2)]), 0));
    assert_eq!(draw(2, 0..22, 3), (px(&[]), 1));
}

#[test]
fn an_empty_layout_answers_everything() {
    let flame = Flame::default();
    assert_eq!((flame.total(), flame.rows(), flame.first_row()), (0, 0, 0));
    assert_eq!(flame.row(0), []);
    assert_eq!(flame.bars_in(0, &(0..10)), []);
    let mut out = vec![];
    assert_eq!(flame.draw(0, &(0..10), 100, &mut out), 0);
    let p = gap();
    assert_eq!(flame.locate(&p, PathId::ROOT), None);
    assert_eq!(Costs::default().site(symbol(&p, "a")), None);
}

#[test]
fn a_layout_that_is_stopped_is_an_empty_one() {
    // a tree of 30,000 paths: wide rows and narrow ones, several
    // thousand bars each.
    let mut fixture = Fixture::aggregate();
    for i in 0..30_000u32 {
        let frames = format!("main > a{} > b{} > c{i}", i % 7, i % 4000);
        fixture.sample(&frames, u64::from(i % 5) + 1);
    }
    let profile = fixture.builder.finish().unwrap();
    let costs = Costs::of(&Selection::track(&profile, fixture.track));
    let whole = Flame::of(&costs);
    let all = |flame: &Flame| -> Vec<Bar> {
        (0..flame.rows())
            .flat_map(|row| flame.row(row).to_vec())
            .collect()
    };
    let mut flame = Flame::default();
    // stop at the first time of asking, at the second, and so on.
    let mut stops = 0;
    loop {
        let asked = std::cell::Cell::new(0);
        let built = flame.rebuild_unless(&costs, || {
            asked.set(asked.get() + 1);
            asked.get() > stops
        });
        if built {
            break;
        }
        assert_eq!((flame.total(), flame.rows(), flame.first_row()), (0, 0, 0));
        assert_eq!(
            flame.locate(&profile, costs.children(PathId::ROOT)[0]),
            None
        );
        stops += 1;
    }
    assert!(stops >= 4, "{stops}");
    assert_eq!(flame.total(), whole.total());
    assert_eq!(all(&flame), all(&whole));
}

#[test]
fn costs_that_were_never_built_lay_out_as_nothing() {
    let flame = Flame::of(&Costs::default());
    assert_eq!(flame.rows(), 0);
    let mut out = Vec::new();
    assert_eq!(flame.draw(0, &(0..10), 100, &mut out), 0);
    assert_eq!(out, []);
}

#[test]
fn a_range_or_a_width_that_holds_nothing_draws_nothing() {
    let (_, flame) = flame(&gap(), None);
    let bars = u32::try_from(flame.row(1).len()).unwrap();
    assert!(bars > 1);
    let whole = 0..flame.total();
    let mut out = Vec::new();
    // no pixel columns: every bar is hidden.
    assert_eq!(flame.draw(1, &whole, 0, &mut out), bars);
    assert_eq!(out, []);
    // a range that is turned around shows nothing, in the middle of a
    // bar as anywhere.
    for row in 0..flame.rows() {
        #[allow(clippy::reversed_empty_ranges)]
        for reversed in [10..2, 6..4, 22..0, 13..12] {
            assert_eq!(flame.draw(row, &reversed, 100, &mut out), 0);
            assert_eq!(out, []);
        }
    }
}
