//! Folded stacks, macOS `sample` and `perf script`.
// fixtures name a profile and tracks with one letter.
#![allow(clippy::many_single_char_names)]

use evp_import::{Format, ImportError, Limits, Options, decode, decode_as};
use evp_model::{BuildError, Kind, Limit, PathId, Profile, Symbol, Track, Unit};

fn read(name: &str, text: &str) -> Result<Profile, ImportError> {
    decode(name, text.as_bytes(), &Options::default())
}

fn forced(format: Format, text: &str) -> Result<Profile, ImportError> {
    decode_as(format, text.as_bytes(), Limits::default())
}

fn flaw(result: Result<Profile, ImportError>) -> String {
    match result.unwrap_err() {
        ImportError::Malformed { what, .. } => what.into_owned(),
        other => panic!("{other}"),
    }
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

// ---- folded stacks ----

#[test]
fn folded_lines_become_weighted_paths_in_file_order() {
    let p = read(
        "capture",
        "# comment\nmain;f;f;函数  1\n\nmain;f;f;函数 3\r\nworker loop\t5\n",
    )
    .unwrap();
    assert_eq!(p.format(), "folded");
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        (t.name(), t.kind(), t.unit(), t.event()),
        ("All stacks", Kind::Aggregate, Unit::Count, None)
    );
    assert_eq!(t.total(), 9);
    assert_eq!(
        rows(&p, t),
        [
            (0, vec!["main", "f", "f", "函数"], 1),
            (1, vec!["main", "f", "f", "函数"], 3),
            (4, vec!["worker loop"], 5),
        ]
    );
    assert_eq!(p.symbols().len(), 4);
    assert!(p.notes().is_empty() && p.duration() == 0);
}

#[test]
fn folded_a_line_takes_from_the_line_before_only_what_it_shares() {
    // the decoder keeps the paths of the line before and reuses them
    // frame by frame. a frame of the same text at the same depth is
    // another path when what is above it differs.
    let text = "a;b;c 1\na;b;d 1\na;x;d 1\nb;x;d 1\nb 1\nb;x;d;e 1\na;b;c 1\n";
    let p = forced(Format::Folded, text).unwrap();
    let [t] = p.tracks() else { panic!() };
    let stacks: Vec<_> = t.samples().iter().map(|s| names(&p, s.path)).collect();
    assert_eq!(
        stacks,
        [
            vec!["a", "b", "c"],
            vec!["a", "b", "d"],
            vec!["a", "x", "d"],
            vec!["b", "x", "d"],
            vec!["b"],
            vec!["b", "x", "d", "e"],
            vec!["a", "b", "c"],
        ]
    );
    // the first and the last line are one path, and so are the stems
    // that the lines share: 6 functions, 10 paths and the root.
    assert_eq!(t.samples()[0].path, t.samples()[6].path);
    assert_eq!((p.symbols().len(), p.path_count()), (6, 11));
}

#[test]
fn folded_one_frame_needs_the_extension_or_the_name() {
    assert!(matches!(
        read("capture", "main 5"),
        Err(ImportError::Unrecognized)
    ));
    assert_eq!(read("x.folded", "main 5").unwrap().tracks()[0].total(), 5);
    assert_eq!(
        forced(Format::Folded, "main 5").unwrap().tracks()[0].total(),
        5
    );
    // a rust trait name is not xml.
    let text = "<app::Foo as core::fmt::Debug>::fmt;write 2\n";
    for name in [
        "profile.folded",
        "profile.collapsed",
        "profile.folded.gz",
        "P.FOLDED",
    ] {
        assert_eq!(read(name, text).unwrap().tracks()[0].total(), 2, "{name}");
    }
}

#[test]
fn folded_what_a_line_must_hold() {
    for line in [
        "a;b",
        "a; b -1",
        "a;b 0",
        "a;b 0.1",
        "a;b 18446744073709551616",
    ] {
        assert_eq!(
            flaw(forced(Format::Folded, &format!("ok 1\n{line}\n"))),
            "line 2 needs a stack and a positive integer weight",
            "{line}"
        );
    }
    for line in ["a;;b 3", "a; 3", ";a 3", " ; 3"] {
        assert_eq!(
            flaw(forced(Format::Folded, line)),
            "empty frame on line 1",
            "{line}"
        );
    }
}

