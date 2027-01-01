//! A real `sample` recording, checked against the tool's own summary.
//! See tests/fixtures/sample/README.md.

use evp_analysis::{Costs, Selection};
use evp_import::{Options, decode};
use evp_model::{Kind, Unit};

const RECORDING: &str = include_str!("../fixtures/sample/workload.sample.txt");

/// The section `Sort by top of stack`: samples per leaf function.
fn top_of_stack() -> Vec<(String, String, u64)> {
    let section = RECORDING
        .split_once("Sort by top of stack, same collapsed (when >= 5):\n")
        .unwrap()
        .1;
    section
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .map(|line| {
            let (function, count) = line.trim().rsplit_once(')').unwrap();
            let (name, module) = function.split_once("  (in ").unwrap();
            (
                name.to_owned(),
                module.to_owned(),
                count.trim().parse().unwrap(),
            )
        })
        .collect()
}

#[test]
fn own_costs_agree_with_the_tools_own_summary() {
    let profile = decode(
        "workload.sample.txt",
        RECORDING.as_bytes(),
        &Options::default(),
    )
    .unwrap();
    assert_eq!(profile.format(), "sample");
    assert_eq!(profile.sample_period_ns(), Some(1_000_000));
    let tracks = profile.tracks();
    assert_eq!(tracks.len(), 2);
    for track in tracks {
        assert_eq!(
            (track.kind(), track.unit()),
            (Kind::Aggregate, Unit::Samples)
        );
        // one sample a millisecond for a second, less what the tool missed.
        assert_eq!(track.total(), 853);
    }
    assert!(tracks[0].name().contains("com.apple.main-thread"));

    let all: Vec<_> = profile.track_ids().collect();
    let costs = Costs::of(&Selection::new(&profile, &all, None).unwrap());
    let expected = top_of_stack();
    assert_eq!(expected.len(), 2);
    let mut found: Vec<_> = costs
        .hot()
        .iter()
        .map(|&f| {
            let symbol = profile.symbol(f);
            (
                symbol.name.to_string(),
                symbol.module.to_string(),
                costs.function(f).own,
            )
        })
        .collect();
    found.sort_by_key(|row| std::cmp::Reverse(row.2));
    assert_eq!(found, expected);
    assert_eq!(costs.total(), 1706);

    // the call tree the workload was written to have.
    let total = |name: &str| {
        let f = profile
            .symbol_ids()
            .find(|&f| *profile.symbol(f).name == *name);
        costs.function(f.unwrap()).total
    };
    assert_eq!(total("main"), 853);
    assert_eq!(total("worker"), 853);
    assert_eq!(total("parse"), 851);
    assert_eq!(total("read_input"), 629);
    assert_eq!(total("render"), 850);
    assert_eq!(total("draw"), 586);
    assert_eq!(total("descend"), 264);
    assert_eq!(total("mix"), 1701);
}
