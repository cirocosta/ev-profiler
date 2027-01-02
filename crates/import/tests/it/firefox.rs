//! Firefox Profiler and Samply profiles written by hand.
// fixtures name a profile and tracks with one letter.
#![allow(clippy::many_single_char_names)]

use evp_import::{Format, ImportError, Limits, Options, decode, decode_as};
use evp_model::{BuildError, Kind, Limit, PathId, Profile, Track, Unit};
use std::fmt::Write as _;
use std::io::Write as _;
use std::time::{Duration, Instant};

/// The shape that Samply writes: tables that the threads share.
const EXAMPLE: &str = r#"{"meta":{"preprocessedProfileVersion":75,"symbolicated":false,
         "sampleUnits":{"time":"ms","threadCPUDelta":"µs"}},
 "shared":{
   "stringArray":["main","lib.so","0x2a","pulse","paint"],
   "resourceTable":{"length":1,"name":[1]},
   "funcTable":{"length":2,"name":[0,2],"resource":[0,0],"source":[0,0],"flags":[0,4]},
   "frameTable":{"length":2,"func":[0,1]},
   "stackTable":{"length":3,"prefixOffset":[0,1,1],"frame":[0,1,1]}},
 "threads":[
   {"name":"app","pid":"42","tid":"42",
    "samples":{"length":4,"stack":[null,2,1,0],"weightType":"samples","weight":[1,7,2,0],
               "timeDeltas":[1,0.000001,1.25,1],"threadCPUDelta":[1,0,0,0]}},
   {"name":"worker","processName":"app","pid":"42","tid":43,
    "samples":{"length":1,"stack":[2],"time":[0.5],"weight":null}},
   {"name":"markers","pid":"42","tid":"44.1",
    "markers":{"length":4,"phase":[0,1,2,3],"name":[3,4,4,4],
               "startTime":[-1,1,5,0],"endTime":[null,4,0,6]}}]}"#;

/// An older shape: every table inside the thread.
const OLD: &str = r#"{"meta":{"preprocessedProfileVersion":49,"symbolicated":true},
 "threads":[{"name":"main","pid":13,"tid":2,
   "stringArray":["root","draw","index.js"],
   "stackTable":{"length":2,"frame":[0,1],"prefix":[null,0]},
   "frameTable":{"length":2,"func":[0,1]},
   "funcTable":{"length":2,"name":[0,1],"resource":[-1,-1],"fileName":[null,2],
                "lineNumber":[null,8],"columnNumber":[null,3]},
   "samples":{"length":1,"stack":[1],"time":[4.123456],"weight":[0.125],
              "weightType":"tracing-ms"}}]}"#;

/// The same recording with shared strings and sources (version 58).
fn shared_strings() -> String {
    let doc = change(OLD, r#""stringArray":["root","draw","index.js"],"#, "");
    let doc = change(&doc, r#""fileName":[null,2]"#, r#""source":[null,0]"#);
    let doc = change(&doc, ":49,", ":58,");
    let shared = r#""shared":{"stringArray":["root","draw","index.js"],
        "sources":{"length":1,"filename":[2]}},"threads""#;
    change(&doc, r#""threads""#, shared)
}

/// One thread with its own tables and the stacks `a`, `a > b` and
/// `a > b > c`. `meta` and `thread` are members to add, each with a
/// leading comma.
fn thread(meta: &str, thread: &str) -> String {
    format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49{meta}}},"threads":[{{"name":"t",
            "stringArray":["a","b","c"],
            "funcTable":{{"length":3,"name":[0,1,2]}},
            "frameTable":{{"length":3,"func":[0,1,2]}},
            "stackTable":{{"length":3,"frame":[0,1,2],"prefix":[null,0,1]}}{thread}}}]}}"#
    )
}

/// The thread of [`thread`] with these members of its sample table.
fn sampled(samples: &str) -> String {
    thread("", &format!(r#","samples":{{{samples}}}"#))
}

/// A thread that has only these members and one marker, so its track
/// is kept.
fn marked(members: &str) -> String {
    format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49}},"threads":[{{{members},
            "stringArray":["m"],"markers":{{"length":1,"name":[0],"startTime":[0]}}}}]}}"#
    )
}

/// A thread with these members of its marker table. Strings 0 to 2 are
/// `pulse`, `paint` and a blank.
fn markers(table: &str) -> String {
    format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49}},"threads":[{{"name":"t",
            "stringArray":["pulse","paint"," "],"markers":{{{table}}}}}]}}"#
    )
}

/// Replace the one place where `from` occurs.
fn change(doc: &str, from: &str, to: &str) -> String {
    assert_eq!(doc.matches(from).count(), 1, "{from}");
    doc.replace(from, to)
}

fn read(doc: &str) -> Result<Profile, ImportError> {
    decode_as(Format::Firefox, doc.as_bytes(), Limits::default())
}

fn flaw(doc: &str) -> String {
    match read(doc) {
        Err(ImportError::Malformed {
            format: "firefox",
            what,
        }) => what.into_owned(),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("the profile was accepted"),
    }
}

fn refusal(doc: &str) -> BuildError {
    match read(doc) {
        Err(ImportError::Build {
            format: "firefox",
            line: None,
            error,
        }) => error,
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("the profile was accepted"),
    }
}

/// Where a positional error must point: the first byte of `needle`.
fn position(doc: &str, what: &str, needle: &str) -> String {
    let before = &doc[..doc.find(needle).expect(needle)];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap().chars().count() + 1;
    format!("invalid {what} at line {line}, column {column}")
}

fn names(p: &Profile, path: PathId) -> Vec<&str> {
    p.frames(path).iter().map(|&s| &*p.symbol(s).name).collect()
}

fn rows<'a>(p: &'a Profile, t: &Track) -> Vec<(u64, Vec<&'a str>, u64)> {
    t.samples()
        .iter()
        .map(|s| (s.at, names(p, s.path), s.weight))
        .collect()
}

fn marks<'a>(p: &'a Profile, t: &Track) -> Vec<(u64, &'a str)> {
    t.marks()
        .iter()
        .map(|m| (m.at, &*p.symbol(m.label).name))
        .collect()
}

fn symbols(p: &Profile) -> Vec<(&str, &str, &str, u32)> {
    p.symbols()
        .iter()
        .map(|s| (&*s.name, &*s.module, &*s.file, s.line))
        .collect()
}

const NO_NOTES: [&str; 0] = [];

const UNSYMBOLICATED: &str =
    "Some frames may be unsymbolicated. Only embedded names are available.";

// ---- whole recordings ----

#[test]
fn the_samply_example_through_gzip() {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(EXAMPLE.as_bytes()).unwrap();
    let bytes = gzip.finish().unwrap();
    let p = decode("profile.json.gz", &bytes, &Options::default()).unwrap();
    assert_eq!(p.format(), "firefox");
    let [app, worker, events, intervals] = p.tracks() else {
        panic!()
    };
    // flags 0 makes the resource 0 padding. flags 4 names the
    // resource only: source 0 is padding and there is no source table.
    assert_eq!(
        symbols(&p),
        [
            ("main", "", "", 0),
            ("0x2a", "lib.so", "", 0),
            ("pulse", "", "", 0),
            ("paint", "", "", 0),
        ]
    );

    // row 0 has no stack and row 3 has weight 0.
    assert_eq!(app.name(), "app [42:42]");
    assert_eq!(
        (app.kind(), app.unit(), app.total()),
        (Kind::Points, Unit::Samples, 9)
    );
    assert_eq!(
        rows(&p, app),
        [
            (2_000_001, vec!["main", "0x2a", "0x2a"], 7),
            (3_250_001, vec!["main", "0x2a"], 2),
        ]
    );
    // the microsecond of row 0 is reported and belongs to
    // no sample.
    let cpu = app.cpu().unwrap();
    assert_eq!(cpu.deltas_ns, [Some(0), Some(0)]);
    assert_eq!((cpu.raw_ns, cpu.attributed_ns(), cpu.missing), (1000, 0, 0));

    assert_eq!(worker.name(), "app / worker [42:43]");
    assert_eq!(
        rows(&p, worker),
        [(1_500_000, vec!["main", "0x2a", "0x2a"], 1)]
    );
    assert_eq!(worker.samples()[0].path, app.samples()[0].path);
    assert!(worker.cpu().is_none());

    // the null, the 0 in endTime of row 2 and
    // the 0 in startTime of row 3 are never read.
    assert_eq!(events.name(), "markers [42:44.1]");
    assert!(events.samples().is_empty() && events.cpu().is_none());
    assert_eq!(marks(&p, events), [(0, "pulse")]);
    // row 1 is an interval, and so are rows 2 and 3 together.
    assert_eq!(intervals.name(), "markers · markers [42:44.1]");
    assert_eq!(
        spans(&p, intervals),
        [
            (2_000_000, 5_000_000, "paint"),
            (6_000_000, 7_000_000, "paint")
        ]
    );
    // the ids as numbers and the name of the process. `44.1` is no
    // number and stays in the name of the track only.
    let ids = |t: &Track| {
        (
            t.thread().pid,
            t.thread().tid,
            t.thread().process.to_string(),
        )
    };
    assert_eq!(ids(app), (Some(42), Some(42), String::new()));
    assert_eq!(ids(worker), (Some(42), Some(43), "app".to_owned()));
    assert_eq!(ids(events), (Some(42), None, String::new()));

    // the marker at -1 ms is the earliest tick, and a note states it.
    assert_eq!((p.origin(), p.duration()), (-1_000_000, 7_000_000));
    assert_eq!(
        p.notes(),
        [
            "Skipped samples without a stack (1)",
            UNSYMBOLICATED,
            "Skipped samples with zero weight (1)",
            "Interval markers appear as spans on the tracks named markers (2 intervals).",
            "The file's clock starts below zero. Tick 0 of the profile is -1000000 ns on \
             that clock.",
        ]
    );
}

#[test]
fn per_thread_tables_and_shared_strings() {
    for doc in [OLD.to_owned(), shared_strings()] {
        let p = read(&doc).unwrap();
        let [t] = p.tracks() else { panic!() };
        assert_eq!(t.name(), "main [13:2]");
        assert_eq!(
            (t.kind(), t.unit(), t.total()),
            (Kind::Intervals, Unit::Time, 125_000)
        );
        assert_eq!((t.thread().pid, t.thread().tid), (Some(13), Some(2)));
        // one interval that starts at the time and is as long as the
        // weight. the origin is its start.
        assert_eq!(rows(&p, t), [(0, vec!["root", "draw"], 125_000)]);
        assert_eq!((p.origin(), p.duration()), (4_123_456, 125_000));
        // -1 and null both mean none. the column has no place in a
        // symbol.
        assert_eq!(
            symbols(&p),
            [("root", "", "", 0), ("draw", "", "index.js", 8)]
        );
        assert_eq!(p.notes(), NO_NOTES);
    }
}

#[test]
fn every_table_shared() {
    // the tables of a thread are ignored when the shared ones exist.
    let doc = change(
        EXAMPLE,
        r#""name":"app","#,
        r#""name":"app","stringArray":[7],"stackTable":7,"frameTable":7,"funcTable":7,"#,
    );
    assert_eq!(read(&doc).unwrap().tracks()[0].total(), 9);
}

#[test]
fn missing_samples_still_define_the_shared_clock() {
    let doc =
        sampled(r#""length":4,"time":[0,100,120,130],"stack":[null,0,0,0],"weight":[1,1,1,0]"#);
    let p = read(&doc).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        rows(&p, t),
        [(100_000_000, vec!["a"], 1), (120_000_000, vec!["a"], 1)]
    );
    // the stackless row at 0 is the origin, and the row without weight
    // at 130 ms ends the recording one tick later.
    assert_eq!((p.origin(), p.duration()), (0, 130_000_001));
    assert!(t.samples_in(&(0..10_000_000)).is_empty());
    assert_eq!(t.samples_in(&(100_000_000..121_000_000)), 0..2);

    let doc = sampled(
        r#""length":4,"time":[0,100,120,130],"stack":[null,0,0,null],"weight":[20,10,1,4],
           "weightType":"tracing-ms""#,
    );
    let p = read(&doc).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        rows(&p, t),
        [
            (100_000_000, vec!["a"], 10_000_000),
            (120_000_000, vec!["a"], 1_000_000)
        ]
    );
    assert_eq!(
        (t.total(), p.origin(), p.duration()),
        (11_000_000, 0, 134_000_000)
    );
    assert_eq!(p.notes(), ["Skipped samples without a stack (2)"]);
}

#[test]
fn sourced_functions_in_different_resources_stay_distinct() {
    let doc = r#"{"meta":{"preprocessedProfileVersion":49},"threads":[{"name":"t",
        "stringArray":["draw","libA","libB","frame.rs","index.js","lib.so","lonely"],
        "resourceTable":{"length":3,"name":[1,2,5]},
        "funcTable":{"length":6,"name":[0,0,0,5,4,6],"resource":[0,1,0,2,null,null],
                     "fileName":[3,3,3,null,4,null],"lineNumber":[8,8,8,null,8,8],
                     "columnNumber":[null,null,null,null,3,3]},
        "frameTable":{"length":6,"func":[0,1,2,3,4,5]},
        "stackTable":{"length":6,"frame":[0,1,2,3,4,5],"prefix":[null,null,null,null,null,null]},
        "samples":{"length":6,"stack":[0,1,2,3,4,5],"time":[0,1,2,3,4,5]}}]}"#;
    let p = read(doc).unwrap();
    // the third function equals the first. a line without a file is
    // dropped.
    assert_eq!(
        symbols(&p),
        [
            ("draw", "libA", "frame.rs", 8),
            ("draw", "libB", "frame.rs", 8),
            ("lib.so", "lib.so", "", 0),
            ("index.js", "", "index.js", 8),
            ("lonely", "", "", 0),
        ]
    );
    let t = &p.tracks()[0];
    assert_eq!(t.samples()[0].path, t.samples()[2].path);
    assert_ne!(t.samples()[0].path, t.samples()[1].path);
}

#[test]
fn byte_weights_keep_the_clock_and_fractional_deltas_accumulate() {
    let doc = sampled(
        r#""length":4,"weightType":"bytes","stack":[0,null,0,2],
           "timeDeltas":[0,4e-7,4e-7,4e-7],"weight":[512,128,64,8]"#,
    );
    let p = read(&doc).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        (t.kind(), t.unit(), t.total()),
        (Kind::Points, Unit::Bytes, 584)
    );
    // the sums are 0, 0.4, 0.8 and 1.2 ns.
    assert_eq!(
        rows(&p, t),
        [
            (0, vec!["a"], 512),
            (1, vec!["a"], 64),
            (1, vec!["a", "b", "c"], 8)
        ]
    );
    let doc = sampled(r#""length":4,"stack":[0,0,0,0],"timeDeltas":[1,0.000001,1.25,1]"#);
    let p = read(&doc).unwrap();
    let times: Vec<_> = p.tracks()[0].samples().iter().map(|s| s.at).collect();
    assert_eq!(times, [0, 1, 1_250_001, 2_250_001]);
    assert_eq!(p.origin(), 1_000_000);
}