#[test]
fn folded_the_model_refuses_with_the_line() {
    for text in ["", "# only\n\n# comments"] {
        let error = forced(Format::Folded, text).unwrap_err();
        assert_eq!(
            error.to_string(),
            "folded: no samples, intervals or marks that can be used"
        );
    }
    let error = forced(Format::Folded, "a;b 18446744073709551615\nc;d 1").unwrap_err();
    assert!(matches!(
        error,
        ImportError::Build {
            line: Some(2),
            error: BuildError::TotalOverflow,
            ..
        }
    ));
    let deep = |n: usize| forced(Format::Folded, &format!("{} 1", vec!["f"; n].join(";")));
    assert_eq!(deep(1024).unwrap().tracks()[0].total(), 1);
    let error = deep(1025).unwrap_err();
    assert_eq!(
        error.to_string(),
        "folded: the recording exceeds 1024 frames in one call path, at line 1"
    );
    let long = format!("{} 1", "x".repeat(65_537));
    assert!(matches!(
        forced(Format::Folded, &long),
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
fn names_are_demangled_before_interning() {
    let text = "_ZN3foo3bar17h0123456789abcdefE 1\n_ZN3foo3bar17hfedcba9876543210E 2\n";
    let p = forced(Format::Folded, text).unwrap();
    assert_eq!(p.symbols().len(), 1);
    assert_eq!(&*p.symbols()[0].name, "foo::bar");
}

// ---- macOS sample ----

const SAMPLE: &str = "\
Analysis of sampling demo (pid 1) every 1 millisecond
Process: demo [1]

Call graph:
    9 Thread_23   DispatchQueue_1: main (serial)
    + 8 start  (in dyld) + 3  [0x1]
    + ! 6 foo  (in demo) + 1  [0x2]
    + ! : 3 foo  (in demo) + 2  [0x3]
    + ! : | 1 -[Obj do:  more:]  (in App Kit) + 7  (App.m:27)  [0x4]
    + ! 1 ???  (in <unknown binary>)  [0x5]
    5 Thread_42: ev-arena
      5 Thread_9_start  (in libpthread)
        5 semaphore_wait_trap  (in libkernel)

Total number in stack (recursive counted multiple, when >=5):
    999 start
Sort by top of stack, same collapsed (when >= 5):
Binary Images:
";

#[test]
fn sample_threads_become_tracks_and_counts_become_exclusive() {
    let p = read("capture", SAMPLE).unwrap();
    assert_eq!(p.format(), "sample");
    let [main, arena] = p.tracks() else { panic!() };
    assert_eq!(main.name(), "Thread_23   DispatchQueue_1: main (serial)");
    assert_eq!(
        (main.kind(), main.unit(), main.total()),
        (Kind::Aggregate, Unit::Samples, 9)
    );
    // the id in a thread header is the thread id of its track.
    assert_eq!(
        (main.thread().tid, arena.thread().tid),
        (Some(23), Some(42))
    );
    let paths: Vec<_> = rows(&p, main)
        .into_iter()
        .map(|(_, path, weight)| (path, weight))
        .collect();
    assert_eq!(
        paths,
        [
            (vec!["start", "foo", "foo", "-[Obj do:  more:]"], 1),
            (vec!["start", "foo", "foo"], 2),
            (vec!["start", "foo"], 3),
            (vec!["start", "0x5"], 1),
            (vec!["start"], 1),
            (vec!["[no stack]"], 1),
        ]
    );
    assert_eq!(arena.name(), "Thread_42: ev-arena");
    assert_eq!(
        rows(&p, arena),
        [(0, vec!["Thread_9_start", "semaphore_wait_trap"], 5)]
    );
    // Declared cadence is advisory; it does not create a clock or weights.
    assert_eq!(
        p.notes(),
        [
            "Declared sampling interval: 1 ms (not elapsed CPU time).",
            "Samples include waiting threads. Each thread is counted independently."
        ]
    );
    assert_eq!(p.duration(), 0);
    // image and source file, and one `foo`.
    let symbol = |name: &str| p.symbols().iter().find(|s| &*s.name == name).unwrap();
    assert_eq!(&*symbol("foo").module, "demo");
    assert_eq!(
        (
            &*symbol("-[Obj do:  more:]").module,
            &*symbol("-[Obj do:  more:]").file
        ),
        ("App Kit", "App.m")
    );
    assert_eq!(&*symbol("0x5").module, "<unknown binary>");
    assert_eq!(p.symbols().iter().filter(|s| &*s.name == "foo").count(), 1);
}

#[test]
fn sample_lines_of_one_function_are_one_symbol() {
    let text = "Call graph:\n  3 Thread_1\n    2 visit  (in App) + 40  (View.mm:18)  [0x1]\n    1 visit  (in App) + 26  (View.mm:20)  [0x2]\n";
    let p = forced(Format::Sample, text).unwrap();
    assert_eq!(p.symbols().len(), 1);
    assert_eq!(&*p.symbols()[0].file, "View.mm");
    assert_eq!(p.symbols()[0].line, 0);
    let got: Vec<_> = p.tracks()[0]
        .samples()
        .iter()
        .map(|sample| (sample.weight, p.frame_location(sample.path)))
        .collect();
    assert_eq!(
        got,
        [(2, Some(("View.mm", 18))), (1, Some(("View.mm", 20)))]
    );
}

#[test]
fn sample_observed_sites_preserve_parent_remainders_and_unknown_lines() {
    let text = "Call graph:
  13 Thread_1
    10 visit (in App) + 2 [0x1] View.mm:18
      4 visit (in App) + 3 [0x2] View.mm:20
      3 visit (in App) + 4 [0x3] View.mm:0
    2 visit (in App) + 5 [0x4] View.mm:4294967296
";
    let p = forced(Format::Sample, text).unwrap();
    let track = &p.tracks()[0];
    assert_eq!(track.total(), 13);
    assert_eq!(
        p.symbols().iter().filter(|s| &*s.name == "visit").count(),
        1
    );
    assert_eq!(
        p.symbols()
            .iter()
            .find(|s| &*s.name == "visit")
            .unwrap()
            .line,
        0
    );
    let got: Vec<_> = track
        .samples()
        .iter()
        .map(|sample| {
            (
                sample.weight,
                p.frame_location(sample.path).unwrap(),
                p.depth(sample.path),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (4, ("View.mm", 20), 2),
            (3, ("View.mm", 0), 2),
            (3, ("View.mm", 18), 1),
            (2, ("View.mm", 0), 1),
            (1, ("", 0), 1),
        ]
    );
}

#[test]
fn sample_recent_frames_remain_valid_across_site_activation_and_cache_retry() {
    use std::fmt::Write as _;
    let mut text = String::from("Call graph:\n  604 Thread_1\n");
    // Cache a frame before the source-site table exists, then alternate it
    // with a located frame. Both cached ids must remain valid.
    for row in [
        "    1 work (in app) + 1 [0x1]\n",
        "    1 work (in app) + 1 [0x1] work.rs:7\n",
        "    1 work (in app) + 1 [0x1]\n",
        "    1 work (in app) + 1 [0x1] work.rs:7\n",
    ] {
        text.push_str(row);
    }
    // Enough distinct labels to exercise bypass and retry, then a
    // concentrated stream. Counts and sites survive both phases.
    for i in 0..544 {
        writeln!(text, "    1 work (in app) + {} [0x2]", i + 2).unwrap();
    }
    for _ in 0..56 {
        text.push_str("    1 work (in app) + 1 [0x1] work.rs:7\n");
    }
    let p = forced(Format::Sample, &text).unwrap();
    let mut observed = 0;
    let mut unknown = 0;
    for sample in p.tracks()[0].samples() {
        match p.frame_location(sample.path).unwrap() {
            ("work.rs", 7) => observed += sample.weight,
            ("", 0) => unknown += sample.weight,
            other => panic!("unexpected location {other:?}"),
        }
    }
    assert_eq!((observed, unknown), (58, 546));
    assert_eq!(p.tracks()[0].total(), 604);
    assert_eq!(p.symbols().len(), 2);
}

#[test]
fn sample_only_the_call_graph_section_is_read() {
    assert_eq!(
        flaw(read("capture", "Analysis of sampling x (pid 1)\n")),
        "the call graph is missing"
    );
    let bare = "noise\n  Call graph:  \n  2 Thread_1\n    2 main  (in app)\nBinary Images:\n  7 Thread_2\n";
    let p = read("capture", bare).unwrap();
    assert_eq!(p.tracks().len(), 1);
    assert_eq!(p.tracks()[0].total(), 2);
    // a call graph without a row.
    assert_eq!(
        flaw(read("capture", "Call graph:\n\nBinary Images:\n")),
        "the call graph is empty. Capture while the process is running"
    );
}

#[test]
fn sample_report_image_catalog_is_advisory_and_bounded() {
    use std::fmt::Write as _;
    let base = "Call graph:\n  3 Thread_1\n    3 work (in app) + 1 [0x1] file.rs:7\n";
    let mut text = String::from(base);
    text.push_str("Total number in stack:\n  ignored summary\nBinary Images:\n");
    text.push_str(
        "  0x100 - 0x200 +app (1.0) <bad79f53-22d5-3a4a-93c9-19a4ed747996> /private/path/app\n",
    );
    text.push_str(
        "  0x300 - 0x400 app (2) <6376EAC4-A4EE-3AA2-A09C-00F2B651018B> /different/app\n",
    );
    text.push_str("  0x500 - 0x600 App (Beta) (2.0 - 3) <invalid> /private/another\n");
    text.push_str(
        "  0x700 - 0x800 /private/path (0) <6376EAC4-A4EE-3AA2-A09C-00F2B651018B> /path\n",
    );
    text.push_str(" malformed row\n");
    let plain = forced(Format::Sample, base).unwrap();
    assert!(plain.images().is_none());
    let p = forced(Format::Sample, &text).unwrap();
    assert_eq!(p.symbols(), plain.symbols());
    assert_eq!(p.tracks()[0].total(), plain.tracks()[0].total());
    assert_eq!(p.path_count(), plain.path_count());
    let catalog = p.images().unwrap();
    assert_eq!(catalog.omitted(), 2);
    let got: Vec<_> = catalog
        .entries()
        .iter()
        .map(|row| {
            (
                &*row.module,
                row.mach_o_uuid.as_deref(),
                row.architecture.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("app", Some("BAD79F53-22D5-3A4A-93C9-19A4ED747996"), None),
            ("app", Some("6376EAC4-A4EE-3AA2-A09C-00F2B651018B"), None),
            ("App (Beta)", None, None),
        ]
    );
    let mut bounded = format!("{base}Binary Images:\n");
    for i in 0..1026 {
        writeln!(
            bounded,
            "  0x100 - 0x200 module{i} (0) <00000000-0000-0000-0000-000000000000> /path"
        )
        .unwrap();
    }
    let catalog = forced(Format::Sample, &bounded).unwrap();
    let catalog = catalog.images().unwrap();
    assert_eq!(catalog.entries().len(), 1024);
    assert_eq!(catalog.omitted(), 2);
    assert!(
        catalog
            .entries()
            .iter()
            .all(|row| row.mach_o_uuid.is_none())
    );
}

#[test]
fn sample_footer_search_ignores_false_prefixes_and_handles_crlf() {
    let base = "Call graph:\r\n  1 Thread_1\r\n    1 work (in app)\r\nTotal number in stack:\r\n";
    let no_footer = forced(
        Format::Sample,
        &format!("{base}Binary Images: not a footer\r\nnoise\r\n"),
    )
    .unwrap();
    assert!(no_footer.images().is_none());
    let with_footer = format!(
        "{base}Binary Images: not a footer\r\nnoise\r\nBinary Images:\r\n  0x1 - 0x2 +app (0) <6376EAC4-A4EE-3AA2-A09C-00F2B651018B> /private/path\r\n"
    );
    let got = forced(Format::Sample, &with_footer).unwrap();
    let catalog = got.images().unwrap();
    assert_eq!(catalog.omitted(), 0);
    assert_eq!(catalog.entries().len(), 1);
    assert_eq!(&*catalog.entries()[0].module, "app");
    assert_eq!(got.tracks()[0].total(), 1);
}

#[test]
fn sample_rows_that_do_not_fit() {
    let graph = |rows: &str| {
        forced(
            Format::Sample,
            &format!("Call graph:\n    2 Thread_1\n{rows}\n"),
        )
    };
    for (rows, message) in [
        ("     2 main", "invalid stack depth on line 3"),
        ("    + ! 2 main", "invalid stack depth on line 3"),
        ("broken", "expected a count and a frame on line 3"),
        ("  2 main", "invalid stack depth on line 3"),
        ("    + 2", "expected a count and a frame on line 3"),
        ("    + 0 main", "expected a count and a frame on line 3"),
        ("    + 2main", "expected a count and a frame on line 3"),
        ("\t+ 2 main", "expected a count and a frame on line 3"),
        (
            "    + 1 Thread_2",
            "invalid thread or indentation on line 3",
        ),
        ("    2 main", "invalid thread or indentation on line 3"),
        (
            "    + 1 foo\n    + 2 bar",
            "children exceed their parent's count on line 4",
        ),
        (
            "    + 2 foo\n    + ! 3 bar",
            "children exceed their parent's count on line 4",
        ),
        ("    + 2 f  (in )", "empty image name on line 3"),
    ] {
        assert_eq!(flaw(graph(rows)), message, "{rows}");
    }
    for first in ["    2 main", "    2 Thread_"] {
        let text = format!("Call graph:\n{first}\n");
        assert_eq!(
            flaw(forced(Format::Sample, &text)),
            "invalid thread or indentation on line 2"
        );
    }
}

#[test]
fn sample_a_thread_and_1024_frames_is_the_deepest_graph() {
    let graph = |depth: usize| {
        let mut text = String::from("Call graph:\n1 Thread_1\n");
        for level in 1..=depth {
            text.push_str(&" ".repeat(level * 2));
            text.push_str("1 f  (in app)\n");
        }
        forced(Format::Sample, &text)
    };
    let p = graph(1024).unwrap();
    assert_eq!(p.depth(p.tracks()[0].samples()[0].path), 1024);
    assert!(graph(1025).is_err());
}

#[test]
fn sample_every_id_that_fits_64_bits_is_the_thread_id() {
    let tid_of = |header: &str| {
        let text = format!("Call graph:\n1 {header}\n  1 f  (in app)\n");
        let p = forced(Format::Sample, &text).unwrap();
        p.tracks()[0].thread().tid
    };
    assert_eq!(tid_of("Thread_7"), Some(7));
    assert_eq!(tid_of("Thread 0x1a2b"), Some(0x1a2b));
    // the largest one fits, in both spellings.
    assert_eq!(tid_of("Thread_18446744073709551615"), Some(u64::MAX));
    assert_eq!(tid_of("Thread 0xffffffffffffffff"), Some(u64::MAX));
    // one more does not: still a thread, without a number.
    assert_eq!(tid_of("Thread_18446744073709551616"), None);
    assert_eq!(tid_of("Thread 0x10000000000000000"), None);
}

// ---- perf script ----

const PERF: &str = "\
# perf script --header
#
pool  7 51/52 [003] 12345678.000000002: 10010 cycles:u:
    7ff1 worker::operator+(int)+0xfe (/bin/Test App (deleted))
    7ff2 run+0x5 (/bin/Test App)
    7ff3 run+0x2 (/bin/Test App)

pool  7 51/52 [002] 12345678.000000001: 20202 cycles:u:
    ffff [unknown] ([kernel.kallsyms])
pool  7 51/53 12345678.5: cycles:u:
    7ff4 run (inlined)
pool  7 51/52 [001] 12345679.000000: instructions: 7ff5 run (/bin/Test App)
";

#[test]
fn perf_samples_become_points_on_one_track_per_thread_and_event() {
    let p = read("capture", PERF).unwrap();
    assert_eq!(p.format(), "perf-script");
    assert_eq!(p.origin(), 12_345_678_000_000_001);
    let [cycles, other, instructions] = p.tracks() else {
        panic!()
    };
    assert_eq!(cycles.name(), "pool  7 51/52  cycles:u");
    assert_eq!(
        (cycles.kind(), cycles.unit(), cycles.event()),
        (Kind::Points, Unit::Samples, Some("cycles:u"))
    );
    // the track records the pid and tid of its header.
    assert_eq!(
        (cycles.thread().pid, cycles.thread().tid),
        (Some(51), Some(52))
    );
    assert_eq!(
        rows(&p, cycles),
        [
            (0, vec!["0xffff"], 1),
            (1, vec!["run", "run", "worker::operator+(int)"], 1),
        ]
    );
    assert_eq!(other.name(), "pool  7 51/53  cycles:u");
    assert_eq!(rows(&p, other), [(499_999_999, vec!["run"], 1)]);
    assert_eq!(instructions.name(), "pool  7 51/52  instructions");
    assert_eq!(instructions.event(), Some("instructions"));
    assert_eq!(rows(&p, instructions), [(999_999_999, vec!["run"], 1)]);
    // a header had a period. every sample still weighs 1.
    assert_eq!(
        p.notes(),
        ["Each perf observation counts once. Event periods are ignored."]
    );
    // the deleted binary is the same module. a lone inlined frame has
    // no module to take.
    let modules: Vec<_> = p.symbols().iter().map(|s| (&*s.name, &*s.module)).collect();
    assert_eq!(
        modules,
        [
            ("run", "Test App"),
            ("worker::operator+(int)", "Test App"),
            ("0xffff", "[kernel.kallsyms]"),
            ("run", ""),
        ]
    );
}

#[test]
fn sample_and_perf_distinguish_literal_names_from_fallback_addresses() {
    use evp_model::SymbolOrigin::{Absolute, Named};
    for (format, text) in [
        (
            Format::PerfScript,
            "task 7 1.0: cycles: 42 [unknown] (app)\ntask 7 2.0: cycles: 7 0x42 (app)\n",
        ),
        (
            Format::Sample,
            "Call graph:\n    2 Thread_7\n    + 1 ??? (in app) [0x42]\n    + 1 0x42 (in app) [0x7]\n",
        ),
    ] {
        let p = forced(format, text).unwrap();
        let [t] = p.tracks() else { panic!() };
        assert_eq!(t.total(), 2);
        assert_eq!(p.symbols().len(), 2, "{format:?}");
        let a = &p.symbols()[0];
        let b = &p.symbols()[1];
        assert_eq!((&*a.name, &*a.module, a.origin), ("0x42", "app", Absolute));
        assert_eq!((&*b.name, &*b.module, b.origin), ("0x42", "app", Named));
    }
}

#[test]
fn perf_marks_each_unknown_spelling_after_stripping_an_offset() {
    use evp_model::SymbolOrigin::Absolute;
    for token in ["[unknown]", "??", "???"] {
        let text = format!("task 1 1.0: cycles:\n 42 {token}+0x3 (inlined)\n 1 outer (/bin/app)\n");
        let p = forced(Format::PerfScript, &text).unwrap();
        let sample = p.tracks()[0].samples()[0];
        let leaf = p.symbol(*p.frames(sample.path).last().unwrap());
        assert_eq!(
            (&*leaf.name, &*leaf.module, leaf.origin),
            ("0x42", "app", Absolute)
        );
    }
}

#[test]
fn perf_an_image_that_perf_does_not_know_is_no_module() {
    // perf writes `([unknown])` for an address in no mapped file. it
    // is not a module of that name: a frame in it is in no module.
    let text =
        "task 1 1.0: cycles:\n 42 [unknown] ([unknown])\n 7 f ([unknown])\n 1 main (/bin/app)\n";
    let p = forced(Format::PerfScript, text).unwrap();
    let modules: Vec<_> = p
        .symbols()
        .iter()
        .map(|symbol| (&*symbol.name, &*symbol.module))
        .collect();
    assert_eq!(modules, [("main", "app"), ("f", ""), ("0x42", "")]);
    // an inlined frame takes what its caller has, which is nothing.
    let text = "task 1 1.0: cycles:\n 42 g (inlined)\n 7 f ([unknown])\n";
    let p = forced(Format::PerfScript, text).unwrap();
    assert!(p.symbols().iter().all(|symbol| symbol.module.is_empty()));
}

#[test]
fn sample_needs_a_nonempty_address_to_replace_an_unknown_name() {
    for suffix in ["", " []", " [  ]"] {
        let text = format!("Call graph:\n    1 Thread_7\n    + 1 ??? (in app){suffix}\n");
        let p = forced(Format::Sample, &text).unwrap();
        let [f] = p.symbols() else { panic!() };
        assert_eq!(
            (&*f.name, f.origin),
            ("???", evp_model::SymbolOrigin::Named)
        );
    }
}

#[test]
fn perf_an_inlined_frame_belongs_to_its_callers_image() {
    let text = "task 1 1.0: cycles:\n 3 leaf (inlined)\n 2 mid (inlined)\n 1 outer (/bin/app)\n 0 start (/lib/libc.so.6)\n";
    let p = forced(Format::PerfScript, text).unwrap();
    let sample = p.tracks()[0].samples()[0];
    let frames: Vec<_> = p
        .frames(sample.path)
        .iter()
        .map(|&s| (&*p.symbol(s).name, &*p.symbol(s).module))
        .collect();
    assert_eq!(
        frames,
        [
            ("start", "libc.so.6"),
            ("outer", "app"),
            ("mid", "app"),
            ("leaf", "app")
        ]
    );
}

#[test]
fn perf_source_lines_belong_to_the_preceding_pc() {
    let text = "\
task 7 1.5: cycles:
  123 paint+0x1
  /tree with spaces/a.rs:42 (inlined)
  abc caller+0x2 (/bin/app)
  caller.rs:0
task 7 2.5: cycles: 456 paint+0x3 (/bin/app)
  /tree with spaces/a.rs:47
  7ffe [unknown] ([vdso])
  [vdso][abc]
";
    let p = read("capture", text).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(
        rows(&p, t),
        [
            (0, vec!["caller", "paint"], 1),
            (1_000_000_000, vec!["0x7ffe", "paint"], 1),
        ]
    );
    assert_eq!(p.symbols().len(), 3);
    let places = p
        .path_ids()
        .map(|id| {
            let site = p.site(p.frame_site(id).unwrap());
            (&*p.symbol(site.symbol).module, site.file, site.line)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        places,
        [
            ("app", "caller.rs", 0),
            ("app", "/tree with spaces/a.rs", 42),
            ("[vdso]", "", 0),
            ("app", "/tree with spaces/a.rs", 47),
        ]
    );
    assert_eq!(p.leaf(t.samples()[0].path), p.leaf(t.samples()[1].path));
    assert!(p.notes().iter().any(|s| s.contains("sampled")));
}

#[test]
fn perf_an_inlined_frame_with_a_source_line_has_no_image_on_its_row() {
    // with a source line, perf writes the row of an inlined frame
    // without an image, and `(inlined)` after the source line.
    let text = "\
task 7 1.0: cycles:
\t             123 leaf
  /src/a.rs:42 (inlined)
\t             124 mid::f(int)
  /src/m.rs:3 (inlined)
\t             abc caller+0x2 (/bin/app)
  /src/b.rs:7
";
    let p = read("capture", text).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(rows(&p, t), [(0, vec!["caller", "mid::f(int)", "leaf"], 1)]);
    let places = p
        .path_ids()
        .map(|id| {
            let site = p.site(p.frame_site(id).unwrap());
            let symbol = p.symbol(site.symbol);
            (&*symbol.name, &*symbol.module, site.file, site.line)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        places,
        [
            ("caller", "app", "/src/b.rs", 7),
            ("mid::f(int)", "app", "/src/m.rs", 3),
            ("leaf", "app", "/src/a.rs", 42),
        ]
    );
    // a row without an image that no such source line follows is not
    // a frame.
    for (text, line) in [
        (
            "task 7 1.0: cycles:\n 123 leaf\n abc caller (/bin/app)\n",
            2,
        ),
        (
            "task 7 1.0: cycles:\n 123 leaf\n  /src/a.rs:42\n abc caller (/bin/app)\n",
            2,
        ),
        (
            "task 7 1.0: cycles:\n abc caller (/bin/app)\n 123 leaf\n",
            3,
        ),
    ] {
        let message = flaw(read("capture", text));
        assert!(message.contains(&format!("on line {line}.")), "{message}");
    }
}

#[test]
fn perf_recorded_inline_context_preserves_logical_identity_and_cache_separation() {
    use evp_analysis::{Costs, Selection, Sort};
    use evp_query::{GroupBy, RowLimit, groups};

    let text = "\
task 7 1.0: cycles:
  1 work (/bin/app)
  a.rs:7
  2 outer (/bin/app)
task 7 2.0: cycles:
  1 work
  a.rs:7 (inlined)
  2 outer (/bin/app)
task 7 3.0: cycles:
  1 work (/bin/app)
  a.rs:7
  3 other (/bin/app)
task 7 4.0: cycles:
  1 work
  a.rs:7 (inlined)
  3 other (/bin/app)
task 7 5.0: cycles:
  1 work (inlined)
  2 outer ([unknown])
task 7 6.0: cycles:
  1 work ([unknown])
  2 outer ([unknown])
task 7 7.0: cycles:
  1 work
  ??:0 (inlined)
  2 outer ([unknown])
task 7 8.0: cycles:
  1 work (inlined)
  2 outer ([unknown])
";
    let p = read("capture", text).unwrap();
    let [t] = p.tracks() else { panic!() };
    let paths: Vec<_> = t.samples().iter().map(|s| s.path).collect();
    assert_eq!(paths.len(), 8);
    for (&path, expected) in paths
        .iter()
        .zip([false, true, false, true, true, false, true, true])
    {
        let site = p.site(p.frame_site(path).unwrap());
        assert_eq!(site.recorded_inlined, expected);
        assert!(
            !p.site(p.frame_site(p.parent(path)).unwrap())
                .recorded_inlined
        );
    }
    for [ordinary, inline] in [[0, 1], [2, 3], [5, 4]] {
        assert_ne!(paths[ordinary], paths[inline]);
        assert_eq!(
            p.logical_path(paths[ordinary]),
            p.logical_path(paths[inline])
        );
        assert_eq!(
            p.frame_location(paths[ordinary]),
            p.frame_location(paths[inline])
        );
    }
    assert_eq!(paths[4], paths[6]);
    assert_eq!(paths[4], paths[7]);
    assert_eq!(p.frame_location(paths[4]), Some(("", 0)));
    for &path in &paths[..4] {
        assert_eq!(p.frame_location(path), Some(("a.rs", 7)));
        assert_eq!(p.symbol(p.leaf(path).unwrap()).module.as_ref(), "app");
    }
    for &path in &paths[4..] {
        assert!(p.symbol(p.leaf(path).unwrap()).module.is_empty());
    }
    let costs = Costs::of(&Selection::track(&p, p.track_ids().next().unwrap()));
    assert_eq!(costs.total(), 8);
    assert_eq!(costs.function(p.leaf(paths[0]).unwrap()).own, 4);
    assert_eq!(costs.function(p.leaf(paths[4]).unwrap()).own, 4);
    for by in [GroupBy::File, GroupBy::Line] {
        let grouped = groups(&p, &costs, by, Sort::Name, RowLimit::NONE);
        assert_eq!(
            grouped
                .rows
                .iter()
                .map(|r| (r.name, r.own, r.total))
                .collect::<Vec<_>>(),
            [("", 4, 8), ("a.rs", 4, 4)]
        );
    }
}

#[test]
fn perf_a_source_line_without_debug_info_is_an_image_and_an_address() {
    // the name before the address is perf's short name of the image,
    // which is not always the name in the frame.
    let text = "\
task 7 1.0: cycles: ffffffff81234567 do_syscall_64+0x10 ([kernel.kallsyms])
  [kernel][ffffffff81234567]
  1 f (/bin/app (deleted))
  app (deleted)[abc]
";
    let p = read("capture", text).unwrap();
    let places = p
        .symbols()
        .iter()
        .map(|s| (&*s.name, &*s.module, &*s.file, s.line))
        .collect::<Vec<_>>();
    assert_eq!(
        places,
        [
            ("f", "app", "", 0),
            ("do_syscall_64", "[kernel.kallsyms]", "", 0)
        ]
    );
}

#[test]
fn perf_unresolved_source_locations_do_not_create_a_file() {
    let text = "\
task 7 1.0: cycles: 1 paint (app)
  ??:0
  2 caller (app)
  /src/paint.rs:0
task 7 2.0: cycles: 1 paint (app)
  app[1]
  2 caller (app)
  /src/paint.rs:0
";
    let p = read("capture", text).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.samples()[0].path, t.samples()[1].path);
    let places = p
        .path_ids()
        .map(|id| {
            let site = p.site(p.frame_site(id).unwrap());
            (&*p.symbol(site.symbol).name, site.file, site.line)
        })
        .collect::<Vec<_>>();
    assert_eq!(places, [("caller", "/src/paint.rs", 0), ("paint", "", 0)]);
}

#[test]
fn perf_shared_callers_keep_their_path_until_a_frame_changes() {
    let text = "\
task 7 1.0: cycles: 1 _RNvCs1234_3foo3bar
  a.rs:7 (inlined)
  2 outer (one)
task 7 2.0: cycles: 2 outer (one)
task 7 3.0: cycles: 9 _RNvCs1234_3foo3bar+0x8
  a.rs:7 (inlined)
  8 outer+0x6 (one)
task 7 4.0: cycles: 1 _RNvCs1234_3foo3bar
  a.rs:8 (inlined)
  2 outer (one)
task 7 5.0: cycles: 1 _RNvCs1234_3foo3bar
  a.rs:8 (inlined)
  2 outer (two)
";
    let p = read("capture", text).unwrap();
    let samples = p.tracks()[0].samples();
    assert_eq!(samples.len(), 5);
    assert_eq!(samples[0].path, samples[2].path);
    assert_eq!(names(&p, samples[1].path), ["outer"]);
    for (i, module, line) in [(0, "one", 7), (3, "one", 8), (4, "two", 8)] {
        let path = p.frames(samples[i].path);
        assert_eq!(path.len(), 2);
        let leaf = p.symbol(path[1]);
        assert_eq!(
            (
                &*leaf.name,
                &*leaf.module,
                p.frame_location(samples[i].path).unwrap().1
            ),
            ("foo::bar", module, line)
        );
    }
}

#[test]
fn perf_a_line_that_comes_again_reads_as_it_does_alone() {
    let leaf = "  7f0000001040 inner::function+0x40 (/usr/lib/libone.so)\n";
    let caller = "  7f0000002080 outer::function+0x80 (/usr/lib/libone.so)\n";
    let inlined = "  7f0000001040 inlined::function\n  c.rs:3 (inlined)\n";
    let chains = [
        format!("{leaf}{caller}"),
        format!("{leaf}  a.rs:7\n{caller}  b.rs:1\n"),
        format!("{leaf}  a.rs:8\n{caller}"),
        format!("{inlined}{leaf}{caller}"),
        format!("{caller}{leaf}"),
        format!("{leaf}{}", caller.replace("one", "two")),
    ];
    let sample = |i: usize| format!("task 7 {i}.0: cycles:\n{}\n", chains[i]);
    let places = |p: &Profile, sample: usize| -> Vec<(Symbol, bool)> {
        let path = p.tracks()[0].samples()[sample].path;
        std::iter::successors(Some(path), |&path| Some(p.parent(path)))
            .take_while(|&path| path != PathId::ROOT)
            .map(|path| {
                let site = p.site(p.frame_site(path).unwrap());
                let mut symbol = p.symbol(site.symbol).clone();
                symbol.file = site.file.into();
                symbol.line = site.line;
                (symbol, site.recorded_inlined)
            })
            .collect()
    };
    let together = read(
        "capture",
        &(0..chains.len()).map(sample).collect::<String>(),
    )
    .unwrap();
    for (i, chain) in chains.iter().enumerate() {
        let alone = read("capture", &sample(i)).unwrap();
        assert_eq!(places(&together, i), places(&alone, 0), "{chain}");
    }
    // a frame that waits for its source line does not lose it to a
    // known line that follows.
    let text = format!(
        "{}task 7 9.0: cycles:\n  1 waits\n{leaf}  c.rs:3 (inlined)\n",
        sample(0)
    );
    let message = flaw(read("capture", &text));
    assert!(message.contains("on line 6."), "{message}");
}

#[test]
fn perf_idle_threads_split_by_cpu_and_equal_times_keep_order() {
    let text = "\
swapper 0 [000] 0.000: cpu-clock: 1 wait ([kernel.kallsyms])
swapper 0 [001] 0.000: cpu-clock: 2 wait ([kernel.kallsyms])
task 44 [000] 0.000: cpu-clock: 3 a (lib)
task 44 [001] 0.000: cpu-clock: 4 b (lib)
task 44 0.000: cpu-clock:u: 5 c (lib)
";
    let p = read("capture", text).unwrap();
    let names: Vec<_> = p.tracks().iter().map(Track::name).collect();
    assert_eq!(
        names,
        [
            "swapper 0 [CPU 0]  cpu-clock",
            "swapper 0 [CPU 1]  cpu-clock",
            "task 44  cpu-clock",
            "task 44  cpu-clock:u",
        ]
    );
    assert_eq!(
        rows(&p, &p.tracks()[2]),
        [(0, vec!["a"], 1), (0, vec!["b"], 1)]
    );
    assert_eq!(p.notes(), [] as [&str; 0]);
}

#[test]
fn perf_a_sample_without_a_stack_keeps_its_weight() {
    // perf could not read the stack of the second sample. the first and
    // the third share a caller, which it does not come between.
    let text = "\
task 1/2 1.000000001: cpu-clock:u: 
\t1 leaf (lib)
\t2 main (app)

task 1/2 1.000000002: cpu-clock:u: 

task 1/2 1.000000003: cpu-clock:u: 
\t3 other (lib)
\t2 main (app)

task 1/3 1.000000004: cpu-clock:u: 

";
    let p = read("capture", text).unwrap();
    let [first, second] = p.tracks() else {
        panic!()
    };
    assert_eq!(
        rows(&p, first),
        [
            (0, vec!["main", "leaf"], 1),
            (1, vec!["[no stack]"], 1),
            (2, vec!["main", "other"], 1),
        ]
    );
    assert_eq!(rows(&p, second), [(3, vec!["[no stack]"], 1)]);
    assert_eq!(
        p.notes(),
        ["Samples without a stack appear as [no stack] (2)."]
    );
    // the name is one function, and it is in no module.
    let none: Vec<_> = p
        .symbols()
        .iter()
        .filter(|symbol| &*symbol.name == "[no stack]")
        .map(|symbol| &*symbol.module)
        .collect();
    assert_eq!(none, [""]);

    // an export without `ip,sym` has no stack at all: the cause is said.
    let bare = "task 1 1.0: cycles:\n\ntask 1 2.0: cycles:\n\n";
    let message = flaw(forced(Format::PerfScript, bare));
    assert!(message.contains("on line 1. Export with"), "{message}");
    // perf ends a sample with a blank line. without one the export was
    // cut, or holds what is not a call chain.
    for cut in [
        "task 1 1.0: cycles:\n1 a (lib)\n\ntask 1 2.0: cycles:",
        "task 1 1.0: cycles:\n1 a (lib)\n\ntask 1 2.0: cycles:\ntask 1 3.0: cycles:\n1 a (lib)\n",
        "task 1 1.0: cycles:\n1 a (lib)\n\ntask 1 2.0: cycles:\n# comment\n",
    ] {
        let message = flaw(forced(Format::PerfScript, cut));
        assert!(message.contains("on line 4. Export with"), "{message}");
    }
}

#[test]
fn perf_structural_failures_name_the_line_and_the_export() {
    for (text, line) in [
        ("task 1 cycles:\n1 a (lib)", 1),
        ("task 1 0.000: cycles:", 1),
        ("task 1 18446744074.1: cycles:\n1 a (lib)", 1),
        ("task 1 0.0000000001: cycles:\n1 a (lib)", 1),
        ("task 1 2.0: cycles:\ninvalid stack row", 2),
        ("task 1 2.0: cycles:\n  f.rs:1", 2),
        ("task 1 2.0: cycles: 1 a (lib)\n  f.rs:1\n  g.rs:2", 3),
        ("task 1 2.0: cycles: 1 a (lib)\n  bad:4294967296", 2),
        ("task 1 2.0: cycles: 1 a (lib)\n  [abc]", 2),
        ("task 1 2.0: cycles: 1 a (lib)\n  lib[zz]", 2),
        ("task 1 2.0: cycles:\n11 foo ()", 2),
        ("task 1 2.0: cycles:\n1 a (lib)\n\n2 b (lib)", 4),
        ("task 1 2.0: cycles:\n1 a (lib)\ntask 1 3.0: cycles:", 3),
        ("task 1 2.0: sched:sched_switch: prev_comm=task", 1),
        ("worker 7/7 1.100: cpu-clock:u:\nnot a stack", 2),
    ] {
        let message = flaw(forced(Format::PerfScript, text));
        assert!(
            message.contains(&format!("on line {line}. Export with: perf script --ns")),
            "{text}: {message}"
        );
        assert!(
            !message.contains("task") && !message.contains("worker"),
            "{message}"
        );
    }
    for empty in ["", "# only\n\n# comments\n"] {
        let message = flaw(forced(Format::PerfScript, empty));
        assert!(
            message.starts_with("no perf samples. Export with: perf script"),
            "{message}"
        );
    }
}

#[test]
fn perf_a_call_chain_holds_1024_frames() {
    let chain = |depth: usize| {
        let mut text = String::from("task 1 2.0: cycles:\n");
        for _ in 0..depth {
            text += "1 f (lib)\n";
        }
        forced(Format::PerfScript, &text)
    };
    let p = chain(1024).unwrap();
    assert_eq!(p.depth(p.tracks()[0].samples()[0].path), 1024);
    assert_eq!(
        flaw(chain(1025)),
        "the call chain is deeper than 1024 on line 1026"
    );
}

#[test]
fn perf_the_three_formats_are_told_apart() {
    assert_eq!(read("capture", PERF).unwrap().format(), "perf-script");
    assert_eq!(read("capture", SAMPLE).unwrap().format(), "sample");
    assert_eq!(read("capture", "foo;bar 5").unwrap().format(), "folded");
    // a command that starts with a bracket needs the extension.
    for (name, command) in [("run.perf", "[worker]"), ("run.perf-script.gz", "<app>")] {
        let text = format!("{command} 7/7 [000] 1.100: cpu-clock:u: 10 run (worker)\n");
        let p = read(name, &text).unwrap();
        assert_eq!(
            (p.format(), p.tracks()[0].total()),
            ("perf-script", 1),
            "{name}"
        );
    }
    // a forced text decoder still needs text.
    assert!(matches!(
        decode("x.folded", b"\xff\xfe", &Options::default()),
        Err(ImportError::NotText { .. })
    ));
    // a named format skips sniffing altogether.
    let options = Options {
        format: Some(Format::Folded),
        ..Options::default()
    };
    assert_eq!(
        decode("capture", b"main 5", &options).unwrap().format(),
        "folded"
    );
    assert_eq!(Format::from_name("perf-script"), Some(Format::PerfScript));
    assert_eq!(Format::from_name("nope"), None);
}

#[test]
fn messages_hold_no_text_of_the_input() {
    let secret = "s3cret".repeat(60_000);
    let inputs = [
        (Format::Folded, format!("{secret};a")),
        (Format::Folded, format!("a;{secret} 0")),
        (
            Format::Sample,
            format!("Call graph:\n  2 Thread_1\n      2 {secret}"),
        ),
        (
            Format::Sample,
            format!("Call graph:\n  2 Thread_1\n    2 f  (in {secret}"),
        ),
        (Format::PerfScript, format!("{secret} 1 2.0: cycles:\nbad")),
        (
            Format::PerfScript,
            format!("task 1 2.0: cycles:\n1 {secret}"),
        ),
        (
            Format::PerfScript,
            format!("task 1 2.0: cycles:\n1 f ({secret})\nx"),
        ),
    ];
    for (format, text) in inputs {
        let message = forced(format, &text).unwrap_err().to_string();
        assert!(!message.contains("s3cret"), "{format:?}");
        assert!(message.len() < 400, "{format:?}: {}", message.len());
    }
}

#[test]
fn folded_stacks_that_start_as_json_or_xml_does_are_stacks() {
    // the outermost frame of a kernel stack is `[kernel]`, and a runtime
    // may call its entry `<main>`. neither is an array or a document.
    for text in [
        "[kernel];idle 1\n[kernel];work 2\n",
        "<main>;run 1\n<main>;stop 2\n",
        "\n\n[unknown];f;g 3\n",
        "{closure#0};f 3\n",
        "{{closure}};f 1\nmain 2\n",
    ] {
        let p = evp_import::decode("", text.as_bytes(), &evp_import::Options::default())
            .unwrap_or_else(|error| panic!("{text:?}: {error}"));
        let weight: u64 = p.tracks()[0].samples().iter().map(|s| s.weight).sum();
        assert_eq!((p.format(), weight), ("folded", 3), "{text:?}");
    }
    // an array of events and a document are still what they were.
    let events = r#"[{"ph":"X","ts":1,"dur":2,"pid":1,"tid":1,"name":"a;b"}]"#;
    let p = evp_import::decode("", events.as_bytes(), &evp_import::Options::default()).unwrap();
    assert_eq!(p.format(), "chrome-trace");
    let events = "{\"traceEvents\": [\n{\"ph\":\"X\",\"ts\":1,\"dur\":2,\"pid\":1,\"tid\":1,\"name\":\"a;b\"}]}";
    let p = evp_import::decode("", events.as_bytes(), &evp_import::Options::default()).unwrap();
    assert_eq!(p.format(), "chrome-trace");
}

#[test]
fn a_line_number_counts_from_the_start_of_the_file() {
    // three blank lines, a good line, and a bad one: line 5, whether
    // the format was detected or named.
    let text = "\n\n\nmain;f 1\nmain;g x\n";
    let named = decode_as(Format::Folded, text.as_bytes(), Limits::default()).unwrap_err();
    let detected = read("x.txt", text).unwrap_err();
    assert_eq!(
        named.to_string(),
        "folded: line 5 needs a stack and a positive integer weight"
    );
    assert_eq!(detected.to_string(), named.to_string());
    // and a line and a column of JSON.
    let json = "\n\n  {\"nodes\": [}";
    let detected = read("x.json", json).unwrap_err().to_string();
    assert!(detected.ends_with("at line 3, column 14"), "{detected}");
}
