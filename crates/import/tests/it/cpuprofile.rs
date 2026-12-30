//! V8 `.cpuprofile` files.
// fixtures name a profile and tracks with one letter.
#![allow(clippy::many_single_char_names)]

use evp_import::{Format, ImportError, Limits, Options, decode, decode_as};
use evp_model::{BuildError, Kind, Limit, PathId, Profile, Track, Unit};
use std::fmt::Write;

fn read(text: &str) -> Result<Profile, ImportError> {
    decode_as(Format::CpuProfile, text.as_bytes(), Limits::default())
}

fn flaw(text: &str) -> String {
    match read(text) {
        Err(ImportError::Malformed { format, what }) => {
            assert_eq!(format, "cpuprofile");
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

/// Name, file and line of every symbol, in the order they were met.
fn symbols(p: &Profile) -> Vec<(&str, &str, u32)> {
    p.symbols()
        .iter()
        .map(|s| {
            assert_eq!(&*s.module, "");
            (&*s.name, &*s.file, s.line)
        })
        .collect()
}

/// A node that is not sampled and gives its name to no message.
const N: &str = r#"{"id":1,"callFrame":{"functionName":"secret"}}"#;

const MISSING: &str = "a CPU profile sample or link names a node that is not in the profile";
const MISMATCH: &str = "CPU timeDeltas do not match samples: there must be one per sample";
const CYCLE: &str = "cycle in the CPU profile tree: a node is its own ancestor";
const RANGE: &str = "a CPU sample falls outside the clock range that can be held";
const TIME: &str = "a CPU profile startTime or endTime is negative, not a number or too large";
const EMPTY: &str = "the CPU profile has no samples and no positive hit counts";
const ROOTS: &str = "disconnected CPU profile nodes: more than one has no parent";
const OUTSIDE: &str =
    "CPU samples before startTime or after endTime (1). They are kept at their own times";

/// a timed profile: samples with deltas, one of them negative, over
/// sparse ids and a frame that calls itself.
const TIMED: &str = r#"{"nodes":[
  {"id":999999999,"callFrame":{"functionName":"visit","url":"app.js","lineNumber":1,"columnNumber":0},"hitCount":1},
  {"id":30,"callFrame":{"functionName":"visit","url":"app.js","lineNumber":1,"columnNumber":0},"children":[999999999]},
  {"id":4,"callFrame":{"functionName":"(root)","lineNumber":-1,"columnNumber":-1},"children":[30]}],
 "startTime":1700000000123456,"endTime":1700000000123556,
 "samples":[4,30,999999999,30],"timeDeltas":[10,25,-5,5]}"#;

/// no samples: the weight of a node is its `hitCount`.
const HITS: &str = r#"{"nodes":[
  {"id":1,"callFrame":{"functionName":"A"},"children":[2],"hitCount":2},
  {"id":2,"callFrame":{"functionName":"","scriptId":"42"},"hitCount":3}],
 "startTime":10,"endTime":20}"#;

/// the frames V8 makes up, linked by `parent`.
const IDLE: &str = r#"{"nodes":[
  {"id":1,"callFrame":{"functionName":"(root)","scriptId":"0","url":"","lineNumber":-1}},
  {"id":2,"parent":1,"callFrame":{"functionName":"(program)","scriptId":"0"}},
  {"id":3,"parent":1,"callFrame":{"functionName":"(idle)","scriptId":"0"}},
  {"id":4,"parent":1,"callFrame":{"functionName":"(garbage collector)","scriptId":"0"}},
  {"id":5,"parent":1,"callFrame":{"functionName":"run","scriptId":"9","url":"file:///app.js","lineNumber":0}}],
 "samples":[3,5,3,2,4,3],"timeDeltas":[100,100,100,100,100,100],"startTime":1,"endTime":900}"#;