#[test]
fn missing_stacks_do_not_hide_invalid_weights() {
    let weigh = |kind: &str, weight: &str| {
        flaw(&sampled(&format!(
            r#""length":2,"stack":[null,0],"time":[0,1],"weightType":"{kind}","weight":[{weight},1]"#
        )))
    };
    let negative = "a Firefox sample weight is negative. Comparison profiles are not supported";
    let whole = "expected whole Firefox sample or byte weight";
    for kind in ["samples", "bytes"] {
        // a negative weight has a message of its own, `-0` included.
        assert_eq!(weigh(kind, "-1"), negative);
        assert_eq!(weigh(kind, "-0"), negative);
        for weight in [
            "1.25",
            "null",
            "\"7\"",
            "1e-200",
            "18446744073709551616",
            "[1]",
        ] {
            assert_eq!(weigh(kind, weight), whole, "{weight}");
        }
    }
    assert_eq!(weigh("tracing-ms", "-0.5"), negative);
    for weight in ["null", "\"7\"", "1e25"] {
        assert_eq!(
            weigh("tracing-ms", weight),
            "invalid or overflowing Firefox timestamp"
        );
    }
    // any spelling of a whole number.
    let doc = sampled(r#""length":3,"stack":[0,0,0],"time":[0,1,2],"weight":[2e0,3.0,1500e-2]"#);
    assert_eq!(read(&doc).unwrap().tracks()[0].total(), 20);
    // a weight column that is null is no weight column.
    let doc = sampled(r#""length":2,"stack":[0,0],"time":[0,1],"weight":null"#);
    assert_eq!(read(&doc).unwrap().tracks()[0].total(), 2);
}

// ---- thread CPU deltas ----

/// the example with these units.
fn cpu(units: &str) -> String {
    let samples = r#","samples":{"length":8,"stack":[0,2,1,null,0,1,2,0],
        "weight":[1,2,3,4,0,6,7,8],"time":[3,1,1,2,3,4,2,1],
        "threadCPUDelta":[50,11,0,13,9,null,16,17]}"#;
    thread(&format!(r#","sampleUnits":{units}"#), samples)
}

#[test]
fn thread_cpu_follows_sorted_rows_and_keeps_raw_totals() {
    for (unit, scale) in [("ns", 1), ("\u{b5}s", 1000), ("\u{3bc}s", 1000)] {
        let p = read(&cpu(&format!(r#"{{"threadCPUDelta":"{unit}"}}"#))).unwrap();
        let [t] = p.tracks() else { panic!() };
        // rows 3 (no stack) and 4 (no weight) give no sample.
        let weights: Vec<_> = t.samples().iter().map(|s| s.weight).collect();
        assert_eq!(weights, [2, 3, 8, 7, 1, 6]);
        let cpu = t.cpu().unwrap();
        let scaled = |deltas: [Option<u64>; 6]| deltas.map(|d| d.map(|d| d * scale));
        assert_eq!(
            cpu.deltas_ns,
            scaled([Some(11), Some(0), Some(17), Some(16), None, None]),
            "{unit}"
        );
        assert_eq!(
            (cpu.missing, cpu.raw_ns, cpu.attributed_ns()),
            (1, 116 * scale, 44 * scale)
        );
    }
}

#[test]
fn cpu_with_unknown_units_does_not_invent_time() {
    for units in [
        r#"{"threadCPUDelta":"variable CPU cycles"}"#,
        r#"{"threadCPUDelta":null}"#,
        r#"{"time":"ms"}"#,
        "null",
    ] {
        let p = read(&cpu(units)).unwrap();
        let [t] = p.tracks() else { panic!() };
        assert!(t.cpu().is_none(), "{units}");
        assert_eq!(t.total(), 27);
        assert_eq!(
            p.notes(),
            [
                "Skipped samples without a stack (1)",
                "Skipped thread CPU deltas without nanosecond or microsecond units.",
                "Skipped samples with zero weight (1)",
            ]
        );
    }
    // the column is not read at all, so a broken one passes.
    let doc = change(&cpu("null"), "[50,11,0,13,9,null,16,17]", r#"["x",-1]"#);
    assert_eq!(read(&doc).unwrap().tracks()[0].total(), 27);
    // no rows, no note.
    let empty = r#","samples":{"length":0,"stack":[],"time":[],"threadCPUDelta":[1]},
        "markers":{"length":1,"name":[0],"startTime":[0]}"#;
    assert_eq!(read(&thread("", empty)).unwrap().notes(), NO_NOTES);
}

#[test]
fn an_empty_cpu_column_does_not_make_a_marker_thread_look_measured() {
    let units = r#","sampleUnits":{"threadCPUDelta":"ns"}"#;
    let marker = r#""markers":{"length":1,"name":[0],"startTime":[0]}"#;
    let empty =
        format!(r#","samples":{{"length":0,"stack":[],"time":[],"threadCPUDelta":[]}},{marker}"#);
    let p = read(&thread(units, &empty)).unwrap();
    assert!(p.tracks()[0].cpu().is_none());
    // with a known unit the column is read, and must be empty.
    let doc = change(
        &thread(units, &empty),
        r#""threadCPUDelta":[]"#,
        r#""threadCPUDelta":[1]"#,
    );
    assert_eq!(
        flaw(&doc),
        "a Firefox table column does not have the length of its table"
    );
    // measured, though no row became a sample.
    let stackless = format!(
        r#","samples":{{"length":2,"stack":[null,null],"time":[0,1],"threadCPUDelta":[5,null]}},
            {marker}"#
    );
    let p = read(&thread(units, &stackless)).unwrap();
    let cpu = p.tracks()[0].cpu().unwrap();
    assert_eq!(cpu.deltas_ns.len(), 0);
    assert_eq!((cpu.raw_ns, cpu.missing), (5, 1));
}

#[test]
fn rejects_misaligned_negative_and_overflowing_cpu_deltas() {
    let with = |column: &str| change(EXAMPLE, r#""threadCPUDelta":[1,0,0,0]"#, column);
    let length = "a Firefox table column does not have the length of its table";
    assert_eq!(flaw(&with(r#""threadCPUDelta":[1,2,3]"#)), length);
    assert_eq!(flaw(&with(r#""threadCPUDelta":[1,2,3,4,5]"#)), length);
    for (column, bad) in [
        (r#""threadCPUDelta":[1,2,-1,0]"#, "-1"),
        (r#""threadCPUDelta":[1,"secret",3,4]"#, "\"secret\""),
        (r#""threadCPUDelta":[1,2.5,3,4]"#, "2.5"),
    ] {
        let doc = with(column);
        assert_eq!(flaw(&doc), position(&doc, "Firefox column", bad));
    }
    let overflow = "Firefox thread CPU time overflow";
    assert_eq!(
        flaw(&with(r#""threadCPUDelta":[18446744073709551615,0,0,0]"#)),
        overflow
    );
    assert_eq!(
        flaw(&with(r#""threadCPUDelta":[18446744073709551,1,0,0]"#)),
        overflow
    );
}

// ---- rejections ----

#[test]
fn rejects_corrupt_tables_and_non_measurements() {
    let length = "a Firefox table column does not have the length of its table";
    let time = "invalid or overflowing Firefox timestamp";
    let deltas = r#""timeDeltas":[1,0.000001,1.25,1]"#;
    let weight = r#""weight":[1,7,2,0]"#;
    for (from, to, expected) in [
        (
            r#""prefixOffset":[0,1,1]"#,
            r#""prefixOffset":[0,2,1]"#,
            "invalid Firefox stack offset",
        ),
        (
            r#""frame":[0,1,1]"#,
            r#""frame":[1,1,2]"#,
            "invalid Firefox frame index",
        ),
        (
            r#""func":[0,1]"#,
            r#""func":[0,2]"#,
            "invalid Firefox function index",
        ),
        (
            r#""name":[0,2]"#,
            r#""name":[0,50]"#,
            "invalid Firefox string index",
        ),
        (
            r#""resource":[0,0]"#,
            r#""resource":[0,3]"#,
            "invalid Firefox resource index",
        ),
        (
            r#""samples":{"length":4"#,
            r#""samples":{"length":4000001"#,
            "more than 4000000 Firefox samples or markers",
        ),
        (
            r#""stack":[null,2,1,0]"#,
            r#""stack":[0,1,2,4]"#,
            "invalid Firefox sample stack",
        ),
        (deltas, r#""timeDeltas":[0,1,2]"#, length),
        (deltas, r#""timeDeltas":[0,1,2,1e25]"#, time),
        (
            weight,
            r#""weight":[1,-1,1,1]"#,
            "a Firefox sample weight is negative. Comparison profiles are not supported",
        ),
        (
            weight,
            r#""weight":[1,1.25,1,1]"#,
            "expected whole Firefox sample or byte weight",
        ),
        (
            weight,
            r#""weight":["secret",7,2,0]"#,
            "expected whole Firefox sample or byte weight",
        ),
        (
            r#""weightType":"samples""#,
            r#""weightType":"secret""#,
            "unknown Firefox sample weight type",
        ),
        (r#""name":[3,4,4,4]"#, r#""name":[3,4,4,4,4]"#, length),
        (
            r#""endTime":[null,4,0,6]"#,
            r#""endTime":[0,0,0,4]"#,
            "reversed Firefox marker interval",
        ),
        (
            r#""phase":[0,1,2,3]"#,
            r#""phase":[0,0,2,7]"#,
            "invalid Firefox marker phase",
        ),
        (
            r#""time":"ms""#,
            r#""time":"bytes""#,
            "Firefox timeline must use milliseconds",
        ),
        (
            r#""preprocessedProfileVersion":75"#,
            r#""preprocessedProfileVersion":null"#,
            "expected a processed Firefox profile. Save the profile from Firefox Profiler first",
        ),
    ] {
        assert_eq!(flaw(&change(EXAMPLE, from, to)), expected, "{to}");
    }
    let doc = change(EXAMPLE, r#""tid":"42""#, r#""tid":{"value":"secret"}"#);
    assert_eq!(
        flaw(&doc),
        position(&doc, "Firefox thread ID", r#"{"value""#)
    );
}

/// A stack table of `depth` rows, each the child of the one before,
/// and one sample of `stack`.
fn chain(depth: usize, stack: usize) -> String {
    let offsets = format!("0{}", ",1".repeat(depth - 1));
    let frames = format!("0{}", ",0".repeat(depth - 1));
    let table = format!(r#""length":{depth},"prefixOffset":[{offsets}],"frame":[{frames}]"#);
    let doc = change(
        EXAMPLE,
        r#""length":3,"prefixOffset":[0,1,1],"frame":[0,1,1]"#,
        &table,
    );
    change(&doc, r#""stack":[2]"#, &format!(r#""stack":[{stack}]"#))
}

#[test]
fn recursion_is_kept_up_to_the_depth_limit() {
    let p = read(&chain(1024, 1023)).unwrap();
    let deepest = p.tracks()[1].samples()[0].path;
    assert_eq!(p.depth(deepest), 1024);
    assert!(names(&p, deepest).iter().all(|&name| name == "main"));
    assert_eq!(
        refusal(&chain(1025, 1024)),
        BuildError::Limit {
            limit: Limit::Depth,
            max: 1024
        }
    );
    // a stack that no sample uses is not made into a path.
    let p = read(&chain(100_000, 5)).unwrap();
    assert_eq!(p.depth(p.tracks()[1].samples()[0].path), 6);
    // the seventh is that of the `paint` spans.
    assert_eq!(p.path_count(), 8);
}

// ---- metadata ----

#[test]
fn the_version_marks_a_processed_profile() {
    let version = |meta: &str| {
        change(
            OLD,
            r#"{"preprocessedProfileVersion":49,"symbolicated":true}"#,
            meta,
        )
    };
    let processed =
        "expected a processed Firefox profile. Save the profile from Firefox Profiler first";
    assert_eq!(flaw(&version("{}")), processed);
    assert_eq!(flaw(&version(r#"{"interval":1}"#)), processed);
    // what the browser writes before processing.
    let gecko = flaw(&version(r#"{"version":29,"interval":1}"#));
    assert!(gecko.starts_with("this is an unprocessed Gecko profile"));
    assert!(gecko.ends_with("Load it in Firefox Profiler and save the profile from there"));
    // the layout is taken from the members, whatever the number.
    for number in [0, 1, 49, 75, 79] {
        let p = read(&version(&format!(
            r#"{{"preprocessedProfileVersion":{number},"version":29}}"#
        )))
        .unwrap();
        assert!(p.notes().is_empty(), "{number}");
    }
    let p = read(&version(r#"{"preprocessedProfileVersion":80}"#)).unwrap();
    assert_eq!(
        p.notes(),
        [
            "The profile's format version (80) is newer than the newest that this reader \
             knows (79). Its layout was taken from the members it has."
        ]
    );
    assert!(read(&version(r#"{"preprocessedProfileVersion":4294967295}"#)).is_ok());
    // a member of the wrong type.
    for (meta, bad) in [
        (r#"{"preprocessedProfileVersion":"49"}"#, "\"49\""),
        (r#"{"preprocessedProfileVersion":4294967296}"#, "4294967296"),
        (r#"{"preprocessedProfileVersion":49.0}"#, "49.0"),
        (r#"{"preprocessedProfileVersion":-1}"#, "-1"),
        (
            r#"{"preprocessedProfileVersion":49,"symbolicated":1}"#,
            "1}",
        ),
        (
            r#"{"preprocessedProfileVersion":49,"sampleUnits":[]}"#,
            "[]",
        ),
        (
            r#"{"preprocessedProfileVersion":49,"sampleUnits":{"time":7}}"#,
            "7}",
        ),
        (
            r#"{"preprocessedProfileVersion":49,"sampleUnits":{"threadCPUDelta":true}}"#,
            "true",
        ),
        (
            r#"{"preprocessedProfileVersion":49,"categories":{}}"#,
            "{}}",
        ),
        (
            r#"{"preprocessedProfileVersion":49,"initialSelectedThreads":["x"]}"#,
            "\"x\"",
        ),
    ] {
        let doc = version(meta);
        assert_eq!(
            flaw(&doc),
            position(&doc, "Firefox metadata", bad),
            "{meta}"
        );
    }
    let doc = change(
        OLD,
        r#""meta":{"preprocessedProfileVersion":49,"symbolicated":true}"#,
        r#""meta":[]"#,
    );
    assert_eq!(flaw(&doc), position(&doc, "Firefox metadata", "[]"));
    // `sampleUnits.time` is `ms` or absent.
    let units = |units: &str| {
        version(&format!(
            r#"{{"preprocessedProfileVersion":49,"sampleUnits":{units}}}"#
        ))
    };
    for good in ["null", "{}", r#"{"time":null}"#, r#"{"time":"ms"}"#] {
        assert!(read(&units(good)).is_ok(), "{good}");
    }
    for bad in [r#"{"time":"s"}"#, r#"{"time":""}"#, r#"{"time":"MS"}"#] {
        assert_eq!(
            flaw(&units(bad)),
            "Firefox timeline must use milliseconds",
            "{bad}"
        );
    }
}

#[test]
fn unsymbolicated_frames_are_noted() {
    let named = |name: &str| {
        let doc = change(
            OLD,
            r#"["root","draw","index.js"]"#,
            &format!(r#"["root","{name}","index.js"]"#),
        );
        read(&doc).unwrap().notes().to_vec()
    };
    for address in ["0x2a", "0xDEADbeef", "0x0"] {
        assert_eq!(named(address), [UNSYMBOLICATED], "{address}");
    }
    for name in ["0x", "0x2g", "x2a", "0x2a ", "f 0x2a"] {
        assert!(named(name).is_empty(), "{name}");
    }
    let doc = change(OLD, r#""symbolicated":true"#, r#""symbolicated":false"#);
    assert_eq!(read(&doc).unwrap().notes(), [UNSYMBOLICATED]);
    let doc = change(OLD, r#""symbolicated":true"#, r#""symbolicated":null"#);
    assert_eq!(read(&doc).unwrap().notes(), NO_NOTES);
}

// ---- tables ----

#[test]
fn call_path_tables_must_fit_together() {
    let length = "a Firefox table column does not have the length of its table";
    for (from, to, expected) in [
        (
            r#""frameTable":{"length":2,"func":[0,1]},"#,
            "",
            "missing Firefox frame table",
        ),
        (
            r#""frameTable":{"length":2,"func":[0,1]},"#,
            r#""frameTable":null,"#,
            "missing Firefox frame table",
        ),
        (
            r#""funcTable":{"length":2,"name":[0,1],"resource":[-1,-1],"fileName":[null,2],
                "lineNumber":[null,8],"columnNumber":[null,3]},"#,
            "",
            "missing Firefox function table",
        ),
        (r#""func":[0,1]"#, r#""func":[0]"#, length),
        (r#""func":[0,1]"#, r#""func":[0,1,0]"#, length),
        (r#""resource":[-1,-1]"#, r#""resource":[-1]"#, length),
        (r#""lineNumber":[null,8]"#, r#""lineNumber":[]"#, length),
        (r#""frame":[0,1],"#, r#""frame":[0,1,1],"#, length),
        (r#""prefix":[null,0]"#, r#""prefix":[null]"#, length),
        // exactly one of `prefix` and `prefixOffset`.
        (
            r#""prefix":[null,0]"#,
            r#""prefix":[null,0],"prefixOffset":[0,1]"#,
            "expected Firefox prefix or prefixOffset",
        ),
        (
            r#","prefix":[null,0]"#,
            "",
            "expected Firefox prefix or prefixOffset",
        ),
        // a parent is an earlier row.
        (
            r#""prefix":[null,0]"#,
            r#""prefix":[null,1]"#,
            "invalid Firefox stack prefix",
        ),
        (
            r#""prefix":[null,0]"#,
            r#""prefix":[1,null]"#,
            "invalid Firefox stack prefix",
        ),
        (
            r#""prefix":[null,0]"#,
            r#""prefix":[0,0]"#,
            "invalid Firefox stack prefix",
        ),
        // an offset is not null and reaches no further back than the
        // first row.
        (
            r#""prefix":[null,0]"#,
            r#""prefixOffset":[0,null]"#,
            "invalid Firefox stack offset",
        ),
        (
            r#""prefix":[null,0]"#,
            r#""prefixOffset":[1,1]"#,
            "invalid Firefox stack offset",
        ),
        (
            r#""prefix":[null,0]"#,
            r#""prefixOffset":[0,4294967295]"#,
            "invalid Firefox stack offset",
        ),
    ] {
        assert_eq!(flaw(&change(OLD, from, to)), expected, "{to}");
    }
}

#[test]
fn a_table_has_a_length_and_columns_of_integers() {
    // a table needs its length, and a column that is read must be there.
    for (from, to, bad) in [
        (
            r#"{"length":2,"func":[0,1]}"#,
            r#"{"func":[0,1]}"#,
            r#"{"func""#,
        ),
        (
            r#"{"length":2,"func":[0,1]}"#,
            r#"{"length":2}"#,
            r#"{"length":2}"#,
        ),
        (
            r#"{"length":2,"func":[0,1]}"#,
            r#"{"length":-2,"func":[0,1]}"#,
            "-2",
        ),
        (
            r#"{"length":2,"func":[0,1]}"#,
            r#"{"length":2.0,"func":[0,1]}"#,
            "2.0",
        ),
        (
            r#"{"length":2,"func":[0,1]}"#,
            r#"{"length":null,"func":[0,1]}"#,
            "null,\"func",
        ),
        (r#""func":[0,1]"#, r#""func":[0,-1]"#, "-1]"),
        (r#""func":[0,1]"#, r#""func":[0,null]"#, "null]}"),
        (r#""func":[0,1]"#, r#""func":{"0":1}"#, r#"{"0""#),
        (r#""prefix":[null,0]"#, r#""prefix":[null,"0"]"#, "\"0\""),
        (
            r#""prefix":[null,0]"#,
            r#""prefixOffset":[0,4294967296]"#,
            "4294967296",
        ),
        (
            r#""lineNumber":[null,8]"#,
            r#""lineNumber":[null,2147483648]"#,
            "2147483648",
        ),
        (
            r#""lineNumber":[null,8]"#,
            r#""lineNumber":[null,8.5]"#,
            "8.5",
        ),
    ] {
        let doc = change(OLD, from, to);
        let what = if from.starts_with('{') {
            "Firefox thread tables"
        } else {
            "Firefox column"
        };
        assert_eq!(flaw(&doc), position(&doc, what, bad), "{to}");
    }
}

#[test]
fn a_prefix_offset_counts_back_from_its_row() {
    let doc = change(OLD, r#""prefix":[null,0]"#, r#""prefixOffset":[0,1]"#);
    let p = read(&doc).unwrap();
    assert_eq!(names(&p, p.tracks()[0].samples()[0].path), ["root", "draw"]);
    // a root in the middle, and two rows that reach back to row 0.
    let doc = change(
        &sampled(r#""length":3,"stack":[0,1,2],"time":[0,1,2]"#),
        r#""prefix":[null,0,1]"#,
        r#""prefixOffset":[0,0,2]"#,
    );
    let p = read(&doc).unwrap();
    let paths: Vec<_> = rows(&p, &p.tracks()[0])
        .into_iter()
        .map(|(_, path, _)| path)
        .collect();
    assert_eq!(paths, [vec!["a"], vec!["b"], vec!["a", "c"]]);
}

#[test]
fn a_sample_needs_a_stack_table_to_point_into() {
    let doc = r#"{"meta":{"preprocessedProfileVersion":49},"threads":[{"name":"t",
        "samples":{"length":1,"stack":[0],"time":[0]}}]}"#;
    assert_eq!(flaw(doc), "invalid Firefox sample stack");
    // without a stack every row is only a tick of the clock.
    let doc = r#"{"meta":{"preprocessedProfileVersion":49},"threads":[{"name":"t",
        "stringArray":["m"],"markers":{"length":1,"name":[0],"startTime":[5]},
        "samples":{"length":2,"stack":[null,null],"time":[0,9]}}]}"#;
    let p = read(doc).unwrap();
    assert_eq!((p.origin(), p.duration()), (0, 9_000_001));
    assert_eq!(marks(&p, &p.tracks()[0]), [(5_000_000, "m")]);
    for (stack, expected) in [
        ("[3]", "invalid Firefox sample stack"),
        ("[4294967295]", "invalid Firefox sample stack"),
    ] {
        let doc = sampled(&format!(r#""length":1,"stack":{stack},"time":[0]"#));
        assert_eq!(flaw(&doc), expected, "{stack}");
    }
    for stack in ["[-1]", "[1.0]", "[\"1\"]", "[4294967296]"] {
        let doc = sampled(&format!(r#""length":1,"stack":{stack},"time":[0]"#));
        assert_eq!(
            flaw(&doc),
            position(&doc, "Firefox column", &stack[1..]),
            "{stack}"
        );
    }
}

#[test]
fn strings_are_checked_when_they_name_something() {
    // a large string that names nothing is fine: profiles keep
    // screenshots there.
    let large = "x".repeat(200_000);
    let doc = change(OLD, r#""index.js"]"#, &format!(r#""index.js","{large}"]"#));
    assert!(read(&doc).is_ok());
    // the model's limit on one name applies to a label.
    for from in [r#""name":[0,1]"#, r#""fileName":[null,2]"#] {
        let to = from.replace(['1', '2'], "3");
        assert_eq!(
            refusal(&change(&doc, from, &to)),
            BuildError::Limit {
                limit: Limit::LabelBytes,
                max: 65_536
            }
        );
    }
    for (from, to) in [
        (r#""name":[0,1]"#, r#""name":[0,3]"#),
        (r#""fileName":[null,2]"#, r#""fileName":[3,2]"#),
    ] {
        assert_eq!(
            flaw(&change(OLD, from, to)),
            "invalid Firefox string index",
            "{to}"
        );
    }
    let doc = change(OLD, r#""draw","index.js""#, r#""draw",7"#);
    assert_eq!(flaw(&doc), position(&doc, "Firefox strings", "7]"));
    let doc = change(OLD, r#"["root","draw","index.js"]"#, r#"{"0":"root"}"#);
    assert_eq!(flaw(&doc), position(&doc, "Firefox strings", r#"{"0""#));
    // a thread without strings has an empty table.
    let doc = change(OLD, r#""stringArray":["root","draw","index.js"],"#, "");
    assert_eq!(flaw(&doc), "invalid Firefox string index");

    // `name` also names the column of sources,
    // and their indices are checked like any other.
    let v58 = shared_strings();
    let doc = change(&v58, r#""filename":[2]"#, r#""name":[2]"#);
    assert_eq!(
        symbols(&read(&doc).unwrap())[1],
        ("draw", "", "index.js", 8)
    );
    for (from, to, expected) in [
        (
            r#""filename":[2]"#,
            r#""filename":[3]"#,
            "invalid Firefox string index",
        ),
        (
            r#""source":[null,0]"#,
            r#""source":[null,1]"#,
            "invalid Firefox source index",
        ),
        (
            r#""filename":[2]"#,
            r#""filename":[2,2]"#,
            "a Firefox table column does not have the length of its table",
        ),
    ] {
        assert_eq!(flaw(&change(&v58, from, to)), expected, "{to}");
    }
    let doc = change(&v58, r#"{"length":1,"filename":[2]}"#, r#"{"length":1}"#);
    assert_eq!(
        flaw(&doc),
        position(&doc, "Firefox shared tables", r#"{"length":1}"#)
    );
    let doc = change(OLD, r#""resource":[-1,-1]"#, r#""resource":[-1,0]"#);
    assert_eq!(flaw(&doc), "invalid Firefox resource index");
}

#[test]
fn flags_guard_the_optional_columns() {
    let table = |columns: &str| {
        format!(
            r#"{{"meta":{{"preprocessedProfileVersion":75}},"threads":[{{"name":"t",
            "stringArray":["f","lib","a.rs"," \t"],
            "resourceTable":{{"length":1,"name":[1]}},
            "funcTable":{{"length":1,"name":[0],"resource":[0],"fileName":[2],"lineNumber":[9]
                {columns}}},
            "frameTable":{{"length":1,"func":[0]}},
            "stackTable":{{"length":1,"frame":[0],"prefix":[null]}},
            "samples":{{"length":1,"stack":[0],"time":[0]}}}}]}}"#
        )
    };
    for (flags, expected) in [
        (0, ("f", "", "", 0)),
        (4, ("f", "lib", "", 0)),
        (8, ("f", "", "a.rs", 0)),
        // a line without a file is dropped.
        (16, ("f", "", "", 0)),
        (24, ("f", "", "a.rs", 9)),
        (28, ("f", "lib", "a.rs", 9)),
        (255, ("f", "lib", "a.rs", 9)),
        (3, ("f", "", "", 0)),
    ] {
        let p = read(&table(&format!(r#","flags":[{flags}]"#))).unwrap();
        assert_eq!(symbols(&p), [expected], "{flags}");
    }
    // without flags, what is there is present.
    assert_eq!(
        symbols(&read(&table("")).unwrap()),
        [("f", "lib", "a.rs", 9)]
    );
    // a clear bit hides a value that would be no index.
    let doc = change(
        &table(r#","flags":[0]"#),
        r#""resource":[0]"#,
        r#""resource":[9]"#,
    );
    assert_eq!(symbols(&read(&doc).unwrap()), [("f", "", "", 0)]);
    for flags in ["[256]", "[-1]", "[null]", "[1.0]"] {
        let doc = table(&format!(r#","flags":{flags}"#));
        assert_eq!(
            flaw(&doc),
            position(&doc, "Firefox column", &flags[1..]),
            "{flags}"
        );
    }
    // a function whose name is blank is `(unnamed)`.
    let doc = change(
        &table(""),
        r#""name":[0],"resource""#,
        r#""name":[3],"resource""#,
    );
    assert_eq!(
        symbols(&read(&doc).unwrap()),
        [("(unnamed)", "lib", "a.rs", 9)]
    );
}

// ---- threads ----

#[test]
fn a_thread_is_a_track_named_after_its_ids() {
    for (members, expected) in [
        (r#""name":"app""#, "app"),
        (r#""name":"app","pid":"42","tid":"42""#, "app [42:42]"),
        (
            r#""name":"worker","processName":"app","pid":"42","tid":43"#,
            "app / worker [42:43]",
        ),
        (
            r#""name":"markers","pid":"42","tid":"44.1""#,
            "markers [42:44.1]",
        ),
        (r#""name":"main","pid":13"#, "main [13:?]"),
        (r#""name":"main","tid":-7"#, "main [?:-7]"),
        (
            r#""name":"GeckoMain","processName":"GeckoMain""#,
            "GeckoMain",
        ),
        (r#""name":"x","processName":"","pid":null,"tid":null"#, "x"),
        (r#""name":"x","processName":null,"isMainThread":true"#, "x"),
    ] {
        let p = read(&marked(members)).unwrap();
        assert_eq!(p.tracks()[0].name(), expected);
    }
    // an id is a string or an integer.
    for id in [
        r#"{"value":1}"#,
        "1.5",
        "true",
        "[1]",
        "9223372036854775808",
    ] {
        let doc = marked(&format!(r#""name":"a","tid":{id}"#));
        assert_eq!(flaw(&doc), position(&doc, "Firefox thread ID", id), "{id}");
    }
    // the name is required, and a thread is an object.
    let doc = marked(r#""pid":1"#);
    assert_eq!(flaw(&doc), position(&doc, "Firefox thread", r#"{"pid""#));
    for (members, bad) in [
        (r#""name":null"#, "null"),
        (r#""name":7"#, "7"),
        (r#""name":"a","processName":7"#, "7"),
        (r#""name":"a","samples":[]"#, "[]"),
        (r#""name":"a","samples":{"length":"x"}"#, "\"x\""),
        (r#""name":"a","samples":{"stack":[]}"#, r#"{"stack""#),
        (
            r#""name":"a","samples":{"length":0,"time":[]}"#,
            r#"{"length":0,"time""#,
        ),
        (
            r#""name":"a","samples":{"length":0,"stack":[],"time":[],"weightType":7}"#,
            "7}",
        ),
    ] {
        let doc = marked(members);
        assert_eq!(
            flaw(&doc),
            position(&doc, "Firefox thread", bad),
            "{members}"
        );
    }
    for (threads, bad) in [("{}", "{}"), ("[7]", "7]"), ("7", "7"), ("[[]]", "[]]")] {
        let doc = format!(r#"{{"meta":{{"preprocessedProfileVersion":49}},"threads":{threads}}}"#);
        assert_eq!(
            flaw(&doc),
            position(&doc, "Firefox threads", bad),
            "{threads}"
        );
    }
    // file order, and a track without content is removed.
    let doc = change(
        EXAMPLE,
        r#""stack":[2],"time":[0.5]"#,
        r#""stack":[null],"time":[0.5]"#,
    );
    let p = read(&doc).unwrap();
    let tracks: Vec<_> = p.tracks().iter().map(Track::name).collect();
    assert_eq!(
        tracks,
        [
            "app [42:42]",
            "markers [42:44.1]",
            "markers · markers [42:44.1]"
        ]
    );
    assert_eq!(
        refusal(r#"{"meta":{"preprocessedProfileVersion":49},"threads":[]}"#),
        BuildError::Empty
    );
    assert_eq!(refusal(&marked(r#""name":" ""#)), BuildError::EmptyName);
}

#[test]
fn the_weight_type_sets_kind_and_unit() {
    let kind = |members: &str| {
        let doc = sampled(&format!(r#""length":1,"stack":[0],"time":[2]{members}"#));
        read(&doc).map(|p| {
            (
                p.tracks()[0].kind(),
                p.tracks()[0].unit(),
                p.tracks()[0].total(),
            )
        })
    };
    let points = (Kind::Points, Unit::Samples, 1);
    assert_eq!(kind("").unwrap(), points);
    assert_eq!(kind(r#","weightType":null"#).unwrap(), points);
    assert_eq!(kind(r#","weightType":"samples""#).unwrap(), points);
    assert_eq!(
        kind(r#","weightType":"bytes","weight":[4096]"#).unwrap(),
        (Kind::Points, Unit::Bytes, 4096)
    );
    // without a weight column a row weighs 1, here 1 ms.
    assert_eq!(
        kind(r#","weightType":"tracing-ms""#).unwrap(),
        (Kind::Intervals, Unit::Time, 1_000_000)
    );
    for other in ["Samples", "tracing", "", "ms"] {
        let doc = sampled(&format!(
            r#""length":1,"stack":[0],"time":[2],"weightType":"{other}""#
        ));
        assert_eq!(flaw(&doc), "unknown Firefox sample weight type", "{other}");
    }
    // a thread without samples is a track of points that holds marks.
    let p = read(&marked(r#""name":"a""#)).unwrap();
    assert_eq!(
        (p.tracks()[0].kind(), p.tracks()[0].unit()),
        (Kind::Points, Unit::Samples)
    );
    // exactly one of `time` and `timeDeltas`.
    for times in [r#""time":[0],"timeDeltas":[0]"#, r#""eventDelay":[0]"#] {
        let doc = sampled(&format!(r#""length":1,"stack":[0],{times}"#));
        assert_eq!(flaw(&doc), "expected Firefox time or timeDeltas");
    }
    // deltas may be negative, and so may times.
    let doc = sampled(r#""length":3,"stack":[0,1,2],"timeDeltas":[5,-2,-4.5]"#);
    let p = read(&doc).unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [
            (0, vec!["a", "b", "c"], 1),
            (4_500_000, vec!["a", "b"], 1),
            (6_500_000, vec!["a"], 1)
        ]
    );
    for time in ["null", "\"1\"", "true", "1e25", "-1e25", "[1]"] {
        let doc = sampled(&format!(r#""length":1,"stack":[0],"time":[{time}]"#));
        assert_eq!(
            flaw(&doc),
            "invalid or overflowing Firefox timestamp",
            "{time}"
        );
    }
    let doc = sampled(r#""length":2,"stack":[0,0],"timeDeltas":[9223372036854,9223372036854]"#);
    assert_eq!(flaw(&doc), "invalid or overflowing Firefox timestamp");
}

#[test]
fn tracing_rows_round_their_absolute_ends() {
    // starts and ends are rounded, not lengths: 0.4 to 1.6 ns is 0 to 2.
    let doc = sampled(
        r#""length":4,"weightType":"tracing-ms","stack":[0,1,2,0],
           "time":[4e-7,0.00001,0.00002,0.00003],"weight":[1.2e-6,4e-7,0,1e-7]"#,
    );
    let p = read(&doc).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, vec!["a"], 2)]);
    // two rows have a weight that rounds away. the row with
    // no weight at all is counted apart.
    assert_eq!(
        p.notes(),
        [
            "Tracing intervals rounded to zero nanoseconds (2)",
            "Skipped samples with zero weight (1)"
        ]
    );
    assert_eq!((p.origin(), p.duration()), (0, 31));
}

#[test]
fn records_are_sorted_and_tracing_rows_may_not_overlap() {
    let doc = sampled(r#""length":3,"stack":[0,1,2],"time":[3,1,2]"#);
    let p = read(&doc).unwrap();
    let paths: Vec<_> = rows(&p, &p.tracks()[0])
        .into_iter()
        .map(|(_, path, _)| path.len())
        .collect();
    assert_eq!(paths, [2, 3, 1]);
    let doc = sampled(
        r#""length":2,"stack":[0,1],"time":[0,1],"weight":[2,2],"weightType":"tracing-ms""#,
    );
    assert!(matches!(
        refusal(&doc),
        BuildError::Overlap { at: 1_000_000, .. }
    ));
}

#[test]
fn threads_share_one_clock() {
    let doc = r#"{"meta":{"preprocessedProfileVersion":49},"threads":[
        {"name":"one","stringArray":["m"],"markers":{"length":1,"name":[0],"startTime":[7.5]}},
        {"name":"two","stringArray":["m"],"markers":{"length":1,"name":[0],"startTime":[2.25]}}
    ],"meta":{"preprocessedProfileVersion":49,"startTime":1700000000000}}"#;
    let p = read(doc).unwrap();
    let [one, two] = p.tracks() else { panic!() };
    assert_eq!((one.marks()[0].at, two.marks()[0].at), (5_250_000, 0));
    // the wall clock of meta.startTime plays no part.
    assert_eq!((p.origin(), p.duration()), (2_250_000, 5_250_001));
}

// ---- markers ----

#[test]
fn markers_become_marks_at_the_endpoints_their_phase_uses() {
    // without a phase column every row is an instant.
    let p = read(&markers(
        r#""length":2,"name":[1,0],"startTime":[3,1],"endTime":[9,9]"#,
    ))
    .unwrap();
    assert_eq!(
        marks(&p, &p.tracks()[0]),
        [(0, "pulse"), (2_000_000, "paint")]
    );
    // `time` stands in for `startTime`, which wins when both are there.
    let p = read(&markers(r#""length":1,"name":[0],"time":[3]"#)).unwrap();
    assert_eq!(p.origin(), 3_000_000);
    let p = read(&markers(
        r#""length":1,"name":[0],"time":["x"],"startTime":[4]"#,
    ))
    .unwrap();
    assert_eq!(p.origin(), 4_000_000);
    // a blank name, and the start mark before the end mark
    // of one row at one tick.
    let p = read(&markers(
        r#""length":2,"name":[2,1],"phase":[1,0],"startTime":[1,1],"endTime":[1,null]"#,
    ))
    .unwrap();
    assert_eq!(
        marks(&p, &p.tracks()[0]),
        [
            (0, "(unnamed) (start)"),
            (0, "(unnamed) (end)"),
            (0, "paint")
        ]
    );
    // cells that the phase does not use hold anything.
    let p = read(&markers(
        r#""length":2,"name":[0,0],"phase":[2,3],"startTime":[1,{"x":[]}],"endTime":["x",2]"#,
    ))
    .unwrap();
    assert_eq!(p.tracks()[0].marks(), []);
    assert_eq!(spans(&p, &p.tracks()[0]), [(0, 1_000_000, "pulse")]);
}

#[test]
fn markers_that_cannot_be_placed_are_refused() {
    let time = "invalid or overflowing Firefox timestamp";
    let length = "a Firefox table column does not have the length of its table";
    for (table, expected) in [
        (r#""length":1,"name":[0]"#, "missing Firefox marker times"),
        (
            r#""length":1,"name":[0],"endTime":[1]"#,
            "missing Firefox marker times",
        ),
        (
            r#""length":1,"name":[0],"startTime":[0],"phase":[1]"#,
            "missing Firefox marker end",
        ),
        (
            r#""length":1,"name":[0],"startTime":[0],"phase":[3]"#,
            "missing Firefox marker end",
        ),
        (
            r#""length":1,"name":[0],"startTime":[0],"phase":[4]"#,
            "invalid Firefox marker phase",
        ),
        (
            r#""length":1,"name":[0],"startTime":[2],"endTime":[1],"phase":[1]"#,
            "reversed Firefox marker interval",
        ),
        (r#""length":1,"name":[0],"startTime":[null]"#, time),
        (r#""length":1,"name":[0],"startTime":["1"]"#, time),
        (r#""length":1,"name":[0],"startTime":[1e25]"#, time),
        (
            r#""length":1,"name":[0],"startTime":[0],"endTime":[null],"phase":[1]"#,
            time,
        ),
        (
            r#""length":1,"name":[0],"startTime":[null],"endTime":[null],"phase":[3]"#,
            time,
        ),
        (
            r#""length":1,"name":[3],"startTime":[0]"#,
            "invalid Firefox string index",
        ),
        (r#""length":1,"name":[0,0],"startTime":[0]"#, length),
        (r#""length":2,"name":[0,0],"startTime":[0]"#, length),
        (
            r#""length":1,"name":[0],"startTime":[0],"endTime":[]"#,
            length,
        ),
        (
            r#""length":1,"name":[0],"startTime":[0],"phase":[0,0]"#,
            length,
        ),
    ] {
        assert_eq!(flaw(&markers(table)), expected, "{table}");
    }
    for (table, bad) in [
        (
            r#""length":1,"name":[0],"startTime":[0],"phase":[256]"#,
            "256",
        ),
        (
            r#""length":1,"name":[0],"startTime":[0],"phase":[null]"#,
            "null]",
        ),
        (r#""length":1,"name":[null],"startTime":[0]"#, "null]"),
        (r#""length":1,"name":7,"startTime":[0]"#, "7,"),
    ] {
        let doc = markers(table);
        assert_eq!(flaw(&doc), position(&doc, "Firefox column", bad), "{table}");
    }
    let doc = markers(r#""length":1,"startTime":[0]"#);
    assert_eq!(
        flaw(&doc),
        position(&doc, "Firefox thread", r#"{"length":1,"#)
    );
}

#[test]
fn an_empty_marker_table_needs_no_columns() {
    let with = |table: &str| {
        let doc = sampled(r#""length":1,"stack":[0],"time":[0]"#);
        change(
            &doc,
            r#","samples""#,
            &format!(r#","markers":{{{table}}},"samples""#),
        )
    };
    for table in [
        r#""length":0"#,
        r#""length":0,"name":[],"data":[]"#,
        r#""length":0,"name":[],"startTime":[],"endTime":[],"phase":[]"#,
    ] {
        assert_eq!(
            read(&with(table)).unwrap().tracks()[0].total(),
            1,
            "{table}"
        );
    }
    // the columns it has are empty too.
    for table in [r#""length":0,"name":[0]"#, r#""length":0,"endTime":[1]"#] {
        assert_eq!(
            flaw(&with(table)),
            "a Firefox table column does not have the length of its table",
            "{table}"
        );
    }
}

// ---- limits ----

#[test]
fn tables_are_bounded_by_their_declared_length() {
    let table = |name: &str, length: usize| {
        let from = format!(r#""{name}":{{"length":"#);
        let to = format!(r#""{name}":{{"length":{length},"was":"#);
        change(EXAMPLE, &from, &to)
    };
    // the length alone is enough: no column is read first.
    for (name, max, what) in [
        ("stackTable", 2_000_000, "Firefox stacks or frames"),
        ("frameTable", 2_000_000, "Firefox stacks or frames"),
        ("funcTable", 500_000, "Firefox functions"),
        ("resourceTable", 500_000, "Firefox resources or sources"),
    ] {
        assert_eq!(
            flaw(&table(name, max + 1)),
            format!("more than {max} {what}"),
            "{name}"
        );
        assert_eq!(
            flaw(&table(name, max)),
            "a Firefox table column does not have the length of its table",
            "{name}"
        );
    }
    let doc = change(
        &shared_strings(),
        r#""sources":{"length":1"#,
        r#""sources":{"length":500001"#,
    );
    assert_eq!(flaw(&doc), "more than 500000 Firefox resources or sources");
    let doc = change(
        EXAMPLE,
        r#""markers":{"length":4"#,
        r#""markers":{"length":4000001"#,
    );
    assert_eq!(flaw(&doc), "more than 4000000 Firefox samples or markers");
    let doc = change(
        EXAMPLE,
        r#""markers":{"length":4"#,
        r#""markers":{"length":18446744073709551615"#,
    );
    assert_eq!(flaw(&doc), "more than 4000000 Firefox samples or markers");
    // the rows of all threads count together: 4 + 1 + 3999996.
    let doc = change(
        EXAMPLE,
        r#""markers":{"length":4"#,
        r#""markers":{"length":3999996"#,
    );
    assert_eq!(flaw(&doc), "more than 4000000 Firefox samples or markers");
    let doc = change(
        EXAMPLE,
        r#""markers":{"length":4"#,
        r#""markers":{"length":3999995"#,
    );
    assert_eq!(
        flaw(&doc),
        "a Firefox table column does not have the length of its table"
    );
}

#[test]
fn strings_and_libraries_are_counted_as_they_are_read() {
    let strings = |n: usize| {
        let array = format!(
            r#"["main","lib.so","0x2a","pulse","paint"{}]"#,
            r#","""#.repeat(n - 5)
        );
        change(
            EXAMPLE,
            r#"["main","lib.so","0x2a","pulse","paint"]"#,
            &array,
        )
    };
    assert_eq!(read(&strings(2_000_000)).unwrap().tracks().len(), 4);
    assert_eq!(
        flaw(&strings(2_000_001)),
        "more than 2000000 Firefox strings"
    );
    let libs = |n: usize| {
        let array = format!(r#""libs":[{}],"shared""#, vec!["{}"; n].join(","));
        change(EXAMPLE, r#""shared""#, &array)
    };
    assert_eq!(read(&libs(500_000)).unwrap().tracks().len(), 4);
    assert_eq!(flaw(&libs(500_001)), "more than 500000 Firefox libraries");
}

/// `count` functions that share one long name, each reached by a
/// sample, and `count` markers of that name.
fn expansive(count: usize, name: &str) -> String {
    let rows = (0..count)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let zeros = vec!["0"; count].join(",");
    let nulls = vec!["null"; count].join(",");
    format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49}},"threads":[{{"name":"t",
        "stringArray":["{name}"],
        "funcTable":{{"length":{count},"name":[{zeros}]}},
        "frameTable":{{"length":{count},"func":[{rows}]}},
        "stackTable":{{"length":{count},"frame":[{rows}],"prefix":[{nulls}]}},
        "samples":{{"length":{count},"stack":[{rows}],"time":[{rows}]}},
        "markers":{{"length":{count},"name":[{zeros}],"startTime":[{rows}]}}}}]}}"#
    )
}

#[test]
fn label_text_is_bounded_however_often_it_is_named() {
    // 65,000 bytes 4,200 times is more than 256 MiB.
    let name = "n".repeat(65_000);
    assert_eq!(
        flaw(&expansive(4200, &name)),
        "Firefox labels expand to more than 256 MiB of text"
    );
    let p = read(&expansive(4000, &name)).unwrap();
    assert_eq!(p.symbols().len(), 1);
    // a marker name is charged once, not once per marker.
    let (samples, marks) = (p.tracks()[0].samples(), p.tracks()[0].marks());
    assert_eq!((samples.len(), marks.len()), (4000, 4000));
}

#[test]
fn the_limits_of_the_caller_apply() {
    let with = |limits: Limits| decode_as(Format::Firefox, EXAMPLE.as_bytes(), limits);
    let limit = |limits: Limits| match with(limits) {
        Err(ImportError::Build {
            error: BuildError::Limit { limit, max },
            ..
        }) => (limit, max),
        other => panic!("{:?}", other.map(|_| ())),
    };
    let default = Limits::default();
    // three samples, a mark, and the samples of two spans.
    assert!(
        with(Limits {
            records: 6,
            ..default
        })
        .is_ok()
    );
    assert_eq!(
        limit(Limits {
            records: 5,
            ..default
        }),
        (Limit::Records, 5)
    );
    assert_eq!(
        limit(Limits {
            symbols: 3,
            ..default
        }),
        (Limit::Symbols, 3)
    );
    assert_eq!(
        limit(Limits {
            paths: 2,
            ..default
        }),
        (Limit::Paths, 2)
    );
    assert_eq!(
        limit(Limits {
            depth: 2,
            ..default
        }),
        (Limit::Depth, 2)
    );
    assert_eq!(
        limit(Limits {
            tracks: 2,
            ..default
        }),
        (Limit::Tracks, 2)
    );
    assert_eq!(
        limit(Limits {
            label_bytes: 5,
            ..default
        }),
        (Limit::LabelBytes, 5)
    );
    assert_eq!(
        limit(Limits {
            text_bytes: 30,
            ..default
        }),
        (Limit::TextBytes, 30)
    );
}

// ---- the document, symbols and notes ----

#[test]
fn the_decoder_finds_its_members_itself() {
    // members in any order. the last of two counts.
    // a member that is null is absent.
    let doc = r#"{"threads":[{"markers":{"startTime":[0],"name":[0],"length":1},"name":"old",
            "stringArray":["m"],"name":"t"}],
        "libs":null,"shared":null,"pages":[{"x":[1,2,{"y":null}]}],
        "meta":{"preprocessedProfileVersion":null},"meta":{"preprocessedProfileVersion":49}}"#;
    let p = read(doc).unwrap();
    assert_eq!(p.tracks()[0].name(), "t");
    let needs = "expected a Firefox profile with meta and threads";
    for doc in [
        "{}",
        r#"{"meta":{"preprocessedProfileVersion":49}}"#,
        r#"{"threads":[]}"#,
        r#"{"meta":{"preprocessedProfileVersion":49},"threads":null}"#,
        r#"{"meta":null,"threads":[]}"#,
        r#"{"shared":{"frames":[]},"profiles":[]}"#,
    ] {
        assert_eq!(flaw(doc), needs, "{doc}");
    }
    // an object, sound to its end.
    for (doc, column) in [
        ("[]", 1),
        ("7", 1),
        ("", 1),
        ("{", 2),
        (r#"{"meta":{},"threads":[],"x":[1,}"#, 32),
        (r#"{"meta":{},"threads":[]} x"#, 26),
    ] {
        assert_eq!(
            flaw(doc),
            format!("invalid Firefox profile at line 1, column {column}"),
            "{doc}"
        );
    }
    // the other parts that a positional error can name.
    for (from, to, what, bad) in [
        (
            r#""shared":{"#,
            r#""shared":7,"was":{"#,
            "Firefox shared tables",
            "7,\"was",
        ),
        (
            r#""resourceTable":{"length":1,"#,
            r#""resourceTable":{"#,
            "Firefox shared tables",
            r#"{"name":[1]}"#,
        ),
        (
            r#""stackTable":{"length":3,"#,
            r#""stackTable":{"length":true,"#,
            "Firefox shared tables",
            "true",
        ),
        (
            r#""shared":{"#,
            r#""libs":{},"shared":{"#,
            "Firefox libraries",
            "{},",
        ),
        (
            r#""shared":{"#,
            r#""libs":[{"name":7}],"shared":{"#,
            "Firefox libraries",
            "7}",
        ),
        (
            r#""shared":{"#,
            r#""libs":[7],"shared":{"#,
            "Firefox libraries",
            "7]",
        ),
    ] {
        let doc = change(EXAMPLE, from, to);
        assert_eq!(flaw(&doc), position(&doc, what, bad), "{to}");
    }
    // through detection the same file is found by its members.
    let p = decode("capture", OLD.as_bytes(), &Options::default()).unwrap();
    assert_eq!(p.format(), "firefox");
    assert_eq!(Format::from_name("firefox"), Some(Format::Firefox));
}

#[test]
fn the_module_is_the_short_name_of_the_library() {
    let doc = |libs: &str, thread_libs: &str, column: &str| {
        format!(
            r#"{{"meta":{{"preprocessedProfileVersion":49}}{libs},"threads":[{{"name":"t"{thread_libs},
            "stringArray":["f","g","/usr/lib/system/libsystem_kernel.dylib","https://a.example/app.js"],
            "resourceTable":{{"length":2,"name":[2,3]{column}}},
            "funcTable":{{"length":2,"name":[0,1],"resource":[0,1]}},
            "frameTable":{{"length":2,"func":[0,1]}},
            "stackTable":{{"length":2,"frame":[0,1],"prefix":[null,0]}},
            "samples":{{"length":1,"stack":[1],"time":[0]}}}}]}}"#
        )
    };
    let modules = |doc: String| {
        let p = read(&doc).unwrap();
        p.symbols()
            .iter()
            .map(|s| s.module.to_string())
            .collect::<Vec<_>>()
    };
    let kernel =
        r#"{"name":"libsystem_kernel.dylib","path":"/usr/lib/system/libsystem_kernel.dylib"}"#;
    let path = "/usr/lib/system/libsystem_kernel.dylib";
    let script = "https://a.example/app.js";
    let top = format!(r#","libs":[{{"name":"other"}},{kernel}]"#);
    let own = format!(r#","libs":[{kernel}]"#);
    // the library of the resource, from the profile's list.
    assert_eq!(
        modules(doc(&top, "", r#","lib":[1,null]"#)),
        ["libsystem_kernel.dylib", script]
    );
    // the profile's list comes before one inside the thread.
    assert_eq!(
        modules(doc(&top, &own, r#","lib":[0,-1]"#)),
        ["other", script]
    );
    // an older file keeps the list in each thread.
    assert_eq!(
        modules(doc("", &own, r#","lib":[0,null]"#)),
        ["libsystem_kernel.dylib", script]
    );
    // no library, no list, a library that is not there or has no name:
    // the name of the resource as it is written.
    for (libs, column) in [
        ("", ""),
        (top.as_str(), ""),
        ("", r#","lib":[0,0]"#),
        (top.as_str(), r#","lib":[2,null]"#),
        (
            r#","libs":[{"name":" "},{"path":"/x"},{"name":null}]"#,
            r#","lib":[0,1]"#,
        ),
        (
            r#","libs":[{"name":" "},{"path":"/x"},{"name":null}]"#,
            r#","lib":[2,null]"#,
        ),
    ] {
        assert_eq!(
            modules(doc(libs, "", column)),
            [path, script],
            "{libs} {column}"
        );
    }
    let bad = doc(&top, "", r#","lib":[0,"x"]"#);
    assert_eq!(flaw(&bad), position(&bad, "Firefox column", "\"x\""));
    let short = doc(&top, "", r#","lib":[0]"#);
    assert_eq!(
        flaw(&short),
        "a Firefox table column does not have the length of its table"
    );
}

#[test]
fn newer_files_name_the_library_on_the_frame() {
    // version 70 moved `lib` to the frame table and version 71 put it
    // behind a flag. `resource` is the flags of the first function.
    let doc = |frames: &str, resource: u8| {
        format!(
            r#"{{"meta":{{"preprocessedProfileVersion":75}},
            "libs":[{{"name":"XUL","path":"/app/XUL"}},{{"name":"libc.so"}}],
            "shared":{{"stringArray":["f","g","a resource"],
              "resourceTable":{{"length":1,"name":[2]}},
              "funcTable":{{"length":2,"name":[0,1],"resource":[0,0],"flags":[{resource},0]}},
              "frameTable":{{"length":2,"func":[0,1]{frames}}},
              "stackTable":{{"length":2,"frame":[0,1],"prefixOffset":[0,1]}}}},
            "threads":[{{"name":"t","samples":{{"length":1,"stack":[1],"time":[0]}}}}]}}"#
        )
    };
    for (frames, resource, expected) in [
        // the library of the frame comes before the name of the resource.
        (r#","lib":[1,0],"flags":[2,0]"#, 4, ["libc.so", ""]),
        // a clear bit makes the 0 padding, not library 0.
        (r#","lib":[1,0],"flags":[0,2]"#, 4, ["a resource", "XUL"]),
        (
            r#","lib":[1,0],"flags":[253,255]"#,
            4,
            ["a resource", "XUL"],
        ),
        // version 70: no flags, and -1 for a frame without a library.
        (r#","lib":[-1,1]"#, 4, ["a resource", "libc.so"]),
        (r#","lib":[0,9]"#, 0, ["XUL", ""]),
        ("", 4, ["a resource", ""]),
    ] {
        let p = read(&doc(frames, resource)).unwrap();
        let modules: Vec<_> = p.symbols().iter().map(|s| &*s.module).collect();
        assert_eq!(modules, expected, "{frames}");
    }
    let bad = doc(r#","lib":[0,null],"flags":[2,256]"#, 4);
    assert_eq!(flaw(&bad), position(&bad, "Firefox column", "256"));
}

#[test]
fn names_are_demangled_before_interning() {
    let doc = r#"{"meta":{"preprocessedProfileVersion":49},"threads":[{"name":"t",
        "stringArray":["_ZN3foo3bar17h0123456789abcdefE","_ZN3foo3bar17hfedcba9876543210E"],
        "funcTable":{"length":2,"name":[0,1]},
        "frameTable":{"length":2,"func":[0,1]},
        "stackTable":{"length":2,"frame":[0,1],"prefix":[null,0]},
        "samples":{"length":1,"stack":[1],"time":[0]}}]}"#;
    let p = read(doc).unwrap();
    assert_eq!(symbols(&p), [("foo::bar", "", "", 0)]);
    assert_eq!(p.depth(p.tracks()[0].samples()[0].path), 2);
}

#[test]
fn symbols_and_paths_are_made_when_a_sample_reaches_them() {
    // four functions, of which the samples reach two.
    let doc = r#"{"meta":{"preprocessedProfileVersion":49},"threads":[{"name":"t",
        "stringArray":["used","unused","leaf","0xdead"],
        "funcTable":{"length":4,"name":[0,1,2,3]},
        "frameTable":{"length":4,"func":[0,1,2,3]},
        "stackTable":{"length":5,"frame":[0,1,2,3,3],"prefix":[null,0,0,2,null]},
        "samples":{"length":2,"stack":[2,0],"time":[0,1]}}]}"#;
    let p = read(doc).unwrap();
    assert_eq!(symbols(&p), [("used", "", "", 0), ("leaf", "", "", 0)]);
    assert_eq!(p.path_count(), 3);
    // the address that no sample reached raises no note.
    assert_eq!(p.notes(), NO_NOTES);
    // an index is checked on every row all the same.
    for (from, to, expected) in [
        (
            r#""name":[0,1,2,3]"#,
            r#""name":[0,9,2,3]"#,
            "invalid Firefox string index",
        ),
        (
            r#""func":[0,1,2,3]"#,
            r#""func":[0,9,2,3]"#,
            "invalid Firefox function index",
        ),
        (
            r#""frame":[0,1,2,3,3]"#,
            r#""frame":[0,9,2,3,3]"#,
            "invalid Firefox frame index",
        ),
        (
            r"[null,0,0,2,null]",
            r"[null,0,0,2,4]",
            "invalid Firefox stack prefix",
        ),
    ] {
        assert_eq!(flaw(&change(doc, from, to)), expected, "{to}");
    }
}

#[test]
fn the_file_names_the_thread_to_show_first() {
    let selected = |meta: &str| {
        let doc = change(EXAMPLE, r#""symbolicated":false,"#, meta);
        let p = read(&doc).unwrap();
        p.preferred().map(|id| p.track(id).name().to_owned())
    };
    // a file that names none has spans, and its thread with the most
    // samples is shown.
    for meta in [
        "",
        r#""initialSelectedThreads":null,"#,
        r#""initialSelectedThreads":[],"#,
        r#""initialSelectedThreads":[3],"#,
    ] {
        assert_eq!(selected(meta).as_deref(), Some("app [42:42]"), "{meta}");
    }
    assert_eq!(
        selected(r#""initialSelectedThreads":[2,0],"#).as_deref(),
        Some("markers [42:44.1]")
    );
    assert_eq!(
        selected(r#""initialSelectedThreads":[1],"#).as_deref(),
        Some("app / worker [42:43]")
    );
    // the thread exists and its track was dropped.
    let doc = change(
        EXAMPLE,
        r#""stack":[2],"time":[0.5]"#,
        r#""stack":[null],"time":[0.5]"#,
    );
    let doc = change(
        &doc,
        r#""symbolicated":false,"#,
        r#""initialSelectedThreads":[1],"#,
    );
    assert_eq!(preferred(&read(&doc).unwrap()), Some("app [42:42]"));
}

/// Stacks `root`, `root > wait` and `root > wait > poll`, with these
/// categories for the three frames.
fn categorized(meta: &str, frames: &str, samples: &str) -> String {
    format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49{meta}}},"threads":[{{"name":"t",
        "stringArray":["root","wait","poll"],
        "funcTable":{{"length":3,"name":[0,1,2]}},
        "frameTable":{{"length":3,"func":[0,1,2]{frames}}},
        "stackTable":{{"length":3,"frame":[0,1,2],"prefix":[null,0,1]}},
        "samples":{{{samples}}}}}]}}"#
    )
}

#[test]
fn idle_samples_are_counted_and_said() {
    let categories = r#","categories":[{"name":"Other","color":"grey"},
        {"name":"Idle","color":"transparent","subcategories":["Other"]},{"name":"Idle"}]"#;
    let samples = r#""length":7,"stack":[0,1,2,2,null,1,0],"time":[0,1,2,3,4,5,6],
        "weight":[1,1,1,5,1,0,1]"#;
    let notes = |meta: &str, frames: &str| {
        let p = read(&categorized(meta, frames, samples)).unwrap();
        assert_eq!(p.tracks()[0].total(), 9);
        p.notes()[2..].to_vec()
    };
    // `wait` is idle and `poll` below it has no category of its own:
    // rows 1, 2 and 3 are idle, and row 5 would be but for its weight.
    assert_eq!(
        notes(categories, r#","category":[0,1,null]"#),
        [
            "Samples in the Idle category count like any other (3 of 5 samples with a \
          category, 60.0%)."
        ]
    );
    // a frame with a category of its own ends what it inherits: only
    // the two samples of `root` alone are idle.
    assert_eq!(
        notes(categories, r#","category":[1,0,null]"#),
        [
            "Samples in the Idle category count like any other (2 of 5 samples with a \
          category, 40.0%)."
        ]
    );
    assert_eq!(notes(categories, r#","category":[0,0,null]"#), NO_NOTES);
    assert_eq!(
        notes(categories, r#","category":[1,null,null]"#),
        [
            "Samples in the Idle category count like any other (5 of 5 samples with a \
          category, 100.0%)."
        ]
    );
    assert_eq!(
        notes(categories, r#","category":[null,null,1]"#),
        [
            "Samples in the Idle category count like any other (2 of 5 samples with a \
          category, 40.0%)."
        ]
    );
    // version 71: a category counts only where the frame's flag says so.
    // without that, the padding 0 of `poll` would be the Idle category
    // that the browser lists first.
    let first = r#","categories":[{"name":"Idle"},{"name":"Other"}]"#;
    assert_eq!(
        notes(first, r#","category":[1,0,0],"flags":[4,4,0]"#),
        [
            "Samples in the Idle category count like any other (3 of 5 samples with a \
          category, 60.0%)."
        ]
    );
    assert_eq!(
        notes(first, r#","category":[1,0,0],"flags":[4,251,0]"#),
        NO_NOTES
    );
    assert_eq!(
        notes(first, r#","category":[0,0,0],"flags":[0,0,0]"#),
        NO_NOTES
    );
    // nothing is said when the file does not say what is idle.
    for (meta, frames) in [
        ("", r#","category":[1,1,1]"#),
        (categories, ""),
        (
            r#","categories":[{"name":"Other"},{"name":"idle"}]"#,
            r#","category":[1,1,1]"#,
        ),
        (r#","categories":null"#, r#","category":[1,1,1]"#),
        (categories, r#","category":[2,2,2]"#),
        (categories, r#","category":[-1,null,0]"#),
    ] {
        assert!(notes(meta, frames).is_empty(), "{meta} {frames}");
    }
    let doc = categorized(categories, r#","category":[0,"x",1]"#, samples);
    assert_eq!(flaw(&doc), position(&doc, "Firefox column", "\"x\""));
    let doc = categorized(categories, r#","category":[0,1]"#, samples);
    assert_eq!(
        flaw(&doc),
        "a Firefox table column does not have the length of its table"
    );
    let doc = categorized(r#","categories":[{"name":7}]"#, "", samples);
    assert_eq!(flaw(&doc), position(&doc, "Firefox metadata", "7}"));
    // shares are in tenths of a percent, rounded down.
    let samples = r#""length":3,"stack":[1,0,0],"time":[0,1,2]"#;
    let p = read(&categorized(
        categories,
        r#","category":[0,1,null]"#,
        samples,
    ))
    .unwrap();
    assert_eq!(
        p.notes(),
        [
            "Samples in the Idle category count like any other (1 of 3 samples with a \
          category, 33.3%)."
        ]
    );
}

#[test]
fn shared_call_paths_need_shared_strings() {
    let doc = change(
        EXAMPLE,
        r#""stringArray":["main","lib.so","0x2a","pulse","paint"],"#,
        "",
    );
    let doc = change(
        &doc,
        r#""name":"app","#,
        r#""name":"app","stringArray":["main","lib.so","0x2a","pulse","paint"],"#,
    );
    assert_eq!(
        flaw(&doc),
        "Firefox shared call path tables need shared.stringArray for their names"
    );
}

#[test]
fn what_is_not_read_is_said() {
    let said = "Counters and allocation tables are not read.";
    for (from, to) in [
        (
            r#""shared":{"#,
            r#""counters":[{"name":"Memory"}],"shared":{"#,
        ),
        (
            r#""name":"worker","#,
            r#""name":"worker","jsAllocations":{"length":0},"#,
        ),
        (
            r#""name":"worker","#,
            r#""name":"worker","nativeAllocations":{},"#,
        ),
    ] {
        let p = read(&change(EXAMPLE, from, to)).unwrap();
        assert!(p.notes().iter().any(|note| note == said), "{to}");
    }
    for (from, to) in [
        (r#""shared":{"#, r#""counters":[],"shared":{"#),
        (
            r#""shared":{"#,
            r#""counters":null,"profilerOverhead":[1],"shared":{"#,
        ),
        (
            r#""name":"worker","#,
            r#""name":"worker","jsAllocations":null,"#,
        ),
    ] {
        let p = read(&change(EXAMPLE, from, to)).unwrap();
        assert!(!p.notes().iter().any(|note| note == said), "{to}");
    }
}

#[test]
fn times_below_zero_are_counted_from_the_earliest() {
    // samples, clock ticks and marks all find the earliest time.
    for (samples, origin_note) in [
        (r#""length":2,"stack":[0,1],"time":[-2,3]"#, "-2000000"),
        (r#""length":2,"stack":[null,1],"time":[-2,3]"#, "-2000000"),
        (
            r#""length":2,"stack":[0,1],"time":[-2,3],"weightType":"tracing-ms""#,
            "-2000000",
        ),
        (
            r#""length":2,"stack":[null,1],"time":[-2,3],"weightType":"tracing-ms""#,
            "-2000000",
        ),
        (
            r#""length":2,"stack":[0,1],"timeDeltas":[3,-5]"#,
            "-2000000",
        ),
        (
            r#""length":2,"stack":[0,1],"time":[-9223372036854.775808,3]"#,
            "-9223372036854775808",
        ),
    ] {
        let p = read(&sampled(samples)).unwrap();
        assert_eq!(p.origin().to_string(), origin_note, "{samples}");
        let note = format!(
            "The file's clock starts below zero. Tick 0 of the profile is {origin_note} ns \
             on that clock."
        );
        assert_eq!(p.notes().last(), Some(&note), "{samples}");
        let last = p.tracks()[0].samples().last().unwrap().at;
        let expected = 3_000_000 + origin_note[1..].parse::<u64>().unwrap();
        assert_eq!(last, expected, "{samples}");
    }
    // without a time below zero the origin is the file's own, exactly.
    let p = read(&sampled(r#""length":2,"stack":[0,1],"time":[2,3]"#)).unwrap();
    assert_eq!((p.origin(), p.notes().len()), (2_000_000, 0));
    // the thread CPU deltas of a file that is read twice are whole.
    let doc = thread(
        r#","sampleUnits":{"threadCPUDelta":"ns"}"#,
        r#","samples":{"length":3,"stack":[0,1,2],"time":[1,-1,0],"threadCPUDelta":[5,6,7]}"#,
    );
    let p = read(&doc).unwrap();
    let cpu = p.tracks()[0].cpu().unwrap();
    assert_eq!(cpu.deltas_ns, [Some(6), Some(7), None]);
    assert_eq!(cpu.raw_ns, 18);
    // the two ends of the clock are too far apart for one profile.
    let doc =
        sampled(r#""length":2,"stack":[0,1],"time":[-9223372036854.775808,9223372036854.775807]"#);
    assert_eq!(refusal(&doc), BuildError::ClockOverflow);
}

// ---- hostile input ----

/// Changes to the example that are refused. `"@"` stands for a secret.
const REFUSED: [(&str, &str); 30] = [
    (r#""prefixOffset":[0,1,1]"#, r#""prefixOffset":[0,2,1]"#),
    (r#""prefixOffset":[0,1,1]"#, r#""prefixOffset":[0,"@",1]"#),
    (r#""frame":[0,1,1]"#, r#""frame":[1,1,2]"#),
    (r#""func":[0,1]"#, r#""func":[0,2]"#),
    (r#""name":[0,2]"#, r#""name":[0,50]"#),
    (r#""resource":[0,0]"#, r#""resource":[0,3]"#),
    (r#""resource":[0,0]"#, r#""resource":[0,"@"]"#),
    (r#""stack":[null,2,1,0]"#, r#""stack":[0,1,2,4]"#),
    (r#""stack":[null,2,1,0]"#, r#""stack":[0,1,2,"@"]"#),
    (r#""timeDeltas":[1,0.000001"#, r#""timeDeltas":[1,"@""#),
    (r#""weight":[1,7,2,0]"#, r#""weight":["@",7,2,0]"#),
    (r#""weight":[1,7,2,0]"#, r#""weight":[1,-1,1,1]"#),
    (r#""weightType":"samples""#, r#""weightType":"@""#),
    (r#""threadCPUDelta":[1,0"#, r#""threadCPUDelta":[1,"@""#),
    (r#""threadCPUDelta":[1,0"#, r#""threadCPUDelta":[1e30,0"#),
    (r#""endTime":[null,4,0,6]"#, r#""endTime":[0,0,0,4]"#),
    (r#""endTime":[null,4,0,6]"#, r#""endTime":[null,"@",0,6]"#),
    (r#""phase":[0,1,2,3]"#, r#""phase":[0,0,2,7]"#),
    (r#""phase":[0,1,2,3]"#, r#""phase":[0,0,2,"@"]"#),
    (r#""time":"ms""#, r#""time":"@""#),
    (r#""preprocessedProfileVersion":75"#, r#""version":"@""#),
    (r#":75,"symbolicated""#, r#":"@","symbolicated""#),
    (r#""symbolicated":false"#, r#""symbolicated":"@""#),
    (r#""tid":43"#, r#""tid":{"value":"@"}"#),
    (r#""name":"worker""#, r#""name":{"value":"@"}"#),
    (r#""processName":"app""#, r#""processName":["@"]"#),
    (
        r#""length":3,"prefixOffset""#,
        r#""length":"@","prefixOffset""#,
    ),
    (r#""0x2a","pulse","paint"]"#, r#""0x2a","pulse","paint",7]"#),
    (r#""shared":{"#, r#""libs":[{"name":["@"]}],"shared":{"#),
    (r#""threads":["#, r#""threads":["@","#),
];

/// Files that are refused, with `secret` wherever a file holds text.
fn refused(secret: &str) -> Vec<String> {
    let quoted = format!("\"{secret}\"");
    let hide = |doc: &str| {
        ["\"@\"", "\"app\"", "\"main\"", "\"lib.so\"", "\"pulse\""]
            .iter()
            .fold(doc.to_owned(), |doc, name| doc.replace(name, &quoted))
    };
    // the secrets alone do not make the file unreadable.
    assert!(read(&hide(EXAMPLE)).is_ok());
    let mut docs: Vec<_> = REFUSED
        .iter()
        .map(|(from, to)| hide(&change(EXAMPLE, from, to)))
        .collect();
    // a label and a track name that are too long for the model.
    let long = "secret".repeat(20_000);
    docs.push(EXAMPLE.replace("\"main\"", &format!("\"{long}\"")));
    docs.push(EXAMPLE.replace("\"paint\"", &format!("\"{long}\"")));
    docs.push(EXAMPLE.replace("\"worker\"", &format!("\"{long}\"")));
    docs.push(marked(r#""name":" ""#).replace("\"m\"", &quoted));
    docs.push(format!("{{{quoted}:1}}"));
    docs.push(format!("[{quoted}]"));
    docs.push(format!("{}{secret}", &EXAMPLE[..200]));
    docs
}

/// every way to be refused, and no message repeats the file.
#[test]
fn no_message_repeats_the_input() {
    let secret = format!("secret{}", "s3cr3t".repeat(100));
    for (case, doc) in refused(&secret).iter().enumerate() {
        let Err(error) = read(doc) else {
            panic!("case {case} was accepted");
        };
        let message = error.to_string();
        assert!(!message.contains("secret"), "{message}");
        assert!(!message.contains("s3cr3t"), "{message}");
        assert!(message.len() < 200, "{message}");
    }
}

/// A fixed sequence of numbers, the same on every run.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Charter gate 2: every cut and 2,500 one-byte changes of each valid
/// document are read or refused, without a panic and without a wait.
#[test]
fn firefox_survives_truncated_and_mutated_documents() {
    let categories = r#","categories":[{"name":"Idle"}],"initialSelectedThreads":[0],
        "sampleUnits":{"time":"ms","threadCPUDelta":"ns"}"#;
    let tracing = r#""length":3,"stack":[0,null,2],"time":[4e-7,1,2.5],"weight":[1.2e-6,4,0.25],
        "weightType":"tracing-ms","threadCPUDelta":[1,null,3]"#;
    let docs = [
        EXAMPLE.to_owned(),
        OLD.to_owned(),
        shared_strings(),
        lines(58, r#","line":[3,20,21,null,11,0],"inlineDepth":[0,1,2,0,0,0]"#),
        cpu(r#"{"threadCPUDelta":"ns"}"#),
        categorized(
            categories,
            r#","category":[null,0,null]"#,
            r#""length":3,"stack":[0,1,2],"timeDeltas":[0,1,-5],"weight":[1,2,3]"#,
        ),
        thread(categories, &format!(r#","samples":{{{tracing}}}"#)),
        // version 71 and later: flags, libraries and categories of frames.
        r#"{"meta":{"preprocessedProfileVersion":79,"categories":[{"name":"Idle"},{"name":"Other"}]},
            "libs":[{"name":"XUL","path":"/app/XUL"},{"name":"libc.so"}],"counters":[{}],
            "shared":{"stringArray":["f","g","a resource","a.rs"],
              "sources":{"length":1,"filename":[3]},
              "resourceTable":{"length":1,"name":[2]},
              "funcTable":{"length":2,"name":[0,1],"resource":[0,0],"source":[0,0],
                "lineNumber":[7,0],"flags":[28,0]},
              "frameTable":{"length":2,"func":[0,1],"lib":[1,0],"category":[1,0],"line":[12,13],
                "flags":[22,21]},
              "stackTable":{"length":2,"frame":[0,1],"prefixOffset":[0,1]}},
            "threads":[{"name":"t","pid":"7","tid":8,"nativeAllocations":{"length":0},
              "samples":{"length":2,"stack":[1,0],"time":[-2,0.5],"weight":null}}]}"#
            .to_owned(),
        markers(
            r#""length":4,"name":[0,1,2,1],"phase":[1,2,3,3],"startTime":[1,2,3,4],"endTime":[4,5,6,7],
               "data":[{"name":"a"},null,{"name":1},{"type":"Text","name":"b"}]"#,
        ),
    ];
    let start = Instant::now();
    let mut random = Xorshift(0x9e37_79b9_7f4a_7c15);
    let (mut accepted, mut refused) = (0u32, 0u32);
    let mut run = |bytes: &[u8]| match decode_as(Format::Firefox, bytes, Limits::default()) {
        Ok(_) => accepted += 1,
        Err(_) => refused += 1,
    };
    for doc in &docs {
        assert!(read(doc).is_ok(), "{doc}");
        let bytes = doc.as_bytes();
        for end in 0..bytes.len() {
            run(&bytes[..end]);
        }
        let mut mutated = bytes.to_vec();
        for _ in 0..2500 {
            let at = usize::try_from(random.next() % bytes.len() as u64).unwrap();
            let byte = random.next().to_le_bytes()[0];
            mutated[at] = byte;
            run(&mutated);
            mutated[at] = bytes[at];
        }
    }
    // some changes land in members that are not read, or keep a number
    // a number.
    assert!(accepted > 500 && refused > 10_000, "{accepted} {refused}");
    assert!(start.elapsed() < Duration::from_secs(60));
}

/// Charter gate 3: a wide forest of stacks and many samples. A reader
/// that walked a prefix chain per sample, or searched a table per row,
/// would not finish in this time.
#[test]
fn firefox_a_large_profile_is_read_in_linear_time() {
    const STACKS: usize = 300_000;
    const SAMPLES: usize = 600_000;
    let mut doc = String::from(
        r#"{"meta":{"preprocessedProfileVersion":75,"categories":[{"name":"Idle"}]},"shared":{"#,
    );
    let column = |doc: &mut String, name: &str, rows: usize, cell: &dyn Fn(usize) -> usize| {
        write!(doc, r#""{name}":["#).unwrap();
        for row in 0..rows {
            write!(doc, "{}{}", if row == 0 { "" } else { "," }, cell(row)).unwrap();
        }
        doc.push_str("],");
    };
    doc.push_str(r#""stringArray":["#);
    for function in 0..1000 {
        write!(doc, r#""function {function}","#).unwrap();
    }
    doc.push_str(r#""lib"],"resourceTable":{"length":1,"name":[1000]},"#);
    doc.push_str(r#""funcTable":{"#);
    column(&mut doc, "name", 1000, &|row| row);
    column(&mut doc, "resource", 1000, &|_| 0);
    doc.push_str(r#""length":1000},"frameTable":{"#);
    column(&mut doc, "func", 5000, &|row| row % 1000);
    column(&mut doc, "category", 5000, &|row| row % 2);
    doc.push_str(r#""length":5000},"stackTable":{"#);
    column(&mut doc, "frame", STACKS, &|row| {
        (row * 31 + row / 1000) % 5000
    });
    // chains of 1,000 rows: deep, and inside the depth limit.
    column(&mut doc, "prefixOffset", STACKS, &|row| {
        usize::from(row % 1000 != 0)
    });
    write!(
        doc,
        r#""length":{STACKS}}}}},"threads":[{{"name":"t","samples":{{"#
    )
    .unwrap();
    column(&mut doc, "stack", SAMPLES, &|row| (row * 7919) % STACKS);
    column(&mut doc, "timeDeltas", SAMPLES, &|_| 1);
    column(&mut doc, "weight", SAMPLES, &|row| row % 3 + 1);
    write!(doc, r#""length":{SAMPLES}}}}}]}}"#).unwrap();

    let start = Instant::now();
    let p = read(&doc).unwrap();
    let elapsed = start.elapsed();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.samples().len(), SAMPLES);
    assert_eq!(p.path_count(), STACKS + 1);
    assert_eq!(p.symbols().len(), 1000);
    // a debug build reads this in about a second.
    eprintln!("read {} bytes in {elapsed:?}", doc.len());
    assert!(elapsed < Duration::from_secs(30), "{elapsed:?}");
}

#[test]
fn a_blank_library_name_is_not_read_again_for_every_frame() {
    // a name of 200,000 spaces, and 100,000 frames that name the
    // library: a file of 600 KB.
    let zeros = vec!["0"; 100_000].join(",");
    let doc = format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49}},"libs":[{{"name":"{}"}}],
 "threads":[{{"name":"main","pid":13,"tid":2,
   "stringArray":["root"],
   "stackTable":{{"length":1,"frame":[0],"prefix":[null]}},
   "frameTable":{{"length":100000,"func":[{zeros}],"lib":[{zeros}]}},
   "funcTable":{{"length":1,"name":[0]}},
   "samples":{{"length":1,"stack":[0],"time":[1],"weight":[1]}}}}]}}"#,
        " ".repeat(200_000)
    );
    let start = Instant::now();
    let p = read(&doc).unwrap();
    let elapsed = start.elapsed();
    // a library without a name names nothing.
    assert_eq!(&*p.symbols()[0].module, "");
    // read again for every frame it takes minutes.
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

// ---- the lines of frames ----

/// What every frame of a path says of itself, root first: the function,
/// the file and line, whether these are observed, and inline evidence.
fn sites(p: &Profile, path: PathId) -> Vec<(&str, &str, u32, bool, bool)> {
    let mut sites: Vec<_> = std::iter::successors(Some(path), |&path| Some(p.parent(path)))
        .map_while(|path| p.frame_site(path))
        .map(|frame| {
            let site = p.site(frame);
            (
                &*p.symbol(site.symbol).name,
                site.file,
                site.line,
                site.source_file.is_some(),
                site.recorded_inlined,
            )
        })
        .collect();
    sites.reverse();
    sites
}

/// A native function `work` and a script function `tick` that is defined
/// on line 8, with these members of the frame table for the stacks
/// `main > work`, `main > work > work`, `main > work`, `main > tick`
/// and `main > tick`. `main` has no file.
fn lines(version: u32, frames: &str) -> String {
    format!(
        r#"{{"meta":{{"preprocessedProfileVersion":{version}}},"threads":[{{"name":"t",
            "stringArray":["main","work","tick","work.rs","tick.js"],
            "funcTable":{{"length":3,"name":[0,1,2],"fileName":[null,3,4],
                          "lineNumber":[null,null,8]}},
            "frameTable":{{"length":6,"func":[0,1,1,1,2,2]{frames}}},
            "stackTable":{{"length":6,"frame":[0,1,2,3,4,5],"prefix":[null,0,1,0,0,0]}},
            "samples":{{"length":5,"stack":[1,2,3,4,5],"time":[0,1,2,3,4]}}}}]}}"#
    )
}

#[test]
fn the_line_of_a_frame_is_an_observed_site() {
    let doc = lines(58, r#","line":[3,20,21,20,11,null]"#);
    // a newer file names its sources in a table.
    let sourced = change(
        &change(&doc, r#""fileName":[null,3,4]"#, r#""source":[null,1,0]"#),
        r#""funcTable""#,
        r#""sources":{"length":2,"filename":[4,3]},"funcTable""#,
    );
    for doc in [doc, sourced] {
        let p = read(&doc).unwrap();
        let t = &p.tracks()[0];
        // a line without a file is no place, and a frame without a line
        // is where its function is defined.
        let main = ("main", "", 0, false, false);
        let paths: Vec<_> = t.samples().iter().map(|s| s.path).collect();
        assert_eq!(
            paths
                .iter()
                .map(|&path| sites(&p, path))
                .collect::<Vec<_>>(),
            [
                vec![main, ("work", "work.rs", 20, true, false)],
                vec![
                    main,
                    ("work", "work.rs", 20, true, false),
                    ("work", "work.rs", 21, true, false)
                ],
                vec![main, ("work", "work.rs", 20, true, false)],
                vec![main, ("tick", "tick.js", 11, true, false)],
                vec![main, ("tick", "tick.js", 8, false, false)],
            ]
        );
        // two frames that say the same are one.
        assert_eq!(paths[0], paths[2]);
        // the functions are what they are without the lines.
        assert_eq!(
            symbols(&p),
            [
                ("main", "", "", 0),
                ("work", "", "work.rs", 0),
                ("tick", "", "tick.js", 8)
            ]
        );
        let plain = read(&lines(58, "")).unwrap();
        assert!(!plain.has_sampled_sites());
        assert_eq!(rows(&p, t), rows(&plain, &plain.tracks()[0]));
    }
}

#[test]
fn a_thread_without_lines_beside_one_with_them_has_the_same_functions() {
    let thread = |frames: &str| {
        let doc = lines(58, frames);
        let from = doc.find(r#"{"name":"t""#).unwrap();
        doc[from..doc.len() - 2].to_owned()
    };
    let (plain, empty) = (thread(""), thread(r#","line":[0,0,0,0,0,0]"#));
    let lined = thread(r#","line":[0,20,20,20,0,0]"#);
    for order in [[&plain, &lined, &empty], [&lined, &empty, &plain]] {
        let p = read(&format!(
            r#"{{"meta":{{"preprocessedProfileVersion":58}},"threads":[{}]}}"#,
            order.map(|thread| &**thread).join(",")
        ))
        .unwrap();
        // no function is there twice, and a path without lines is one.
        assert_eq!(p.symbols().len(), 3);
        let of = |at: usize| p.tracks()[at].samples()[0].path;
        let at = order.iter().position(|&thread| *thread == lined).unwrap();
        for (i, _) in order.iter().enumerate() {
            let line = if i == at { 20 } else { 0 };
            assert_eq!(
                sites(&p, of(i))[1],
                ("work", "work.rs", line, i == at, false)
            );
            assert_eq!(rows(&p, &p.tracks()[i]), rows(&p, &p.tracks()[at]));
        }
        assert_eq!(of((at + 1) % 3), of((at + 2) % 3));
    }
}

#[test]
fn frames_say_which_of_them_are_inlined() {
    let inlined = |doc: &str| {
        let p = read(doc).unwrap();
        let path = p.tracks()[0].samples()[1].path;
        sites(&p, path)
            .iter()
            .map(|&(_, _, line, _, inlined)| (line, inlined))
            .collect::<Vec<_>>()
    };
    // the outermost function at an address has depth 0. evidence needs
    // no line.
    for (frames, expected) in [
        (
            r#","inlineDepth":[0,1,2,0,0,0],"line":[1,20,21,0,0,0]"#,
            [(0, false), (20, true), (21, true)],
        ),
        (
            r#","inlineDepth":[0,0,3,0,0,0]"#,
            [(0, false), (0, false), (0, true)],
        ),
        (
            r#","inlineDepth":[1,null,-1,0,0,0]"#,
            [(0, true), (0, false), (0, false)],
        ),
        // newer files have a bit for it, and one for a line that is there.
        (
            r#","flags":[16,17,1,0,0,0],"line":[1,20,21,0,0,0]"#,
            [(0, false), (20, true), (0, true)],
        ),
        (
            r#","flags":[0,0,16,0,0,0],"line":[1,20,21,0,0,0],"inlineDepth":[1,1,1,1,1,1]"#,
            [(0, false), (0, false), (21, false)],
        ),
    ] {
        assert_eq!(inlined(&lines(71, frames)), expected, "{frames}");
    }
    // none of these say anything, and a profile without sites is smaller.
    for frames in [
        r#","line":[7,0,null,-1,0,0]"#,
        r#","inlineDepth":[0,0,0,0,0,0]"#,
        r#","flags":[14,14,14,14,14,14],"line":[7,7,7,7,7,7]"#,
    ] {
        let p = read(&lines(71, frames)).unwrap();
        assert!(!p.has_sampled_sites(), "{frames}");
    }
}

#[test]
fn a_line_or_inline_column_that_does_not_fit_says_so() {
    let note = "Source lines or inline evidence of frames are unknown where a column does not \
                fit its table or a value is no 32-bit integer (frame tables: 1).";
    let plain = read(&lines(58, "")).unwrap();
    let work = |frames: &str| {
        let p = read(&lines(58, frames)).unwrap();
        let t = &p.tracks()[0];
        assert_eq!(p.notes(), [note], "{frames}");
        assert_eq!(rows(&p, t), rows(&plain, &plain.tracks()[0]));
        let [_, outer, inner] = sites(&p, t.samples()[1].path)[..] else {
            panic!()
        };
        [(outer.2, outer.4), (inner.2, inner.4)]
    };
    // the rows of a column of another length are not known.
    for bad in ["[0,1]", "[]", "[0,1,1,4,5,6,7]", "{}", "7"] {
        for (frames, expected) in [
            (format!(r#","line":{bad}"#), [(0, false); 2]),
            (format!(r#","inlineDepth":{bad}"#), [(0, false); 2]),
            // the other column is still read.
            (
                format!(r#","line":{bad},"inlineDepth":[0,1,0,0,0,0]"#),
                [(0, true), (0, false)],
            ),
            (
                format!(r#","line":[0,9,8,0,0,0],"inlineDepth":{bad}"#),
                [(9, false), (8, false)],
            ),
        ] {
            assert_eq!(work(&frames), expected, "{frames}");
        }
    }
    // a value that is no line is that of one frame.
    for bad in [
        "3000000000",
        "-2147483649",
        "2.0",
        "1e1",
        r#""6""#,
        "[6,7]",
        "true",
    ] {
        for (frames, expected) in [
            (
                format!(r#","line":[1,{bad},3,4,5,6]"#),
                [(0, false), (3, false)],
            ),
            (
                format!(r#","line":[1,2,{bad},4,5,6]"#),
                [(2, false), (0, false)],
            ),
            (
                format!(r#","inlineDepth":[0,{bad},2,0,0,0]"#),
                [(0, false), (0, true)],
            ),
        ] {
            assert_eq!(work(&frames), expected, "{frames}");
        }
    }
    // nothing is said of a column that is not there.
    let p = read(&lines(58, r#","line":null,"inlineDepth":null"#)).unwrap();
    assert_eq!(p.notes(), NO_NOTES);
}

#[test]
fn many_columns_that_do_not_fit_are_passed_over_in_linear_time() {
    // an error with a place for each thread would count the lines before.
    let thread = format!(
        r#""name":"t","stringArray":["f"],"funcTable":{{"length":1,"name":[0]}},
            "frameTable":{{"length":1,"func":[0],"line":["x"]{}}},
            "stackTable":{{"length":1,"frame":[0],"prefix":[null]}},
            "samples":{{"length":1,"stack":[0],"time":[0]}}"#,
        " ".repeat(2000)
    );
    let doc = format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49}},"threads":[{{{}}}]}}"#,
        vec![thread; 5000].join("},{")
    );
    let start = Instant::now();
    let p = read(&doc).unwrap();
    let elapsed = start.elapsed();
    assert!(p.notes()[0].ends_with(": 5000)."), "{:?}", p.notes());
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

#[test]
fn lines_stay_where_the_spans_alone_exceed_a_limit() {
    let default = Limits::default();
    let lined = r#","line":[0,20,21,22,11,12],"inlineDepth":[0,1,1,0,0,0]"#;
    let with = |frames: &str, markers: &str, limits| {
        let markers = format!(r#""markers":{{{markers}}},"samples""#);
        let doc = change(&lines(58, frames), r#""samples""#, &markers);
        decode_as(Format::Firefox, doc.as_bytes(), limits).unwrap()
    };
    // a label of 1,000 bytes, and spans that are ten deep.
    let labelled = format!(
        r#""length":1,"name":[0],"phase":[1],"startTime":[0],"endTime":[3],
           "data":[{{"name":"{}"}}]"#,
        "l".repeat(1000)
    );
    let nested = r#""length":10,"name":[0,0,0,0,0,0,0,0,0,0],"phase":[1,1,1,1,1,1,1,1,1,1],
        "startTime":[0,1,2,3,4,5,6,7,8,9],"endTime":[29,28,27,26,25,24,23,22,21,20]"#;
    let text = Limits {
        text_bytes: 500,
        ..default
    };
    // the stacks take four paths, and six with their lines.
    let paths = |paths| Limits { paths, ..default };
    let labels_left = "Names in the payloads of markers are left out. With them the recording \
                       exceeds 500 bytes of names.";
    let marks = |max| {
        format!(
            "Interval markers stay marks at their start and end. As spans they exceed {max} call \
             paths."
        )
    };
    let lines_left = "Source lines and inline evidence of frames are left out. With them the \
                      recording exceeds 5 call paths.";
    for (markers, limits, kept, notes) in [
        (&*labelled, text, true, vec![labels_left.to_owned()]),
        (nested, paths(8), true, vec![marks(8)]),
        // both are too much, and each is for itself.
        (
            nested,
            paths(5),
            false,
            vec![marks(5), lines_left.to_owned()],
        ),
    ] {
        let p = with(lined, markers, limits);
        assert_eq!(p.has_sampled_sites(), kept, "{notes:?}");
        let left: Vec<_> = p
            .notes()
            .iter()
            .filter(|note| !note.starts_with("Interval markers appear"))
            .collect();
        assert_eq!(left, notes.iter().collect::<Vec<_>>());
        // the spans are what they are without the lines.
        let plain = with("", markers, limits);
        let of = |p: &Profile| {
            p.tracks()
                .iter()
                .map(|t| (format!("{:?}", spans(p, t)), labels(p, t)))
                .collect::<Vec<_>>()
        };
        assert_eq!(of(&p), of(&plain));
    }
}

#[test]
fn lines_give_way_to_a_limit() {
    let base = lines(58, "");
    let lined = lines(
        58,
        r#","line":[0,20,21,22,11,12],"inlineDepth":[0,1,1,0,0,0]"#,
    );
    let markers = r#""markers":{"length":2,"name":[0,1],"phase":[1,1],"startTime":[0,1],
        "endTime":[3,4],"data":[{"name":"a label"},null]},"samples""#;
    let spanned = |doc: &str| change(doc, r#""samples""#, markers);
    let note = |max: usize, limit: &str| {
        format!(
            "Source lines and inline evidence of frames are left out. With them the recording \
             exceeds {max} {limit}."
        )
    };
    let default = Limits::default();
    let with = |doc: &str, limits| decode_as(Format::Firefox, doc.as_bytes(), limits);
    let describe = |p: &Profile| {
        p.tracks()
            .iter()
            .map(|t| {
                (
                    t.name().to_owned(),
                    format!("{:?}", rows(p, t)),
                    format!("{:?}", spans(p, t)),
                    labels(p, t),
                )
            })
            .collect::<Vec<_>>()
    };
    // the least that the file needs without its lines, and what it is
    // called when it is exceeded with them.
    for (base, lined) in [
        (base.clone(), lined.clone()),
        (spanned(&base), spanned(&lined)),
    ] {
        for (limits, name) in [
            (
                &(|max| Limits {
                    symbols: max,
                    ..default
                }) as &dyn Fn(usize) -> Limits,
                "symbols",
            ),
            (
                &|max| Limits {
                    paths: max,
                    ..default
                },
                "call paths",
            ),
            (
                &|max| Limits {
                    text_bytes: max,
                    ..default
                },
                "bytes of names",
            ),
        ] {
            // the spans of the file without lines are all there.
            let whole = describe(&with(&base, default).unwrap());
            let fits = |max: &usize| with(&base, limits(*max)).is_ok_and(|p| describe(&p) == whole);
            let least = (1..200).find(fits).unwrap();
            let p = with(&lined, limits(least)).unwrap();
            assert!(!p.has_sampled_sites());
            assert_eq!(describe(&p), whole, "{name}");
            assert!(p.notes().contains(&note(least, name)), "{:?}", p.notes());
            // with enough room the lines stay.
            let p = with(&lined, default).unwrap();
            assert!(p.has_sampled_sites());
            assert!(!p.notes().iter().any(|note| note.contains("left out")));
            // what does not fit without lines either is refused as ever.
            let refused = |doc: &str| with(doc, limits(1)).map(|_| ()).unwrap_err().to_string();
            assert_eq!(refused(&lined), refused(&base));
        }
    }
}

#[test]
fn the_path_of_a_file_is_not_read_again_for_every_line() {
    // 100,000 lines of one file whose path is as long as a label may be.
    const LINES: usize = 100_000;
    let column = |cell: &dyn Fn(usize) -> usize| {
        let cells: Vec<_> = (0..LINES).map(|row| cell(row).to_string()).collect();
        cells.join(",")
    };
    let (zeros, rows, numbers) = (column(&|_| 0), column(&|row| row), column(&|row| row + 1));
    let doc = format!(
        r#"{{"meta":{{"preprocessedProfileVersion":58}},"threads":[{{"name":"t",
   "stringArray":["f","{}"],
   "stackTable":{{"length":{LINES},"frame":[{rows}],"prefixOffset":[{zeros}]}},
   "frameTable":{{"length":{LINES},"func":[{zeros}],"line":[{numbers}]}},
   "funcTable":{{"length":1,"name":[0],"fileName":[1]}},
   "samples":{{"length":{LINES},"stack":[{rows}],"time":[{rows}]}}}}]}}"#,
        "d".repeat(65_000)
    );
    let start = Instant::now();
    let p = read(&doc).unwrap();
    let elapsed = start.elapsed();
    assert_eq!((p.symbols().len(), p.site_count()), (1, LINES + 1));
    // read again for every line, a debug build takes much longer.
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

// ---- interval markers ----

fn spans<'a>(p: &'a Profile, t: &Track) -> Vec<(u64, u64, &'a str)> {
    t.spans()
        .iter()
        .map(|s| (s.start, s.end, &*p.symbol(s.symbol).name))
        .collect()
}

fn track_names(p: &Profile) -> Vec<&str> {
    p.tracks().iter().map(Track::name).collect()
}

/// A marker table of intervals, all named `pulse`, in microseconds.
fn intervals(rows: &[(u64, u64)]) -> String {
    let column =
        |cell: &dyn Fn(&(u64, u64)) -> String| rows.iter().map(cell).collect::<Vec<_>>().join(",");
    format!(
        r#""length":{},"name":[{}],"phase":[{}],"startTime":[{}],"endTime":[{}]"#,
        rows.len(),
        column(&|_| "0".into()),
        column(&|_| "1".into()),
        column(&|row| format!("{}e-3", row.0)),
        column(&|row| format!("{}e-3", row.1)),
    )
}

/// A file of threads, each the members of its object. Strings 0 to 2
/// are those of [`markers`] and there is one stack.
fn threads(meta: &str, threads: &[&str]) -> String {
    format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49{meta}}},"shared":{{
            "stringArray":["pulse","paint"," "],"funcTable":{{"length":1,"name":[2]}},
            "frameTable":{{"length":1,"func":[0]}},
            "stackTable":{{"length":1,"frame":[0],"prefix":[null]}}}},
            "threads":[{{{}}}]}}"#,
        threads.join("},{")
    )
}

fn preferred(p: &Profile) -> Option<&str> {
    p.preferred().map(|id| p.track(id).name())
}

#[test]
fn interval_markers_are_spans_on_a_track_of_their_own() {
    let p = read(&threads(
        "",
        &[
            r#""name":"t","processName":"app","pid":7,"tid":"9",
               "samples":{"length":1,"stack":[0],"time":[1],"weight":[9],"weightType":"tracing-ms"},
               "markers":{"length":3,"name":[0,1,0],"phase":[1,1,0],
                          "startTime":[2,3,4],"endTime":[8,5,null]}"#,
            r#""name":"u","tid":10,
               "samples":{"length":1,"stack":[0],"time":[3]}"#,
        ],
    ))
    .unwrap();
    // the tracks that were there keep their numbers.
    let [own, other, added] = p.tracks() else {
        panic!("{:?}", track_names(&p))
    };
    assert_eq!((own.name(), other.name()), ("app / t [7:9]", "u [?:10]"));
    assert_eq!(added.name(), "markers · app / t [7:9]");
    assert_eq!(added.thread(), own.thread());
    assert_eq!((added.kind(), added.unit()), (Kind::Intervals, Unit::Time));
    assert_eq!(
        spans(&p, added),
        [
            (1_000_000, 7_000_000, "pulse"),
            (2_000_000, 4_000_000, "paint")
        ]
    );
    // the samples of the thread, and the instant, are where they were.
    assert_eq!(rows(&p, own), [(0, vec!["(unnamed)"], 9_000_000)]);
    assert_eq!(marks(&p, own), [(3_000_000, "pulse")]);
    assert!(own.spans().is_empty() && added.marks().is_empty());
    // the spans are never added to the stacks of their thread.
    assert!(!own.compatible(added));
    assert_eq!(
        p.notes(),
        ["Interval markers appear as spans on the tracks named markers (2 intervals)."]
    );
}

#[test]
fn a_start_and_an_end_of_one_name_are_a_span() {
    // pulse 1, paint 2, pulse 3 | pulse 4, paint 5, pulse 6: an end
    // closes the last start of its name, and names may cross.
    let p = read(&markers(
        r#""length":6,"name":[0,1,0,0,1,0],"phase":[2,2,2,3,3,3],
           "startTime":[1,2,3,0,0,0],"endTime":[0,0,0,4,5,6]"#,
    ))
    .unwrap();
    assert_eq!(track_names(&p), ["markers · t"]);
    assert_eq!(
        spans(&p, &p.tracks()[0]),
        [
            (0, 5_000_000, "pulse"),
            (1_000_000, 4_000_000, "paint"),
            (2_000_000, 3_000_000, "pulse"),
        ]
    );
}

#[test]
fn what_is_no_span_stays_marks() {
    // an end before any start, a start without an end, a pair whose end
    // is the earlier one, and a pair and an interval without length.
    let p = read(&markers(
        r#""length":8,"name":[0,0,1,1,1,1,1,1],"phase":[3,2,2,3,2,3,1,2],
           "startTime":[0,2,9,0,3,0,4,8],"endTime":[1,0,0,7,0,3,4,0]"#,
    ))
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        marks(&p, t),
        [
            (0, "pulse (end)"),
            (1_000_000, "pulse (start)"),
            (2_000_000, "paint (start)"),
            (2_000_000, "paint (end)"),
            (3_000_000, "paint (start)"),
            (3_000_000, "paint (end)"),
            (6_000_000, "paint (end)"),
            (7_000_000, "paint (start)"),
            (8_000_000, "paint (start)"),
        ]
    );
    assert_eq!(t.spans(), []);
    assert_eq!(p.notes(), NO_NOTES);
}

#[test]
fn interval_markers_that_cross_have_a_bounded_number_of_tracks() {
    // each starts inside the one before and ends after it.
    let rows: Vec<_> = (0..10).map(|i| (i, 100 + i)).collect();
    let p = read(&markers(&intervals(&rows))).unwrap();
    let tracks = track_names(&p);
    assert_eq!(tracks.len(), 9);
    assert_eq!(
        (tracks[0], tracks[1], tracks[2], tracks[8]),
        ("t", "markers · t", "markers 2 · t", "markers 8 · t")
    );
    // the last two fit none and stay marks.
    assert_eq!(
        marks(&p, &p.tracks()[0]),
        [
            (8000, "pulse (start)"),
            (9000, "pulse (start)"),
            (108_000, "pulse (end)"),
            (109_000, "pulse (end)"),
        ]
    );
    assert_eq!(
        p.notes(),
        [
            "Interval markers appear as spans on the tracks named markers (8 intervals).",
            "Interval markers that cross another on their thread are on a track of their own (7).",
            "Interval markers for which their thread has no track left stay marks at their start \
             and end (2).",
        ]
    );
}

#[test]
fn interval_markers_do_not_make_a_recording_exceed_a_limit() {
    let read = |doc: &str, limits: Limits| {
        decode_as(Format::Firefox, doc.as_bytes(), limits).map(|p| {
            let spans: Vec<_> = p.tracks().iter().map(|t| t.spans().len()).collect();
            (spans, p.tracks()[0].marks().len())
        })
    };
    // three that nest, on tracks that hold two.
    let doc = markers(&intervals(&[(0, 9), (1, 8), (2, 7)]));
    let limits = Limits {
        depth: 2,
        ..Limits::default()
    };
    assert_eq!(read(&doc, limits).unwrap(), (vec![2, 1], 0));
    // two threads that cross, and room for one track more.
    let table = format!(
        r#""name":"t","markers":{{{}}}"#,
        intervals(&[(0, 5), (1, 6)])
    );
    let instant = r#""name":"u","markers":{"length":1,"name":[0],"startTime":[0]}"#;
    let doc = threads("", &[instant, &table]);
    let limits = Limits {
        tracks: 3,
        ..Limits::default()
    };
    assert_eq!(read(&doc, limits).unwrap(), (vec![0, 0, 1], 1));
    let limits = Limits {
        tracks: 2,
        ..limits
    };
    assert_eq!(read(&doc, limits).unwrap(), (vec![0, 0], 1));
}

#[test]
fn interval_markers_leave_the_default_thread_as_it_is() {
    let sampled = r#""samples":{"length":1,"stack":[0],"time":[0]}"#;
    let busy = format!(
        r#""markers":{{{}}}"#,
        intervals(&[(0, 9), (1, 2), (3, 4), (5, 6)])
    );
    let a = format!(r#""name":"a",{busy}"#);
    let b = format!(r#""name":"b",{sampled}"#);
    let c = format!(r#""name":"c",{sampled},{busy}"#);
    let chosen = |meta: &str, list: &[&str]| {
        let p = read(&threads(meta, list)).unwrap();
        preferred(&p).map(str::to_owned)
    };
    // the most samples, then the most ends of markers, then the first.
    assert_eq!(chosen("", &[&a, &b, &c]).as_deref(), Some("c"));
    assert_eq!(chosen("", &[&a, &b]).as_deref(), Some("b"));
    assert_eq!(
        chosen("", &[&c, &c.replace("\"c\"", "\"d\"")]).as_deref(),
        Some("c")
    );
    let first = r#","initialSelectedThreads":[1]"#;
    assert_eq!(chosen(first, &[&c, &b]).as_deref(), Some("b"));
    // a thread of intervals alone has its content on the added track.
    assert_eq!(chosen("", &[&a]).as_deref(), Some("markers · a"));
    let first = r#","initialSelectedThreads":[0]"#;
    assert_eq!(chosen(first, &[&a, &b]).as_deref(), Some("markers · a"));
    // without intervals the file alone says what is preferred.
    assert_eq!(chosen("", &[&b]), None);
}

#[test]
fn interval_markers_keep_the_origin_of_the_clock() {
    let p = read(&markers(&intervals(&[(3000, 5000)]))).unwrap();
    // a span ends where the recording does. the mark of its end, one
    // tick long, made that a tick later.
    assert_eq!((p.origin(), p.duration()), (3_000_000, 2_000_000));
    // below zero the file is read twice, and its spans are kept once.
    let p = read(&markers(
        r#""length":2,"name":[0,1],"phase":[1,0],"startTime":[-2,1],"endTime":[1,0]"#,
    ))
    .unwrap();
    assert_eq!(spans(&p, &p.tracks()[1]), [(0, 3_000_000, "pulse")]);
    assert_eq!(marks(&p, &p.tracks()[0]), [(3_000_000, "paint")]);
}

fn labels(p: &Profile, t: &Track) -> Vec<Option<String>> {
    let text = |s: &evp_model::Span| s.label.map(|label| p.label(label).to_owned());
    t.spans().iter().map(text).collect()
}

#[test]
fn the_name_in_the_payload_of_an_interval_is_its_label() {
    let p = read(&markers(
        r#""length":8,"name":[0,0,0,0,0,1,0,1],"phase":[1,1,1,1,0,2,2,3],
           "startTime":[0,10,20,30,40,50,60,0],"endTime":[1,11,21,31,0,0,0,51],
           "data":[{"type":"Text","name":"GET /a"},null,{"name":7},"x",{"name":"instant"},
                   {"x":{"name":"deep"},"name":"at the start"},{"name":"open"},{"name":7}]"#,
    ))
    .unwrap();
    let given = labels(&p, &p.tracks()[1]);
    let given: Vec<_> = given.iter().map(Option::as_deref).collect();
    // of two halves the end says it, and the start when the end does not.
    assert_eq!(
        given,
        [Some("GET /a"), None, None, None, Some("at the start")]
    );
    let p = read(&markers(
        r#""length":2,"name":[0,0],"phase":[2,3],"startTime":[0,0],"endTime":[0,1],
           "data":[{"name":"at the start"},{"name":"at the end"}]"#,
    ))
    .unwrap();
    assert_eq!(labels(&p, &p.tracks()[0]), [Some("at the end".to_owned())]);
    // the place of a text in the strings, which only `Text` has.
    let p = read(&markers(
        r#""length":4,"name":[0,0,0,0],"phase":[1,1,1,1],"startTime":[0,1,2,3],"endTime":[1,2,3,4],
           "data":[{"name":1,"type":"Text"},{"type":"Text","name":3},{"type":"Text","name":0.5},
                   {"type":"Other","name":1}]"#,
    ))
    .unwrap();
    let given = labels(&p, &p.tracks()[0]);
    assert_eq!(given, [Some("paint".to_owned()), None, None, None]);
}

#[test]
fn labels_of_intervals_are_bounded_and_refuse_nothing() {
    let note = |n: usize| {
        format!(
            "Names in the payloads of markers that are too long or too many are left out ({n})."
        )
    };
    let with = |count: usize, label: &dyn Fn(usize) -> String| {
        let rows: Vec<_> = (0..count as u64).map(|i| (i * 2, i * 2 + 1)).collect();
        let data: Vec<_> = (0..count)
            .map(|i| format!(r#"{{"name":"{}"}}"#, label(i)))
            .collect();
        let table = format!(r#"{},"data":[{}]"#, intervals(&rows), data.join(","));
        let p = read(&markers(&table)).unwrap();
        let kept = labels(&p, &p.tracks()[0]).iter().flatten().count();
        (kept, p.notes().last().unwrap().clone())
    };
    let long = |i: usize| "n".repeat(4096 + i);
    assert_eq!(with(2, &long), (1, note(1)));
    // one text is kept once, however many rows say it.
    let same = |_: usize| "n".repeat(4096);
    assert_eq!(with(8200, &same).0, 8200);
    // 32 MiB of names, where the model takes 64 and then refuses.
    let many = |i: usize| format!("{i:04096}");
    assert_eq!(with(8200, &many), (8192, note(8)));
}

#[test]
fn marks_of_one_time_keep_the_order_of_the_file() {
    // a start without an end before an instant.
    let p = read(&markers(
        r#""length":2,"name":[0,1],"phase":[2,0],"startTime":[1,1]"#,
    ))
    .unwrap();
    assert_eq!(
        marks(&p, &p.tracks()[0]),
        [(0, "pulse (start)"), (0, "paint")]
    );
    // nine that cross, each between two instants of its own start and
    // end. the ninth finds no track.
    let (mut names, mut phases, mut starts, mut ends) = (vec![], vec![], vec![], vec![]);
    for i in 0..9 {
        for (phase, name, at) in [(0, 1, i), (1, 0, i), (0, 2, i), (0, 2, 100 + i)] {
            names.push(name.to_string());
            phases.push(phase.to_string());
            starts.push(at.to_string());
            ends.push((100 + i).to_string());
        }
    }
    let p = read(&markers(&format!(
        r#""length":36,"name":[{}],"phase":[{}],"startTime":[{}],"endTime":[{}]"#,
        names.join(","),
        phases.join(","),
        starts.join(","),
        ends.join(",")
    )))
    .unwrap();
    let all = marks(&p, &p.tracks()[0]);
    let at = |ms: u64| -> Vec<_> {
        let here = all.iter().filter(|&&(at, _)| at == ms * 1_000_000);
        here.map(|&(_, name)| name).collect()
    };
    assert_eq!(at(7), ["paint", "(unnamed)"]);
    assert_eq!(at(8), ["paint", "pulse (start)", "(unnamed)"]);
    assert_eq!(at(108), ["pulse (end)", "(unnamed)"]);
}

#[test]
fn only_the_names_that_label_a_span_are_counted() {
    // 8200 pairs. each start has a name of 4096 bytes that the end
    // replaces, and every end names the same string.
    let pairs = 8200;
    let column =
        |cell: &dyn Fn(usize) -> String| (0..pairs * 2).map(cell).collect::<Vec<_>>().join(",");
    let p = read(&markers(&format!(
        r#""length":{},"name":[{}],"phase":[{}],"startTime":[{}],"endTime":[{}],"data":[{}]"#,
        pairs * 2,
        column(&|_| "0".into()),
        column(&|i| (2 + i % 2).to_string()),
        column(&|i| i.to_string()),
        column(&|i| i.to_string()),
        column(&|i| match i % 2 {
            0 => format!(r#"{{"name":"{i:04096}"}}"#),
            _ => r#"{"type":"Text","name":1}"#.into(),
        }),
    )))
    .unwrap();
    let given = labels(&p, &p.tracks()[0]);
    assert_eq!(given.len(), pairs);
    assert!(given.iter().all(|label| label.as_deref() == Some("paint")));
    assert_eq!(p.notes().len(), 1);
}

#[test]
fn the_two_fragments_of_a_network_load_are_two_spans() {
    // Firefox Profiler shows these as one load of 9 ms, by their id.
    let p = read(&markers(
        r#""length":2,"name":[0,0],"phase":[1,1],"startTime":[1,2],"endTime":[2,10],
           "data":[{"type":"Network","id":7,"status":"STATUS_START"},
                   {"type":"Network","id":7,"status":"STATUS_STOP"}]"#,
    ))
    .unwrap();
    assert_eq!(
        spans(&p, &p.tracks()[0]),
        [(0, 1_000_000, "pulse"), (1_000_000, 9_000_000, "pulse")]
    );
}

#[test]
fn payloads_that_do_not_fit_the_table_give_no_labels() {
    let note =
        "The payloads of markers are not read where their column does not fit the table (1).";
    for data in [
        "[null]",
        "[]",
        "{}",
        "7",
        r#"[{"name":"a"},{"name":"b"},null]"#,
    ] {
        for phase in ["0,0", "1,1"] {
            let p = read(&markers(&format!(
                r#""length":2,"name":[0,1],"phase":[{phase}],"startTime":[1,3],"endTime":[2,4],"data":{data}"#
            )))
            .unwrap();
            let given: Vec<_> = p.tracks().iter().flat_map(|t| labels(&p, t)).collect();
            assert!(given.iter().all(Option::is_none), "{data} {phase}");
            assert_eq!(p.notes().last().unwrap(), note, "{data} {phase}");
        }
    }
    // a table without rows has nothing to say.
    let doc = change(
        &sampled(r#""length":1,"stack":[0],"time":[0]"#),
        r#","samples""#,
        r#","markers":{"length":0,"data":[null]},"samples""#,
    );
    assert_eq!(read(&doc).unwrap().notes(), NO_NOTES);
}

/// Intervals of these names, one after another, as the members of a
/// thread. `data` gives the payload of each.
fn one_by_one(names: &[usize], data: &dyn Fn(usize) -> String) -> String {
    let column =
        |cell: &dyn Fn(usize) -> String| (0..names.len()).map(cell).collect::<Vec<_>>().join(",");
    format!(
        r#""name":"t","markers":{{"length":{},"name":[{}],"phase":[{}],
            "startTime":[{}],"endTime":[{}],"data":[{}]}}"#,
        names.len(),
        column(&|i| names[i].to_string()),
        column(&|_| "1".into()),
        column(&|i| (i * 2).to_string()),
        column(&|i| (i * 2 + 1).to_string()),
        column(data),
    )
}

#[test]
fn labels_give_way_to_the_names_of_a_recording() {
    // 540 names of 65 kB are 35 MB, and 8100 labels of 4 kB 33 MB more.
    let strings: Vec<_> = (0..540).map(|i| format!(r#""{i:065000}""#)).collect();
    let names: Vec<_> = (0..8100).map(|i| i % 540).collect();
    let thread = one_by_one(&names, &|i| format!(r#"{{"name":"{i:04096}"}}"#));
    let doc = format!(
        r#"{{"meta":{{"preprocessedProfileVersion":49}},"threads":[{{"stringArray":[{}],{thread}}}]}}"#,
        strings.join(",")
    );
    let p = read(&doc).unwrap();
    let given = labels(&p, &p.tracks()[0]);
    assert_eq!((given.len(), given.iter().flatten().count()), (8100, 0));
    assert_eq!(
        p.notes().last().unwrap(),
        "Names in the payloads of markers are left out. With them the recording exceeds 67108864 \
         bytes of names."
    );
}

#[test]
fn a_long_thread_name_is_cut_on_the_tracks_of_its_spans() {
    // 65,520 bytes, of characters of two.
    let name = "\u{e9}".repeat(32_760);
    let doc = change(
        &markers(&intervals(&[(0, 5), (1, 6)])),
        r#""name":"t""#,
        &format!(r#""name":"{name}""#),
    );
    let p = read(&doc).unwrap();
    for (track, prefix) in p.tracks().iter().zip(["markers · ", "markers 2 · "]) {
        let rest = track.name().strip_prefix(prefix).unwrap();
        assert!(
            name.starts_with(rest) && rest.len() > 65_400,
            "{}",
            rest.len()
        );
        assert_eq!(track.spans().len(), 1);
    }
}

#[test]
fn spans_that_exceed_a_limit_stay_marks() {
    // as marks the intervals take two records each, no path, and names
    // that other marks have too.
    let doc = threads("", &[&one_by_one(&[0, 1, 2], &|_| "null".into())]);
    for (limits, what) in [
        (
            Limits {
                spans: 2,
                ..Limits::default()
            },
            "2 spans",
        ),
        (
            Limits {
                paths: 2,
                ..Limits::default()
            },
            "2 call paths",
        ),
    ] {
        let p = decode_as(Format::Firefox, doc.as_bytes(), limits).unwrap();
        let [t] = p.tracks() else { panic!("{what}") };
        assert_eq!(t.marks().len(), 6);
        assert_eq!(
            marks(&p, t)[..2],
            [(0, "pulse (start)"), (1_000_000, "pulse (end)")]
        );
        assert_eq!(
            p.notes(),
            [format!(
                "Interval markers stay marks at their start and end. As spans they exceed {what}."
            )]
        );
    }
    // what is too much either way is refused as it always was.
    let limits = Limits {
        records: 2,
        ..Limits::default()
    };
    let error = decode_as(Format::Firefox, doc.as_bytes(), limits).unwrap_err();
    assert_eq!(
        error.to_string(),
        "firefox: the recording exceeds 2 samples and marks"
    );
}
