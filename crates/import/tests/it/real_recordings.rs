//! Real recordings of known workloads, each checked against a count
//! made by other means. The fixtures' README files say how each was
//! recorded and what was changed by hand.

use evp_analysis::spans::Choice;
use evp_analysis::{Costs, Selection};
use evp_import::{Options, decode};
use evp_model::{Kind, Profile, Unit};
use evp_query::{Pick, pick};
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
fn a_linux_perf_recording_agrees_with_the_recorder_and_leaf_counts() {
    let bytes = include_bytes!("../fixtures/perf/workload.perf.gz");
    let profile = decode("workload.perf.gz", bytes, &Options::default()).unwrap();
    assert_eq!(profile.format(), "perf-script");
    let [track] = profile.tracks() else { panic!() };
    assert_eq!((track.kind(), track.unit()), (Kind::Points, Unit::Samples));
    assert_eq!(track.samples().len(), 24);
    assert_eq!(track.thread().pid, Some(10001));
    assert_eq!(track.thread().tid, Some(10001));
    assert_eq!(
        own(&profile),
        BTreeMap::from([
            ("workload::layout".into(), 16),
            ("workload::paint".into(), 8),
        ])
    );
}

#[test]
fn an_instruments_export_agrees_with_an_independent_count() {
    let bytes = include_bytes!("../fixtures/instruments/workload.time-profile.xml.gz");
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
        oracle(include_str!("../fixtures/instruments/workload.own.txt"))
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
    let bytes = include_bytes!("../fixtures/cpuprofile/workload.cpuprofile");
    let profile = decode("workload.cpuprofile", bytes, &Options::default()).unwrap();
    assert_eq!(profile.format(), "cpuprofile");
    let [track] = profile.tracks() else {
        panic!("one track")
    };
    assert_eq!((track.kind(), track.unit()), (Kind::Points, Unit::Samples));
    assert_eq!(track.samples().len(), 749);
    assert_eq!(
        own(&profile),
        oracle(include_str!("../fixtures/cpuprofile/workload.own.txt"))
    );
    // the script is the file, with the line the function starts on.
    let parse = profile
        .symbols()
        .iter()
        .find(|s| &*s.name == "parse")
        .unwrap();
    assert_eq!((&*parse.file, parse.line), ("file:///work/workload.js", 16));
}

#[test]
fn signposts_of_a_real_run_choose_the_samples_of_its_slow_frames() {
    // the time profile and the signposts of one run of frames.c: 120
    // frames, and every tenth paints for 9 ms in a function of its own.
    let bytes = include_bytes!("../fixtures/instruments/frames.xml.gz");
    let profile = decode("frames.xml.gz", bytes, &Options::default()).unwrap();
    let [samples, spans] = profile.tracks() else {
        panic!("two tracks")
    };
    assert_eq!(
        (samples.kind(), samples.samples().len()),
        (Kind::Points, 394)
    );
    assert_eq!(spans.kind(), Kind::Intervals);
    assert!(spans.name().starts_with("signposts \u{b7} Main Thread"));
    // one thread, stated by both tables.
    assert_eq!(samples.thread(), spans.thread());
    assert_eq!(samples.thread().pid, Some(18170));
    assert_eq!(profile.preferred().map(evp_model::TrackId::index), Some(0));
    // each frame says its serial, and that is the label of its span:
    // the only mark is the event that anchors the clock.
    assert_eq!(spans.marks().len(), 1);
    let frames: Vec<_> = spans
        .spans()
        .iter()
        .filter(|span| *profile.symbol(span.symbol).name == *"frame")
        .map(|span| span.label.map(|label| profile.label(label)))
        .collect();
    assert_eq!(frames.len(), 120);
    assert_eq!(
        (frames[0], frames[119]),
        (Some("serial=1"), Some("serial=120"))
    );

    let asked = Pick {
        during: Some("paint"),
        choice: Choice {
            longer: Some(4_000_000),
            ..Choice::default()
        },
        ..Pick::default()
    };
    let picked = pick(&profile, &asked).unwrap();
    let narrowed = picked.during.as_ref().unwrap();
    assert_eq!((narrowed.found, narrowed.chosen), (120, 12));
    // the windows and the weights that during.py finds in the export.
    let oracle = include_str!("../fixtures/instruments/frames.during.txt");
    let (windows, weights): (Vec<_>, Vec<_>) =
        oracle.lines().partition(|line| line.starts_with("window"));
    let origin = u64::try_from(profile.origin()).unwrap();
    let windows: Vec<_> = windows
        .iter()
        .map(|line| {
            let mut fields = line.split('\t').skip(1).map(|n| n.parse::<u64>().unwrap());
            fields.next().unwrap() - origin..fields.next().unwrap() - origin
        })
        .collect();
    assert_eq!(picked.selection.windows(), windows);
    let costs = Costs::of(&picked.selection);
    let mut own = BTreeMap::new();
    for &function in costs.hot() {
        let name = profile.symbol(function).name.to_string();
        *own.entry(name).or_default() += costs.function(function).own;
    }
    own.retain(|_, weight| *weight != 0);
    assert_eq!(own, self::oracle(&weights.join("\n")));
    // every sample of a slow paint is in the function that only a slow
    // paint runs, so the two clocks are one.
    let slow = picked.selection.clone().focus(|s| *s.name == *"paint_slow");
    assert_eq!(Costs::of(&slow).total(), costs.total());
    assert_eq!(costs.total(), 108_000_000);
    let coverage = picked.selection.coverage();
    assert_eq!((coverage.windows, coverage.sampled), (12, 12));
}
