//! A Chrome trace made by a real tool, against a count of the same
//! file by a script that shares no code with the decoder. How the
//! fixture was made is in the README of its directory.

use ev_profile_import::{Options, decode};
use evp_analysis::spans::occurrences;
use evp_analysis::{Costs, Selection};
use evp_model::{Kind, Unit};
use std::collections::BTreeMap;

#[test]
fn a_trace_of_node_agrees_with_an_independent_count() {
    let bytes = include_bytes!("fixtures/chrome/node.trace.json");
    let profile = decode("node.trace.json", bytes, &Options::default()).unwrap();
    assert_eq!(profile.format(), "chrome-trace");
    // the threads that only have a name hold nothing and are no track.
    let [track] = profile.tracks() else {
        panic!("one track")
    };
    assert_eq!((track.kind(), track.unit()), (Kind::Intervals, Unit::Time));
    assert_eq!(track.name(), "JavaScriptMainThread 259 \u{b7} node 98930");
    assert_eq!(
        (track.thread().pid, track.thread().tid),
        (Some(98930), Some(259))
    );
    assert_eq!(&*track.thread().process, "node");

    let costs = Costs::of(&Selection::track(
        &profile,
        profile.track_ids().next().unwrap(),
    ));
    let mut own = BTreeMap::new();
    for &function in costs.hot() {
        let name = profile.symbol(function).name.to_string();
        *own.entry(name).or_default() += costs.function(function).own;
    }
    own.retain(|_, weight| *weight != 0);
    // lines of `nanoseconds TAB name`.
    let oracle: BTreeMap<String, u64> = include_str!("fixtures/chrome/node.own.txt")
        .lines()
        .map(|line| {
            let (weight, name) = line.split_once('\t').unwrap();
            (name.to_owned(), weight.parse().unwrap())
        })
        .collect();
    assert_eq!(own, oracle);

    // every event with a length is one span: 43 complete events and
    // 110 pairs.
    assert_eq!(track.spans().len(), 153);
    assert_eq!(track.marks().len(), 0);
    let named = |name: &str| {
        track
            .spans()
            .iter()
            .filter(|span| *profile.symbol(span.symbol).name == *name)
            .collect::<Vec<_>>()
    };
    // a collection holds its scavenge.
    let scavenges = named("V8.GCScavenger");
    assert_eq!(scavenges.len(), 18);
    assert!(scavenges.iter().all(|span| span.depth == 1));
    assert_eq!(named("MinorGC").len(), 18);
    // OCCUR-1: V8 deoptimizes inside a deoptimization twice. Six
    // spans of the name are four occurrences.
    let deoptimizations = named("V8.DeoptimizeCode");
    assert_eq!(deoptimizations.len(), 6);
    assert_eq!(
        deoptimizations
            .iter()
            .filter(|span| span.depth == 1)
            .count(),
        2
    );
    let tracks: Vec<_> = profile.track_ids().collect();
    assert_eq!(occurrences(&profile, &tracks, "V8.DeoptimizeCode").len(), 4);
    assert!(profile.notes().is_empty(), "{:?}", profile.notes());
}
