//! Trace Event JSON.
// fixtures name a profile and tracks with one letter.
#![allow(clippy::many_single_char_names)]

use evp_import::{Format, ImportError, Limits, Options, decode, decode_as};
use evp_model::{BuildError, Kind, Limit, PathId, Profile, Track, Unit};
use std::fmt::Write;

fn read(text: &str) -> Result<Profile, ImportError> {
    decode_as(Format::ChromeTrace, text.as_bytes(), Limits::default())
}

fn flaw(text: &str) -> String {
    match read(text) {
        Err(ImportError::Malformed { format, what }) => {
            assert_eq!(format, "chrome-trace");
            what.into_owned()
        }
        Err(other) => panic!("{text}: {other}"),
        Ok(_) => panic!("{text}: accepted"),
    }
}

/// Nothing was skipped and nothing needs saying.
#[track_caller]
fn quiet(p: &Profile) {
    assert_eq!(p.notes(), &[] as &[String]);
}

fn names(p: &Profile, path: PathId) -> Vec<&str> {
    p.frames(path).iter().map(|&s| &*p.symbol(s).name).collect()
}

/// Time, weight and path of every sample.
fn rows<'a>(p: &'a Profile, t: &Track) -> Vec<(u64, u64, Vec<&'a str>)> {
    t.samples()
        .iter()
        .map(|s| (s.at, s.weight, names(p, s.path)))
        .collect()
}

fn marks<'a>(p: &'a Profile, t: &Track) -> Vec<(u64, &'a str)> {
    t.marks()
        .iter()
        .map(|m| (m.at, &*p.symbol(m.label).name))
        .collect()
}

fn track_names(p: &Profile) -> Vec<&str> {
    p.tracks().iter().map(Track::name).collect()
}

/// spans that nest on one thread, written out of order, from `X` events
/// and a `B` and `E` pair. Another process has a span of its own.
const NESTED: &str = r#"{"displayTimeUnit":"ns","traceEvents":[
 {"pid":1,"tid":2,"ph":"E","ts":109},
 {"pid":1,"tid":2,"ph":"X","name":"paint","ts":104,"dur":3,"cat":"ui"},
 {"pid":1,"tid":2,"ph":"B","name":"draw","ts":102},
 {"pid":1,"tid":2,"ph":"X","name":"frame","ts":100,"dur":10,"tdur":1},
 {"pid":2,"tid":2,"ph":"X","name":"other","ts":103,"dur":1},
 {"pid":1,"tid":2,"ph":"M","name":"thread_name","args":{"name":"Main"}},
 {"pid":1,"ph":"M","name":"process_name","args":{"name":"Renderer"}}]}"#;

/// two spans with the same start and end, which nest in file order, and
/// a span that crosses them and takes its child to another track.
const CROSSING: &str = r#"[{"ph":"B","ts":1,"name":"outer"},
 {"ph":"B","ts":1,"name":"inner"},
 {"ph":"E","ts":11},
 {"ph":"E","ts":11},
 {"ph":"X","name":"crossing","ts":5,"dur":10},
 {"ph":"X","name":"child","ts":12,"dur":1},
 {"ph":"X","name":"later","ts":30,"dur":5}]"#;

/// marks from the instant phases and from an `X` of no length, and what
/// each note counts: a `B` and an `E` without a partner, phases that are
/// not read, and a chunk whose profile has no header.
const MARKS: &str = r#"[{"ph":"i","ts":1700000000123456.001,"name":"first"},
 {"ph":"I","ts":1700000000123456.002,"name":"next","args":{"data":3}},
 {"ph":"X","ts":1700000000123456.003,"name":"zero","dur":0},
 {"ph":"R","ts":1.700000000123456004e15,"name":"mark"},
 {"ph":"E","ts":2},
 {"ph":"B","ts":3,"name":"unfinished"},
 {"ph":"b","ts":1},{"ph":"e","ts":2},{"ph":"C","ts":5},
 {"ph":"P","name":"ProfileChunk","id":"0x5","ts":1,"args":{"data":{}}}]"#;

/// a chunked profile: chunks out of order and from other threads, a
/// negative delta, and two processes that use one id.
const CHUNKED: &str = r#"[{"ph":"X","pid":7,"tid":1,"ts":100,"dur":100,"name":"task"},
 {"ph":"M","pid":7,"tid":1,"name":"thread_name","args":{"name":"Main"}},
 {"ph":"P","pid":7,"tid":9,"id":"0x1","ts":250,"name":"ProfileChunk",
  "args":{"data":{"cpuProfile":{"samples":[5,5]},"timeDeltas":[8,-2]}}},
 {"ph":"P","pid":7,"tid":1,"id":"0x1","ts":110,"name":"Profile",
  "args":{"data":{"startTime":90000}}},
 {"ph":"P","pid":7,"tid":8,"id":"0x1","ts":150,"name":"ProfileChunk",
  "args":{"data":{"cpuProfile":{"nodes":[
    {"id":5,"parent":1,"callFrame":{"functionName":"draw"}},
    {"id":1,"callFrame":{"functionName":"frame"}}],"samples":[1]},
    "timeDeltas":[2]}}},
 {"ph":"P","pid":7,"tid":1,"id":"0x1","ts":260,"name":"ProfileChunk",
  "args":{"data":{"endTime":91000}}},
 {"ph":"P","pid":8,"tid":1,"id":"0x1","ts":130,"name":"Profile"},
 {"ph":"P","pid":8,"tid":9,"id":"0x1","ts":200,"name":"ProfileChunk",
  "args":{"data":{"cpuProfile":{"nodes":[
    {"id":1,"callFrame":{"functionName":"worker"}}],"samples":[1]},
    "timeDeltas":[1]}}}]"#;

/// a whole CPU profile in one event.
const SINGLE: &str = r#"[{"ph":"I","name":"record","ts":0},
 {"ph":"X","name":"CpuProfile","ts":20,"dur":30,"args":{"data":{"cpuProfile":{
   "nodes":[{"id":1,"callFrame":{"functionName":"inner"}}],
   "startTime":20,"endTime":50,"samples":[1],"timeDeltas":[12]}}}}]"#;

/// every way to be left out, between two events that stay.
const ODD: &str = r#"[{"ph":"I","ts":1,"name":"kept"},
 7, "X", null, [1], {},
 {"ph":"II","ts":1}, {"ph":"","ts":1}, {"ph":7,"ts":1}, {"ph":null,"ts":1},
 {"ph":"I","ts":1,"pid":"0x1"}, {"ph":"I","ts":1,"tid":1.5},
 {"ph":"I","ts":1,"name":7}, {"ph":"X","ts":1,"dur":1,"cat":[]},
 {"ph":"I"}, {"ph":"X","ts":1,"tdur":4}, {"ph":"B","ts":null}, {"ph":"E"},
 {"ph":"I","ts":-1}, {"ph":"I","ts":1e200}, {"ph":"X","ts":10,"dur":-5},
 {"ph":"X","ts":18446744073709551,"dur":1}, {"ph":"I","ts":"12"},
 {"ph":"I","ts":3,"name":"also kept"}]"#;

#[test]
fn trace_both_forms_decode_alike() {
    let array = r#"[{"ph":"X","ts":1,"dur":2,"name":"a"},{"ph":"I","ts":9,"name":"m"}]"#;
    let object = format!(
        r#"{{"displayTimeUnit":"ns","metadata":{{"x":[1,{{}}]}},"stackFrames":{{}},
            "samples":[],"traceEvents":{array},"more":null}}"#
    );
    for text in [array, &object, &format!("\n\t {array} \n")] {
        // detection sends both forms here.
        let p = decode("capture", text.as_bytes(), &Options::default()).unwrap();
        assert_eq!(p.format(), "chrome-trace");
        let [t] = p.tracks() else { panic!() };
        assert_eq!(
            (t.name(), t.kind(), t.unit()),
            ("Thread 0 · Process 0", Kind::Intervals, Unit::Time)
        );
        assert_eq!(rows(&p, t), [(0, 2000, vec!["a"])]);
        assert_eq!(marks(&p, t), [(8000, "m")]);
        assert_eq!((p.origin(), p.duration()), (1000, 8001));
        quiet(&p);
    }
}

