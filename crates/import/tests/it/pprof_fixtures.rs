//! Profiles written by Go, checked against `go tool pprof -top` on the
//! same files. See tests/fixtures/pprof/README.md.

use evp_analysis::{Costs, Selection};
use evp_import::{Options, decode, open};
use evp_model::{Kind, Unit};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/pprof")
        .join(name)
}

/// function name to (flat, cumulative), and the total, from a `.top` file.
fn reference(name: &str, suffix: &str) -> (BTreeMap<String, (u64, u64)>, u64) {
    let text = std::fs::read_to_string(fixture(name)).unwrap();
    let number = |token: &str| -> u64 {
        let digits = token.strip_suffix(suffix).unwrap_or(token);
        digits.parse().unwrap_or_else(|_| panic!("{name}: {token}"))
    };
    let mut total = None;
    let mut rows = BTreeMap::new();
    let mut lines = text.lines();
    for line in lines.by_ref() {
        if let Some(rest) = line.strip_prefix("Showing nodes accounting for ") {
            let of = rest.split(" of ").nth(1).unwrap();
            total = Some(number(of.strip_suffix(" total").unwrap()));
        }
        if line.trim_start().starts_with("flat") {
            break;
        }
    }
    for line in lines {
        let mut tokens = line.split_whitespace();
        let flat = number(tokens.next().unwrap());
        let cum = number(tokens.nth(2).unwrap());
        let function = tokens.skip(1).collect::<Vec<_>>().join(" ");
        let function = function.strip_suffix(" (inline)").unwrap_or(&function);
        let row: &mut (u64, u64) = rows.entry(function.to_owned()).or_default();
        row.0 += flat;
        row.1 += cum;
    }
    (rows, total.unwrap())
}

fn check(profile: &str, track: &str, unit: Unit, suffix: &str) {
    let p = open(&fixture(profile), &Options::default()).unwrap();
    assert_eq!(p.format(), "pprof");
    let id = p
        .track_ids()
        .find(|&id| p.track(id).name() == track)
        .unwrap_or_else(|| panic!("{profile} has no track {track}"));
    assert_eq!(
        (p.track(id).kind(), p.track(id).unit()),
        (Kind::Aggregate, unit)
    );
    let costs = Costs::of(&Selection::track(&p, id));
    let mut ours = BTreeMap::<String, (u64, u64)>::new();
    for &function in costs.functions() {
        let cost = costs.function(function);
        let row = ours.entry(p.symbol(function).name.to_string()).or_default();
        row.0 += cost.own;
        row.1 += cost.total;
    }
    let stem = profile.strip_suffix(".pprof").unwrap();
    let (theirs, total) = reference(&format!("{stem}.{track}.top"), suffix);
    assert_eq!(costs.total(), total, "{profile} {track}");
    assert_eq!(ours, theirs, "{profile} {track}");
}

#[test]
fn cpu_profile_agrees_with_go_tool_pprof() {
    check("cpu.pprof", "cpu", Unit::Time, "ns");
    check("cpu.pprof", "samples", Unit::Samples, "");
    let p = open(&fixture("cpu.pprof"), &Options::default()).unwrap();
    // the last sample type.
    assert_eq!(p.track(p.preferred().unwrap()).name(), "cpu");
    assert_eq!(p.notes()[0], "Period (raw): 10000000 nanoseconds of cpu.");
    assert!(
        p.notes()[1].starts_with("The profile covers 2."),
        "{:?}",
        p.notes()
    );
    // -trimpath keeps module-relative source paths. the module is the binary.
    let fib = p.symbols().iter().find(|s| &*s.name == "main.fib").unwrap();
    assert_eq!(
        (&*fib.module, &*fib.file),
        ("workload", "example.com/workload/main.go")
    );
    assert!(fib.line > 0);
}

#[test]
fn allocation_profile_agrees_with_go_tool_pprof() {
    check("allocs.pprof", "alloc_space", Unit::Bytes, "B");
    check("allocs.pprof", "alloc_objects", Unit::Count, "");
    check("allocs.pprof", "inuse_space", Unit::Bytes, "B");
    let p = open(&fixture("allocs.pprof"), &Options::default()).unwrap();
    let names: Vec<_> = p.tracks().iter().map(evp_model::Track::name).collect();
    assert_eq!(
        names,
        [
            "alloc_objects",
            "alloc_space",
            "inuse_objects",
            "inuse_space"
        ]
    );
    // the file names its default sample type.
    assert_eq!(p.track(p.preferred().unwrap()).name(), "alloc_space");
    // heap samples carry a `bytes` label.
    assert!(
        p.notes()
            .iter()
            .any(|n| n.ends_with("Labels are not used.")),
        "{:?}",
        p.notes()
    );
}

#[test]
fn contention_profiles_agree_with_go_tool_pprof() {
    check("mutex.pprof", "delay", Unit::Time, "ns");
    check("mutex.pprof", "contentions", Unit::Count, "");
    check("block.pprof", "delay", Unit::Time, "ns");
}

#[test]
fn a_profile_is_found_by_its_content_whatever_its_name() {
    // what a pipe gives: the bytes and no name to go by. a real profile
    // has samples, mappings, locations and functions between its sample
    // types and its strings.
    for fixture_name in ["cpu.pprof", "allocs.pprof", "mutex.pprof", "block.pprof"] {
        let bytes = std::fs::read(fixture(fixture_name)).unwrap();
        for name in ["", "stdin", "profile", "cpu.out"] {
            let profile = decode(name, &bytes, &Options::default())
                .unwrap_or_else(|error| panic!("{fixture_name} as {name:?}: {error}"));
            assert_eq!(profile.format(), "pprof");
        }
    }
}
