//! speedscope files written by hand.
// fixtures name a profile and tracks with one letter.
#![allow(clippy::many_single_char_names)]

use evp_import::{Format, ImportError, Limits, Options, decode, decode_as};
use evp_model::{BuildError, Kind, Limit, PathId, Profile, Track, TrackId, Unit};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const SAMPLED_NOTE: &str = "Sampled profiles hold no timestamps. \
     Each sample is placed at startValue plus the weights before it.";

/// Three frames named `a`, `b` and `c`.
const ABC: &str = r#"[{"name":"a"},{"name":"b"},{"name":"c"}]"#;

fn forced(text: &str) -> Result<Profile, ImportError> {
    decode_as(Format::Speedscope, text.as_bytes(), Limits::default())
}

/// The message of a refusal, without the name of the format.
fn flaw(text: &str) -> String {
    match forced(text) {
        Err(ImportError::Malformed { format, what }) => {
            assert_eq!(format, "speedscope");
            what.into_owned()
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("accepted: {text}"),
    }
}

/// The model's refusal.
fn refusal(text: &str) -> BuildError {
    match forced(text) {
        Err(ImportError::Build {
            error, line: None, ..
        }) => error,
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("accepted: {text}"),
    }
}

fn file(frames: &str, profiles: &str) -> String {
    format!(r#"{{"shared":{{"frames":{frames}}},"profiles":[{profiles}]}}"#)
}

fn sampled(unit: &str, start: &str, end: &str, samples: &str, weights: &str) -> String {
    format!(
        r#"{{"type":"sampled","name":"s","unit":"{unit}","startValue":{start},"endValue":{end},"samples":[{samples}],"weights":[{weights}]}}"#
    )
}

fn evented(unit: &str, start: &str, end: &str, events: &str) -> String {
    format!(
        r#"{{"type":"evented","name":"e","unit":"{unit}","startValue":{start},"endValue":{end},"events":[{events}]}}"#
    )
}

/// Events as `O0@1 C0@2`: the type, the frame, and the place.
fn events(short: &str) -> String {
    let event = |word: &str| {
        let (head, at) = word.split_once('@').unwrap();
        let (kind, frame) = head.split_at(1);
        format!(r#"{{"type":"{kind}","frame":{frame},"at":{at}}}"#)
    };
    short
        .split_whitespace()
        .map(event)
        .collect::<Vec<_>>()
        .join(",")
}

/// The column of the first `needle` in a document of one line.
fn column(text: &str, needle: &str) -> usize {
    assert!(text.is_ascii() && !text.contains('\n'));
    text.find(needle).unwrap() + 1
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

fn shape(t: &Track) -> (&str, Kind, Unit, u64) {
    (t.name(), t.kind(), t.unit(), t.total())
}

// ---- recognition and the top level ----

#[test]
fn the_decoder_finds_its_members_in_any_order() {
    let profile = sampled("none", "0", "1", "[0]", "1");
    let text = format!(
        r#" {{"profiles":[{profile}],"exporter":"x","shared":{{"more":1,"frames":{ABC}}}}} "#
    );
    // selection sends it here, and a caller can name the decoder.
    let detected = decode("capture", text.as_bytes(), &Options::default()).unwrap();
    for p in [detected, forced(&text).unwrap()] {
        assert_eq!(p.format(), "speedscope");
        assert_eq!(
            shape(&p.tracks()[0]),
            ("s", Kind::Aggregate, Unit::Count, 1)
        );
        assert_eq!(p.notes(), [""; 0]);
    }
    assert_eq!(Format::from_name("speedscope"), Some(Format::Speedscope));
}

#[test]
fn both_members_are_needed_and_null_is_absent() {
    let profile = sampled("none", "0", "1", "[0]", "1");
    for (text, expected) in [
        (
            r#"{"profiles":[]}"#.to_owned(),
            "speedscope needs shared.frames",
        ),
        ("{}".to_owned(), "speedscope needs shared.frames"),
        (
            r#"{"shared":null,"profiles":[]}"#.to_owned(),
            "speedscope needs shared.frames",
        ),
        (
            format!(r#"{{"shared":{{"frames":{ABC}}}}}"#),
            "speedscope needs profiles",
        ),
        (
            format!(r#"{{"shared":{{"frames":{ABC}}},"profiles":null}}"#),
            "speedscope needs profiles",
        ),
        // the last of a repeated member counts.
        (
            format!(r#"{{"shared":{{"frames":{ABC}}},"profiles":[{profile}],"profiles":null}}"#),
            "speedscope needs profiles",
        ),
    ] {
        assert_eq!(flaw(&text), expected, "{text}");
    }
    let twice = format!(
        r#"{{"shared":7,"profiles":null,"shared":{{"frames":{ABC}}},"profiles":[{profile}]}}"#
    );
    assert_eq!(forced(&twice).unwrap().tracks()[0].total(), 1);
}

#[test]
fn the_document_is_checked_to_its_end() {
    let good = file(ABC, &sampled("none", "0", "1", "[0]", "1"));
    for (text, expected) in [
        (
            "[]".to_owned(),
            "invalid speedscope file at line 1, column 1",
        ),
        (
            "7".to_owned(),
            "invalid speedscope file at line 1, column 1",
        ),
        (String::new(), "invalid speedscope file at line 1, column 1"),
        (
            format!("{good} {{}}"),
            "invalid speedscope file at line 1, column 179",
        ),
        // a member that is not read still has to be JSON.
        (
            format!("{{\"x\":[1,],\n{}", &good[1..]),
            "invalid speedscope file at line 1, column 9",
        ),
        (
            format!("{},\n \"x\":tru}}", &good[..good.len() - 1]),
            "invalid speedscope file at line 2, column 6",
        ),
    ] {
        assert_eq!(flaw(&text), expected, "{text}");
    }
}

#[test]
fn other_top_level_members_are_not_checked() {
    let profile = sampled("none", "0", "1", "[0]", "1");
    let text = format!(
        r#"{{"$schema":["not","a","schema"],"name":7,"exporter":{{"deep":[[[]]]}},"shared":{{"frames":{ABC}}},"profiles":[{profile}],"extra":null}}"#
    );
    assert_eq!(forced(&text).unwrap().tracks()[0].total(), 1);
}

// ---- shared frames ----

#[test]
fn what_the_frame_table_must_look_like() {
    let profile = sampled("none", "0", "1", "[0]", "1");
    let with = |shared: &str| format!(r#"{{"shared":{shared},"profiles":[{profile}]}}"#);
    for shared in [
        "7",
        "[]",
        r#""frames""#,
        "{}",
        r#"{"frames":null}"#,
        r#"{"frames":{}}"#,
        r#"{"frames":7}"#,
        r#"{"Frames":[]}"#,
    ] {
        let message = flaw(&with(shared));
        assert!(
            message.starts_with("invalid speedscope shared.frames at line 1, column "),
            "{shared}: {message}"
        );
    }
    // a table without its member is reported where the table starts.
    assert_eq!(
        flaw(&with("{}")),
        "invalid speedscope shared.frames at line 1, column 11"
    );
    for frame in [
        "7",
        "[]",
        r#"["a"]"#,
        "null",
        "{}",
        r#"{"file":"a.c"}"#,
        r#"{"name":null}"#,
        r#"{"name":7}"#,
        r#"{"name":"a","file":7}"#,
        r#"{"name":"a","line":11.0}"#,
        r#"{"name":"a","line":1e1}"#,
        r#"{"name":"a","line":"11"}"#,
        r#"{"name":"a","line":9223372036854775808}"#,
        r#"{"name":"a","col":0.5}"#,
        r#"{"name":"a","col":true}"#,
    ] {
        let message = flaw(&file(&format!("[{frame}]"), &profile));
        assert!(
            message.starts_with("invalid speedscope frames at line 1, column "),
            "{frame}: {message}"
        );
    }
    assert_eq!(
        flaw(&file(r#"[{"name":"a"},{"file":"a.c"}]"#, &profile)),
        "invalid speedscope frames at line 1, column 35"
    );
}

#[test]
fn a_frame_becomes_a_symbol_with_file_and_line() {
    let frames = r#"[
        {"name":"root","file":null,"line":null,"col":null},
        {"name":"λ","file":"src/ui.js","line":11,"col":0},
        {"name":"[idle]"},
        {"name":"f","line":5},
        {"name":"f","file":"a.js","col":3},
        {"name":"  "},
        {"name":"","file":"b.js","line":-4},
        {"name":"g","file":"c.js","line":4294967296},
        {"name":"g","file":"c.js","line":4294967295},
        {"name":"esc\u0061ped\n","file":"d\\e.js"}
    ]"#;
    let samples = "[0],[1],[2],[3],[4],[5],[6],[7],[8],[9]";
    let p = forced(&file(
        frames,
        &sampled("none", "0", "10", samples, "1,1,1,1,1,1,1,1,1,1"),
    ))
    .unwrap();
    let symbols: Vec<_> = p.tracks()[0]
        .samples()
        .iter()
        .map(|s| p.symbol(p.leaf(s.path).unwrap()))
        .map(|s| (&*s.name, &*s.module, &*s.file, s.line))
        .collect();
    assert_eq!(
        symbols,
        [
            ("root", "", "", 0),
            ("λ", "", "src/ui.js", 11),
            ("[idle]", "", "", 0),
            ("f", "", "", 5),
            ("f", "", "a.js", 0),
            ("(anonymous)", "", "", 0),
            // a line the model cannot hold is not known.
            ("(anonymous)", "", "b.js", 0),
            ("g", "", "c.js", 0),
            ("g", "", "c.js", u32::MAX),
            ("escaped\n", "", "d\\e.js", 0),
        ]
    );
}

#[test]
fn equal_frames_are_one_symbol_and_all_frames_are_kept() {
    let frames = r#"[
        {"name":"f","file":"a.c","line":3,"col":1},
        {"name":"f","file":"a.c","line":3,"col":9},
        {"name":"f","file":"a.c","line":4},
        {"name":"f","file":"b.c","line":3},
        {"name":"never used"}
    ]"#;
    let p = forced(&file(
        frames,
        &sampled("none", "0", "4", "[0],[1],[2],[3],[1,0]", "1,1,1,1,1"),
    ))
    .unwrap();
    // used or not, every frame is a symbol. the column tells nothing apart.
    assert_eq!(p.symbols().len(), 4);
    assert!(p.symbols().iter().any(|s| &*s.name == "never used"));
    let [a, b, c, d, twice] = p.tracks()[0].samples() else {
        panic!()
    };
    assert_eq!(a.path, b.path);
    assert!(a.path != c.path && a.path != d.path && c.path != d.path);
    // equal frames keep their own index, and either one names the symbol.
    assert_eq!(p.parent(twice.path), a.path);
    assert_eq!(p.leaf(twice.path), p.leaf(a.path));
}

#[test]
fn names_are_demangled_before_interning() {
    let frames = r#"[{"name":"_ZN3foo3bar17h0123456789abcdefE"},
        {"name":"_ZN3foo3bar17hfedcba9876543210E"},{"name":"_RNvCs1234_3foo3bar"}]"#;
    let p = forced(&file(
        frames,
        &sampled("none", "0", "3", "[0],[1],[2]", "1,2,4"),
    ))
    .unwrap();
    assert_eq!(p.symbols().len(), 1);
    assert_eq!(&*p.symbols()[0].name, "foo::bar");
    let [a, b, c] = p.tracks()[0].samples() else {
        panic!()
    };
    assert!(a.path == b.path && b.path == c.path);
}

#[test]
fn a_source_path_holds_64_kib() {
    let limits = Limits {
        label_bytes: 1 << 20,
        ..Limits::default()
    };
    let read = |bytes: usize| {
        let frames = format!(r#"[{{"name":"f","file":"{}"}}]"#, "p".repeat(bytes));
        let text = file(&frames, &sampled("none", "0", "1", "[0]", "1"));
        decode_as(Format::Speedscope, text.as_bytes(), limits)
    };
    assert_eq!(read(65_536).unwrap().symbols()[0].file.len(), 65_536);
    assert_eq!(
        read(65_537).unwrap_err().to_string(),
        "speedscope: speedscope source path exceeds 64 KiB"
    );
}

#[test]
fn a_frame_index_is_checked_wherever_it_stands() {
    const OUTSIDE: &str = "speedscope frame index outside shared.frames";
    let one = |samples: &str, weights: &str| {
        flaw(&file(ABC, &sampled("none", "0", "9", samples, weights)))
    };
    assert_eq!(one("[3]", "1"), OUTSIDE);
    assert_eq!(one("[0,1,2,3]", "1"), OUTSIDE);
    assert_eq!(one("[18446744073709551615]", "1"), OUTSIDE);
    // also in a sample that weighs nothing.
    assert_eq!(one("[0],[3]", "1,0"), OUTSIDE);
    for index in [
        "-1",
        "-0",
        "1.0",
        "1e0",
        "\"1\"",
        "null",
        "[1]",
        "18446744073709551616",
    ] {
        let message = one(&format!("[0,{index}]"), "1");
        assert!(
            message.starts_with("invalid speedscope frame indices at line 1, column "),
            "{index}: {message}"
        );
        let event = format!(r#"{{"type":"O","frame":{index},"at":0}}"#);
        let message = flaw(&file(ABC, &evented("none", "0", "9", &event)));
        assert!(
            message.starts_with("invalid speedscope events at line 1, column "),
            "{index}: {message}"
        );
    }
    // a sample that is not a list of indices is a flaw of `samples`.
    for sample in ["0", "{}", "null", "\"0\""] {
        let message = one(sample, "1");
        assert!(
            message.starts_with("invalid speedscope samples at line 1, column "),
            "{sample}: {message}"
        );
    }
    assert_eq!(
        flaw(&file(ABC, &evented("none", "0", "9", &events("O3@0 C3@1")))),
        OUTSIDE
    );
    // an empty table has no index at all.
    assert_eq!(
        flaw(&file("[]", &sampled("none", "0", "1", "[0]", "1"))),
        OUTSIDE
    );
}

// ---- profiles ----

#[test]
fn what_a_profile_must_hold() {
    let members = [
        r#""type":"sampled""#,
        r#""name":"s""#,
        r#""unit":"none""#,
        r#""startValue":0"#,
        r#""endValue":1"#,
        r#""samples":[[0]]"#,
        r#""weights":[1]"#,
    ];
    let with = |members: &[&str]| file(ABC, &format!("{{{}}}", members.join(",")));
    assert_eq!(forced(&with(&members)).unwrap().tracks()[0].total(), 1);
    // each of the first five is required: reported where the profile starts.
    for missing in 0..5 {
        let mut rest = members.to_vec();
        rest.remove(missing);
        assert_eq!(
            flaw(&with(&rest)),
            "invalid speedscope profiles at line 1, column 75",
            "{}",
            members[missing]
        );
    }
    for wrong in [
        r#""type":7"#,
        r#""type":null"#,
        r#""name":null"#,
        r#""name":["s"]"#,
        r#""unit":0"#,
        r#""startValue":"0""#,
        r#""startValue":null"#,
        r#""endValue":true"#,
        r#""endValue":[1]"#,
    ] {
        let mut all = members.to_vec();
        all.push(wrong);
        let message = flaw(&with(&all));
        assert!(
            message.starts_with("invalid speedscope profiles at line 1, column "),
            "{wrong}: {message}"
        );
    }
    for (wrong, part) in [
        (r#""samples":7"#, "samples"),
        (r#""samples":{}"#, "samples"),
        (r#""weights":"1""#, "weights"),
        (r#""weights":{"0":1}"#, "weights"),
        // a weight that is no number is found by its place.
        (r#""weights":["1"]"#, "weights"),
        (r#""weights":[null]"#, "weights"),
        (r#""weights":[[1]]"#, "weights"),
    ] {
        let mut all = members.to_vec();
        all.push(wrong);
        let message = flaw(&with(&all));
        assert!(
            message.starts_with(&format!("invalid speedscope {part} at line 1, column ")),
            "{wrong}: {message}"
        );
    }
    for profiles in ["7", "{}", r#""x""#] {
        let text = format!(r#"{{"shared":{{"frames":{ABC}}},"profiles":{profiles}}}"#);
        assert_eq!(
            flaw(&text),
            "invalid speedscope profiles at line 1, column 74"
        );
    }
    for profile in ["7", "[]", "null", r#"["sampled"]"#] {
        assert_eq!(
            flaw(&file(ABC, profile)),
            "invalid speedscope profiles at line 1, column 75"
        );
    }
    for kind in ["Sampled", "", "samples", "evented "] {
        let text = with(&members).replace("\"sampled\"", &format!("\"{kind}\""));
        assert_eq!(
            flaw(&text),
            "speedscope profile type must be sampled or evented"
        );
    }
}

#[test]
fn each_profile_is_a_track_in_file_order() {
    let named = |name: &str, weight: &str| {
        sampled("none", "0", "9", "[0]", weight).replace("\"s\"", &format!("\"{name}\""))
    };
    let profiles = [
        named("first", "1"),
        named("", "2"),
        named("empty", "0"),
        named(" \\t\\n", "3"),
        named("first", "4"),
    ]
    .join(",");
    let p = forced(&file(ABC, &profiles)).unwrap();
    let tracks: Vec<_> = p.tracks().iter().map(|t| (t.name(), t.total())).collect();
    // the track without a record is gone, and names need not differ.
    assert_eq!(
        tracks,
        [
            ("first", 1),
            ("(unnamed)", 2),
            ("(unnamed)", 3),
            ("first", 4)
        ]
    );
    assert_eq!(refusal(&file(ABC, "")), BuildError::Empty);
    assert_eq!(refusal(&file(ABC, &named("empty", "0"))), BuildError::Empty);
}

#[test]
fn type_and_unit_choose_kind_and_unit() {
    for (unit, kind, model, weight) in [
        ("seconds", Kind::Points, Unit::Time, 2_000_000_000),
        ("milliseconds", Kind::Points, Unit::Time, 2_000_000),
        ("microseconds", Kind::Points, Unit::Time, 2_000),
        ("nanoseconds", Kind::Points, Unit::Time, 2),
        ("bytes", Kind::Aggregate, Unit::Bytes, 2),
        ("none", Kind::Aggregate, Unit::Count, 2),
    ] {
        let p = forced(&file(ABC, &sampled(unit, "0", "2", "[0]", "2"))).unwrap();
        assert_eq!(shape(&p.tracks()[0]), ("s", kind, model, weight), "{unit}");
        let evented_kind = match kind {
            Kind::Points => Kind::Intervals,
            other => other,
        };
        let p = forced(&file(ABC, &evented(unit, "0", "2", &events("O0@0 C0@2")))).unwrap();
        assert_eq!(
            shape(&p.tracks()[0]),
            ("e", evented_kind, model, weight),
            "{unit}"
        );
    }
    for unit in ["", "Seconds", "ns", "s", "hours", "count", "none "] {
        for profile in [
            sampled(unit, "0", "2", "[0]", "2"),
            evented(unit, "0", "2", &events("O0@0 C0@2")),
        ] {
            assert_eq!(
                flaw(&file(ABC, &profile)),
                "expected a speedscope time unit, bytes or none",
                "{unit}"
            );
        }
    }
}

#[test]
fn values_are_exact_and_bounded() {
    let weight = |unit: &str, weight: &str| {
        forced(&file(ABC, &sampled(unit, "0", "0", "[0]", weight)))
            .map(|p| p.tracks()[0].total())
            .map_err(|error| error.to_string())
    };
    let refused = |what: &str| Err(format!("speedscope: {what}"));
    for (unit, text, expected) in [
        ("seconds", "0.000000001", Ok(1)),
        ("seconds", "1.2345678915e0", Ok(1_234_567_892)),
        ("milliseconds", "0.0000005", Ok(1)),
        ("microseconds", "1.2346", Ok(1_235)),
        (
            "nanoseconds",
            "1700000000123456001",
            Ok(1_700_000_000_123_456_001),
        ),
        (
            "microseconds",
            "1.700000000123456004e15",
            Ok(1_700_000_000_123_456_004),
        ),
        ("seconds", "18446744073.709551615", Ok(u64::MAX)),
        ("bytes", "1024.0", Ok(1024)),
        ("bytes", "2e3", Ok(2000)),
        ("none", "1.5e1", Ok(15)),
        ("bytes", "18446744073709551615", Ok(u64::MAX)),
    ] {
        assert_eq!(weight(unit, text), expected, "{unit} {text}");
    }
    for (unit, text, what) in [
        ("seconds", "1e200", "invalid or overflowing speedscope time"),
        (
            "seconds",
            "18446744073.709551616",
            "invalid or overflowing speedscope time",
        ),
        (
            "nanoseconds",
            "18446744073709551616",
            "invalid or overflowing speedscope time",
        ),
        (
            "nanoseconds",
            "1e99999999999999999999",
            "invalid or overflowing speedscope time",
        ),
        // a time is bounded before it is rounded.
        (
            "nanoseconds",
            "18446744073709551615.4",
            "invalid or overflowing speedscope time",
        ),
        (
            "bytes",
            "1.00001",
            "speedscope bytes and counts must be whole numbers",
        ),
        (
            "none",
            "1e-200",
            "speedscope bytes and counts must be whole numbers",
        ),
        (
            "none",
            "0.5",
            "speedscope bytes and counts must be whole numbers",
        ),
        (
            "bytes",
            "18446744073709551615.5",
            "speedscope bytes and counts must be whole numbers",
        ),
        (
            "none",
            "1e-99999999999999999999",
            "speedscope bytes and counts must be whole numbers",
        ),
        (
            "none",
            "18446744073709551616",
            "speedscope clock range or weight overflow",
        ),
        (
            "bytes",
            "1e200",
            "speedscope clock range or weight overflow",
        ),
    ] {
        assert_eq!(weight(unit, text), refused(what), "{unit} {text}");
    }
    // a time too small to keep is zero, wherever it stands.
    let tiny = evented(
        "seconds",
        "1e-80",
        "1",
        &events("O0@1e-30 C0@0.5000000000000000000000000001"),
    );
    let p = forced(&file(ABC, &tiny)).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, vec!["a"], 500_000_000)]);
    assert_eq!(p.origin(), 0);
}

#[test]
fn the_start_must_not_follow_the_end() {
    const REVERSED: &str = "speedscope endValue precedes startValue";
    for (unit, start, end) in [
        ("none", "2", "1"),
        ("bytes", "-1", "-2"),
        ("seconds", "0.0000000000000000000000001", "0"),
        ("nanoseconds", "1e3", "999.999999999999999999"),
    ] {
        assert_eq!(
            flaw(&file(ABC, &sampled(unit, start, end, "[0]", "1"))),
            REVERSED
        );
        assert_eq!(flaw(&file(ABC, &evented(unit, start, end, ""))), REVERSED);
    }
    // both may lie below zero, and they may be equal.
    let p = forced(&file(ABC, &sampled("bytes", "-5", "-5", "[0]", "7"))).unwrap();
    assert_eq!(p.tracks()[0].total(), 7);
    // the values are converted in the profile's unit, each kind with its own refusal.
    for (unit, value, what) in [
        ("seconds", "1e200", "invalid or overflowing speedscope time"),
        (
            "none",
            "0.5",
            "speedscope bytes and counts must be whole numbers",
        ),
        ("bytes", "1e30", "speedscope clock range or weight overflow"),
    ] {
        assert_eq!(
            flaw(&file(ABC, &sampled(unit, "0", value, "[0]", "1"))),
            what
        );
        let start = format!("-{value}");
        assert_eq!(
            flaw(&file(ABC, &sampled(unit, &start, "0", "[0]", "1"))),
            what
        );
    }
}

// ---- sampled profiles ----

#[test]
fn samples_and_weights_pair_up() {
    const UNEQUAL: &str = "speedscope samples and weights must have equal lengths";
    let with = |body: &str| {
        let head = r#"{"type":"sampled","name":"s","unit":"none","startValue":0,"endValue":1"#;
        file(ABC, &format!("{head}{body}}}"))
    };
    for (body, expected) in [
        (
            r#","weights":[1]"#,
            "speedscope sampled profile needs samples",
        ),
        (
            r#","samples":[[0]]"#,
            "speedscope sampled profile needs weights",
        ),
        ("", "speedscope sampled profile needs samples"),
        // a member that is null is absent.
        (
            r#","samples":null,"weights":[1]"#,
            "speedscope sampled profile needs samples",
        ),
        (
            r#","samples":[[0]],"weights":null"#,
            "speedscope sampled profile needs weights",
        ),
        (r#","samples":[[0],[0]],"weights":[1]"#, UNEQUAL),
        (r#","samples":[[0]],"weights":[1,2]"#, UNEQUAL),
        (r#","samples":[],"weights":[1]"#, UNEQUAL),
        (r#","samples":[[]],"weights":[]"#, UNEQUAL),
    ] {
        assert_eq!(flaw(&with(body)), expected, "{body}");
    }
    // the order of the two members does not matter, nor what else is there.
    let p = forced(&with(
        r#","weights":[1,2],"events":[{"type":"X"}],"samples":[[0],[1]]"#,
    ))
    .unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [(0, vec!["a"], 1), (1, vec!["b"], 2)]
    );
    // the pair that fails first in file order is reported.
    assert_eq!(
        flaw(&with(r#","samples":[[0],[9],[0]],"weights":[1,2]"#)),
        "speedscope frame index outside shared.frames"
    );
    assert_eq!(
        flaw(&with(r#","samples":[[0],[9]],"weights":[-1,2]"#)),
        "negative speedscope sample weight"
    );
    // of one pair the stack is read first.
    assert_eq!(
        flaw(&with(r#","weights":[-1],"samples":[[9]]"#)),
        "speedscope frame index outside shared.frames"
    );
}

#[test]
fn a_path_depends_only_on_its_own_frames() {
    let samples = "[0,1],[0],[0,1],[1,1],[0,1],[0,0],[0,1,1],[0,1,2],[0,1],[2,1],[]";
    let p = forced(&file(
        ABC,
        &sampled("none", "0", "99", samples, "1,1,1,1,1,1,1,1,1,1,0"),
    ))
    .unwrap();
    let t = &p.tracks()[0];
    let stacks: Vec<_> = t.samples().iter().map(|s| names(&p, s.path)).collect();
    assert_eq!(
        stacks,
        [
            vec!["a", "b"],
            vec!["a"],
            vec!["a", "b"],
            vec!["b", "b"],
            vec!["a", "b"],
            vec!["a", "a"],
            vec!["a", "b", "b"],
            vec!["a", "b", "c"],
            vec!["a", "b"],
            vec!["c", "b"],
        ]
    );
    let paths: Vec<_> = t.samples().iter().map(|s| s.path).collect();
    assert!(paths[0] == paths[2] && paths[2] == paths[4] && paths[4] == paths[8]);
    for other in [1, 3, 5, 6, 7, 9] {
        assert_ne!(paths[other], paths[0], "{other}");
    }
    // recursion is kept, and callers are shared.
    assert_eq!(p.depth(paths[6]), 3);
    assert_eq!(p.parent(paths[6]), paths[0]);
    assert_eq!(p.parent(paths[0]), paths[1]);
}

#[test]
fn a_weight_is_not_negative() {
    for weight in ["-1", "-0", "-0.0", "-1e-80", "-1e200"] {
        for unit in ["none", "seconds"] {
            let text = file(
                ABC,
                &sampled(unit, "0", "1", "[0],[0]", &format!("1,{weight}")),
            );
            let message = flaw(&text);
            assert!(
                message == "negative speedscope sample weight"
                    // a value that is refused as a value is refused first.
                    || (weight == "-1e200" && message.contains("overflow"))
                    || (weight == "-1e-80" && message.contains("whole numbers")),
                "{unit} {weight}: {message}"
            );
        }
    }
}

#[test]
fn fractions_add_up_without_drift() {
    let n = 3_000;
    let samples = vec!["[0]"; n].join(",");
    let weights = vec!["0.0003333333333333333"; n].join(",");
    let p = forced(&file(
        ABC,
        &sampled("seconds", "0", "1", &samples, &weights),
    ))
    .unwrap();
    let t = &p.tracks()[0];
    assert_eq!(shape(t), ("s", Kind::Points, Unit::Time, 1_000_000_000));
    assert_eq!(t.samples().len(), n);
    let head: Vec<_> = t.samples()[..4].iter().map(|s| (s.at, s.weight)).collect();
    assert_eq!(
        head,
        [
            (0, 333_333),
            (333_333, 333_334),
            (666_667, 333_333),
            (1_000_000, 333_333)
        ]
    );
    // every sample stands where the rounded weights before it end.
    let mut sum = 0;
    for sample in t.samples() {
        assert_eq!(sample.at, sum);
        sum += sample.weight;
    }
    assert_eq!(p.notes(), [SAMPLED_NOTE]);
}

#[test]
fn weights_that_round_to_nothing_are_counted() {
    let text = file(
        ABC,
        &sampled(
            "nanoseconds",
            "0",
            "1",
            "[0],[1],[1],[1]",
            "0.25,0.5,0.25,0",
        ),
    );
    let p = forced(&text).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, vec!["b"], 1)]);
    assert_eq!(
        p.notes(),
        [
            SAMPLED_NOTE,
            "Positive sample weights rounded to zero nanoseconds (2)"
        ]
    );
    // also a weight below what is kept. profiles are counted together.
    let profiles = [
        sampled("seconds", "0", "1", "[0],[1],[2]", "1e-80,1e-9,0.0"),
        sampled("microseconds", "0", "1", "[0],[1]", "0.0004,1"),
    ]
    .join(",");
    let p = forced(&file(ABC, &profiles)).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, vec!["b"], 1)]);
    assert_eq!(rows(&p, &p.tracks()[1]), [(0, vec!["b"], 1000)]);
    assert_eq!(
        p.notes()[1],
        "Positive sample weights rounded to zero nanoseconds (2)"
    );
    // whole units cannot round away, and a weight of zero is not counted.
    let p = forced(&file(ABC, &sampled("none", "0", "1", "[0],[1]", "0,1"))).unwrap();
    assert_eq!(p.notes(), [""; 0]);
}

#[test]
fn an_empty_stack_is_a_symbol_only_without_a_clock() {
    for unit in ["bytes", "none"] {
        let text = file(ABC, &sampled(unit, "0", "9", "[],[0],[],[]", "2,3,0,4"));
        let p = forced(&text).unwrap();
        assert_eq!(
            rows(&p, &p.tracks()[0]),
            [
                (0, vec!["[no stack]"], 2),
                (2, vec!["a"], 3),
                (5, vec!["[no stack]"], 4)
            ],
            "{unit}"
        );
        let symbol = p.symbol(p.leaf(p.tracks()[0].samples()[0].path).unwrap());
        assert_eq!((&*symbol.module, &*symbol.file, symbol.line), ("", "", 0));
        assert_eq!(p.symbols().len(), 4);
    }
    // on the clock the weight of an empty stack is time that passes.
    let text = file(
        ABC,
        &sampled("nanoseconds", "0", "9", "[],[0],[],[1],[]", "2,3,4,1,7"),
    );
    let p = forced(&text).unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [(2, vec!["a"], 3), (9, vec!["b"], 1)]
    );
    assert_eq!(p.tracks()[0].total(), 4);
    assert_eq!(p.symbols().len(), 3);
    // the clock covers the empty samples at both ends.
    assert_eq!((p.origin(), p.duration()), (0, 11));
}

#[test]
fn sampled_example() {
    let text = r#"{"profiles":[
  {"type":"sampled","name":"main","unit":"seconds","startValue":42.0,"endValue":43,
   "samples":[[0],[0,1,1],[],[2]],"weights":[0.0,0.125,5e-3,0.375]},
  {"type":"sampled","name":"allocations","unit":"bytes","startValue":0,"endValue":3024,
   "weights":[1024.0,2e3],"samples":[[0,1],[0]]}],
 "shared":{"frames":[{"name":"root","file":null,"line":null,"col":null},
   {"name":"λ","file":"src/ui.js","line":11,"col":0},{"name":"[idle]"}]},
 "$schema":"https://www.speedscope.app/file-format-schema.json"}"#;
    let p = forced(text).unwrap();
    assert_eq!(p.format(), "speedscope");
    assert_eq!(p.notes(), [SAMPLED_NOTE]);
    let [main, allocations] = p.tracks() else {
        panic!()
    };
    assert_eq!(shape(main), ("main", Kind::Points, Unit::Time, 500_000_000));
    // the sample of weight 0 gives no record. the empty stack gives none
    // either, but the 5 ms it weighs still pass.
    assert_eq!(
        rows(&p, main),
        [
            (0, vec!["root", "λ", "λ"], 125_000_000),
            (130_000_000, vec!["[idle]"], 375_000_000)
        ]
    );
    assert_eq!(p.origin(), 42_000_000_000);
    assert_eq!(p.duration(), 130_000_001);
    // without a clock a record starts where the last ended.
    assert_eq!(
        shape(allocations),
        ("allocations", Kind::Aggregate, Unit::Bytes, 3024)
    );
    assert_eq!(
        rows(&p, allocations),
        [(0, vec!["root", "λ"], 1024), (1024, vec!["root"], 2000)]
    );
    // one path node for `root > λ` in both tracks.
    assert_eq!(
        p.parent(main.samples()[0].path),
        allocations.samples()[0].path
    );
    assert_eq!(p.symbols().len(), 3);
    // the weights need not add up to the range.
    assert_eq!(p.domain(main), 0..130_000_001);
    assert_eq!(p.domain(allocations), 0..3024);
}

#[test]
fn sampled_and_evented_profiles_share_the_clock() {
    let profiles = [
        sampled("milliseconds", "10", "20", "[0],[1],[0]", "1,2.5,1"),
        evented("seconds", "0.005", "1", &events("O2@0.0125 C2@0.0135")),
        sampled("microseconds", "9000", "9001", "[2]", "0.5"),
    ]
    .join(",");
    let p = forced(&file(ABC, &profiles)).unwrap();
    let [first, spans, last] = p.tracks() else {
        panic!()
    };
    // the origin is the smallest startValue, 5 ms. the earliest record
    // is 4 ms later.
    assert_eq!(p.origin(), 9_000_000);
    assert_eq!(
        rows(&p, first),
        [
            (1_000_000, vec!["a"], 1_000_000),
            (2_000_000, vec!["b"], 2_500_000),
            (4_500_000, vec!["a"], 1_000_000)
        ]
    );
    assert_eq!(rows(&p, spans), [(3_500_000, vec!["c"], 1_000_000)]);
    assert_eq!(rows(&p, last), [(0, vec!["c"], 500)]);
    assert_eq!(p.duration(), 4_500_001);
}

// ---- evented profiles ----

#[test]
fn what_an_event_must_hold() {
    let with = |event: &str| file(ABC, &evented("nanoseconds", "0", "9", event));
    for event in [
        "7",
        "null",
        r#"["O",0,0]"#,
        "{}",
        r#"{"frame":0,"at":0}"#,
        r#"{"type":"O","at":0}"#,
        r#"{"type":"O","frame":0}"#,
        r#"{"type":"","frame":0,"at":0}"#,
        r#"{"type":"OC","frame":0,"at":0}"#,
        r#"{"type":"open","frame":0,"at":0}"#,
        r#"{"type":0,"frame":0,"at":0}"#,
        r#"{"type":null,"frame":0,"at":0}"#,
        r#"{"type":"O","frame":null,"at":0}"#,
        r#"{"type":"O","frame":"0","at":0}"#,
        // an `at` that is not a number.
        r#"{"type":"O","frame":0,"at":"0"}"#,
        r#"{"type":"O","frame":0,"at":null}"#,
        r#"{"type":"O","frame":0,"at":[0]}"#,
    ] {
        let message = flaw(&with(event));
        assert!(
            message.starts_with("invalid speedscope events at line 1, column "),
            "{event}: {message}"
        );
    }
    // a missing member is reported where the event starts, a wrong
    // type where the type is.
    let text = with(r#"{"type":"O","frame":0,"at":0},{"at":0}"#);
    let at = column(&text, r#"{"at":0}"#);
    assert_eq!(
        flaw(&text),
        format!("invalid speedscope events at line 1, column {at}")
    );
    let text = with(r#"{"frame":0,"type":"OC","at":0}"#);
    let at = column(&text, r#""OC""#);
    assert_eq!(
        flaw(&text),
        format!("invalid speedscope events at line 1, column {at}")
    );
    for kind in ["X", "o", "c", " ", "λ", "\\u004f\\u0043", "0"] {
        let event = format!(r#"{{"type":"{kind}","frame":0,"at":0}}"#);
        let message = flaw(&with(&event));
        let positional = message.starts_with("invalid speedscope events at ");
        assert!(
            message == "speedscope event type must be O or C" || (kind.len() > 4 && positional),
            "{kind}: {message}"
        );
    }
    // the frame index is checked before the type and the place.
    assert_eq!(
        flaw(&with(r#"{"type":"X","frame":3,"at":1e200}"#)),
        "speedscope frame index outside shared.frames"
    );
    assert_eq!(
        flaw(&with(r#"{"type":"X","frame":0,"at":1e200}"#)),
        "speedscope event type must be O or C"
    );
    assert_eq!(
        flaw(&with(r#"{"type":"O","frame":0,"at":1e200}"#)),
        "invalid or overflowing speedscope time"
    );
    let head = r#"{"type":"evented","name":"e","unit":"none","startValue":0,"endValue":1"#;
    for body in ["", r#","events":null"#, r#","samples":[],"weights":[]"#] {
        assert_eq!(
            flaw(&file(ABC, &format!("{head}{body}}}"))),
            "speedscope evented profile needs events"
        );
    }
    for body in ["7", "{}", r#""O""#] {
        let message = flaw(&file(ABC, &format!("{head},\"events\":{body}}}")));
        assert!(
            message.starts_with("invalid speedscope events at line 1, column "),
            "{body}: {message}"
        );
    }
    // members in any order, with others between them, and an escaped type.
    let p = forced(&with(
        r#"{"at":1,"x":[{}],"frame":0,"type":"\u004f"},{"frame":0,"type":"C","at":4,"at":3}"#,
    ))
    .unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, vec!["a"], 2)]);
}

#[test]
fn events_are_ordered_inside_the_range() {
    const ORDER: &str = "speedscope events must be ordered between startValue and endValue";
    for (unit, start, end, short) in [
        ("nanoseconds", "0", "10", "O0@1.2 C0@1.1"),
        ("nanoseconds", "0", "10", "O0@-1 C0@4"),
        ("nanoseconds", "0", "10", "O0@0 C0@11"),
        // the exact values are compared, not the rounded ones.
        ("nanoseconds", "0", "10", "O0@1.0000000001 C0@1"),
        ("nanoseconds", "0.4", "10", "O0@0.3 C0@1"),
        ("nanoseconds", "0", "9.6", "O0@0 C0@9.7"),
        (
            "seconds",
            "0",
            "1",
            "O0@0.5 O1@0.4999999999999 C1@0.6 C0@0.7",
        ),
        ("bytes", "3", "80", "O0@2 C0@4"),
        ("none", "3", "80", "O0@5 C0@4"),
        ("none", "-3", "-1", "O0@-2 C0@0"),
    ] {
        assert_eq!(
            flaw(&file(ABC, &evented(unit, start, end, &events(short)))),
            ORDER,
            "{short}"
        );
    }
    // the ends of the range and equal places are in order.
    let text = file(
        ABC,
        &evented(
            "nanoseconds",
            "0.4",
            "9.6",
            &events("O0@0.4 O1@0.4 C1@9.6 C0@9.6"),
        ),
    );
    let p = forced(&text).unwrap();
    // the distance to the origin of 0.4 is what is rounded: 9.2.
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, vec!["a", "b"], 9)]);
    assert_eq!(marks(&p, &p.tracks()[0]), []);
}

#[test]
fn example_1_two_units_on_one_clock() {
    let text = r#"{"shared":{"frames":[{"name":"visit"}]},
 "profiles":[
  {"type":"evented","name":"A","unit":"microseconds",
   "startValue":1700000000123456.001,"endValue":1700000000123456.011,
   "events":[{"type":"O","frame":0,"at":1700000000123456.001},
             {"type":"O","frame":0,"at":1700000000123456.004},
             {"type":"C","frame":0,"at":1700000000123456.006},
             {"type":"C","frame":0,"at":1700000000123456.008},
             {"type":"O","frame":0,"at":1700000000123456.010},
             {"type":"C","frame":0,"at":1700000000123456.011}]},
  {"type":"evented","name":"B","unit":"nanoseconds",
   "startValue":1700000000123456000,"endValue":1700000000123456010,
   "events":[{"type":"O","frame":0,"at":1700000000123456002},
             {"type":"C","frame":0,"at":1700000000123456010}]}]}"#;
    let p = forced(text).unwrap();
    assert_eq!(p.notes(), [""; 0]);
    // the file's clock starts at B's startValue. the earliest record,
    // A's first open, lies 1 ns later.
    assert_eq!(p.origin(), 1_700_000_000_123_456_001);
    let [a, b] = p.tracks() else { panic!() };
    assert_eq!(shape(a), ("A", Kind::Intervals, Unit::Time, 8));
    assert_eq!(shape(b), ("B", Kind::Intervals, Unit::Time, 8));
    let depths = |t: &Track| -> Vec<_> {
        t.samples()
            .iter()
            .map(|s| (s.at, s.weight, p.depth(s.path)))
            .collect()
    };
    // the gap in A between 7 and 9 has no record.
    assert_eq!(depths(a), [(0, 3, 1), (3, 2, 2), (5, 2, 1), (9, 1, 1)]);
    assert_eq!(depths(b), [(1, 8, 1)]);
    assert!(a.marks().is_empty() && b.marks().is_empty());
    assert_eq!(p.duration(), 10);
}

#[test]
fn example_2_a_clock_below_zero_and_a_zero_width_call() {
    let text = r#"{"shared":{"frames":[{"name":"worker"},{"name":"notify"}]},
 "profiles":[
  {"type":"evented","unit":"milliseconds","name":"first","startValue":0,"endValue":1,
   "events":[{"type":"O","frame":0,"at":1e-6},{"type":"C","frame":0,"at":4e-6}]},
  {"type":"evented","unit":"seconds","name":"second","startValue":-1e-9,"endValue":1,
   "events":[{"type":"O","frame":0,"at":-1e-9},{"type":"C","frame":0,"at":1.5e-9},
             {"type":"O","frame":1,"at":0.3},{"type":"C","frame":1,"at":0.30000000000000004}]}]}"#;
    let p = forced(text).unwrap();
    let [first, second] = p.tracks() else {
        panic!()
    };
    // 1 ns and 4 ns are 2 and 5 after the origin of -1 ns.
    assert_eq!(rows(&p, first), [(2, vec!["worker"], 3)]);
    // the close at 1.5 ns is 2.5 after the origin and rounds up to 3.
    assert_eq!(rows(&p, second), [(0, vec!["worker"], 3)]);
    assert_eq!(marks(&p, second), [(300_000_001, "notify")]);
    assert_eq!(first.marks(), []);
    // a tick cannot lie below zero, so the clock counts from its start,
    // and the origin and a note say where that is.
    assert_eq!(p.origin(), -1);
    assert_eq!(p.notes(), [below_zero(-1)]);
    assert_eq!(p.duration(), 300_000_002);
}

#[test]
fn example_3_events_without_a_clock() {
    for (unit, model) in [("bytes", Unit::Bytes), ("none", Unit::Count)] {
        let text = format!(
            r#"{{"shared":{{"frames":[{{"name":"outer"}},{{"name":"inner"}}]}},
 "profiles":[{{"name":"cost","type":"evented","unit":"{unit}",
   "startValue":3,"endValue":80,"events":[
     {{"type":"O","frame":0,"at":4}},
     {{"type":"O","frame":1,"at":6}},
     {{"type":"C","frame":1,"at":10}},
     {{"type":"C","frame":0,"at":10}},
     {{"type":"O","frame":1,"at":50}},
     {{"type":"C","frame":1,"at":53}},
     {{"type":"O","frame":0,"at":60}},
     {{"type":"C","frame":0,"at":60}}]}}]}}"#
        );
        let p = forced(&text).unwrap();
        let [t] = p.tracks() else { panic!() };
        assert_eq!(shape(t), ("cost", Kind::Aggregate, model, 9));
        // only exclusive weight. the idle stretch from 10 to 50 is gone,
        // and so is the call of no width.
        assert_eq!(
            rows(&p, t),
            [
                (0, vec!["outer"], 2),
                (2, vec!["outer", "inner"], 4),
                (6, vec!["inner"], 3)
            ]
        );
        assert!(t.marks().is_empty() && p.notes().is_empty());
        assert_eq!((p.origin(), p.duration()), (0, 0));
    }
}

#[test]
fn example_4_track_kinds_side_by_side() {
    let text = r#"{"shared":{"frames":[{"name":"paint"}]},
 "profiles":[
  {"type":"sampled","name":"CPU","unit":"none","startValue":0,"endValue":2,
   "samples":[[0],[0]],"weights":[1,1]},
  {"type":"evented","name":"events","unit":"milliseconds","startValue":0,"endValue":1,
   "events":[{"type":"O","frame":0,"at":0},{"type":"C","frame":0,"at":1}]}]}"#;
    let p = forced(text).unwrap();
    let [cpu, spans] = p.tracks() else { panic!() };
    assert_eq!(shape(cpu), ("CPU", Kind::Aggregate, Unit::Count, 2));
    assert_eq!(cpu.samples().len(), 2);
    assert_eq!(
        shape(spans),
        ("events", Kind::Intervals, Unit::Time, 1_000_000)
    );
    assert_eq!(rows(&p, spans), [(0, vec!["paint"], 1_000_000)]);
    // each track lies on its own axis.
    assert_eq!(p.domain(cpu), 0..2);
    assert_eq!(p.domain(spans), 0..1_000_000);
    assert!(p.notes().is_empty() && p.preferred().is_none());
    // without a profile on the clock the origin is 0.
    let alone = file(ABC, &sampled("none", "5", "9", "[0]", "1"));
    let p = forced(&alone).unwrap();
    assert_eq!((p.origin(), p.duration()), (0, 0));
}

#[test]
fn a_close_names_the_innermost_open_frame() {
    const MATCH: &str = "speedscope close must match the last open frame";
    const OPEN: &str = "speedscope profile ends with open frames";
    // two frames with one name: they are one symbol and still two indices.
    let frames = r#"[{"name":"same"},{"name":"same"},{"name":"other"}]"#;
    for (short, expected) in [
        ("C0@0", MATCH),
        ("O0@1 C1@2", MATCH),
        ("O0@1 O2@2 C0@3 C2@4", MATCH),
        ("O0@1 C0@2 C0@3", MATCH),
        ("O0@0", OPEN),
        ("O0@1 O1@2 C1@3", OPEN),
        ("O0@1 C0@2 O2@3", OPEN),
    ] {
        for unit in ["nanoseconds", "none"] {
            assert_eq!(
                flaw(&file(frames, &evented(unit, "0", "10", &events(short)))),
                expected,
                "{short}"
            );
        }
    }
    let nested = evented("nanoseconds", "0", "10", &events("O0@1 O1@2 C1@3 C0@5"));
    let p = forced(&file(frames, &nested)).unwrap();
    assert_eq!(p.symbols().len(), 2);
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [
            (0, vec!["same"], 1),
            (1, vec!["same", "same"], 1),
            (2, vec!["same"], 2)
        ]
    );
}

#[test]
fn stretches_and_calls_of_no_width() {
    // a parent and a child of no width at one tick, then idle time, then
    // a call whose whole width belongs to its child.
    let short = "O0@2 O1@2 C1@2.4 C0@2.4 O2@5 O1@5 C1@8 C2@8 O0@9 C0@9";
    let p = forced(&file(
        ABC,
        &evented("nanoseconds", "0", "10", &events(short)),
    ))
    .unwrap();
    let t = &p.tracks()[0];
    assert_eq!(rows(&p, t), [(3, vec!["c", "b"], 3)]);
    // one mark for each call of no width, in the order they opened.
    assert_eq!(marks(&p, t), [(0, "a"), (0, "b"), (7, "a")]);
    // a call with a width is a span.
    let spans: Vec<_> = t.spans().iter().map(evp_model::Span::range).collect();
    assert_eq!(spans, [3..6, 3..6]);
    assert_eq!((p.origin(), p.duration()), (2, 8));
    // a track of marks alone is kept.
    let p = forced(&file(
        ABC,
        &evented("seconds", "0", "1", &events("O0@0.5 C0@0.5")),
    ))
    .unwrap();
    assert_eq!(marks(&p, &p.tracks()[0]), [(0, "a")]);
    assert_eq!(p.origin(), 500_000_000);
    // without a clock there is nothing to keep.
    let alone = file(ABC, &evented("none", "0", "1", &events("O0@1 C0@1")));
    assert_eq!(refusal(&alone), BuildError::Empty);
}

#[test]
fn both_encodings_hold_1024_frames() {
    let stack = |depth: usize| {
        let indices = vec!["0"; depth].join(",");
        file(
            ABC,
            &sampled("none", "0", "1", &format!("[{indices}]"), "1"),
        )
    };
    let calls = |depth: usize, unit: &str| {
        let mut short = String::new();
        for i in 0..depth {
            write!(short, "O0@{i} ").unwrap();
        }
        for i in 0..depth {
            write!(short, "C0@{} ", depth + i).unwrap();
        }
        file(ABC, &evented(unit, "0", "5000", &events(&short)))
    };
    let deepest = |p: &Profile| {
        let samples = p.tracks()[0].samples();
        samples.iter().map(|s| p.depth(s.path)).max().unwrap()
    };
    assert_eq!(deepest(&forced(&stack(1024)).unwrap()), 1024);
    let too_deep = BuildError::Limit {
        limit: Limit::Depth,
        max: 1024,
    };
    assert_eq!(refusal(&stack(1025)), too_deep);
    for unit in ["nanoseconds", "none"] {
        assert_eq!(deepest(&forced(&calls(1024, unit)).unwrap()), 1024);
        assert_eq!(refusal(&calls(1025, unit)), too_deep);
    }
    // the caller's limit is the one that counts, also for a sample
    // that weighs nothing.
    let limits = Limits {
        depth: 2,
        ..Limits::default()
    };
    let text = file(ABC, &sampled("none", "0", "1", "[0],[0,1,2]", "1,0"));
    let error = decode_as(Format::Speedscope, text.as_bytes(), limits).unwrap_err();
    assert_eq!(
        error.to_string(),
        "speedscope: the recording exceeds 2 frames in one call path"
    );
}

// ---- clock ----

/// what is said of a file whose earliest `startValue` is `start` ns.
fn below_zero(start: i128) -> String {
    format!("The file's clock starts below zero: its earliest startValue is {start} ns.")
}

#[test]
fn a_clock_below_zero_keeps_its_origin() {
    for (unit, start, at, base, origin) in [
        ("nanoseconds", "-5", "-5", -5, -5),
        // the first record may come later, and even above zero.
        ("nanoseconds", "-5", "-2", -5, -2),
        ("nanoseconds", "-5", "3", -5, 3),
        ("milliseconds", "-2", "-1.5", -2_000_000, -1_500_000),
        // a half rounds up, as it does above zero.
        ("nanoseconds", "-1.5", "-1.5", -1, -1),
        ("nanoseconds", "-1.6", "-1.6", -2, -2),
    ] {
        let calls = events(&format!("O0@{at} C0@4"));
        let text = file(ABC, &evented(unit, start, "4", &calls));
        let p = forced(&text).unwrap();
        assert_eq!(p.origin(), origin, "{start} {at}");
        assert_eq!(p.notes(), [below_zero(base)], "{start} {at}");
    }
    // a start that an i64 cannot hold.
    let first = "-18446744073709551615";
    let calls = events(&format!("O0@{first} C0@0"));
    let p = forced(&file(ABC, &evented("nanoseconds", first, "0", &calls))).unwrap();
    assert_eq!(
        (p.origin(), p.duration()),
        (-i128::from(u64::MAX), u64::MAX)
    );
    // less than half a nanosecond below zero is zero.
    let calls = events("O0@-0.4 C0@4");
    let p = forced(&file(ABC, &evented("nanoseconds", "-0.4", "4", &calls))).unwrap();
    assert_eq!((p.origin(), p.notes().len()), (0, 0));
}

#[test]
fn a_clock_range_must_fit() {
    const OVERFLOW: &str = "speedscope clock range or weight overflow";
    // the last tick is a valid place to start.
    let last = "18446744073709551615";
    let p = forced(&file(ABC, &sampled("nanoseconds", last, last, "[0]", "1"))).unwrap();
    assert_eq!(p.origin(), i128::from(u64::MAX));
    // one profile starts below zero, and the other ends 2^64 ns later.
    let profiles = [
        sampled("nanoseconds", "-1", "0", "[0]", "1"),
        evented(
            "nanoseconds",
            "0",
            last,
            &events(&format!("O0@0 C0@{last}")),
        ),
    ]
    .join(",");
    assert_eq!(flaw(&file(ABC, &profiles)), OVERFLOW);
    // samples that run past the last tick.
    let past = sampled("nanoseconds", last, last, "[0],[0]", "1,1");
    assert_eq!(flaw(&file(ABC, &past)), OVERFLOW);
    // without a clock, the distance from the start is what must fit.
    let far = evented(
        "bytes",
        &format!("-{last}"),
        "1",
        &events(&format!("O0@-{last} C0@1")),
    );
    assert_eq!(flaw(&file(ABC, &far)), OVERFLOW);
    let near = evented(
        "bytes",
        &format!("-{last}"),
        "0",
        &events(&format!("O0@-{last} C0@0")),
    );
    assert_eq!(
        forced(&file(ABC, &near)).unwrap().tracks()[0].total(),
        u64::MAX
    );
    // weights that add up past 64 bits.
    let sum = sampled("bytes", "0", "1", "[0],[0]", &format!("{last},1"));
    assert_eq!(flaw(&file(ABC, &sum)), OVERFLOW);
    let sum = sampled("seconds", "0", "1", "[0],[0]", "18446744073.709551615,1e-9");
    assert_eq!(flaw(&file(ABC, &sum)), OVERFLOW);
}

// ---- the default track ----

#[test]
fn the_active_profile_is_the_preferred_track() {
    let profiles = [
        sampled("none", "0", "1", "[0]", "0"),
        sampled("none", "0", "1", "[0]", "1"),
        sampled("none", "0", "1", "[0]", "2"),
    ]
    .join(",");
    let preferred = |active: &str| {
        let text = format!(
            r#"{{"activeProfileIndex":{active},"shared":{{"frames":{ABC}}},"profiles":[{profiles}]}}"#
        );
        let p = forced(&text).unwrap();
        assert_eq!(p.tracks().len(), 2);
        p.preferred()
            .map(|track| (TrackId::index(track), p.track(track).total()))
    };
    // profile 0 is empty and dropped, so profile 2 is track 1.
    assert_eq!(preferred("2"), Some((1, 2)));
    assert_eq!(preferred("1"), Some((0, 1)));
    // the active profile left no track.
    assert_eq!(preferred("0"), None);
    // a hint that names no profile is not followed, and not refused.
    for active in [
        "3",
        "-1",
        "1.0",
        "1e0",
        "\"1\"",
        "null",
        "[1]",
        "{\"index\":1}",
        "true",
        "18446744073709551616",
    ] {
        assert_eq!(preferred(active), None, "{active}");
    }
    // when the member comes twice the last one counts.
    assert_eq!(preferred("1,\"activeProfileIndex\":2"), Some((1, 2)));
    assert_eq!(preferred("1,\"activeProfileIndex\":null"), None);
}

// ---- errors ----

#[test]
fn the_first_profile_that_fails_is_the_one_reported() {
    const OUTSIDE: &str = "speedscope frame index outside shared.frames";
    const UNIT: &str = "expected a speedscope time unit, bytes or none";
    const MATCH: &str = "speedscope close must match the last open frame";
    let good = sampled("none", "0", "1", "[0]", "1");
    let bad_samples = sampled("none", "0", "1", "[9]", "1");
    let bad_unit = sampled("hours", "0", "1", "[0]", "1");
    let bad_events = evented("nanoseconds", "0", "1", &events("C0@0"));
    let no_name = r#"{"type":"sampled"}"#.to_owned();
    for (profiles, expected) in [
        (vec![&bad_samples, &bad_unit], OUTSIDE),
        (vec![&bad_unit, &bad_samples], UNIT),
        (vec![&good, &bad_unit, &bad_samples], UNIT),
        // an evented profile before a sampled one is read before it.
        (vec![&bad_events, &bad_samples], MATCH),
        (vec![&bad_samples, &bad_events], OUTSIDE),
        (vec![&bad_events, &no_name], MATCH),
        (vec![&good, &bad_events, &bad_unit], MATCH),
    ] {
        let profiles: Vec<_> = profiles.into_iter().map(String::as_str).collect();
        assert_eq!(flaw(&file(ABC, &profiles.join(","))), expected);
    }
    let text = file(ABC, &[good.as_str(), &no_name].join(","));
    let at = column(&text, &no_name);
    assert_eq!(
        flaw(&text),
        format!("invalid speedscope profiles at line 1, column {at}")
    );
    // inside one profile the header comes first, whatever the order
    // of its members.
    let text = file(ABC, &bad_samples.replace("\"none\"", "\"hours\""));
    assert_eq!(flaw(&text), UNIT);
    // the frame table is read before any profile.
    let text = file(r#"[{"name":7}]"#, &bad_unit);
    assert!(flaw(&text).starts_with("invalid speedscope frames at "));
}

#[test]
fn sampled_inputs_that_are_refused() {
    let frames = r#"[{"name":"secret"},{"name":"other"}]"#;
    let text = |unit: &str, samples: &str, weights: &str| {
        let profile = sampled(unit, "0", "1", samples, weights).replace("\"s\"", "\"secret\"");
        file(frames, &profile)
    };
    for (unit, samples, weights, expected) in [
        (
            "bytes",
            "[0]",
            "1.00001",
            "speedscope bytes and counts must be whole numbers",
        ),
        (
            "none",
            "[0]",
            "1e-200",
            "speedscope bytes and counts must be whole numbers",
        ),
        (
            "none",
            "[0]",
            "18446744073709551616",
            "speedscope clock range or weight overflow",
        ),
        (
            "bytes",
            "[0],[0]",
            "18446744073709551615,1",
            "speedscope clock range or weight overflow",
        ),
        (
            "none",
            "[0],[0]",
            "1",
            "speedscope samples and weights must have equal lengths",
        ),
        (
            "none",
            "[0]",
            "1,2",
            "speedscope samples and weights must have equal lengths",
        ),
        ("none", "[0]", "-1", "negative speedscope sample weight"),
        (
            "none",
            "[2]",
            "1",
            "speedscope frame index outside shared.frames",
        ),
        (
            "none",
            "[0],[2]",
            "1,0",
            "speedscope frame index outside shared.frames",
        ),
        (
            "seconds",
            "[0]",
            "1e200",
            "invalid or overflowing speedscope time",
        ),
        (
            "seconds",
            "[0],[0]",
            "1,-1e-80",
            "negative speedscope sample weight",
        ),
        (
            "secret",
            "[0]",
            "1",
            "expected a speedscope time unit, bytes or none",
        ),
    ] {
        assert_eq!(flaw(&text(unit, samples, weights)), expected);
    }
    for (unit, samples, weights, part) in [
        ("none", "[\"secret\"]", "1", "frame indices"),
        ("seconds", "[0]", "\"secret\"", "weights"),
    ] {
        let message = flaw(&text(unit, samples, weights));
        assert!(
            message.starts_with(&format!("invalid speedscope {part} at line 1, column ")),
            "{message}"
        );
        assert!(!message.contains("secret"));
    }
    // nothing is left of a profile whose only weight is zero.
    let error = forced(&text("none", "[0]", "0")).unwrap_err().to_string();
    assert_eq!(
        error,
        "speedscope: no samples, intervals or marks that can be used"
    );
    let p = forced(&text("bytes", "[0]", "18446744073709551615")).unwrap();
    assert_eq!(p.tracks()[0].total(), u64::MAX);
}

#[test]
fn evented_inputs_that_are_refused() {
    let frames = r#"[{"name":"secret"},{"name":"secret"}]"#;
    for (short, expected) in [
        ("O0@0", "speedscope profile ends with open frames"),
        ("C0@0", "speedscope close must match the last open frame"),
        (
            "O0@1 C1@2",
            "speedscope close must match the last open frame",
        ),
        (
            "O0@1.2 C0@1.1",
            "speedscope events must be ordered between startValue and endValue",
        ),
        (
            "O0@-1 C0@4",
            "speedscope events must be ordered between startValue and endValue",
        ),
        (
            "O0@0 C0@11",
            "speedscope events must be ordered between startValue and endValue",
        ),
        ("O2@0 C2@1", "speedscope frame index outside shared.frames"),
        ("X0@1", "speedscope event type must be O or C"),
    ] {
        let profile = evented("nanoseconds", "0", "10", &events(short));
        let message = flaw(&file(frames, &profile.replace("\"e\"", "\"secret\"")));
        assert_eq!(message, expected, "{short}");
        assert!(message.contains("speedscope") && !message.contains("secret"));
    }
    // a place that is no number is found by where it stands.
    let profile = evented("nanoseconds", "0", "10", &events("O0@\"secret\""));
    let text = file(frames, &profile.replace("\"e\"", "\"secret\""));
    let at = column(&text, r#""at":"secret""#) + 5;
    let message = flaw(&text);
    assert_eq!(
        message,
        format!("invalid speedscope events at line 1, column {at}")
    );
    assert!(!message.contains("secret"));
}

#[test]
fn messages_hold_no_text_of_the_input() {
    let secret = "s3cret".repeat(20_000);
    let good = sampled("none", "0", "1", "[0]", "1");
    let event = |kind: &str, frame: &str, at: &str| {
        let event = format!(r#"{{"type":"{kind}","frame":{frame},"at":{at}}}"#);
        file(ABC, &evented("nanoseconds", "0", "9", &event))
    };
    let digits = "7".repeat(100_000);
    let inputs = [
        // names past the model's limit, and names of things that fail later.
        file(&format!(r#"[{{"name":"{secret}"}}]"#), &good),
        file(&format!(r#"[{{"name":"a","file":"{secret}"}}]"#), &good),
        file(
            &format!(r#"[{{"name":"s3cret","file":"s3cret"}},{{"name":{secret}}}]"#),
            &good,
        ),
        file(&format!(r#"[{{"name":"a","line":"{secret}"}}]"#), &good),
        file(
            &format!(r#"[{{"name":"a","{secret}":1,"col":"{secret}"}}]"#),
            &good,
        ),
        file(ABC, &good.replace("\"s\"", &format!("\"{secret}\""))),
        file(ABC, &good.replace("\"none\"", &format!("\"{secret}\""))),
        file(ABC, &good.replace("\"sampled\"", &format!("\"{secret}\""))),
        file(ABC, &good.replace(":0,", &format!(":\"{secret}\","))),
        file(
            ABC,
            &sampled("none", "0", "1", &format!("[\"{secret}\"]"), "1"),
        ),
        file(ABC, &sampled("none", "0", "1", &format!("[{digits}]"), "1")),
        file(
            ABC,
            &sampled("none", "0", "1", "[0]", &format!("\"{secret}\"")),
        ),
        file(ABC, &sampled("none", "0", "1", "[0]", &digits)),
        file(
            ABC,
            &sampled("seconds", "0", "1", "[0]", &format!("0.{digits}e99")),
        ),
        file(ABC, &sampled("none", "0", &digits, "[0]", "1")),
        event(&secret, "0", "0"),
        event("O", &format!("\"{secret}\""), "0"),
        event("O", "0", &format!("\"{secret}\"")),
        event("O", &digits, "0"),
        event("O", "0", &digits),
        format!(r#"{{"shared":"{secret}","profiles":[]}}"#),
        format!(r#"{{"shared":{{"frames":{ABC}}},"profiles":"{secret}"}}"#),
        format!(r#"{{"{secret}":"{secret}","shared":{{"frames":{ABC}}}}}"#),
        format!(r#"{{"{secret}":"{secret}","profiles":[]}}"#),
        format!(r#"{{"shared":{{"frames":{ABC}}},"profiles":[{good}],"x":"{secret}"#),
        format!(r#"["{secret}"]"#),
    ];
    for (i, text) in inputs.iter().enumerate() {
        let message = forced(text).unwrap_err().to_string();
        assert!(!message.contains("s3cret"), "{i}: {message}");
        assert!(!message.contains("7777"), "{i}: {message}");
        assert!(message.len() < 200, "{i}: {}", message.len());
        assert!(message.starts_with("speedscope: "), "{i}: {message}");
    }
}

#[test]
fn a_position_is_counted_in_the_whole_document() {
    let text = "{\n \"shared\": {\"frames\": [{\"name\": \"é\"}]},\n \"profiles\": [\n  \
                {\"type\": \"sampled\", \"name\": \"é\", \"unit\": \"none\",\n   \
                \"startValue\": 0, \"endValue\": 1,\n   \
                \"samples\": [[0], [é]],\n   \"weights\": [1, 1]}]}";
    assert_eq!(flaw(text), "invalid speedscope file at line 6, column 22");
    let text = text.replace("[é]", "[0.5]");
    assert_eq!(
        flaw(&text),
        "invalid speedscope frame indices at line 6, column 22"
    );
    let text = text.replace("[1, 1]", "[1,\n  \"é\", true]");
    assert_eq!(
        flaw(&text.replace("[0.5]", "[0]")),
        "invalid speedscope weights at line 8, column 3"
    );
}

#[test]
fn nesting_is_bounded_and_the_last_member_counts() {
    let good = sampled("none", "0", "1", "[0]", "1");
    let nested = |depth: usize| {
        format!(
            r#"{{"x":{}{},"shared":{{"frames":{ABC}}},"profiles":[{good}]}}"#,
            "[".repeat(depth),
            "]".repeat(depth)
        )
    };
    assert_eq!(forced(&nested(127)).unwrap().tracks()[0].total(), 1);
    assert_eq!(
        flaw(&nested(128)),
        "invalid speedscope file at line 1, column 133"
    );
    // far past the limit: refused at once, without using the stack.
    let deep = format!(r#"{{"shared":{{"frames":[{}"#, "[".repeat(3_000_000));
    assert!(flaw(&deep).starts_with("invalid speedscope file at line 1, column "));
    // in every object that is read, the last of a repeated member.
    let frames = r#"[{"name":"first","name":"last","file":"a.c","file":null,"line":1,"line":2}]"#;
    let profile = r#"{"type":"evented","type":"sampled","name":"n","name":"m",
        "unit":"seconds","unit":"none","startValue":5,"startValue":0,"endValue":0,"endValue":9,
        "samples":[[9]],"samples":[[0]],"weights":[7],"weights":[3]}"#;
    let text = format!(
        r#"{{"shared":{{"frames":[]}},"shared":{{"frames":{ABC},"frames":{frames}}},"profiles":[{profile}]}}"#
    );
    let p = forced(&text).unwrap();
    assert_eq!(
        shape(&p.tracks()[0]),
        ("m", Kind::Aggregate, Unit::Count, 3)
    );
    let symbol = &p.symbols()[0];
    assert_eq!((&*symbol.name, &*symbol.file, symbol.line), ("last", "", 2));
    assert_eq!(p.symbols().len(), 1);
}

// ---- limits ----

#[test]
fn the_frame_table_holds_500_000_frames() {
    let table = |frames: usize| {
        let mut text = String::from("[");
        for i in 0..frames {
            text += if i == 0 {
                "{\"name\":\"f\"}"
            } else {
                ",{\"name\":\"f\"}"
            };
        }
        text + "]"
    };
    let profile = sampled("none", "0", "1", "[499999]", "1");
    let p = forced(&file(&table(500_000), &profile)).unwrap();
    assert_eq!((p.symbols().len(), p.tracks()[0].total()), (1, 1));
    assert_eq!(
        flaw(&file(&table(500_001), &profile)),
        "too many speedscope frames"
    );
}

#[test]
fn samples_and_events_are_counted_together() {
    // samples that weigh nothing leave no record, so only the decoder's
    // own count can stop them.
    let text = |samples: usize| {
        let stacks = vec!["[]"; samples].join(",");
        let weights = vec!["0"; samples].join(",");
        let profiles = [
            sampled("none", "0", "1", &stacks, &weights),
            evented("none", "0", "9", &events("O0@1 C0@3")),
        ]
        .join(",");
        file(ABC, &profiles)
    };
    let p = forced(&text(3_999_998)).unwrap();
    assert_eq!(
        shape(&p.tracks()[0]),
        ("e", Kind::Aggregate, Unit::Count, 2)
    );
    assert_eq!(
        flaw(&text(3_999_999)),
        "too many speedscope samples or events"
    );
}

#[test]
fn the_models_limits_are_the_callers() {
    let profiles = [
        sampled("none", "0", "9", "[0],[0,1],[0,1,2]", "1,1,1"),
        evented("nanoseconds", "0", "9", &events("O2@1 C2@1 O2@2 C2@3")),
    ]
    .join(",");
    let text = file(ABC, &profiles);
    assert!(forced(&text).is_ok());
    for (limits, expected) in [
        (
            Limits {
                symbols: 2,
                ..Limits::default()
            },
            "speedscope: the recording exceeds 2 symbols",
        ),
        (
            Limits {
                tracks: 1,
                ..Limits::default()
            },
            "speedscope: the recording exceeds 1 tracks",
        ),
        (
            Limits {
                records: 4,
                ..Limits::default()
            },
            "speedscope: the recording exceeds 4 samples and marks",
        ),
        (
            Limits {
                paths: 3,
                ..Limits::default()
            },
            "speedscope: the recording exceeds 3 call paths",
        ),
        (
            Limits {
                label_bytes: 0,
                ..Limits::default()
            },
            "speedscope: the recording exceeds 0 bytes in one name",
        ),
        (
            Limits {
                text_bytes: 4,
                ..Limits::default()
            },
            "speedscope: the recording exceeds 4 bytes of names",
        ),
    ] {
        let error = decode_as(Format::Speedscope, text.as_bytes(), limits).unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
    // profiles before the one too many are still read first.
    let limits = Limits {
        tracks: 1,
        ..Limits::default()
    };
    let bad = [sampled("none", "0", "9", "[9]", "1"), profiles].join(",");
    let error = decode_as(Format::Speedscope, file(ABC, &bad).as_bytes(), limits).unwrap_err();
    assert_eq!(
        error.to_string(),
        "speedscope: speedscope frame index outside shared.frames"
    );
    // a profile is a track before it is known to be empty.
    let empty = [
        sampled("none", "0", "9", "[0]", "0"),
        sampled("none", "0", "9", "[0]", "1"),
    ]
    .join(",");
    let error = decode_as(Format::Speedscope, file(ABC, &empty).as_bytes(), limits).unwrap_err();
    assert_eq!(
        error.to_string(),
        "speedscope: the recording exceeds 1 tracks"
    );
    // a name past the limit is the model's to refuse.
    let long = sampled("none", "0", "1", "[0]", "1")
        .replace("\"s\"", &format!("\"{}\"", "n".repeat(65_537)));
    assert_eq!(
        refusal(&file(ABC, &long)),
        BuildError::Limit {
            limit: Limit::LabelBytes,
            max: 65_536
        }
    );
}

// ---- robustness ----

/// Valid documents that together use every member the decoder reads.
fn documents() -> Vec<String> {
    let frames = r#"[{"name":"root","file":null,"line":null,"col":null},
        {"name":"λ \"q\" \u00e9\ud83d\ude00","file":"src/ui.js","line":11,"col":0},
        {"name":"_ZN3foo3bar17h0123456789abcdefE","line":-3},{"name":"  "}]"#;
    let mixed = [
        sampled(
            "seconds",
            "42.0",
            "43",
            "[0],[0,1,1],[],[2]",
            "0.0,0.125,5e-3,0.375",
        ),
        sampled("bytes", "0", "3024", "[0,1],[0],[]", "1024.0,2e3,1"),
        evented(
            "microseconds",
            "41999999.5",
            "43e6",
            &events(
                "O0@42000000 O1@42000000.004 C1@42000000.006 C0@42000001 O3@42000002 C3@42000002",
            ),
        ),
        evented(
            "none",
            "3",
            "80",
            &events("O0@4 O1@6 C1@10 C0@10 O1@50 C1@53"),
        ),
    ]
    .join(",\n");
    let extras = format!(
        r#" {{"$schema":"https://www.speedscope.app/file-format-schema.json","name":"run",
        "activeProfileIndex":1,"exporter":"test@1","shared":{{"frames":{frames},"x":[1,{{}}]}},
        "profiles":[{mixed}]}} "#
    );
    let below = file(
        ABC,
        &[
            evented("milliseconds", "0", "1", &events("O0@1e-6 C0@4e-6")),
            evented(
                "seconds",
                "-1e-9",
                "1",
                &events("O0@-1e-9 C0@1.5e-9 O1@0.3 C1@0.30000000000000004"),
            ),
            sampled(
                "nanoseconds",
                "0",
                "1",
                "[0],[1],[1],[1]",
                "0.25,0.5,0.25,0",
            ),
        ]
        .join(","),
    );
    vec![
        extras,
        below,
        file(ABC, &sampled("none", "0", "2", "[0],[0,1]", "1,1")),
    ]
}

#[test]
fn documents_cut_short_or_damaged_never_panic() {
    let started = Instant::now();
    let read = |bytes: &[u8]| decode_as(Format::Speedscope, bytes, Limits::default());
    let structural = b"[]{},:\"\\0123456789-+.eEOCnulltrue \n\x00\xff";
    // xorshift64, from a fixed seed.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let (mut accepted, mut refused) = (0, 0);
    for text in documents() {
        let whole = text.as_bytes();
        assert!(read(whole).is_ok(), "{text}");
        // an object that is cut short is never a document.
        for cut in 0..whole.trim_ascii_end().len() {
            assert!(read(&whole[..cut]).is_err(), "cut at {cut}");
        }
        let mut damaged = whole.to_vec();
        for round in 0..3_000 {
            let at = usize::try_from(next()).unwrap_or(usize::MAX) % damaged.len();
            let byte = if round % 2 == 0 {
                next().to_le_bytes()[0]
            } else {
                structural[usize::try_from(next()).unwrap_or(0) % structural.len()]
            };
            let before = std::mem::replace(&mut damaged[at], byte);
            // one more change in every fourth round.
            let other = usize::try_from(next()).unwrap_or(usize::MAX) % damaged.len();
            let kept = damaged[other];
            if round % 4 == 3 {
                damaged[other] = structural[round % structural.len()];
            }
            match read(&damaged) {
                Ok(_) => accepted += 1,
                Err(_) => refused += 1,
            }
            damaged[other] = kept;
            damaged[at] = before;
        }
        assert_eq!(damaged, whole);
    }
    // both outcomes occur: a changed digit still reads, a changed
    // bracket does not.
    assert!(accepted > 100 && refused > 1_000, "{accepted} {refused}");
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[test]
fn a_large_file_is_read_in_one_pass_per_sample() {
    // deep stacks that share their callers, and stacks that share nothing.
    let frames = (0..2_000)
        .map(|i| {
            format!(
                r#"{{"name":"f{i}","file":"src/m{}.rs","line":{i}}}"#,
                i % 40
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let (mut samples, mut weights) = (String::new(), String::new());
    let n: u64 = 150_000;
    for i in 0..n {
        let depth = 20 + i % 40;
        let leaf = i % 1_900;
        samples += "[";
        for level in 0..depth {
            write!(samples, "{},", level + (i / 5_000) % 3).unwrap();
        }
        write!(samples, "{}],", 100 + leaf).unwrap();
        weights += "0.0001,";
    }
    samples.pop();
    weights.pop();
    let mut calls = String::new();
    for i in 0..n / 2 {
        let frame = i % 2_000;
        write!(calls, "O{frame}@{} C{frame}@{} ", 2 * i, 2 * i + 1).unwrap();
    }
    let profiles = [
        sampled("seconds", "0", "15", &samples, &weights),
        evented("microseconds", "0", "150000", &events(&calls)),
    ]
    .join(",");
    let text = file(&format!("[{frames}]"), &profiles);
    let started = Instant::now();
    let p = forced(&text).unwrap();
    let elapsed = started.elapsed();
    let [points, spans] = p.tracks() else {
        panic!()
    };
    assert_eq!(points.samples().len(), 150_000);
    assert_eq!(points.total(), 15_000_000_000);
    assert_eq!(spans.samples().len(), 75_000);
    assert_eq!(spans.total(), 75_000_000);
    assert_eq!(p.symbols().len(), 2_000);
    assert_eq!(p.duration(), 14_999_900_001);
    // generous: unoptimized, this whole test ran in under two seconds
    // where it was written, building the text included.
    assert!(elapsed < Duration::from_secs(20), "{elapsed:?}");
}