#[test]
fn trace_a_forced_decoder_finds_the_events_itself() {
    let good = r#"[{"ph":"I","ts":1}]"#;
    let wants = "expected an array of trace events, or an object with traceEvents";
    assert_eq!(flaw("{}"), wants);
    assert_eq!(flaw(r#"{"nodes":[]}"#), wants);
    // null is absent.
    assert_eq!(flaw(r#"{"traceEvents":null}"#), wants);
    // `traceEvents` is an array, and the document an array or an object.
    assert_eq!(
        flaw(r#"{"traceEvents":7}"#),
        "invalid Chrome trace events at line 1, column 16"
    );
    assert_eq!(
        flaw(r#"{"traceEvents":{"0":{"ph":"I","ts":1}}}"#),
        "invalid Chrome trace events at line 1, column 16"
    );
    assert_eq!(
        flaw("\"text\""),
        "invalid Chrome trace events at line 1, column 1"
    );
    // the last one counts, and an earlier one may be anything.
    for first in ["7", "null", "[7,{}]", r#"[{"ph":"I","ts":-1}]"#, "{}"] {
        let text = format!(r#"{{"traceEvents":{first},"traceEvents":{good}}}"#);
        let p = read(&text).unwrap();
        assert_eq!(p.tracks()[0].marks().len(), 1, "{first}");
        quiet(&p);
    }
    assert_eq!(
        flaw(&format!(r#"{{"traceEvents":{good},"traceEvents":null}}"#)),
        wants
    );
    assert_eq!(
        flaw(&format!(r#"{{"traceEvents":{good},"traceEvents":7}}"#)),
        "invalid Chrome trace events at line 1, column 50"
    );
    // an object is checked to its end, also past the events.
    assert_eq!(
        flaw(&format!("{{\"traceEvents\":{good},\n\"x\":[1,]}}")),
        "invalid Chrome trace events at line 2, column 8"
    );
    assert_eq!(flaw("{"), "invalid Chrome trace events at line 1, column 2");
    // after the document only whitespace may follow.
    for text in [
        format!("{good} {{}}"),
        format!("{good}]"),
        format!("{{\"traceEvents\":{good}}} 1"),
    ] {
        assert!(flaw(&text).starts_with("invalid Chrome trace events at line 1"));
    }
    // what detection says of an object that is no trace.
    for (text, part) in [
        ("{}", "expected Chrome traceEvents"),
        (r#"{"head":{}}"#, "legacy"),
    ] {
        let error = decode("capture", text.as_bytes(), &Options::default()).unwrap_err();
        assert!(error.to_string().contains(part), "{error}");
    }
}

#[test]
fn trace_a_trace_with_nothing_to_show_says_what_it_held() {
    // nothing at all: the model refuses.
    for text in [
        "[]",
        r#"{"traceEvents":[]}"#,
        r#"[{"ph":"M","name":"thread_name","args":{"name":"Main"}},{"ph":"M","name":"x"}]"#,
    ] {
        let error = read(text).unwrap_err();
        assert!(matches!(
            error,
            ImportError::Build {
                error: BuildError::Empty,
                ..
            }
        ));
        assert_eq!(
            error.to_string(),
            "chrome-trace: no samples, intervals or marks that can be used"
        );
    }
    // the notes are not lost.
    assert_eq!(
        flaw(r#"{"traceEvents":[{"ph":"C","ts":0}]}"#),
        "nothing in the trace can be used. Skipped events with unsupported phases (1)"
    );
    assert_eq!(
        flaw(r#"[{"ph":"b","ts":0},{"ph":"B","ts":1},{"ph":"I"}]"#),
        "nothing in the trace can be used. Skipped events without a ts, dur, id or args that \
         they need (1), the first at line 1, column 38. Skipped events with unsupported \
         phases (1). Skipped unpaired B/E events (1)"
    );
}

#[test]
fn trace_an_id_is_an_integer_however_it_is_written() {
    // some writers put ids in quotes, and a number that went through a
    // float has a fraction of zero.
    let p = read(
        r#"[{"name":"a","ph":"X","ts":0,"dur":10,"pid":"12","tid":"7"},
            {"name":"b","ph":"X","ts":20,"dur":10,"pid":12.0,"tid":7.00},
            {"name":"e","ph":"X","ts":80,"dur":10,"pid":1.2e1,"tid":7e0},
            {"name":"c","ph":"X","ts":40,"dur":10,"pid":12,"tid":7},
            {"name":"d","ph":"X","ts":60,"dur":10,"pid":"-1","tid":7}]"#,
    )
    .unwrap();
    quiet(&p);
    assert_eq!(
        track_names(&p),
        ["Thread 7 \u{b7} Process -1", "Thread 7 \u{b7} Process 12"]
    );
    assert_eq!(p.tracks()[1].samples().len(), 4);
    // what is not an integer is still not an id, and neither is a
    // float too large to be exact.
    for id in [
        r#""main""#,
        r#""""#,
        r#"" 7""#,
        r#""7.0""#,
        "7.5",
        "1e300",
        "9007199254740994.0",
        "true",
    ] {
        let text = format!(r#"[{{"name":"a","ph":"X","ts":0,"dur":10,"pid":1,"tid":{id}}}]"#);
        assert!(flaw(&text).contains("wrong type (1)"), "{id}");
    }
}

#[test]
fn trace_events_that_cannot_be_used_are_counted_and_left_out() {
    let p = read(ODD).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(marks(&p, t), [(0, "kept"), (2000, "also kept")]);
    assert_eq!(t.samples(), []);
    assert_eq!(
        p.notes(),
        [
            "Skipped events that are not objects or have a member of the wrong type (13), the \
             first at line 2, column 2",
            "Skipped events without a ts, dur, id or args that they need (4), the first at \
             line 6, column 2",
            "Skipped events with a ts or dur that is negative, not a number or too large (5), \
             the first at line 7, column 2",
        ]
    );
    // the same events in an object, where the place is still that of the file.
    let object = format!("{{\"traceEvents\":\n{ODD}}}");
    assert!(read(&object).unwrap().notes()[0].ends_with("the first at line 3, column 2"));
}

#[test]
fn trace_an_event_that_cannot_be_used_alone_rejects_the_file() {
    let time = "Skipped events with a ts or dur that is negative, not a number or too large (1)";
    let missing = "Skipped events without a ts, dur, id or args that they need (1)";
    let shape = "Skipped events that are not objects or have a member of the wrong type (1)";
    for (event, cause) in [
        // a time that is negative, too large or not a number.
        (r#"{"ph":"I","ts":-1}"#, time),
        (r#"{"ph":"I","ts":-0}"#, time),
        (r#"{"ph":"I","ts":1e200}"#, time),
        (r#"{"ph":"X","ts":10,"dur":-5}"#, time),
        (r#"{"ph":"X","ts":18446744073709551,"dur":1}"#, time),
        (r#"{"ph":"X","ts":1,"dur":"1"}"#, time),
        (r#"{"ph":"B","ts":true}"#, time),
        // a `ts` or a `dur` that the phase needs is absent.
        (r#"{"ph":"X","dur":1}"#, missing),
        (r#"{"ph":"X","ts":1}"#, missing),
        (r#"{"ph":"B"}"#, missing),
        (r#"{"ph":"E"}"#, missing),
        (r#"{"ph":"R"}"#, missing),
        // the thread clock does not stand in.
        (r#"{"ph":"X","ts":1,"tdur":1}"#, missing),
        (r#"{"ph":"I","tts":1}"#, missing),
        // no `ph` of one character, or no object at all.
        (r#"{"ts":1}"#, shape),
        (r#"{"ph":"XX","ts":1,"dur":1}"#, shape),
        (r#"["X",1,2,"name"]"#, shape),
    ] {
        let expected =
            format!("nothing in the trace can be used. {cause}, the first at line 1, column 2");
        assert_eq!(flaw(&format!("[{event}]")), expected, "{event}");
        // beside an event that can be used it is only a note.
        let p = read(&format!(r#"[{event},{{"ph":"I","ts":5}}]"#)).unwrap();
        assert_eq!(
            p.notes(),
            [format!("{cause}, the first at line 1, column 2")]
        );
    }
    // the largest time that fits.
    let p = read(r#"[{"ph":"X","ts":18446744073709550.615,"dur":1}]"#).unwrap();
    assert_eq!(p.origin(), i128::from(u64::MAX) - 1000);
    assert_eq!(p.tracks()[0].total(), 1000);
}

#[test]
fn trace_members_are_judged_only_where_a_phase_reads_them() {
    // null is absent, in every member.
    let p = read(
        r#"[{"ph":"X","pid":null,"tid":null,"name":null,"cat":null,"ts":1,"dur":1,
             "id":null,"args":null,"tts":null}]"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.name(), "Thread 0 · Process 0");
    assert_eq!(rows(&p, t), [(0, 1000, vec!["(unnamed)"])]);
    quiet(&p);
    // an event of a phase that is not read may hold anything, and so
    // may the members that a phase does not use.
    let p = read(
        r#"[{"ph":"C","pid":"0x1","tid":{},"name":7,"cat":[],"ts":"soon","dur":-1},
            {"ph":"E","ts":4,"name":7,"cat":7,"args":7,"dur":"x","id":{}},
            {"ph":"B","ts":2,"name":"b","dur":-1,"id":[],"args":"text","tts":"x","s":9},
            {"ph":"M","name":7,"pid":"x","args":7},
            {"ph":"M","name":"process_name","tid":"x","args":{"name":"P"}},
            {"ph":"P","name":"ProfileChunk","tid":[],"id":1,"ts":1,"args":{"data":{}}},
            {"ph":"I","ts":3,"dur":"x","id":{},"args":[],"sf":{},"stack":7,"cname":7}]"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.name(), "Thread 0 · P 0");
    assert_eq!(rows(&p, t), [(0, 2000, vec!["b"])]);
    assert_eq!(marks(&p, t), [(1000, "(unnamed)")]);
    assert_eq!(
        p.notes(),
        [
            "Skipped events with unsupported phases (1)",
            "Skipped incomplete or empty CPU profiles (1)"
        ]
    );
    // a member that comes twice is replaced.
    let p = read(r#"[{"ph":"C","ts":"x","name":7,"ph":"I","name":"last","ts":2}]"#).unwrap();
    assert_eq!(marks(&p, &p.tracks()[0]), [(0, "last")]);
    assert_eq!(p.origin(), 2000);
    // ids are whole numbers of 64 bits with a sign.
    let p = read(
        r#"[{"ph":"I","ts":1,"pid":-9223372036854775808,"tid":9223372036854775807},
            {"ph":"I","ts":1,"pid":9223372036854775808},{"ph":"I","ts":1,"tid":1.5},
            {"ph":"I","ts":1,"tid":1e20}]"#,
    )
    .unwrap();
    assert_eq!(
        track_names(&p),
        ["Thread 9223372036854775807 · Process -9223372036854775808"]
    );
    assert!(p.notes()[0].contains("wrong type (3)"));
}

#[test]
fn trace_the_phase_and_the_name_say_what_an_event_is() {
    let p = read(
        r#"[{"ph":"i","ts":1,"name":"CpuProfile"},
            {"ph":"R","ts":2,"name":"Profile"},
            {"ph":"X","ts":3,"dur":1,"name":"ProfileChunk"},
            {"ph":"M","name":"thread_sort_index","args":{"sort_index":-1}},
            {"ph":"M","name":"process_labels","args":7},
            {"ph":"P","name":"Sample","ts":1},
            {"ph":"b","ts":1},{"ph":"n","ts":1},{"ph":"e","ts":1},
            {"ph":"S"},{"ph":"T"},{"ph":"p"},{"ph":"F"},
            {"ph":"s"},{"ph":"t"},{"ph":"f"},{"ph":"C"},
            {"ph":"N"},{"ph":"O"},{"ph":"D"},{"ph":"v"},{"ph":"V"},{"ph":"c"},
            {"ph":"(","ts":1},{"ph":")"},{"ph":"m"},{"ph":"x","ts":1,"dur":1},
            {"ph":"é","ts":1}]"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(marks(&p, t), [(0, "CpuProfile"), (1000, "Profile")]);
    assert_eq!(rows(&p, t), [(2000, 1000, vec!["ProfileChunk"])]);
    // other metadata is not counted. the rest is.
    assert_eq!(p.notes(), ["Skipped events with unsupported phases (23)"]);
}

#[test]
fn trace_round_absolute_endpoints_of_adjacent_events() {
    let p = read(
        r#"[{"ph":"X","name":"first","ts":1.2346,"dur":1.5006},
            {"ph":"X","name":"second","ts":2.7352,"dur":1}]"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(p.origin(), 1235);
    assert_eq!(
        rows(&p, t),
        [(0, 1500, vec!["first"]), (1500, 1000, vec!["second"])]
    );
    assert_eq!(t.total(), 2500);
    quiet(&p);
    // fractions, exponents and displayTimeUnit.
    let p = read(
        r#"{"displayTimeUnit":"ms","traceEvents":[{"ph":"I","ts":0.0005},
            {"ph":"I","ts":0.0004},{"ph":"I","ts":2.5e-3},{"ph":"I","ts":1E3},
            {"ph":"X","ts":0.0004,"dur":0.0004,"name":"x"}]}"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        marks(&p, t).iter().map(|m| m.0).collect::<Vec<_>>(),
        [0, 1, 3, 1_000_000]
    );
    // 0.4 ns rounds down and 0.8 ns rounds up: one tick, not a mark.
    assert_eq!(rows(&p, t), [(0, 1, vec!["x"])]);
}

#[test]
fn trace_metadata_names_threads_and_processes() {
    let labels = |metadata: &str| {
        let text = format!(r#"[{{"ph":"I","pid":1,"tid":2,"ts":0}},{metadata}]"#);
        let p = read(&text).unwrap();
        (p.tracks()[0].name().to_owned(), p.notes().to_vec())
    };
    let thread =
        |args: &str| format!(r#"{{"ph":"M","name":"thread_name","pid":1,"tid":2,"args":{args}}}"#);
    let process = r#"{"ph":"M","name":"process_name","pid":1,"tid":77,"args":{"name":"Renderer"}}"#;
    let unnamed = ("Thread 2 · Process 1".to_owned(), vec![]);
    assert_eq!(labels(r#"{"ph":"M"}"#), unnamed);
    assert_eq!(
        labels(&thread(r#"{"name":"Main"}"#)).0,
        "Main 2 · Process 1"
    );
    assert_eq!(
        labels(&format!("{},{process}", thread(r#"{"name":"Main"}"#))).0,
        "Main 2 · Renderer 1"
    );
    // a later name replaces an earlier one, in the file and inside one
    // `args`.
    let later = format!(
        "{},{}",
        thread(r#"{"name":"a"}"#),
        thread(r#"{"name":"b","name":"λ c"}"#)
    );
    assert_eq!(labels(&later).0, "λ c 2 · Process 1");
    // what is ignored.
    for args in [
        "null",
        "{}",
        r#"{"name":null}"#,
        r#"{"name":""}"#,
        r#"{"name":" \t"}"#,
        r#"{"NAME":"x"}"#,
    ] {
        assert_eq!(labels(&thread(args)), unnamed, "{args}");
    }
    assert_eq!(
        labels(r#"{"ph":"M","name":"thread_name","pid":1,"tid":2}"#),
        unnamed
    );
    assert_eq!(
        labels(r#"{"ph":"M","name":"thread_name","pid":1,"tid":3,"args":{"name":"x"}}"#),
        unnamed
    );
    // metadata that cannot be read is one more skipped event.
    for args in [
        "7",
        "[]",
        "\"Main\"",
        r#"{"name":7}"#,
        r#"{"name":["Main"]}"#,
    ] {
        let (label, notes) = labels(&thread(args));
        assert_eq!(label, unnamed.0, "{args}");
        assert!(notes[0].contains("wrong type (1), the first at line 1, column 36"));
    }
    let (label, notes) =
        labels(r#"{"ph":"M","name":"process_name","pid":"one","args":{"name":"x"}}"#);
    assert_eq!(label, unnamed.0);
    assert!(notes[0].contains("wrong type (1)"));
    // metadata alone makes no track.
    let alone = format!("[{}]", thread(r#"{"name":"Main"}"#));
    assert!(matches!(
        read(&alone),
        Err(ImportError::Build {
            error: BuildError::Empty,
            ..
        })
    ));
}

#[test]
fn trace_retain_zero_time_marks_and_report_what_was_skipped() {
    let p = read(MARKS).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!((t.total(), t.samples().len()), (0, 0));
    assert_eq!(
        marks(&p, t),
        [(0, "first"), (1, "next"), (2, "zero"), (3, "mark")]
    );
    assert_eq!(p.origin(), 1_700_000_000_123_456_001);
    assert_eq!(
        p.notes(),
        [
            "Skipped events with unsupported phases (3)",
            "Skipped unpaired B/E events (2)",
            "Skipped incomplete or empty CPU profiles (1)",
        ]
    );
    // the scope of an instant does not move it.
    let p =
        read(r#"[{"ph":"i","s":"g","pid":3,"tid":4,"ts":1},{"ph":"i","s":"p","ts":1}]"#).unwrap();
    assert_eq!(
        track_names(&p),
        ["Thread 0 · Process 0", "Thread 4 · Process 3"]
    );
    // a dispatch marker of the toolkit is an instant like any other.
    let p = read(
        r#"[{"ph":"i","ts":1,"name":"Clock dispatch","args":{"target_ns":17000000}},
            {"ph":"X","ts":1.1,"dur":0.2,"name":"render"}]"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(marks(&p, t), [(0, "Clock dispatch")]);
    assert_eq!(rows(&p, t), [(100, 200, vec!["render"])]);
    quiet(&p);
}

#[test]
fn trace_begin_and_end_pair_by_time_and_the_innermost_closes_first() {
    // file order does not matter, the time does. an end closes the begin
    // that opened last, whatever the names say.
    let p = read(
        r#"[{"ph":"E","ts":9,"name":"a"},{"ph":"E","ts":7,"name":"a"},
            {"ph":"B","ts":3,"name":"b"},{"ph":"B","ts":1,"name":"a"}]"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        rows(&p, t),
        [
            (0, 2000, vec!["a"]),
            (2000, 4000, vec!["a", "b"]),
            (6000, 2000, vec!["a"])
        ]
    );
    quiet(&p);
    // equal times: file order. the end written first finds nothing open.
    let p = read(
        r#"[{"ph":"E","ts":5},{"ph":"B","ts":5,"name":"late"},{"ph":"I","ts":0},
            {"ph":"B","ts":6,"name":"open"},{"ph":"B","ts":6,"name":"again"}]"#,
    )
    .unwrap();
    assert_eq!(p.tracks()[0].samples().len(), 0);
    assert_eq!(p.notes(), ["Skipped unpaired B/E events (4)"]);
    // all threads in one count, and no track for a thread
    // that has nothing else.
    let p =
        read(r#"[{"ph":"B","ts":1,"tid":1},{"ph":"E","ts":1,"tid":2},{"ph":"I","ts":0,"tid":3}]"#)
            .unwrap();
    assert_eq!(track_names(&p), ["Thread 3 · Process 0"]);
    assert_eq!(p.notes(), ["Skipped unpaired B/E events (2)"]);
    assert_eq!(p.origin(), 0);
    // a pair of no length is a mark, after the other marks of
    // its tick.
    let p = read(
        r#"[{"ph":"B","ts":4,"name":"pair"},{"ph":"E","ts":4},
            {"ph":"I","ts":4,"name":"instant"},{"ph":"X","ts":4,"dur":0,"name":"complete"},
            {"ph":"I","ts":2,"name":"early"}]"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        marks(&p, t),
        [
            (0, "early"),
            (2000, "instant"),
            (2000, "complete"),
            (2000, "pair")
        ]
    );
    quiet(&p);
}

#[test]
fn trace_the_name_is_the_symbol_and_the_category_its_module() {
    let p = read(
        r#"[{"ph":"X","ts":0,"dur":1,"name":"paint","cat":"ui","args":{"name":"other"}},
            {"ph":"X","ts":2,"dur":1,"name":"paint","cat":"ui"},
            {"ph":"X","ts":4,"dur":1,"name":"paint","cat":"gpu"},
            {"ph":"X","ts":6,"dur":1,"name":"paint"},
            {"ph":"I","ts":8,"name":" \t","cat":"ui"},
            {"ph":"B","ts":10,"cat":"ui"},{"ph":"E","ts":11,"name":"x","cat":"y"},
            {"ph":"I","ts":12,"name":"_ZN3foo3bar17h0123456789abcdefE"},
            {"ph":"I","ts":13,"name":"a\u0020\"b\"\n\ud83d\ude00"}]"#,
    )
    .unwrap();
    let symbols: Vec<_> = p
        .symbols()
        .iter()
        .map(|s| (&*s.name, &*s.module, &*s.file, s.line))
        .collect();
    assert_eq!(
        symbols,
        [
            ("paint", "ui", "", 0),
            ("paint", "gpu", "", 0),
            ("paint", "", "", 0),
            ("(unnamed)", "ui", "", 0),
            ("foo::bar", "", "", 0),
            ("a \"b\"\n😀", "", "", 0),
        ]
    );
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.samples()[0].path, t.samples()[1].path);
    assert_eq!(rows(&p, t)[4], (10_000, 1000, vec!["(unnamed)"]));
}

#[test]
fn trace_repeated_symbols_keep_exact_category_and_decoded_identity() {
    let doc = r#"[{"ph":"I","ts":0,"name":"_ZN3foo3bar17h0123456789abcdefE","cat":"ui"},
        {"ph":"I","ts":1,"name":"_ZN3foo3bar17h0123456789abcdefE","cat":"ui"},
        {"ph":"I","ts":2,"name":"\u005fZN3foo3bar17h0123456789abcdefE","cat":"\u0075i"},
        {"ph":"I","ts":3,"name":"foo::bar","cat":"ui"},
        {"ph":"I","ts":4,"name":"_ZN3foo3bar17h0123456789abcdefE","cat":"gpu"},
        {"ph":"I","ts":5,"name":"_ZN3foo3bar17h0123456789abcdefE","cat":"ui"},
        {"ph":"I","ts":6,"name":"_ZN3foo3bar17h0123456789abcdefE","cat":3},
        {"ph":"I","ts":7,"name":"bad","name":"foo::bar","cat":"ui"},
        {"ph":"I","ts":8,"name":"foo::bar","name":false,"cat":"ui"},
        {"ph":"I","ts":9,"cat":"ui"},
        {"ph":"I","ts":10,"name":" \t","cat":"ui"},
        {"ph":"I","ts":11,"name":"","cat":"ui"},
        {"ph":"I","ts":12,"name":"foo::bar","cat":"ui"}]"#;
    let p = read(doc).unwrap();
    let [t] = p.tracks() else { panic!() };
    let actual: Vec<_> = t
        .marks()
        .iter()
        .map(|mark| {
            let symbol = p.symbol(mark.label);
            (mark.at, mark.label.index(), &*symbol.name, &*symbol.module)
        })
        .collect();
    assert_eq!(
        actual,
        [
            (0, 0, "foo::bar", "ui"),
            (1000, 0, "foo::bar", "ui"),
            (2000, 0, "foo::bar", "ui"),
            (3000, 0, "foo::bar", "ui"),
            (4000, 1, "foo::bar", "gpu"),
            (5000, 0, "foo::bar", "ui"),
            (7000, 0, "foo::bar", "ui"),
            (9000, 2, "(unnamed)", "ui"),
            (10000, 2, "(unnamed)", "ui"),
            (11000, 2, "(unnamed)", "ui"),
            (12000, 0, "foo::bar", "ui"),
        ]
    );
    assert_eq!(p.symbols().len(), 3);
    assert_eq!(p.notes().len(), 1);
    assert!(p.notes()[0].starts_with(
        "Skipped events that are not objects or have a member of the wrong type (2), the first at "
    ));
}

#[test]
fn trace_repeated_symbols_still_obey_symbol_and_record_budgets() {
    let doc = r#"[{"ph":"I","ts":0,"name":"x","cat":"ui"},
        {"ph":"I","ts":1,"name":"x","cat":"ui"},
        {"ph":"I","ts":2,"name":"\u0078","cat":"ui"}]"#;
    let limits = Limits {
        symbols: 1,
        records: 3,
        ..Limits::default()
    };
    let profile = decode_as(Format::ChromeTrace, doc.as_bytes(), limits).unwrap();
    assert_eq!(profile.symbols().len(), 1);
    assert_eq!(profile.tracks()[0].marks().len(), 3);
    let different = doc.replace(r#""\u0078","cat":"ui""#, r#""x","cat":"gpu""#);
    assert!(matches!(
        decode_as(Format::ChromeTrace, different.as_bytes(), limits),
        Err(ImportError::Build {
            error: BuildError::Limit {
                limit: Limit::Symbols,
                max: 1
            },
            ..
        })
    ));
    let fewer_records = Limits {
        symbols: 1,
        records: 2,
        ..Limits::default()
    };
    assert!(matches!(
        decode_as(Format::ChromeTrace, doc.as_bytes(), fewer_records),
        Err(ImportError::Build {
            error: BuildError::Limit {
                limit: Limit::Records,
                max: 2
            },
            ..
        })
    ));
}

#[test]
fn trace_tracks_follow_processes_and_threads_and_say_whose_they_are() {
    let p = read(
        r#"[{"ph":"I","pid":10,"tid":1,"ts":5},{"ph":"I","pid":2,"tid":10,"ts":5},
            {"ph":"I","pid":2,"tid":9,"ts":5},{"ph":"I","pid":-1,"tid":3,"ts":5},
            {"ph":"I","pid":2,"tid":-4,"ts":5},{"ph":"I","ts":5},
            {"ph":"M","name":"process_name","pid":2,"args":{"name":"GPU"}},
            {"ph":"X","name":"CpuProfile","pid":2,"tid":9,"ts":1,"args":{"data":{"cpuProfile":{
              "nodes":[{"id":1,"callFrame":{"functionName":"f"}}],"samples":[1],"timeDeltas":[0]}}}},
            {"ph":"P","name":"Profile","pid":2,"tid":10,"id":7,"ts":2},
            {"ph":"P","name":"ProfileChunk","pid":2,"id":7,"ts":2,"args":{"data":{"cpuProfile":{
              "nodes":[{"id":1,"callFrame":{"functionName":"f"},"hitCount":3}]}}}}]"#,
    )
    .unwrap();
    let tracks: Vec<_> = p
        .tracks()
        .iter()
        .map(|t| {
            (
                t.name(),
                t.thread().pid,
                t.thread().tid,
                &*t.thread().process,
            )
        })
        .collect();
    assert_eq!(
        tracks,
        [
            ("Thread 3 · Process -1", None, Some(3), ""),
            ("Thread 0 · Process 0", Some(0), Some(0), ""),
            ("Thread -4 · GPU 2", Some(2), None, "GPU"),
            ("Thread 9 · GPU 2", Some(2), Some(9), "GPU"),
            ("Thread 10 · GPU 2", Some(2), Some(10), "GPU"),
            ("Thread 1 · Process 10", Some(10), Some(1), ""),
            ("Thread 10 · GPU 2 · CPU 7", Some(2), Some(10), "GPU"),
            ("Thread 9 · GPU 2 · CPU", Some(2), Some(9), "GPU"),
        ]
    );
    let kinds: Vec<_> = p.tracks().iter().map(|t| (t.kind(), t.unit())).collect();
    assert_eq!(kinds[..6], [(Kind::Intervals, Unit::Time); 6]);
    assert_eq!(
        kinds[6..],
        [
            (Kind::Aggregate, Unit::Samples),
            (Kind::Points, Unit::Samples)
        ]
    );
    // one clock for all. the earliest tick is the CPU sample.
    assert_eq!(p.origin(), 1000);
    assert_eq!(p.tracks()[0].marks()[0].at, 4000);
    assert_eq!(p.preferred(), None);
}

#[test]
fn trace_the_profile_header_owns_clock_and_thread_across_reordered_chunks() {
    let p = read(CHUNKED).unwrap();
    assert_eq!(
        track_names(&p),
        [
            "Main 1 · Process 7",
            "Main 1 · Process 7 · CPU 0x1",
            "Thread 1 · Process 8 · CPU 0x1"
        ]
    );
    assert_eq!(p.origin(), 100_000);
    let [task, cpu, other] = p.tracks() else {
        panic!()
    };
    assert_eq!(rows(&p, task), [(0, 100_000, vec!["task"])]);
    assert_eq!(
        (cpu.kind(), cpu.unit(), cpu.total()),
        (Kind::Points, Unit::Samples, 3)
    );
    assert_eq!(
        rows(&p, cpu),
        [
            (12_000, 1, vec!["frame"]),
            (18_000, 1, vec!["frame", "draw"]),
            (20_000, 1, vec!["frame", "draw"]),
        ]
    );
    assert_eq!(rows(&p, other), [(31_000, 1, vec!["worker"])]);
    assert_eq!((other.thread().pid, other.thread().tid), (Some(8), Some(1)));
    quiet(&p);
}

#[test]
fn trace_ids_are_told_apart_by_their_raw_text() {
    let profile = |id: &str, name: &str| {
        format!(
            r#"{{"ph":"P","name":"Profile","id":{id},"ts":1}},
               {{"ph":"P","name":"ProfileChunk","id":{id},"ts":1,"args":{{"data":{{
                 "cpuProfile":{{"nodes":[{{"id":1,"callFrame":{{"functionName":"{name}"}}}}],
                 "samples":[1]}},"timeDeltas":[1]}}}}}}"#
        )
    };
    let text = format!(
        "[{},{},{},{},{}]",
        profile("9", "nine"),
        profile("10", "ten"),
        profile("\"10\"", "text"),
        profile("\"a\\u0041\\\"\"", "escaped"),
        profile("18446744073709551615", "largest")
    );
    let p = read(&text).unwrap();
    // by the bytes of the raw text. a quote sorts before a digit.
    assert_eq!(
        track_names(&p),
        [
            "Thread 0 · Process 0 · CPU 10",
            "Thread 0 · Process 0 · CPU aA\"",
            "Thread 0 · Process 0 · CPU 10",
            "Thread 0 · Process 0 · CPU 18446744073709551615",
            "Thread 0 · Process 0 · CPU 9",
        ]
    );
    let leaves: Vec<_> = p.tracks().iter().map(|t| rows(&p, t)[0].2[0]).collect();
    assert_eq!(leaves, ["text", "escaped", "ten", "largest", "nine"]);
    quiet(&p);
    // an event whose id cannot be used is left out.
    let long = format!("\"{}\"", "i".repeat(255));
    for (id, cause) in [
        ("null", "without a ts, dur, id or args that they need (2)"),
        ("-1", "wrong type (2)"),
        ("1.0", "wrong type (2)"),
        ("18446744073709551616", "wrong type (2)"),
        ("true", "wrong type (2)"),
        ("[1]", "wrong type (2)"),
        (&long, "wrong type (2)"),
    ] {
        let text = format!(r#"[{{"ph":"I","ts":1}},{}]"#, profile(id, "f"));
        let p = read(&text).unwrap();
        assert_eq!(p.tracks().len(), 1, "{id}");
        assert!(p.notes()[0].contains(cause), "{id}: {:?}", p.notes());
        assert_eq!(p.notes().len(), 1);
    }
    // 256 bytes of raw text are the most.
    let fits = format!("\"{}\"", "i".repeat(254));
    let p = read(&format!("[{}]", profile(&fits, "f"))).unwrap();
    assert!(p.tracks()[0].name().ends_with("iii"));
}

#[test]
fn trace_a_synthetic_cpu_profile_is_not_billed_as_a_duration() {
    let p = read(SINGLE).unwrap();
    let [thread, cpu] = p.tracks() else { panic!() };
    assert_eq!((thread.name(), thread.total()), ("Thread 0 · Process 0", 0));
    assert_eq!(marks(&p, thread), [(0, "record")]);
    assert_eq!(
        (cpu.name(), cpu.kind(), cpu.total()),
        ("Thread 0 · Process 0 · CPU", Kind::Points, 1)
    );
    assert_eq!(rows(&p, cpu), [(32_000, 1, vec!["inner"])]);
    quiet(&p);
    // without its own startTime the event's ts is the start, in every
    // phase that carries a profile.
    for ph in ["P", "X", "I"] {
        let text = SINGLE
            .replace(r#""ph":"X""#, &format!(r#""ph":"{ph}""#))
            .replace(r#""startTime":20,"#, "");
        let p = read(&text).unwrap();
        assert_eq!(
            rows(&p, &p.tracks()[1]),
            [(32_000, 1, vec!["inner"])],
            "{ph}"
        );
    }
    let moved = SINGLE.replace(r#""startTime":20,"#, r#""startTime":5,"#);
    assert_eq!(read(&moved).unwrap().tracks()[1].samples()[0].at, 17_000);
    // the event needs ts and args.
    for event in [
        r#"{"ph":"X","name":"CpuProfile","ts":20,"dur":30}"#,
        r#"{"ph":"I","name":"CpuProfile","args":{"data":{}}}"#,
    ] {
        let p = read(&format!(r#"[{{"ph":"I","ts":0}},{event}]"#)).unwrap();
        assert!(p.notes()[0].contains("need (1)"), "{:?}", p.notes());
    }
    // no samples: an incomplete profile.
    let p = read(r#"[{"ph":"I","ts":0},{"ph":"P","name":"CpuProfile","ts":1,"args":{"data":{}}}]"#)
        .unwrap();
    assert_eq!(p.notes(), ["Skipped incomplete or empty CPU profiles (1)"]);
}

#[test]
fn trace_a_profile_that_cannot_be_read_is_left_out_of_the_trace() {
    let with = |events: &str| read(&format!(r#"[{{"ph":"I","ts":0,"name":"kept"}},{events}]"#));
    let header = r#"{"ph":"P","name":"Profile","id":1,"ts":5}"#;
    let chunk =
        |args: &str| format!(r#"{{"ph":"P","name":"ProfileChunk","id":1,"ts":6,"args":{args}}}"#);
    let node = r#"{"id":1,"callFrame":{"functionName":"f"}}"#;
    let broken = |events: &str, why: &str| {
        let p = with(events).unwrap();
        assert_eq!(track_names(&p), ["Thread 0 · Process 0"], "{events}");
        let expected =
            format!("Skipped CPU profiles that cannot be read (1), the first because: {why}");
        assert_eq!(p.notes(), [expected], "{events}");
    };
    // args must be an object with a data object.
    for (args, column) in [
        ("7", 129),
        ("{}", 129),
        (r#"{"data":null}"#, 129),
        (r#"{"data":[]}"#, 137),
    ] {
        broken(
            &format!("{header},{}", chunk(args)),
            &format!("invalid CPU profile chunk at line 1, column {column}"),
        );
    }
    broken(
        &format!("{header},{}", chunk(r#"{"data":{"cpuProfile":[]}}"#)),
        "invalid CPU profile chunk at line 1, column 151",
    );
    // the profile's own rules.
    broken(
        &format!(
            "{header},{}",
            chunk(&format!(
                r#"{{"data":{{"cpuProfile":{{"nodes":[{node}],"samples":[2]}}}}}}"#
            ))
        ),
        "a CPU profile sample or link names a node that is not in the profile",
    );
    broken(
        &format!(
            "{header},{}",
            chunk(&format!(
                r#"{{"data":{{"cpuProfile":{{"nodes":[{node}],"samples":[1]}},"timeDeltas":[]}}}}"#
            ))
        ),
        "CPU timeDeltas do not match samples: there must be one per sample",
    );
    // chunks agree on whether their samples have a time.
    broken(
        &format!(
            "{header},{},{}",
            chunk(&format!(
                r#"{{"data":{{"cpuProfile":{{"nodes":[{node}],"samples":[1]}},"timeDeltas":[1]}}}}"#
            )),
            chunk(r#"{"data":{"cpuProfile":{"samples":[1]}}}"#)
        ),
        "CPU timeDeltas do not match samples: there must be one per sample",
    );
    // two headers for one profile.
    broken(
        &format!(
            "{header},{header},{}",
            chunk(&format!(
                r#"{{"data":{{"cpuProfile":{{"nodes":[{node}],"samples":[1]}},"timeDeltas":[1]}}}}"#
            ))
        ),
        "two Profile events have the same pid and id",
    );
    // a single event.
    broken(
        r#"{"ph":"I","name":"CpuProfile","ts":1,"args":{"data":{"cpuProfile":{"endTime":"x"}}}}"#,
        "a CPU profile startTime or endTime is negative, not a number or too large",
    );
    // without a header the chunks are not read at all.
    let p = with(&chunk("7")).unwrap();
    assert_eq!(p.notes(), ["Skipped incomplete or empty CPU profiles (1)"]);
    // a header alone, and chunks that hold nothing.
    let p = with(&format!("{header},{}", chunk(r#"{"data":{}}"#))).unwrap();
    assert_eq!(p.notes(), ["Skipped incomplete or empty CPU profiles (1)"]);
    // a chunk needs args, a header and a chunk need ts.
    let p = with(&format!(
        r#"{header},{{"ph":"P","name":"ProfileChunk","id":1,"ts":6}},
           {{"ph":"P","name":"ProfileChunk","id":1,"args":{{}}}},
           {{"ph":"P","name":"Profile","id":2}}"#
    ))
    .unwrap();
    assert_eq!(
        p.notes(),
        [
            "Skipped events without a ts, dur, id or args that they need (3), the first at \
             line 1, column 76",
            "Skipped incomplete or empty CPU profiles (1)"
        ]
    );
    // what the model refuses still ends the import.
    let limits = Limits {
        symbols: 1,
        ..Limits::default()
    };
    let text = CHUNKED.as_bytes();
    let error = decode_as(Format::ChromeTrace, text, limits).unwrap_err();
    assert_eq!(
        error.to_string(),
        "chrome-trace: the recording exceeds 1 symbols"
    );
}

#[test]
fn cpuprofile_a_chunk_whose_clock_precedes_its_header() {
    let trace = |ts: &str| {
        format!(
            r#"[{{"ph":"I","ts":0,"name":"kept"}},
                {{"ph":"P","name":"Profile","id":1,"ts":{ts}}},
                {{"ph":"P","name":"ProfileChunk","id":1,"ts":9,"args":{{"data":{{"cpuProfile":{{
                  "nodes":[{{"id":1,"callFrame":{{"functionName":"f"}}}}],"samples":[1,1]}},
                  "timeDeltas":[-2,5]}}}}}}]"#
        )
    };
    // the sample has a time, before the header: it is kept and counted.
    let p = read(&trace("10")).unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[1]),
        [(8000, 1, vec!["f"]), (13_000, 1, vec!["f"])]
    );
    assert_eq!(
        p.notes(),
        ["CPU samples before startTime or after endTime (1). They are kept at their own times"]
    );
    // no time can be given to a sample before the clock starts.
    let p = read(&trace("0.001")).unwrap();
    assert_eq!(p.tracks().len(), 1);
    assert_eq!(
        p.notes(),
        [
            "Skipped CPU profiles that cannot be read (1), the first because: a CPU sample \
             falls outside the clock range that can be held"
        ]
    );
}

#[test]
fn trace_budgets_for_names_threads_and_profiles() {
    // 16,384 names: threads and processes together.
    let mut text = String::from(r#"[{"ph":"I","ts":0}"#);
    for n in 0..8192 {
        write!(
            text,
            r#",{{"ph":"M","name":"thread_name","tid":{n},"args":{{"name":"t"}}}}
               ,{{"ph":"M","name":"process_name","pid":{n},"args":{{"name":"p"}}}}"#
        )
        .unwrap();
    }
    // renaming needs no room.
    let renamed = r#",{"ph":"M","name":"process_name","args":{"name":"again"}}]"#;
    let p = read(&format!("{text}{renamed}")).unwrap();
    assert_eq!(track_names(&p), ["t 0 · again 0"]);
    let more = r#",{"ph":"M","name":"thread_name","tid":-1,"args":{"name":"t"}}]"#;
    assert_eq!(
        flaw(&format!("{text}{more}")),
        "more than 16384 named threads and processes"
    );
    // 4,096 bytes in a name.
    let named = |bytes: usize| {
        format!(
            r#"[{{"ph":"I","ts":0}},{{"ph":"M","name":"thread_name","args":{{"name":"{}"}}}}]"#,
            "n".repeat(bytes)
        )
    };
    assert_eq!(
        read(&named(4096)).unwrap().tracks()[0].name().len(),
        4096 + 15
    );
    assert_eq!(
        flaw(&named(4097)),
        "a thread or process name is longer than 4096 bytes"
    );
    // 16,384 threads and CPU profiles together.
    let mut text = String::from("[");
    for n in 0..16_382 {
        write!(text, r#"{{"ph":"E","ts":0,"tid":{n}}},"#).unwrap();
    }
    text.push_str(r#"{"ph":"P","name":"ProfileChunk","id":1,"ts":0,"args":{}},"#);
    text.push_str(r#"{"ph":"P","name":"CpuProfile","ts":0,"args":{}},"#);
    // what is there already needs no room.
    text.push_str(r#"{"ph":"I","ts":0,"tid":5},{"ph":"P","name":"Profile","id":1,"ts":0}"#);
    assert_eq!(read(&format!("{text}]")).unwrap().tracks().len(), 1);
    for more in [
        r#"{"ph":"I","ts":0,"tid":-1}"#,
        r#"{"ph":"P","name":"Profile","id":2,"ts":0}"#,
        r#"{"ph":"P","name":"ProfileChunk","id":"1","ts":0,"args":{}}"#,
        r#"{"ph":"I","name":"CpuProfile","ts":0,"args":{}}"#,
    ] {
        assert_eq!(
            flaw(&format!("{text},{more}]")),
            "more than 16384 threads and CPU profiles",
            "{more}"
        );
    }
}

#[test]
fn trace_the_limits_of_the_model_apply() {
    // the model: tracks, here fewer than the threads allowed.
    let mut text = String::from("[");
    for n in 0..8193 {
        write!(text, r#"{{"ph":"I","ts":0,"tid":{n}}},"#).unwrap();
    }
    let error = read(&format!("{text}{{}}]")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "chrome-trace: the recording exceeds 8192 tracks"
    );
    // the model: nesting.
    let nested = |depth: usize| {
        let mut text = String::from("[");
        for n in 0..depth {
            write!(text, r#"{{"ph":"B","ts":{n},"name":"f"}},"#).unwrap();
        }
        for n in 0..depth {
            write!(text, r#"{{"ph":"E","ts":{}}},"#, depth + n).unwrap();
        }
        read(&format!("{text}{{\"ph\":\"M\"}}]"))
    };
    let p = nested(1024).unwrap();
    assert_eq!(p.tracks()[0].total(), 2_047_000);
    assert_eq!(p.depth(p.tracks()[0].samples()[1023].path), 1024);
    assert!(matches!(
        nested(1025),
        Err(ImportError::Build {
            error: BuildError::Limit {
                limit: Limit::Depth,
                max: 1024
            },
            ..
        })
    ));
    // the model: samples and marks, and the bytes of one name.
    let limits = Limits {
        records: 4,
        ..Limits::default()
    };
    let error = decode_as(Format::ChromeTrace, NESTED.as_bytes(), limits).unwrap_err();
    assert_eq!(
        error.to_string(),
        "chrome-trace: the recording exceeds 4 samples and marks"
    );
    let long = format!(r#"[{{"ph":"I","ts":0,"name":"{}"}}]"#, "n".repeat(65_537));
    assert!(matches!(
        read(&long),
        Err(ImportError::Build {
            error: BuildError::Limit {
                limit: Limit::LabelBytes,
                ..
            },
            ..
        })
    ));
}

#[test]
fn spans_merge_nested_durations_per_thread_without_billing_children_twice() {
    let p = read(NESTED).unwrap();
    quiet(&p);
    assert_eq!(p.origin(), 100_000);
    let [main, other] = p.tracks() else { panic!() };
    assert_eq!(
        (main.name(), main.kind(), main.unit(), main.total()),
        ("Main 2 · Renderer 1", Kind::Intervals, Unit::Time, 10_000)
    );
    assert_eq!(
        rows(&p, main),
        [
            (0, 2000, vec!["frame"]),
            (2000, 2000, vec!["frame", "draw"]),
            (4000, 3000, vec!["frame", "draw", "paint"]),
            (7000, 2000, vec!["frame", "draw"]),
            (9000, 1000, vec!["frame"]),
        ]
    );
    let paint = p.leaf(main.samples()[2].path).unwrap();
    assert_eq!(&*p.symbol(paint).module, "ui");
    assert_eq!(
        (
            main.thread().pid,
            main.thread().tid,
            &*main.thread().process
        ),
        (Some(1), Some(2), "Renderer")
    );
    assert_eq!(other.name(), "Thread 2 · Process 2");
    assert_eq!(rows(&p, other), [(3000, 1000, vec!["other"])]);
}

#[test]
fn spans_touching_spans_gaps_and_recursion() {
    let p = read(
        r#"[{"ph":"X","ts":0,"dur":10,"name":"a"},
            {"ph":"X","ts":0,"dur":4,"name":"a"},
            {"ph":"X","ts":4,"dur":6,"name":"b"},
            {"ph":"X","ts":10,"dur":2,"name":"c"},
            {"ph":"X","ts":20,"dur":2,"name":"a"},
            {"ph":"X","ts":21,"dur":1,"name":"a"}]"#,
    )
    .unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        rows(&p, t),
        [
            // the longer one is the parent, of itself too.
            (0, 4000, vec!["a", "a"]),
            // `b` starts where the inner `a` ends and ends with its
            // parent, which still makes it a child. the parent has no
            // time of its own.
            (4000, 6000, vec!["a", "b"]),
            // `c` starts where `a` ends and is a root.
            (10_000, 2000, vec!["c"]),
            // nothing between 12 and 20.
            (20_000, 1000, vec!["a"]),
            (21_000, 1000, vec!["a", "a"]),
        ]
    );
    assert_eq!(t.total(), 14_000);
    quiet(&p);
    assert_eq!(p.symbols().len(), 3);
}

#[test]
fn spans_equal_boundaries_open_in_file_order_and_crossings_use_separate_tracks() {
    let p = read(CROSSING).unwrap();
    assert_eq!(p.origin(), 1000);
    let [main, overlap] = p.tracks() else {
        panic!()
    };
    assert_eq!(
        (main.name(), overlap.name()),
        ("Thread 0 · Process 0", "Thread 0 · Process 0 · overlap 1")
    );
    assert_eq!(
        rows(&p, main),
        [
            (0, 10_000, vec!["outer", "inner"]),
            (29_000, 5000, vec!["later"])
        ]
    );
    assert_eq!(
        rows(&p, overlap),
        [
            (4000, 7000, vec!["crossing"]),
            (11_000, 1000, vec!["crossing", "child"]),
            (12_000, 2000, vec!["crossing"]),
        ]
    );
    assert_eq!((main.total(), overlap.total()), (15_000, 10_000));
    assert_eq!(
        (overlap.kind(), overlap.unit()),
        (Kind::Intervals, Unit::Time)
    );
    assert_eq!(overlap.thread(), main.thread());
    // the note says that the two tracks count some time twice.
    let [note] = p.notes() else { panic!() };
    assert!(note.starts_with("Additional tracks for crossing durations (1). "));
    assert!(note.contains("can add up to more than its time"));
    // the lowest free track takes a span that nests nowhere,
    // and overlap tracks are numbered as they are made.
    let p = read(
        r#"[{"ph":"X","ts":0,"dur":10,"name":"a"},{"ph":"X","ts":1,"dur":10,"name":"b"},
            {"ph":"X","ts":2,"dur":10,"name":"c"},{"ph":"X","ts":10,"dur":1,"name":"d"},
            {"ph":"X","ts":10.5,"dur":1,"name":"e"},{"ph":"X","ts":3,"dur":1,"name":"f"}]"#,
    )
    .unwrap();
    assert_eq!(
        track_names(&p),
        [
            "Thread 0 · Process 0",
            "Thread 0 · Process 0 · overlap 1",
            "Thread 0 · Process 0 · overlap 2"
        ]
    );
    let paths = |t: usize| {
        let t = &p.tracks()[t];
        rows(&p, t)
            .into_iter()
            .map(|r| r.2.join(">"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    // `f` fits all three and takes the one whose open span ends first.
    assert_eq!(paths(0), "a a>f a");
    // `d` fits `b` and `c`: `b` ends first, at the same tick as `d`.
    // `e` crosses both and fits `c`.
    assert_eq!(paths(1), "b b>d");
    assert_eq!(paths(2), "c c>e c");
    assert!(p.notes()[0].starts_with("Additional tracks for crossing durations (2)"));
}

#[test]
fn spans_every_duration_survives_partition_into_exclusive_intervals() {
    let mut text = String::from("[");
    for id in 0..128u64 {
        let (ts, dur) = (id * 19 % 41, id * 7 % 23 + 1);
        write!(
            text,
            r#"{{"ph":"X","name":"e{id}","ts":{ts},"dur":{dur}}},"#
        )
        .unwrap();
    }
    let p = read(&format!("{text}{{\"ph\":\"M\"}}]")).unwrap();
    let mut sums = vec![0u64; p.symbols().len()];
    for t in p.tracks() {
        assert_eq!(t.kind(), Kind::Intervals);
        for s in t.samples() {
            for symbol in p.callers(s.path) {
                sums[symbol.index()] += s.weight;
            }
        }
    }
    for id in 0..128u64 {
        let name = format!("e{id}");
        let symbol = p.symbols().iter().position(|s| *s.name == name).unwrap();
        assert_eq!(sums[symbol], (id * 7 % 23 + 1) * 1000, "{name}");
    }
    let overlaps = p.tracks().len() - 1;
    assert!(p.notes()[0].starts_with(&format!(
        "Additional tracks for crossing durations ({overlaps})"
    )));
}

#[test]
fn spans_many_spans_and_many_crossings_stay_fast() {
    // every span crosses every other: one track each.
    let crossing = |count: u64| {
        let mut text = String::from("[");
        for n in 0..count {
            write!(text, r#"{{"ph":"X","ts":{n},"dur":{count}}},"#).unwrap();
        }
        read(&format!("{text}{{\"ph\":\"M\"}}]"))
    };
    let p = crossing(8192).unwrap();
    assert_eq!(p.tracks().len(), 8192);
    assert!(p.tracks().iter().all(|t| t.total() == 8_192_000));
    assert_eq!(
        p.tracks()[8191].name(),
        "Thread 0 · Process 0 · overlap 8191"
    );
    assert!(p.notes()[0].starts_with("Additional tracks for crossing durations (8191)"));
    let error = crossing(8193).unwrap_err();
    assert_eq!(
        error.to_string(),
        "chrome-trace: the recording exceeds 8192 tracks"
    );
    // a long run of nested and adjacent spans on a few threads.
    let mut text = String::from("[");
    for n in 0..60_000u64 {
        let (tid, ts) = (n % 3, n / 3 * 10);
        write!(
            text,
            r#"{{"ph":"X","tid":{tid},"ts":{ts},"dur":10,"name":"outer"}},
               {{"ph":"B","tid":{tid},"ts":{},"name":"inner"}},
               {{"ph":"E","tid":{tid},"ts":{}}},"#,
            ts + 2,
            ts + 7
        )
        .unwrap();
    }
    let p = read(&format!("{text}{{\"ph\":\"M\"}}]")).unwrap();
    assert_eq!(p.tracks().len(), 3);
    for t in p.tracks() {
        assert_eq!((t.samples().len(), t.total()), (60_000, 200_000_000));
    }
    quiet(&p);
}

#[test]
fn an_event_array_may_stop_without_its_bracket() {
    let note = "The event array has no closing bracket: the trace may be cut short";
    let events = r#"[{"ph":"I","ts":1,"name":"a"},{"ph":"X","ts":2,"dur":1,"name":"b"}"#;
    for tail in ["", ",", " ,\n", "\n\t ", ", \r\n"] {
        let p = read(&format!("{events}{tail}")).unwrap();
        assert_eq!(p.notes(), [note], "{tail:?}");
        assert_eq!(p.tracks()[0].total(), 1000);
        assert_eq!(p.tracks()[0].marks().len(), 1);
        // through detection as well.
        let p = decode(
            "x.json",
            format!("{events}{tail}").as_bytes(),
            &Options::default(),
        );
        assert_eq!(p.unwrap().notes(), [note], "{tail:?}");
    }
    quiet(&read(&format!("{events}]")).unwrap());
    // nothing but the bracket.
    assert_eq!(
        flaw("["),
        format!("nothing in the trace can be used. {note}")
    );
    // a cut inside an event, or anything else after a comma, is an error.
    for text in [
        format!("{events},{{"),
        format!("{events},{{\"ph\":\"I\""),
        format!("{events},,"),
        format!("{events} 7"),
        format!("{events}}}"),
        r#"[{"ph":"I","ts":1,"name":"a"#.to_owned(),
    ] {
        assert!(
            flaw(&text).starts_with("invalid Chrome trace events at line 1, column "),
            "{text}"
        );
    }
    // an object must be complete.
    for text in [
        format!(r#"{{"traceEvents":{events}"#),
        format!(r#"{{"traceEvents":{events},"#),
        format!(r#"{{"traceEvents":{events}}}"#),
        format!(r#"{{"traceEvents":{events}]"#),
    ] {
        assert!(
            flaw(&text).starts_with("invalid Chrome trace events at line 1, column "),
            "{text}"
        );
    }
}

#[test]
fn nesting_is_bounded_in_members_that_are_skipped() {
    let event = r#"{"ph":"I","ts":1}"#;
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    // an event of an array stands at depth 1, and its members at 2.
    let array = |depth| format!(r#"[{{"args":{},"ph":"I","ts":1}}]"#, nested(depth));
    assert_eq!(read(&array(126)).unwrap().tracks()[0].marks().len(), 1);
    assert!(flaw(&array(127)).starts_with("invalid Chrome trace events at line 1, column 136"));
    let object = |depth| format!(r#"{{"x":{},"traceEvents":[{event}]}}"#, nested(depth));
    assert_eq!(read(&object(127)).unwrap().tracks()[0].marks().len(), 1);
    assert!(flaw(&object(128)).starts_with("invalid Chrome trace events at line 1, column 133"));
    // millions of brackets are refused at once, without using the stack.
    let deep = format!(r#"{{"x":{}"#, "[".repeat(3_000_000));
    assert!(flaw(&deep).starts_with("invalid Chrome trace events"));
    let deep = format!(r#"[{{"ph":"C","args":{}"#, "[{\"a\":".repeat(1_000_000));
    assert!(flaw(&deep).starts_with("invalid Chrome trace events"));
}

#[test]
fn messages_and_notes_hold_no_text_of_the_input() {
    let secret = "s3cret".repeat(20_000);
    let texts = [
        format!(r#"[{{"ph":"{secret}","ts":1,"name":"{secret}"}}]"#),
        format!(r#"[{{"ph":"I","ts":"{secret}","name":"{secret}","cat":"{secret}"}}]"#),
        format!(r#"[{{"ph":"I","ts":1,"pid":"{secret}","tid":"{secret}"}}]"#),
        format!(r#"[{{"ph":"X","ts":1,"dur":"{secret}"}}]"#),
        format!(r#"[{{"ph":"C","name":"{secret}","{secret}":1}}]"#),
        format!(r#"[{{"ph":"I","ts":1,"name":"{secret}"}} {secret}]"#),
        format!(r#"[{{"ph":"M","name":"thread_name","args":{{"name":"{secret}"}}}}]"#),
        format!(r#"[{{"ph":"M","name":"thread_name","args":"{secret}"}},{{"ph":"C"}}]"#),
        format!(r#"[{{"ph":"P","name":"Profile","id":"{secret}","ts":1}}]"#),
        format!(r#"[{{"ph":"P","name":"ProfileChunk","id":"{secret}","ts":1,"args":{{}}}}]"#),
        format!(
            r#"[{{"ph":"P","name":"Profile","id":"1","ts":1}},
                {{"ph":"P","name":"ProfileChunk","id":"1","ts":1,"args":{{"data":{{
                "cpuProfile":{{"nodes":[{{"id":1,"callFrame":{{"functionName":"{secret}",
                "url":"{secret}"}}}}],"samples":["{secret}"]}}}}}}}}]"#
        ),
        format!(r#"[{{"ph":"I","name":"CpuProfile","ts":1,"args":{{"data":"{secret}"}}}}]"#),
        format!(r#"{{"{secret}":1}}"#),
        format!(r#"{{"traceEvents":"{secret}"}}"#),
        format!(r#"{{"traceEvents":[{{"ph":"I","ts":1,"name":"{secret}"}}],"x":{secret}}}"#),
        format!(r#"["{secret}"]"#),
    ];
    for text in &texts {
        let message = read(text).unwrap_err().to_string();
        assert!(!message.contains("s3cret"), "{message}");
        assert!(message.len() < 400, "{message}");
    }
    // a trace that is read keeps its names, but its notes hold none.
    let p = read(&format!(
        r#"[{{"ph":"I","ts":1,"name":"{long}","cat":"{long}"}},
            {{"ph":"M","name":"thread_name","args":{{"name":"{}"}}}},
            {{"ph":"I","ts":1,"pid":"{long}"}},{{"ph":"{long}"}},{{"ph":"I","ts":"{long}"}},
            {{"ph":"B","ts":1,"name":"{long}"}},{{"ph":"c","name":"{long}"}},
            {{"ph":"X","ts":1,"dur":9,"name":"{long}"}},{{"ph":"X","ts":2,"dur":9}},
            {{"ph":"P","name":"ProfileChunk","id":"{}","ts":1,"args":{{}}}},
            {{"ph":"I","name":"CpuProfile","ts":1,"args":{{"data":"{long}"}}}}]"#,
        &secret[..600],
        &secret[..240],
        long = &secret[..6000],
    ))
    .unwrap();
    assert_eq!(p.notes().len(), 7);
    for note in p.notes() {
        assert!(!note.contains("s3cret"), "{note}");
        assert!(note.len() < 300, "{note}");
    }
}

/// A fixed-seed generator: the same mutations on every run.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }
}

#[test]
fn robustness_cut_and_mutated_traces_end_in_a_profile_or_an_error() {
    let started = std::time::Instant::now();
    let read = |bytes: &[u8]| decode_as(Format::ChromeTrace, bytes, Limits::default()).is_ok();
    let mut random = Xorshift(0x9e37_79b9_7f4a_7c15);
    let (mut accepted, mut refused) = (0, 0);
    for text in [NESTED, CROSSING, MARKS, CHUNKED, SINGLE, ODD] {
        assert!(read(text.as_bytes()));
        for cut in 0..text.len() {
            // a cut inside a character is not text, and still no panic.
            let ok = read(&text.as_bytes()[..cut]);
            accepted += usize::from(ok);
            refused += usize::from(!ok);
        }
        let mut bytes = text.as_bytes().to_vec();
        for _ in 0..2000 {
            let at = random.below(bytes.len());
            let before = bytes[at];
            // half of the bytes come from the text itself, so that
            // brackets, quotes and digits move around.
            bytes[at] = if random.next() & 1 == 0 {
                text.as_bytes()[random.below(text.len())]
            } else {
                random.next().to_le_bytes()[0]
            };
            let ok = read(&bytes);
            accepted += usize::from(ok);
            refused += usize::from(!ok);
            bytes[at] = before;
        }
    }
    // both happen: a mutation inside a name changes nothing that matters.
    assert!(accepted > 1000 && refused > 1000, "{accepted} {refused}");
    assert!(started.elapsed().as_secs() < 60);
}

const DRAW_ARGS: &str = r#"{"target_ns":17000000,"interval_ns":16666667,"serial":1,"presented_ns":18000000,"skipped":false,"dropped":false}"#;

#[test]
fn toolkit_dispatch_rows_share_the_clock_and_render_and_preserve_missing_feedback() {
    let p = read(&format!(r#"[
        {{"ph":"i","ts":1000,"pid":1,"tid":1,"name":"Clock dispatch","args":{DRAW_ARGS}}},
        {{"ph":"X","ts":1100,"dur":200,"pid":1,"tid":2,"name":"render"}},
        {{"ph":"X","ts":1200,"dur":200,"pid":1,"tid":1,"name":"render"}},
        {{"ph":"I","ts":3000,"pid":1,"tid":1,"name":"Clock dispatch","args":{{"target_ns":0,"interval_ns":0,"serial":2,"presented_ns":null,"skipped":false,"dropped":false,"cause":"wake","next":null,"repeats":true}}}}
    ]"#)).unwrap();
    let [a, b] = p.draws() else {
        panic!("two draws")
    };
    assert_eq!(p.origin(), 1_000_000);
    assert_eq!(
        (a.dispatch, a.target, a.presented, a.render_end),
        (0, 16_000_000, Some(17_000_000), Some(400_000))
    );
    assert_eq!((a.next, a.repeats), (None, None));
    assert_eq!(
        (b.dispatch, b.target, b.presented, b.next, b.repeats),
        (2_000_000, -1_000_000, None, Some(false), Some(true))
    );
    quiet(&p);
}

#[test]
fn a_mixed_or_malformed_dispatch_omits_the_entire_table_not_the_cpu_marks() {
    let bare = read(r#"[{"ph":"i","ts":1,"name":"Clock dispatch"}]"#).unwrap();
    assert_eq!(bare.draws(), []);
    quiet(&bare);
    for bad in [
        r#"{"ph":"i","ts":2,"name":"Clock dispatch","args":{"target_ns":1,"serial":1,"presented_ns":null,"skipped":false,"dropped":false}}"#.to_owned(),
        format!(r#"{{"ph":"i","ts":2,"tid":2,"name":"Clock dispatch","args":{DRAW_ARGS}}}"#),
        format!(r#"{{"ph":"i","ts":"bad","name":"Clock dispatch","args":{DRAW_ARGS}}}"#),
        r#"{"ph":"i","ts":2,"name":"Clock dispatch","args":{"target_ns":1,"target_ns":2,"interval_ns":10,"serial":1,"presented_ns":10,"skipped":false,"dropped":false}}"#.to_owned(),
        r#"{"ph":"i","ts":2,"name":"Clock dispatch","args":{"target_ns":1,"interval_ns":10,"serial":1,"presented_ns":10,"skipped":"false","dropped":false}}"#.to_owned(),
    ] {
        let p = read(&format!(r#"[{{"ph":"i","ts":1,"name":"Clock dispatch","args":{DRAW_ARGS}}},{bad}]"#)).unwrap();
        assert_eq!(p.draws(), [], "{bad}");
        assert!(p.notes().iter().any(|n| n.contains("Skipped the presentation table")), "{bad}: {:?}", p.notes());
        assert!(!p.tracks().is_empty(), "ordinary Chrome marks survive");
    }
}

#[test]
fn go_log_task_identity_is_exact_optional_and_kept_with_ordered_marks() {
    let p = read(r#"[
        {"ph":"i","ts":2,"pid":1,"tid":7,"name":"max","cat":"go.log","args":{"task_id":18446744073709551615}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"zero","cat":"go.log","args":{"task_id":0}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"large","cat":"go.log","args":{"task_id":9007199254740993}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"dup","cat":"go.log","args":{"task_id":1,"task_id":1}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"extra","cat":"go.log","args":{"task_id":7,"other":{"x":1}}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"reordered","cat":"go.log","args": { "other":1, "task_id" : 8 }},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"escaped-key","cat":"go.log","args":{"\u0074ask_id":9}},

        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"string","cat":"go.log","args":{"task_id":"1"}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"negative","cat":"go.log","args":{"task_id":-1}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"overflow","cat":"go.log","args":{"task_id":18446744073709551616}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"other","cat":"other","args":{"task_id":17}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"decimal","cat":"go.log","args":{"task_id":1.0}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"exponent","cat":"go.log","args":{"task_id":1e0}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"different-dup","cat":"go.log","args":{"task_id":1,"task_id":2}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"null","cat":"go.log","args":{"task_id":null}},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"no-args","cat":"go.log"},
        {"ph":"i","ts":1,"pid":1,"tid":7,"name":"array","cat":"go.log","args":[{"task_id":7}]},
        {"ph":"X","ts":1,"dur":0,"pid":1,"tid":7,"name":"zero-span","cat":"go.log","args":{"task_id":18}},
        {"ph":"B","ts":1,"pid":1,"tid":7,"name":"zero-pair","cat":"go.log","args":{"task_id":19}},
        {"ph":"E","ts":1,"pid":1,"tid":7}
    ]"#).unwrap();
    let rows: Vec<_> = p.tracks()[0]
        .marks()
        .iter()
        .map(|m| {
            (
                m.at,
                p.symbol(m.label).name.as_ref(),
                p.go_mark_task_id(m).copied(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (0, "zero", Some(0)),
            (0, "large", Some(9_007_199_254_740_993)),
            (0, "dup", None),
            (0, "extra", Some(7)),
            (0, "reordered", Some(8)),
            (0, "escaped-key", Some(9)),
            (0, "string", None),
            (0, "negative", None),
            (0, "overflow", None),
            (0, "other", None),
            (0, "decimal", None),
            (0, "exponent", None),
            (0, "different-dup", None),
            (0, "null", None),
            (0, "no-args", None),
            (0, "array", None),
            (0, "zero-span", None),
            (0, "zero-pair", None),
            (1000, "max", Some(u64::MAX)),
        ]
    );
    quiet(&p);
}

#[test]
fn go_log_mark_does_not_poison_a_toolkit_dispatch_table() {
    let p = read(&format!(r#"[
        {{"ph":"i","ts":1000,"pid":1,"tid":1,"name":"Clock dispatch","args":{DRAW_ARGS}}},
        {{"ph":"i","ts":1200,"pid":1,"tid":1,"name":"phase=work dispatch","cat":"go.log","s":"t","args":{{"task_id":13}}}},
        {{"ph":"X","ts":1300,"dur":100,"pid":1,"tid":1,"name":"draw"}}
    ]"#)).unwrap();
    assert_eq!(p.draws().len(), 1);
    assert_eq!(
        marks(&p, &p.tracks()[0]),
        [(0, "Clock dispatch"), (200_000, "phase=work dispatch")]
    );
    assert_eq!(
        p.tracks()[0]
            .samples()
            .iter()
            .map(|s| s.weight)
            .sum::<u64>(),
        100_000
    );
    quiet(&p);
}

#[test]
fn a_dispatch_table_spends_the_model_record_budget_and_non_toolkit_events_do_not() {
    let one = format!(r#"[{{"ph":"i","ts":1,"name":"Clock dispatch","args":{DRAW_ARGS}}}]"#);
    let limits = Limits {
        records: 1,
        ..Limits::default()
    };
    assert!(decode_as(Format::ChromeTrace, one.as_bytes(), limits).is_err());
    let ordinary = read(&format!(
        r#"[{{"ph":"i","ts":1,"name":"ordinary mark","args":{DRAW_ARGS}}}]"#
    ))
    .unwrap();
    assert_eq!(ordinary.draws(), []);
    quiet(&ordinary);
    let p = decode_as(
        Format::ChromeTrace,
        br#"[{"ph":"i","ts":1,"name":"ordinary mark"}]"#,
        limits,
    )
    .unwrap();
    assert_eq!(p.draws(), []);
}

#[test]
fn contradictory_feedback_or_reversed_dispatch_order_cannot_make_a_verdict() {
    for args in [
        DRAW_ARGS.replace("\"dropped\":false", "\"dropped\":true"),
        DRAW_ARGS.replace("\"skipped\":false", "\"skipped\":true"),
        DRAW_ARGS.replace("\"serial\":1", "\"serial\":null"),
        DRAW_ARGS.replace("\"presented_ns\":18000000", "\"presented_ns\":0"),
    ] {
        let p = read(&format!(
            r#"[{{"ph":"i","ts":1,"name":"Clock dispatch","args":{args}}}]"#
        ))
        .unwrap();
        assert_eq!(p.draws(), []);
        assert!(
            p.notes()
                .iter()
                .any(|n| n.contains("Skipped the presentation table"))
        );
    }
    let p = read(&format!(
        r#"[
        {{"ph":"i","ts":2,"name":"Clock dispatch","args":{DRAW_ARGS}}},
        {{"ph":"i","ts":1,"name":"Clock dispatch","args":{DRAW_ARGS}}}
    ]"#
    ))
    .unwrap();
    assert_eq!(p.draws(), []);
    assert!(p.notes().iter().any(|n| n.contains("reordered")));
}

#[test]
fn multi_window_diagnostics_share_the_record_budget_and_reject_missing_anchor() {
    let doc = r#"{"traceEvents":[
        {"name":"ev_ui.multi_window","ph":"M","pid":1,"tid":1,"args":{"version":1,"clock":"shared_monotonic","origin_ns":1,"incomplete":false,"windows":[{"window_id":1,"draws":1,"overflow":0,"evicted":0,"incomplete":false},{"window_id":2,"draws":0,"overflow":0,"evicted":0,"incomplete":false}]}},
        {"name":"ev_ui.multi_capture","ph":"i","pid":1,"tid":1,"ts":0},
        {"name":"ev_ui.multi_frame","ph":"i","pid":1,"tid":1,"ts":0,"args":{"window_id":1,"frame_seq":1,"kind":"Clock","target_ns":0,"interval_ns":10,"serial":1,"presented_ns":null,"skipped":false,"dropped":false,"repeats":false,"cause":null,"next":null,"build_begin_ns":0,"render_end_ns":1}}
    ]}"#;
    let next = |document: &str| {
        read(document)
            .unwrap()
            .multi_presentation()
            .unwrap()
            .windows[0]
            .draws[0]
            .next
    };
    assert_eq!(next(doc), Some(false)); // a paired work hull proves finish
    assert_eq!(
        next(&doc.replace(r#""next":null"#, r#""next":"request""#)),
        Some(true)
    );
    let unknown = doc.replace(
        r#""build_begin_ns":0,"render_end_ns":1"#,
        r#""build_begin_ns":null,"render_end_ns":null"#,
    );
    assert_eq!(next(&unknown), None);
    assert_eq!(
        next(&unknown.replace(r#""next":null"#, r#""next":"request""#)),
        Some(true)
    );
    // Anchor + frame marker + diagnostic row spend three records.
    let limits = |records| Limits {
        records,
        ..Limits::default()
    };
    assert!(decode_as(Format::ChromeTrace, doc.as_bytes(), limits(3)).is_ok());
    assert!(decode_as(Format::ChromeTrace, doc.as_bytes(), limits(2)).is_err());
    let p = read(&doc.replace("ev_ui.multi_capture", "not an anchor")).unwrap();
    assert!(p.multi_presentation().is_none());
    assert!(
        p.notes()
            .iter()
            .any(|n| n.contains("Skipped the multi-window presentation table"))
    );
}

#[test]
fn writing_mixed_lanes_keeps_each_threads_order_marks_and_overlaps() {
    let p = read(
        r#"[
        {"ph":"I","pid":2,"tid":3,"ts":0,"name":"third"},
        {"ph":"E","pid":2,"tid":2,"ts":7},
        {"ph":"B","pid":2,"tid":1,"ts":4,"name":"a-zero"},
        {"ph":"I","pid":2,"tid":1,"ts":4,"name":"z-instant"},
        {"ph":"X","pid":2,"tid":1,"ts":0,"dur":2,"name":"a"},
        {"ph":"X","pid":2,"tid":1,"ts":1,"dur":2,"name":"crossing"},
        {"ph":"E","pid":2,"tid":1,"ts":4},
        {"ph":"B","pid":2,"tid":1,"ts":6,"name":"unclosed"},
        {"ph":"B","pid":2,"tid":3,"ts":8,"name":"later"},
        {"ph":"I","pid":2,"tid":3,"ts":9,"name":"last"},
        {"ph":"E","pid":2,"tid":3,"ts":10},
        {"ph":"I","pid":1,"tid":9,"ts":0,"name":"marks-only"},
        {"ph":"B","pid":3,"tid":1,"ts":12,"name":"zero-only"},
        {"ph":"E","pid":3,"tid":1,"ts":12}
        ]"#,
    )
    .unwrap();
    assert_eq!(
        track_names(&p),
        [
            "Thread 9 · Process 1",
            "Thread 1 · Process 2",
            "Thread 1 · Process 2 · overlap 1",
            "Thread 3 · Process 2",
            "Thread 1 · Process 3",
        ]
    );
    let [marks_only, first, overlap, third, zero_only] = p.tracks() else {
        panic!()
    };
    assert_eq!(marks(&p, marks_only), [(0, "marks-only")]);
    assert_eq!(marks_only.samples(), []);
    assert_eq!(marks(&p, zero_only), [(12000, "zero-only")]);
    assert_eq!(zero_only.samples(), []);
    assert_eq!(rows(&p, first), [(0, 2000, vec!["a"])]);
    assert_eq!(marks(&p, first), [(4000, "z-instant"), (4000, "a-zero")]);
    assert_eq!(rows(&p, overlap), [(1000, 2000, vec!["crossing"])]);
    assert_eq!(overlap.marks(), []);
    assert_eq!(rows(&p, third), [(8000, 2000, vec!["later"])]);
    assert_eq!(marks(&p, third), [(0, "third"), (9000, "last")]);
    assert_eq!(p.notes().len(), 2);
    assert_eq!(p.notes()[0], "Skipped unpaired B/E events (2)");
    assert!(p.notes()[1].starts_with("Additional tracks for crossing durations (1)."));
}

#[test]
fn trace_first_crossing_promotes_single_row_then_keeps_earliest_end_and_idle_order() {
    let p = read(
        r#"[{"ph":"X","ts":0,"dur":10,"name":"a"},
            {"ph":"X","ts":1,"dur":2,"name":"b"},
            {"ph":"X","ts":4,"dur":2,"name":"c"},
            {"ph":"X","ts":8,"dur":4,"name":"d"},
            {"ph":"X","ts":9,"dur":1,"name":"e"},
            {"ph":"X","ts":10,"dur":2,"name":"f"},
            {"ph":"X","ts":12,"dur":1,"name":"g"}]"#,
    )
    .unwrap();
    let [main, overlap] = p.tracks() else {
        panic!()
    };
    assert_eq!(
        rows(&p, main),
        [
            (0, 1000, vec!["a"]),
            (1000, 2000, vec!["a", "b"]),
            (3000, 1000, vec!["a"]),
            (4000, 2000, vec!["a", "c"]),
            (6000, 3000, vec!["a"]),
            (9000, 1000, vec!["a", "e"]),
            (12000, 1000, vec!["g"])
        ]
    );
    assert_eq!(
        rows(&p, overlap),
        [(8000, 2000, vec!["d"]), (10000, 2000, vec!["d", "f"])]
    );
    assert_eq!(main.total(), 11_000);
    assert_eq!(overlap.total(), 4_000);
    assert_eq!(p.notes().len(), 1);
    assert!(p.notes()[0].starts_with("Additional tracks for crossing durations (1)."));
}

#[test]
fn trace_placement_promotion_preserves_deep_stack_and_row_ties() {
    let check = |spans: &[(&str, u64, u64)], expected: &[&[(&str, u32)]], overlaps: usize| {
        let mut text = String::from("[");
        for (i, &(name, start, end)) in spans.iter().enumerate() {
            if i != 0 {
                text.push(',');
            }
            write!(
                text,
                r#"{{"ph":"X","ts":{start},"dur":{},"name":"{name}"}}"#,
                end - start
            )
            .unwrap();
        }
        text.push(']');
        let p = read(&text).unwrap();
        let actual: Vec<Vec<_>> = p
            .tracks()
            .iter()
            .map(|t| {
                t.spans()
                    .iter()
                    .map(|s| (&*p.symbol(s.symbol).name, s.depth))
                    .collect()
            })
            .collect();
        assert_eq!(actual, expected);
        if overlaps == 0 {
            quiet(&p);
        } else {
            assert_eq!(p.notes().len(), 1);
            assert!(p.notes()[0].starts_with(&format!(
                "Additional tracks for crossing durations ({overlaps})."
            )));
        }
    };
    check(
        &[("a", 0, 20), ("b", 1, 5), ("c", 2, 10), ("d", 6, 8)],
        &[&[("a", 0), ("b", 1)], &[("c", 0), ("d", 1)]],
        1,
    );
    check(
        &[("a", 0, 10), ("b", 1, 3), ("c", 2, 10), ("d", 4, 5)],
        &[&[("a", 0), ("b", 1), ("d", 1)], &[("c", 0)]],
        1,
    );
    check(
        &[
            ("a", 0, 20),
            ("b", 1, 10),
            ("c", 2, 6),
            ("d", 3, 8),
            ("e", 7, 9),
        ],
        &[&[("a", 0), ("b", 1), ("c", 2), ("e", 2)], &[("d", 0)]],
        1,
    );
    // The first crossing must seed the deepest end (6), not the outer
    // end (50): the next span fits both rows but must choose row zero.
    check(
        &[
            ("a", 0, 50),
            ("b", 1, 10),
            ("c", 2, 6),
            ("d", 3, 20),
            ("e", 4, 5),
        ],
        &[&[("a", 0), ("b", 1), ("c", 2), ("e", 3)], &[("d", 0)]],
        1,
    );
    check(
        &[("a", 0, 10), ("b", 1, 11), ("c", 2, 12)],
        &[&[("a", 0)], &[("b", 0)], &[("c", 0)]],
        2,
    );
    // A still-busy row cannot fit c, so reuse the lowest idle row.
    check(
        &[("a", 0, 10), ("b", 5, 15), ("c", 11, 20)],
        &[&[("a", 0), ("c", 0)], &[("b", 0)]],
        1,
    );
    check(
        &[("a", 0, 10), ("b", 1, 3), ("c", 3, 5)],
        &[&[("a", 0), ("b", 1), ("c", 1)]],
        0,
    );
}