#[test]
fn a_file_is_one_track_named_javascript() {
    let extra = TIMED.replacen('{', r#"{"$vscode":{"x":[1]},"title":null,"head":7,"#, 1);
    for text in [TIMED, &extra, &format!(" \n{TIMED}\n ")] {
        // detection sends an object with `nodes` here.
        let p = decode("capture", text.as_bytes(), &Options::default()).unwrap();
        assert_eq!(p.format(), "cpuprofile");
        let [t] = p.tracks() else { panic!() };
        assert_eq!(
            (t.name(), t.kind(), t.unit(), t.event()),
            ("JavaScript", Kind::Points, Unit::Samples, None)
        );
        assert_eq!((t.thread().pid, t.thread().tid), (None, None));
        quiet(&p);
    }
    // a `traceEvents` that is null is absent, so `nodes` decides.
    let chosen = TIMED.replacen('{', r#"{"traceEvents":null,"#, 1);
    let p = decode("capture", chosen.as_bytes(), &Options::default()).unwrap();
    assert_eq!(p.format(), "cpuprofile");
}

#[test]
fn sparse_ids_preserve_recursion_and_signed_sample_deltas() {
    let p = read(TIMED).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.total(), 4);
    assert_eq!(
        rows(&p, t),
        [
            (0, 1, vec!["(root)"]),
            (20_000, 1, vec!["(root)", "visit", "visit"]),
            (25_000, 1, vec!["(root)", "visit"]),
            (25_000, 1, vec!["(root)", "visit"]),
        ]
    );
    // both `visit` frames are one symbol, and nodes with
    // equal symbol paths share one path.
    assert_eq!(symbols(&p), [("visit", "app.js", 2), ("(root)", "", 0)]);
    assert_eq!(t.samples()[2].path, t.samples()[3].path);
    assert_eq!(p.path_count(), 4);
    // the first sample, not startTime.
    assert_eq!(p.origin(), 1_700_000_000_123_466_000);
    assert_eq!(p.duration(), 25_001);
    // without startTime the clock starts at 0.
    let p = read(&TIMED.replace(
        r#""startTime":1700000000123456,"endTime":1700000000123556,"#,
        "",
    ))
    .unwrap();
    assert_eq!(p.origin(), 10_000);
    assert_eq!(p.tracks()[0].samples()[3].at, 25_000);
}

#[test]
fn a_call_frame_becomes_name_file_and_line() {
    let frames = [
        r#"{"functionName":"visit","url":"app.js","lineNumber":1,"columnNumber":0}"#,
        r#"{"functionName":"(root)","lineNumber":-1,"columnNumber":-1}"#,
        r#"{"functionName":"","scriptId":"42"}"#,
        r#"{"functionName":"f","scriptId":"7","lineNumber":3}"#,
        r#"{"functionName":"f","lineNumber":5}"#,
        // the id of a script is used only when there is no url, and
        // 0 says there is no script.
        r#"{"functionName":"f","scriptId":"7","url":"a.js","lineNumber":3,"columnNumber":9}"#,
        r#"{"functionName":"f","scriptId":42,"columnNumber":9}"#,
        r#"{"functionName":"g","scriptId":"0","lineNumber":0}"#,
        r#"{"functionName":"g","scriptId":0}"#,
        r#"{"functionName":"g","scriptId":""}"#,
        r#"{"functionName":"g","scriptId":{"x":1},"url":null,"lineNumber":null}"#,
        // two functions without a name stay apart by file and line.
        r#"{"functionName":" \t","url":"a.js","lineNumber":0}"#,
        r#"{"functionName":"","url":"a.js","lineNumber":1}"#,
        r#"{"functionName":"","url":"b.js","lineNumber":1}"#,
        // the column is not read, whatever it holds.
        r#"{"functionName":"","url":"b.js","lineNumber":1,"columnNumber":"x","more":[]}"#,
        r#"{"functionName":"_ZN3foo3bar17h0123456789abcdefE","lineNumber":2147483647}"#,
        r#"{"url":"first","functionName":"first","url":"λ.js","functionName":"last"}"#,
    ];
    let mut text = String::from(r#"{"nodes":[{"id":0,"callFrame":{"functionName":"top"}}"#);
    for (n, frame) in frames.iter().enumerate() {
        write!(
            text,
            r#",{{"id":{},"parent":0,"hitCount":1,"callFrame":{frame}}}"#,
            n + 1
        )
        .unwrap();
    }
    let p = read(&format!("{text}]}}")).unwrap();
    assert_eq!(
        symbols(&p),
        [
            ("top", "", 0),
            ("visit", "app.js", 2),
            ("(root)", "", 0),
            ("(anonymous)", "script 42", 0),
            ("f", "script 7", 4),
            ("f", "", 6),
            ("f", "a.js", 4),
            ("f", "script 42", 0),
            ("g", "", 1),
            ("g", "", 0),
            ("(anonymous)", "a.js", 1),
            ("(anonymous)", "a.js", 2),
            ("(anonymous)", "b.js", 2),
            ("foo::bar", "", 2_147_483_648),
            ("last", "λ.js", 0),
        ]
    );
    assert_eq!(p.tracks()[0].total(), 17);
    // what a call frame must hold.
    for (frame, column) in [
        ("7", 44),
        ("[]", 44),
        ("null", 44),
        ("{}", 44),
        (r#"{"url":"a.js"}"#, 44),
        (r#"{"functionName":null}"#, 60),
        (r#"{"functionName":7}"#, 60),
        (r#"{"functionName":"f","url":7}"#, 70),
        (r#"{"functionName":"f","lineNumber":1.5}"#, 77),
        (r#"{"functionName":"f","lineNumber":2147483648}"#, 77),
        (r#"{"functionName":"f","lineNumber":-2147483649}"#, 77),
        (r#"{"functionName":"f","lineNumber":"1"}"#, 77),
    ] {
        let text = format!(r#"{{"nodes":[{{"id":1,"hitCount":1,"callFrame":{frame}}}]}}"#);
        assert_eq!(
            flaw(&text),
            format!("invalid CPU nodes at line 1, column {column}"),
            "{frame}"
        );
    }
    let least = r#"{"nodes":[{"id":1,"hitCount":1,"callFrame":{"functionName":"f","lineNumber":-2147483648}}]}"#;
    assert_eq!(symbols(&read(least).unwrap()), [("f", "", 0)]);
}

#[test]
fn unclocked_samples_and_hit_counts_are_alternatives() {
    let p = read(HITS).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        (t.name(), t.kind(), t.unit(), t.total()),
        ("JavaScript", Kind::Aggregate, Unit::Samples, 5)
    );
    assert_eq!(
        rows(&p, t),
        [(0, 2, vec!["A"]), (2, 3, vec!["A", "(anonymous)"])]
    );
    assert_eq!(symbols(&p)[1], ("(anonymous)", "script 42", 0));
    assert_eq!((p.origin(), p.duration()), (0, 0));
    quiet(&p);
    // samples replace the hit counts.
    let counted = HITS.replacen('{', r#"{"samples":[2,2,1],"#, 1);
    let p = read(&counted).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.kind(), Kind::Aggregate);
    assert_eq!(
        rows(&p, t),
        [(0, 1, vec!["A"]), (1, 2, vec!["A", "(anonymous)"])]
    );
    // a node without weight gives no sample, and the
    // order is that of the nodes, not of the samples.
    let p = read(&HITS.replacen('{', r#"{"samples":[2,2],"#, 1)).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, 2, vec!["A", "(anonymous)"])]);
    let p = read(&HITS.replace(r#""hitCount":2"#, r#""hitCount":0"#)).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, 3, vec!["A", "(anonymous)"])]);
    // with deltas the hit counts are not used either.
    let timed = HITS.replacen('{', r#"{"samples":[2],"timeDeltas":[3],"#, 1);
    let p = read(&timed).unwrap();
    assert_eq!(
        (p.tracks()[0].kind(), p.tracks()[0].total()),
        (Kind::Points, 1)
    );
    assert_eq!(p.origin(), 13_000);
    // the times are checked though no mode uses them.
    assert_eq!(
        flaw(&HITS.replace(r#""endTime":20"#, r#""endTime":9"#)),
        "CPU profile endTime precedes startTime"
    );
    assert_eq!(
        flaw(&HITS.replace(r#""endTime":20"#, r#""endTime":"x""#)),
        TIME
    );
    // a total that does not fit is the model's to refuse.
    let large = HITS.replace(r#""hitCount":3"#, r#""hitCount":18446744073709551615"#);
    assert!(matches!(
        read(&large),
        Err(ImportError::Build {
            error: BuildError::TotalOverflow,
            ..
        })
    ));
}

#[test]
fn invalid_profiles_fail_without_echoing_input() {
    let other = r#"{"id":2,"callFrame":{"functionName":"B"}}"#;
    let cases = [
        (r#"{"nodes":[]}"#.to_owned(), EMPTY),
        (format!(r#"{{"nodes":[{N}],"samples":[]}}"#), EMPTY),
        (format!(r#"{{"nodes":[{N}],"samples":[2]}}"#), MISSING),
        (format!(r#"{{"nodes":[{N},{N}],"samples":[1]}}"#), "duplicate CPU node id"),
        (format!(r#"{{"nodes":[{N},{other}],"samples":[1]}}"#), ROOTS),
        (format!(r#"{{"nodes":[{N}],"samples":[1],"timeDeltas":[]}}"#), MISMATCH),
        (format!(r#"{{"nodes":[{N}],"samples":[1],"timeDeltas":[1,2]}}"#), MISMATCH),
        (format!(r#"{{"nodes":[{N}],"samples":[1],"timeDeltas":[-5]}}"#), RANGE),
        (
            format!(r#"{{"nodes":[{N}],"samples":[1],"timeDeltas":[9223372036854775807]}}"#),
            RANGE,
        ),
        (
            format!(r#"{{"nodes":[{N}],"startTime":10,"endTime":1,"samples":[1]}}"#),
            "CPU profile endTime precedes startTime",
        ),
        (
            format!(r#"{{"nodes":[{N}],"startTime":18446744073709551615,"samples":[1]}}"#),
            TIME,
        ),
        (
            format!(r#"{{"nodes":[{N}],"samples":["secret"]}}"#),
            "invalid CPU samples at line 1, column 70",
        ),
        (
            r#"{"nodes":[{"id":1,"parent":1,"callFrame":{"functionName":"secret"}}],"samples":[1]}"#
                .to_owned(),
            CYCLE,
        ),
        (
            r#"{"nodes":[{"id":1,"children":[2],"callFrame":{"functionName":"secret"}}],"samples":[1]}"#
                .to_owned(),
            MISSING,
        ),
        // a forced decoder: no member is needed to get this far.
        ("{}".to_owned(), EMPTY),
        (r#"{"nodes":null,"samples":null}"#.to_owned(), EMPTY),
    ];
    for (text, expected) in &cases {
        assert_eq!(flaw(text), *expected, "{text}");
    }
    // a sample after endTime is kept, with a note.
    let late =
        format!(r#"{{"nodes":[{N}],"samples":[1],"timeDeltas":[10],"startTime":5,"endTime":7}}"#);
    let p = read(&late).unwrap();
    assert_eq!(p.notes(), [OUTSIDE]);
    assert_eq!((p.origin(), p.tracks()[0].total()), (15_000, 1));
    // names, ids and urls of any length stay out of messages.
    let secret = "s3cret".repeat(20_000);
    let node = format!(r#"{{"id":1,"callFrame":{{"functionName":"{secret}","url":"{secret}"}}}}"#);
    for text in [
        format!(r#"{{"nodes":[{node}],"samples":[2]}}"#),
        format!(r#"{{"nodes":[{node},{node}]}}"#),
        format!(r#"{{"nodes":[{node}],"samples":["{secret}"]}}"#),
        format!(r#"{{"nodes":[{node}],"samples":[1],"timeDeltas":["{secret}"]}}"#),
        format!(r#"{{"nodes":[{node}],"startTime":"{secret}"}}"#),
        format!(r#"{{"nodes":[{{"id":"{secret}"}}]}}"#),
        format!(r#"{{"nodes":[{{"id":1,"callFrame":{{"functionName":"{secret}","url":7}}}}]}}"#),
        format!(r#"{{"nodes":[{{"id":1,"children":["{secret}"]}}]}}"#),
        format!(r#"{{"nodes":"{secret}"}}"#),
        format!(r#"{{"{secret}":1}}"#),
        format!(r#"{{"nodes":[{node}],"hitCount":1}} {secret}"#),
        format!(r#""{secret}""#),
    ] {
        let message = read(&text).unwrap_err().to_string();
        assert!(!message.contains("s3cret"), "{message}");
        assert!(message.len() < 200, "{message}");
    }
}

#[test]
fn the_nodes_must_be_one_tree() {
    let node = |id: u32, more: &str| {
        format!(r#"{{"id":{id},"callFrame":{{"functionName":"f{id}"}}{more}}}"#)
    };
    let profile = |nodes: &[String]| format!(r#"{{"nodes":[{}],"samples":[1]}}"#, nodes.join(","));
    // `children` and `parent` may both say the same thing, in any order
    // and more than once.
    let agree = profile(&[
        node(3, r#","parent":2"#),
        node(2, r#","parent":1,"children":[3,3]"#),
        node(1, r#","children":[2],"parent":null"#),
    ]);
    let p = read(&agree).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, 1, vec!["f1"])]);
    let deepest = agree.replace(r#""samples":[1]"#, r#""samples":[3]"#);
    let p = read(&deepest).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, 1, vec!["f1", "f2", "f3"])]);
    for (nodes, expected) in [
        // two parents: by `children` twice, and by `children` and `parent`.
        (
            vec![
                node(1, r#","children":[2,3]"#),
                node(2, r#","children":[3]"#),
                node(3, ""),
            ],
            "a CPU profile node has two parents",
        ),
        (
            vec![
                node(1, r#","children":[2,3]"#),
                node(2, ""),
                node(3, r#","parent":2"#),
            ],
            "a CPU profile node has two parents",
        ),
        (vec![node(1, r#","parent":9"#)], MISSING),
        (vec![node(1, r#","children":[9]"#)], MISSING),
        (
            vec![node(1, ""), node(2, ""), node(3, r#","parent":1"#)],
            ROOTS,
        ),
        (
            vec![node(1, ""), node(1, r#","parent":1"#)],
            "duplicate CPU node id",
        ),
        // rings: of one, of two, and one beside a tree.
        (vec![node(1, r#","children":[1]"#)], CYCLE),
        (
            vec![node(1, r#","parent":2"#), node(2, r#","parent":1"#)],
            CYCLE,
        ),
        (
            vec![
                node(1, ""),
                node(2, r#","parent":3"#),
                node(3, r#","parent":2"#),
                node(4, r#","parent":2"#),
            ],
            CYCLE,
        ),
    ] {
        assert_eq!(flaw(&profile(&nodes)), expected, "{nodes:?}");
    }
    // the last `children` and the last `parent` of a node count.
    let last = profile(&[
        node(
            1,
            r#","children":[9],"children":[2],"parent":7,"parent":null"#,
        ),
        node(2, r#","children":[1],"children":null"#),
    ]);
    assert_eq!(read(&last).unwrap().tracks()[0].total(), 1);
}

#[test]
fn a_deep_reversed_graph_is_iterative_and_bounded() {
    // each node the parent of the next, the deepest listed first.
    let chain = |depth: usize, sample: usize, links: &str| {
        let mut text = String::from(r#"{"nodes":["#);
        for id in (1..=depth).rev() {
            let link = match links {
                "parent" if id > 1 => format!(r#","parent":{}"#, id - 1),
                "children" if id < depth => format!(r#","children":[{}]"#, id + 1),
                _ => String::new(),
            };
            write!(
                text,
                r#"{{"id":{id},"callFrame":{{"functionName":"f"}}{link}}},"#
            )
            .unwrap();
        }
        text.pop();
        read(&format!(
            r#"{text}],"samples":[{sample}],"timeDeltas":[1]}}"#
        ))
    };
    for links in ["parent", "children"] {
        let p = chain(1024, 1024, links).unwrap();
        let [sample] = p.tracks()[0].samples() else {
            panic!()
        };
        assert_eq!(p.depth(sample.path), 1024);
        // one more level is refused by the model, with one
        // message in either order of the links.
        let error = chain(1025, 1025, links).unwrap_err();
        assert_eq!(
            error.to_string(),
            "cpuprofile: the recording exceeds 1024 frames in one call path"
        );
        assert!(matches!(
            error,
            ImportError::Build {
                error: BuildError::Limit {
                    limit: Limit::Depth,
                    max: 1024
                },
                ..
            }
        ));
        // a path that no sample needs is never made.
        let p = chain(300_000, 1024, links).unwrap();
        assert_eq!(p.path_count(), 1025);
        // far too deep: refused without walking the stack down.
        assert!(chain(300_000, 300_000, links).is_err());
    }
    // a ring of 300,000 nodes below a root.
    let mut text = String::from(r#"{"nodes":[{"id":0,"callFrame":{"functionName":"root"}}"#);
    for id in 1..=300_000 {
        let parent = if id == 1 { 300_000 } else { id - 1 };
        write!(
            text,
            r#",{{"id":{id},"parent":{parent},"callFrame":{{"functionName":"f"}}}}"#
        )
        .unwrap();
    }
    assert_eq!(flaw(&format!(r#"{text}],"samples":[0]}}"#)), CYCLE);
    // a tree as wide as that one was deep.
    let mut text = String::from(r#"{"nodes":[{"id":0,"callFrame":{"functionName":"root"}}"#);
    for id in 1..=300_000 {
        write!(
            text,
            r#",{{"id":{id},"parent":0,"callFrame":{{"functionName":"f"}}}}"#
        )
        .unwrap();
    }
    let p = read(&format!(r#"{text}],"samples":[300000]}}"#)).unwrap();
    assert_eq!(p.path_count(), 3);
}

#[test]
fn what_the_document_samples_and_deltas_must_hold() {
    // a positional error names the part.
    let after = |members: &str| format!(r#"{{"nodes":[{N}],"samples":{members}}}"#);
    let deltas = |deltas: &str| after(&format!(r#"[1],"timeDeltas":{deltas}"#));
    for (text, expected) in [
        ("[]".to_owned(), "CPU profile at line 1, column 1"),
        ("7".to_owned(), "CPU profile at line 1, column 1"),
        (
            format!(r#"{{"nodes":[{N}]"#),
            "CPU profile at line 1, column 58",
        ),
        (
            format!(r#"{{"nodes":[{N}]}} x"#),
            "CPU profile at line 1, column 60",
        ),
        (
            format!(r#"{{"nodes":[{N},]}}"#),
            "CPU profile at line 1, column 58",
        ),
        // `nodes`, or one of its elements, has the wrong type.
        (
            r#"{"nodes":7}"#.to_owned(),
            "CPU nodes at line 1, column 10",
        ),
        (
            r#"{"nodes":{}}"#.to_owned(),
            "CPU nodes at line 1, column 10",
        ),
        (
            r#"{"nodes":[7]}"#.to_owned(),
            "CPU nodes at line 1, column 11",
        ),
        (
            r#"{"nodes":[[1,{}]]}"#.to_owned(),
            "CPU nodes at line 1, column 11",
        ),
        // `samples` is an array of node ids: integers of 32 bits without
        // a sign.
        (after("7"), "CPU samples at line 1, column 69"),
        (after("[1,4294967296]"), "CPU samples at line 1, column 72"),
        (after("[1,-1]"), "CPU samples at line 1, column 72"),
        (after("[1,1.0]"), "CPU samples at line 1, column 72"),
        // `timeDeltas` is an array of whole numbers of 64 bits with a sign.
        (deltas("{}"), "CPU timeDeltas at line 1, column 86"),
        (deltas("[0.5]"), "CPU timeDeltas at line 1, column 87"),
        (deltas(r#"["1"]"#), "CPU timeDeltas at line 1, column 87"),
        (
            deltas("[9223372036854775808]"),
            "CPU timeDeltas at line 1, column 87",
        ),
    ] {
        assert_eq!(flaw(&text), format!("invalid {expected}"), "{text}");
    }
}

#[test]
fn what_a_node_must_hold() {
    let node = |members: &str| {
        format!(r#"{{"nodes":[{{{members},"callFrame":{{"functionName":"f"}}}}]}}"#)
    };
    for (members, expected) in [
        // id and callFrame are required.
        (r#""hitCount":1"#, "CPU nodes at line 1, column 11"),
        (r#""id":null"#, "CPU nodes at line 1, column 17"),
        (r#""id":-1"#, "CPU nodes at line 1, column 17"),
        (r#""id":1.0"#, "CPU nodes at line 1, column 17"),
        (r#""id":"1""#, "CPU nodes at line 1, column 17"),
        (r#""id":4294967296"#, "CPU nodes at line 1, column 17"),
        (r#""id":1,"parent":"1""#, "CPU nodes at line 1, column 28"),
        (r#""id":1,"parent":-1"#, "CPU nodes at line 1, column 28"),
        (r#""id":1,"hitCount":-1"#, "CPU nodes at line 1, column 30"),
        (r#""id":1,"hitCount":-0"#, "CPU nodes at line 1, column 30"),
        (r#""id":1,"hitCount":1.5"#, "CPU nodes at line 1, column 30"),
        (r#""id":1,"hitCount":"1""#, "CPU nodes at line 1, column 30"),
        (
            r#""id":1,"hitCount":18446744073709551616"#,
            "CPU nodes at line 1, column 30",
        ),
        (
            r#""id":1,"children":7"#,
            "CPU children at line 1, column 30",
        ),
        (
            r#""id":1,"children":{"0":1}"#,
            "CPU children at line 1, column 30",
        ),
        (
            r#""id":1,"children":[1,"2"]"#,
            "CPU children at line 1, column 33",
        ),
        (
            r#""id":1,"children":[1,4294967296]"#,
            "CPU children at line 1, column 33",
        ),
        // beside `children` the part is still the node.
        (
            r#""id":1,"children":[1],"hitCount":"x""#,
            "CPU nodes at line 1, column 45",
        ),
    ] {
        assert_eq!(
            flaw(&node(members)),
            format!("invalid {expected}"),
            "{members}"
        );
    }
    assert_eq!(
        flaw(r#"{"nodes":[{"id":1}]}"#),
        "invalid CPU nodes at line 1, column 11"
    );
    // the largest id and the largest hit count.
    let p = read(&node(r#""id":4294967295,"hitCount":18446744073709551615"#)).unwrap();
    assert_eq!(p.tracks()[0].total(), u64::MAX);
}

#[test]
fn whole_numbers_nulls_and_repeated_members() {
    // a count or a delta is whole in any spelling, and
    // null is absent wherever a member is optional.
    let p = read(
        r#"{"nodes":[{"id":1,"callFrame":{"functionName":"a"},"hitCount":2.0,"children":null,
             "parent":null},{"id":2,"parent":1,"callFrame":{"functionName":"b"},"hitCount":3e0},
             {"id":3,"parent":1,"callFrame":{"functionName":"c"},"hitCount":null}],
            "samples":null,"timeDeltas":null,"startTime":null,"endTime":null}"#,
    )
    .unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [(0, 2, vec!["a"]), (2, 3, vec!["a", "b"])]
    );
    let p = read(&format!(
        r#"{{"nodes":[{N}],"samples":[1,1,1,1],"timeDeltas":[10.0,1e1,-5.000,-0]}}"#
    ))
    .unwrap();
    let times: Vec<_> = p.tracks()[0].samples().iter().map(|s| s.at).collect();
    assert_eq!((p.origin(), times), (10_000, vec![0, 5000, 5000, 10_000]));
    // the last of a repeated member counts, at every level.
    let p = read(&format!(
        r#"{{"samples":[7],"nodes":[],"nodes":[{N}],"timeDeltas":[1,2],"samples":[1],
            "timeDeltas":null,"nodes":[{{"id":5,"id":1,"callFrame":7,
            "callFrame":{{"functionName":"last"}},"hitCount":9}}]}}"#
    ))
    .unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, 1, vec!["last"])]);
    assert_eq!(p.tracks()[0].kind(), Kind::Aggregate);
}

#[test]
fn the_clock_of_a_profile() {
    let timed = |deltas: &str, more: &str| {
        read(&format!(
            r#"{{"nodes":[{N}],"samples":[1,1,1],"timeDeltas":{deltas}{more}}}"#
        ))
    };
    let at = |p: &Profile| {
        let ticks: Vec<_> = p.tracks()[0].samples().iter().map(|s| s.at).collect();
        (p.origin(), ticks)
    };
    // the first delta counts from the start.
    let p = timed("[7,0,2]", "").unwrap();
    assert_eq!(at(&p), (7000, vec![0, 0, 2000]));
    let p = timed("[7,0,2]", r#","startTime":0.5005,"endTime":9.5005"#).unwrap();
    assert_eq!(at(&p), (7501, vec![0, 0, 2000]));
    quiet(&p);
    // outside the stated range a sample is kept and counted.
    let p = timed("[7,0,3]", r#","startTime":1,"endTime":10"#).unwrap();
    assert_eq!(at(&p), (8000, vec![0, 0, 3000]));
    assert_eq!(p.notes(), [OUTSIDE]);
    let p = timed("[-1,1,0]", r#","startTime":1"#).unwrap();
    assert_eq!(at(&p), (0, vec![0, 1000, 1000]));
    assert_eq!(p.notes(), [OUTSIDE]);
    let p = timed("[5,-6,2]", r#","startTime":1,"endTime":5"#).unwrap();
    assert_eq!(at(&p), (0, vec![0, 2000, 6000]));
    assert_eq!(
        p.notes(),
        ["CPU samples before startTime or after endTime (2). They are kept at their own times"]
    );
    // a time that cannot be held, at any sample.
    for (deltas, times) in [
        ("[-1,1,1]", ""),
        ("[0,-1,5]", ""),
        ("[1,1,-3]", r#","startTime":0.001"#),
        ("[1,1,1]", r#","startTime":18446744073709551.613"#),
        ("[9223372036854775807,0,0]", ""),
        (
            "[-9223372036854775808,0,0]",
            r#","startTime":18446744073709551"#,
        ),
    ] {
        match timed(deltas, times) {
            Err(ImportError::Malformed { what, .. }) => assert_eq!(what, RANGE, "{deltas}"),
            other => panic!("{deltas}: {other:?}"),
        }
    }
    let p = timed("[1,1,0]", r#","startTime":18446744073709549.615"#).unwrap();
    assert_eq!(at(&p), (i128::from(u64::MAX) - 1000, vec![0, 1000, 1000]));
    // what startTime and endTime may be.
    for times in [
        r#","startTime":-1"#,
        r#","startTime":-0"#,
        r#","endTime":1e200"#,
        r#","endTime":"5""#,
        r#","startTime":[1]"#,
        r#","startTime":true"#,
        r#","endTime":18446744073709551.616"#,
    ] {
        match timed("[1,1,1]", times) {
            Err(ImportError::Malformed { what, .. }) => assert_eq!(what, TIME, "{times}"),
            other => panic!("{times}: {other:?}"),
        }
    }
    let error = timed("[1,1,1]", r#","startTime":2.0005,"endTime":2"#).unwrap_err();
    assert_eq!(
        error.to_string(),
        "cpuprofile: CPU profile endTime precedes startTime"
    );
    quiet(&timed("[0,0,0]", r#","startTime":2,"endTime":2"#).unwrap());
}

#[test]
fn idle_frames_are_kept_and_the_notes_say_how_much_they_hold() {
    let p = read(IDLE).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.total(), 6);
    assert_eq!(
        rows(&p, t),
        [
            (0, 1, vec!["(root)", "(idle)"]),
            (100_000, 1, vec!["(root)", "run"]),
            (200_000, 1, vec!["(root)", "(idle)"]),
            (300_000, 1, vec!["(root)", "(program)"]),
            (400_000, 1, vec!["(root)", "(garbage collector)"]),
            (500_000, 1, vec!["(root)", "(idle)"]),
        ]
    );
    assert_eq!(
        p.notes(),
        [
            "3 of 6 CPU samples are in (idle), where the thread ran nothing. They count like \
             any other sample"
        ]
    );
    assert_eq!(symbols(&p)[4], ("run", "file:///app.js", 1));
    // without times, and by hit counts, the share is that of the weights.
    let counted = IDLE.replace(r#""timeDeltas":[100,100,100,100,100,100],"#, "");
    assert!(read(&counted).unwrap().notes()[0].starts_with("3 of 6 CPU samples are in (idle)"));
    let hits = HITS.replace(r#""functionName":"""#, r#""functionName":"(idle)""#);
    assert!(read(&hits).unwrap().notes()[0].starts_with("3 of 5 CPU samples are in (idle)"));
    // inside a trace the note covers every profile of the file.
    let trace = format!(
        r#"[{{"ph":"I","name":"CpuProfile","ts":1,"args":{{"data":{{"cpuProfile":{IDLE}}}}}}},
            {{"ph":"I","name":"CpuProfile","ts":1,"tid":2,"args":{{"data":{{"cpuProfile":{HITS}}}}}}}]"#
    );
    let p = decode_as(Format::ChromeTrace, trace.as_bytes(), Limits::default()).unwrap();
    assert_eq!(p.tracks().len(), 2);
    assert!(p.notes()[0].starts_with("3 of 11 CPU samples are in (idle)"));
}

#[test]
fn limits_of_the_decoder_and_of_the_model() {
    // samples: 4,000,000.
    let samples = |count: usize| {
        format!(
            r#"{{"nodes":[{N}],"samples":[1{}]}}"#,
            ",1".repeat(count - 1)
        )
    };
    assert_eq!(
        read(&samples(4_000_000)).unwrap().tracks()[0].total(),
        4_000_000
    );
    assert_eq!(
        flaw(&samples(4_000_001)),
        "more than 4000000 CPU profile samples"
    );
    // links: 2,000,000 over all nodes.
    let links = |count: usize| {
        format!(
            r#"{{"nodes":[{{"id":1,"callFrame":{{"functionName":"a"}},"children":[2{}]}},
                {{"id":2,"callFrame":{{"functionName":"b"}},"children":[3{}]}},
                {{"id":3,"callFrame":{{"functionName":"c"}}}}],"samples":[3]}}"#,
            ",2".repeat(count / 2 - 1),
            ",3".repeat(count - count / 2 - 1)
        )
    };
    let p = read(&links(2_000_000)).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [(0, 1, vec!["a", "b", "c"])]);
    assert_eq!(flaw(&links(2_000_001)), "more than 2000000 CPU node links");
    // deltas can never outnumber the samples that were read.
    let deltas = format!(
        r#"{{"nodes":[{N}],"samples":[1],"timeDeltas":[1{}]}}"#,
        ",1".repeat(100_000)
    );
    assert_eq!(flaw(&deltas), MISMATCH);
    // the model.
    for (limits, expected) in [
        (
            Limits {
                symbols: 1,
                ..Limits::default()
            },
            "cpuprofile: the recording exceeds 1 symbols",
        ),
        (
            Limits {
                records: 3,
                ..Limits::default()
            },
            "cpuprofile: the recording exceeds 3 samples and marks",
        ),
        (
            Limits {
                depth: 2,
                ..Limits::default()
            },
            "cpuprofile: the recording exceeds 2 frames in one call path",
        ),
        (
            Limits {
                label_bytes: 5,
                ..Limits::default()
            },
            "cpuprofile: the recording exceeds 5 bytes in one name",
        ),
    ] {
        let error = decode_as(Format::CpuProfile, TIMED.as_bytes(), limits).unwrap_err();
        assert_eq!(error.to_string(), expected);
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
fn robustness_cut_and_mutated_profiles_end_in_a_profile_or_an_error() {
    let started = std::time::Instant::now();
    let read = |bytes: &[u8]| decode_as(Format::CpuProfile, bytes, Limits::default()).is_ok();
    let mut random = Xorshift(0x2545_f491_4f6c_dd1d);
    let (mut accepted, mut refused) = (0, 0);
    for text in [TIMED, HITS, IDLE] {
        assert!(read(text.as_bytes()));
        for cut in 0..text.len() {
            // a cut profile is never read in part.
            assert!(!read(&text.as_bytes()[..cut]), "{cut}");
        }
        let mut bytes = text.as_bytes().to_vec();
        for _ in 0..3000 {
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
    assert!(accepted > 500 && refused > 500, "{accepted} {refused}");
    assert!(started.elapsed().as_secs() < 60);
}

#[test]
fn sparse_mixed_links_resolve_before_writing_all_sample_modes() {
    let nodes = r#""nodes":[
      {"id":901,"parent":30,"callFrame":{"functionName":"leaf"},"hitCount":4},
      {"id":7,"children":[30],"callFrame":{"functionName":"root"},"hitCount":1},
      {"id":30,"callFrame":{"functionName":"middle"},"hitCount":2}]"#;
    let samples = r#""samples":[901,7,30,901]"#;
    let timed = read(&format!("{{{nodes},{samples},\"timeDeltas\":[1,2,3,4]}}")).unwrap();
    assert_eq!(timed.tracks()[0].kind(), Kind::Points);
    assert_eq!(
        rows(&timed, &timed.tracks()[0]),
        [
            (0, 1, vec!["root", "middle", "leaf"]),
            (2000, 1, vec!["root"]),
            (5000, 1, vec!["root", "middle"]),
            (9000, 1, vec!["root", "middle", "leaf"])
        ]
    );
    let counted = read(&format!("{{{nodes},{samples}}}")).unwrap();
    assert_eq!(counted.tracks()[0].kind(), Kind::Aggregate);
    assert_eq!(
        rows(&counted, &counted.tracks()[0]),
        [
            (0, 2, vec!["root", "middle", "leaf"]),
            (2, 1, vec!["root"]),
            (3, 1, vec!["root", "middle"])
        ]
    );
    // Embedded CPU profiles follow the same resolution and projection path.
    let chrome_source = format!(
        r#"[{{"ph":"X","name":"CpuProfile","pid":2,"tid":9,"ts":1,"args":{{"data":{{"cpuProfile":{{{nodes},{samples},"timeDeltas":[1,2,3,4]}}}}}}}}]"#
    );
    let embedded = decode_as(
        Format::ChromeTrace,
        chrome_source.as_bytes(),
        Limits::default(),
    )
    .unwrap();
    let [track] = embedded.tracks() else { panic!() };
    assert_eq!(track.kind(), Kind::Points);
    assert_eq!((track.thread().pid, track.thread().tid), (Some(2), Some(9)));
    assert_eq!(rows(&embedded, track), rows(&timed, &timed.tracks()[0]));
    let aggregate_source = chrome_source.replace(r#","timeDeltas":[1,2,3,4]"#, "");
    let embedded = decode_as(
        Format::ChromeTrace,
        aggregate_source.as_bytes(),
        Limits::default(),
    )
    .unwrap();
    let [track] = embedded.tracks() else { panic!() };
    assert_eq!(track.kind(), Kind::Aggregate);
    assert_eq!(rows(&embedded, track), rows(&counted, &counted.tracks()[0]));
    let hits = read(&format!("{{{nodes}}}")).unwrap();
    assert_eq!(
        rows(&hits, &hits.tracks()[0]),
        [
            (0, 4, vec!["root", "middle", "leaf"]),
            (4, 1, vec!["root"]),
            (5, 2, vec!["root", "middle"])
        ]
    );
}
