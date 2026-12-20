//! Real recordings of known workloads, each checked against a count
//! made by other means. The fixtures' README files say how each was
//! recorded and what was changed by hand.

use ev_profile::{Costs, Kind, Profile, Selection, Unit};
use ev_profile_import::{Options, decode};
use std::collections::BTreeMap;

/// The own cost of every function over all tracks, by name. Functions
/// that share a name are added up, as the oracles add them.
fn own(profile: &Profile) -> BTreeMap<String, u64> {
    let tracks: Vec<_> = profile.track_ids().collect();
    let costs = Costs::of(&Selection::new(profile, &tracks, None).unwrap());
    let mut own = BTreeMap::new();
    for &function in costs.hot() {
        let name = profile.symbol(function).name.to_string();
        *own.entry(name).or_default() += costs.function(function).own;
    }
    own
}

/// Lines of `weight TAB name`.
fn oracle(text: &str) -> BTreeMap<String, u64> {
    text.lines()
        .map(|line| {
            let (weight, name) = line.split_once('\t').unwrap();
            (name.to_owned(), weight.parse().unwrap())
        })
        .collect()
}

#[test]
fn an_instruments_export_agrees_with_an_independent_count() {
    let bytes = include_bytes!("fixtures/instruments/workload.time-profile.xml.gz");
    let profile = decode("workload.time-profile.xml.gz", bytes, &Options::default()).unwrap();
    assert_eq!(profile.format(), "instruments");
    let tracks = profile.tracks();
    assert_eq!(tracks.len(), 2);
    for track in tracks {
        assert_eq!((track.kind(), track.unit()), (Kind::Points, Unit::Time));
        assert_eq!(track.thread().pid, Some(4015));
        assert_eq!(&*track.thread().process, "workload");
    }
    assert_eq!(
        [tracks[0].total(), tracks[1].total()],
        [2_479_000_000, 2_489_000_000]
    );
    // one sample a millisecond, each a millisecond of weight.
    assert_eq!(tracks[0].samples().len(), 2479);
    assert!(profile.duration() > 2_400_000_000 && profile.duration() < 2_600_000_000);
    assert_eq!(
        own(&profile),
        oracle(include_str!("fixtures/instruments/workload.own.txt"))
    );
    // the binary is the module and the source is the file.
    let mix = profile
        .symbols()
        .iter()
        .find(|s| &*s.name == "mix")
        .unwrap();
    assert_eq!((&*mix.module, &*mix.file), ("workload", "workload.c"));
}

#[test]
fn a_v8_cpu_profile_agrees_with_an_independent_count() {
    let bytes = include_bytes!("fixtures/cpuprofile/workload.cpuprofile");
    let profile = decode("workload.cpuprofile", bytes, &Options::default()).unwrap();
    assert_eq!(profile.format(), "cpuprofile");
    let [track] = profile.tracks() else {
        panic!("one track")
    };
    assert_eq!((track.kind(), track.unit()), (Kind::Points, Unit::Samples));
    assert_eq!(track.samples().len(), 749);
    assert_eq!(
        own(&profile),
        oracle(include_str!("fixtures/cpuprofile/workload.own.txt"))
    );
    // the script is the file, with the line the function starts on.
    let parse = profile
        .symbols()
        .iter()
        .find(|s| &*s.name == "parse")
        .unwrap();
    assert_eq!((&*parse.file, parse.line), ("file:///work/workload.js", 16));
}
