//! The maps that bpftrace prints. The recordings are of a program that
//! does a known number of things: see tests/fixtures/bpftrace/README.md.

use evp_import::{Format, ImportError, Limits, Options, decode, decode_as};
use evp_model::{BuildError, Kind, Limit, Profile, SymbolOrigin, Track, Unit};
use std::collections::BTreeMap;

const TEXT: &str = include_str!("../fixtures/bpftrace/workload.txt");
/// The note that every recording has.
const UNITS: &str = "The unit of a map comes from its name, and its values are taken as counts \
     or sums: the output says neither.";
const JSON: &str = include_str!("../fixtures/bpftrace/workload.json");

fn read(text: &str) -> Result<Profile, ImportError> {
    decode("capture", text.as_bytes(), &Options::default())
}

fn flaw(text: &str) -> String {
    decode_as(Format::Bpftrace, text.as_bytes(), Limits::default())
        .unwrap_err()
        .to_string()
}

/// Every stack of a track with its weight, outermost function first.
fn rows(p: &Profile, track: &Track) -> Vec<(String, u64)> {
    track
        .samples()
        .iter()
        .map(|s| {
            let names = p.frames(s.path);
            let names: Vec<_> = names.iter().map(|&f| &*p.symbol(f).name).collect();
            (names.join(";"), s.weight)
        })
        .collect()
}

/// What is charged to stacks that go through `function`.
fn through(p: &Profile, track: &str, function: &str) -> u64 {
    let track = p.tracks().iter().find(|t| t.name() == track).unwrap();
    rows(p, track)
        .iter()
        .filter(|(stack, _)| stack.split(';').any(|name| name == function))
        .map(|(_, weight)| weight)
        .sum()
}

// ---- recordings ----

#[test]
fn both_forms_hold_what_the_program_did() {
    // by the clock of the program itself, in the same run.
    for (text, nap_took) in [(TEXT, 233_407_479), (JSON, 234_169_563)] {
        let p = read(text).unwrap();
        assert_eq!(p.format(), "bpftrace");
        let tracks: Vec<_> = p
            .tracks()
            .iter()
            .map(|t| (t.name(), t.kind(), t.unit(), t.event()))
            .collect();
        let track = |name, unit| (name, Kind::Aggregate, unit, Some(name));
        assert_eq!(
            tracks,
            [
                track("@alloc_bytes", Unit::Bytes),
                track("@faults", Unit::Count),
                track("@syscalls", Unit::Count),
                track("@offcpu_ns", Unit::Time),
                track("@io_bytes", Unit::Bytes),
            ]
        );
        assert_eq!(through(&p, "@alloc_bytes", "small"), 1000 * 100);
        assert_eq!(through(&p, "@alloc_bytes", "large"), 100 * 10_000);
        assert_eq!(through(&p, "@faults", "touch"), 256);
        assert_eq!(through(&p, "@syscalls", "getppid"), 300);
        // 500 and 64 writes, and an open and a close around them.
        assert_eq!(through(&p, "@syscalls", "emit"), 500 + 2);
        assert_eq!(through(&p, "@syscalls", "nap"), 200);
        assert_eq!(through(&p, "@io_bytes", "workload"), 64 * 4096);
        let asleep = through(&p, "@offcpu_ns", "nap");
        assert!((200_000_000..nap_took).contains(&asleep), "{asleep}");
        let notes = p.notes().join("\n");
        for map in ["@io_size", "@on"] {
            assert!(notes.contains(&format!("Map {map} is left out")), "{notes}");
        }
        assert!(!notes.contains("do not show"), "{notes}");
    }
}

#[test]
fn own_weights_agree_with_an_independent_reading_of_the_text() {
    let expected: BTreeMap<String, u64> = include_str!("../fixtures/bpftrace/workload.own.txt")
        .lines()
        .map(|line| {
            let (key, weight) = line.rsplit_once(' ').unwrap();
            (key.to_owned(), weight.parse().unwrap())
        })
        .collect();
    let p = read(TEXT).unwrap();
    let mut found = BTreeMap::new();
    for track in p.tracks() {
        for (stack, weight) in rows(&p, track) {
            let leaf = stack.rsplit(';').next().unwrap();
            *found.entry(format!("{} {leaf}", track.name())).or_default() += weight;
        }
    }
    assert_eq!(found, expected);
}

#[test]
fn the_kernel_is_called_by_the_program_in_any_order_of_the_key() {
    // the recording has `[ustack, kstack, comm]`.
    let p = read(TEXT).unwrap();
    let track = p
        .tracks()
        .iter()
        .find(|t| t.name() == "@offcpu_ns")
        .unwrap();
    let nap = rows(&p, track)
        .into_iter()
        .find(|(s, _)| s.contains(";nap;"));
    let stack = nap.unwrap().0;
    assert!(stack.starts_with("workload;_start;"), "{stack}");
    assert!(stack.contains(";el0t_64_sync;"), "{stack}");
    assert!(
        stack.ends_with(";schedule;finish_task_switch.isra.0"),
        "{stack}"
    );
}

// ---- keys ----

#[test]
fn text_beside_the_stacks_is_the_outermost_frame() {
    let p = read(
        "@[7, a b, \n        f+1\n        main+20\n, x, y]: 3\n@[7, a b, \n, x, y]: 4\n\
         @only[\n        g+0\n]: 5\n",
    )
    .unwrap();
    let [all, only] = p.tracks() else { panic!() };
    assert_eq!(
        rows(&p, all),
        [
            ("7, a b;x, y;main;f".into(), 3),
            ("7, a b;x, y;[no stack]".into(), 4),
        ]
    );
    assert_eq!(rows(&p, only), [("g".into(), 5)]);
    let label = p.symbols().iter().find(|s| &*s.name == "x, y").unwrap();
    assert_eq!(&*label.module, "[map key]");
    // two maps are never one measurement.
    assert!(!all.compatible(only));
}

#[test]
fn a_string_with_a_line_break_is_not_a_stack() {
    // a command named "two\nlines", and what a program wrote.
    let p = read(
        "@a[\n        f+1\n, two\nlines]: 3\n@b[one\n\ttwo, \n        f+1\n, \n]: 4\n\
         @c[x,\n, \n        f+1\n]: 5\n@d[\n        f+1\n, a\n        b c]: 6\n",
    )
    .unwrap();
    let rows: Vec<_> = p.tracks().iter().flat_map(|t| rows(&p, t)).collect();
    assert_eq!(
        rows,
        [
            ("two\nlines;f".into(), 3),
            ("one\n\ttwo;f".into(), 4),
            ("x,;f".into(), 5),
            ("a\n        b c;f".into(), 6),
        ]
    );
    // json does not indent a stack.
    let event = r#"{"type":"map","data":{"@a":{"\nf+1\n,two\nlines":3}}}"#;
    assert!(flaw(event).contains("a string in its key holds a line break"));
}

#[test]
fn a_string_that_ends_a_key_gives_no_wrong_weight() {
    // commands named "a]: 5\nb" and "a]: 5\n\nb".
    for (command, line) in [("a]: 5\nb", 4), ("a]: 5\n\nb", 5)] {
        let error = flaw(&format!("@a[\n        f+1\n, {command}]: 3\n"));
        let part = format!("line {line} ends a key that no line starts");
        assert!(error.contains(&part), "{error}");
    }
    // on one line the last end counts.
    let p = read("@a[\n        f+1\n, a]: 5 b]: 3\n").unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [("a]: 5 b;f".into(), 3)]);
    // what a program printed before its maps can look like anything.
    assert!(read("took [x]: 3\n@a[\n        f+1\n]: 3\n").is_ok());
}

#[test]
fn functions_lose_their_offset_and_keep_everything_else() {
    let p = read(
        "@[\n        0xffff800080012345\n        operator+(A, int)+12\n        \
         _ZN3foo3bar17h0123456789abcdefE+4\n        0x7f0000001000\n]: 1\n",
    )
    .unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [(
            "0x7f0000001000;foo::bar;operator+(A, int);0xffff800080012345".into(),
            1
        )]
    );
    let origins: Vec<_> = p.symbols().iter().map(|s| s.origin).collect();
    let absolute = |&&o: &&SymbolOrigin| o == SymbolOrigin::Absolute;
    assert_eq!(origins.iter().filter(absolute).count(), 2);
}

#[test]
fn two_builds_of_a_rust_program_have_the_same_names() {
    let stack = |hash| format!("@[\n        r::_$LT$impl$u20$r..T$GT$::go::h{hash}+4\n]: 1\n");
    for hash in ["0123456789abcdef", "fedcba9876543210"] {
        let p = read(&stack(hash)).unwrap();
        assert_eq!(rows(&p, &p.tracks()[0]), [("r::<impl r::T>::go".into(), 1)]);
    }
}

#[test]
fn perf_mode_names_the_module_and_shows_the_side_by_address() {
    let p = read(
        "@[\n\te297 0xe297 ([unknown])\n\tb49e int f(int)+28 (/opt/app dir/app)\n, \n\
         \tffffb82a20add248 schedule+64\n, app]: 2\n",
    )
    .unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [("app;int f(int);0xe297;schedule".into(), 2)]
    );
    let f = p.symbols().iter().find(|s| &*s.name == "int f(int)");
    assert_eq!(&*f.unwrap().module, "app");
    assert_eq!(p.notes(), [UNITS]);
}

/// The note on a map whose keys do not show the side of their stacks.
fn written_order(map: &str) -> String {
    format!(
        "Map {map}: the keys do not show which stack is the kernel's. The first is read as \
         called by the second."
    )
}

#[test]
fn a_broken_frame_chain_does_not_make_a_stack_the_kernels() {
    // a user stack that goes on into nothing has any address at its end.
    let p = read("@a[\n        foo+1\n, \n        g+1\n        0xffffffffffffffff\n]: 3\n");
    let p = p.unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [("0xffffffffffffffff;g;foo".into(), 3)]
    );
    assert_eq!(p.notes(), [UNITS, &written_order("@a")]);

    // the kernel's stack is known by its entry, in the other order too.
    let user = "\n        g+1\n        0xffffffffffffffff\n";
    let kernel = "\n        schedule+1\n        el0t_64_sync+4\n";
    let path = "0xffffffffffffffff;g;el0t_64_sync;schedule";
    for key in [format!("{user}, {kernel}"), format!("{kernel}, {user}")] {
        let p = read(&format!("@a[{key}]: 45\n@a[{key}, x]: 425\n")).unwrap();
        assert_eq!(
            rows(&p, &p.tracks()[0]),
            [(path.into(), 45), (format!("x;{path}"), 425)]
        );
        assert_eq!(p.notes(), [UNITS]);
    }
}

#[test]
fn most_innermost_addresses_tell_the_side_without_an_entry() {
    let user = "\n\te29 g+1 (/bin/app)\n\tffffffffffffffff 0xffffffffffffffff ([unknown])\n";
    let wild = "\n\tfffffffffffffff0 0xfffffffffffffff0 ([unknown])\n";
    let kernel = "\n\tffff800000000010 schedule+1\n";
    let text: String = [user, user, wild]
        .map(|user| format!("@a[{user}, {kernel}]: 1\n"))
        .concat();
    let p = read(&text).unwrap();
    assert!(
        rows(&p, &p.tracks()[0])
            .iter()
            .all(|(s, _)| s.ends_with(";schedule"))
    );
    assert!(!p.notes().iter().any(|n| n.contains("do not show")));

    // a function with the name of an entry that runs at a user address.
    let odd = "\n\te29 ret_from_fork+1 (/bin/app)\n";
    let p = read(&format!("@a[\n\te30 f+1 (/bin/app)\n, {odd}]: 1\n")).unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [("ret_from_fork;f".into(), 1)]);
    assert_eq!(p.notes(), [UNITS, &written_order("@a")]);
}

#[test]
fn an_order_that_no_key_shows_is_said() {
    let p = read("@[\n        a+1\n, \n        b+1\n]: 2\n").unwrap();
    assert_eq!(rows(&p, &p.tracks()[0]), [("b;a".into(), 2)]);
    assert_eq!(p.notes(), [UNITS, &written_order("@")]);
    // one entry of the map is enough to show it for all.
    let p = read(
        "@[\n        a+1\n, \n        b+1\n]: 2\n\
         @[\n        a+1\n, \n        b+1\n        ret_from_fork+16\n]: 3\n",
    )
    .unwrap();
    assert_eq!(
        rows(&p, &p.tracks()[0]),
        [("a;b".into(), 2), ("a;ret_from_fork;b".into(), 3)]
    );
    assert_eq!(p.notes(), [UNITS]);
    // without frames on one side there is no order.
    let p = read("@[\n, \n        b+1\n]: 2\n").unwrap();
    assert_eq!(p.notes(), [UNITS]);
}

// ---- values and units ----

#[test]
fn the_name_of_a_map_says_what_it_measures() {
    for (name, unit, weight) in [
        ("@", Unit::Count, 7),
        ("@ns", Unit::Time, 7),
        ("@offcpu_ns", Unit::Time, 7),
        ("@wait_us", Unit::Time, 7_000),
        ("@wait_ms", Unit::Time, 7_000_000),
        ("@alloc_bytes", Unit::Bytes, 7),
        ("@bytes", Unit::Bytes, 7),
        // only a whole last word counts.
        ("@columns", Unit::Count, 7),
        ("@ns_total", Unit::Count, 7),
    ] {
        for text in [
            format!("{name}[\n        f+1\n]: 7\n"),
            format!(r#"{{"type": "map", "data": {{"{name}": {{"\nf+1\n": 7}}}}}}"#),
        ] {
            let p = read(&text).unwrap();
            let [t] = p.tracks() else { panic!() };
            assert_eq!((t.name(), t.unit(), t.total()), (name, unit, weight));
        }
    }
    let huge = flaw(&format!("@a_ms[\n        f+1\n]: {}\n", u64::MAX));
    assert!(huge.contains("line 1 is longer than 64 bits"), "{huge}");
}

#[test]
fn what_is_no_weight_is_left_out_with_a_note() {
    let stack = "\n        f+1\n";
    let text = format!(
        "Attached 2 probes\nhello\n@a[{stack}]: -4\n@a[{stack}]: 0\n@a[{stack}]: 3\n\
         @avg[{stack}]: {{ .count = 2, .average = 7, .total = 14 }}\n\
         @hist[{stack}]:\n[4, 8)   4 |@@@@|\n\n@last[1]: {stack}\n@n: 4\n@start[7]: 123\n"
    );
    let p = read(&text).unwrap();
    let [t] = p.tracks() else { panic!() };
    assert_eq!(rows(&p, t), [("f".into(), 3)]);
    let integers = "its values are not integers, and only a count or a sum is a weight";
    assert_eq!(
        p.notes(),
        [
            UNITS.to_owned(),
            "Map @a: 1 negative values are left out.".to_owned(),
            format!("Map @avg is left out: {integers}."),
            format!("Map @hist is left out: {integers}."),
            format!("Map @last is left out: {integers}."),
            "Map @n is left out: its key holds no stack.".to_owned(),
            "Map @start is left out: its key holds no stack.".to_owned(),
            "What was printed besides the maps is left out: 1 lines or events.".to_owned(),
        ]
    );
}

#[test]
fn a_map_is_all_read_or_not_at_all() {
    for (text, why) in [
        ("@a[x]: 1\n", "its key holds no stack"),
        (
            "@a[\ne9c7a99ff54c\n]: 1\n",
            "not in stack mode bpftrace or perf",
        ),
        ("@a[1, (x, \n        f+1\n)]: 1\n", "inside a tuple"),
        (
            "@a[\n        f+1\n, \n        f+1\n, \n        f+1\n]: 1\n",
            "more than two stacks",
        ),
        (
            "@a[\n        0xffff800000000000\n, \n        el0t_64_sync+1\n]: 1\n",
            "two stacks of the kernel",
        ),
        (
            "@a[\n        0x1000\n, \n        0x2000\n]: 1\n",
            "two of the program",
        ),
        (
            "@a[\n        f+1\n]: 1\n@a[\n        f\n]: 2\n",
            "not in stack mode",
        ),
        (
            r#"{"type":"map","data":{"@a":{"\n\te9c7now+1(/bin/app)\n":1}}}"#,
            "loses its spaces in JSON",
        ),
        (
            r#"{"type":"stats","data":{"@a":{"\nf+1\n":5}}}"#,
            "not integers",
        ),
    ] {
        let error = flaw(text);
        assert!(
            error.starts_with("bpftrace: no map can be read. @a: "),
            "{error}"
        );
        assert!(error.contains(why), "{text}: {error}");
    }
    assert!(flaw("hello\n").contains("no map holds a weight"));
}

#[test]
fn two_prints_of_a_map_are_refused() {
    let entry = |value| format!("@a[\n        f+1\n]: {value}\n");
    let again = "map @a is printed again on line";
    for (text, line) in [
        // after an empty line, after another map, and right away: a print
        // starts with its smallest value.
        (format!("{}\n\n{}", entry(2), entry(3)), 6),
        (format!("{}@n: 1\n{}", entry(2), entry(3)), 5),
        (format!("{}{}", entry(3), entry(2)), 4),
    ] {
        assert!(flaw(&text).contains(&format!("{again} {line}.")), "{text}");
    }
    let event = "{\"type\":\"map\",\"data\":{\"@a\":{\"\\nf+1\\n\":2}}}\n";
    assert!(flaw(&event.repeat(2)).contains(&format!("{again} 2.")));
    // a map that is left out can be printed any number of times.
    assert!(read(&format!("@s[1]: 2\n\n@s[1]: 2\n{}", entry(1))).is_ok());
}

#[test]
fn a_key_that_is_there_twice_is_never_added_up_silently() {
    // one print of the stacks of several processes, or several prints that
    // follow one another while the values grow: the text is the same.
    let entry = |map, value| format!("{map}[\n        f+1\n]: {value}\n");
    let text = entry("@a", 95) + &entry("@a", 184) + &entry("@a", 278) + &entry("@b", 1);
    let p = read(&text).unwrap();
    assert_eq!(p.tracks()[0].total(), 557);
    let note = "2 entries repeat a key of their map, first of @a, and are added up. That is \
                right for stacks of several processes. It counts events more than once if the \
                map was printed more than once: print it once, when the recording ends.";
    assert_eq!(p.notes(), [UNITS, note]);
    // it is said first, whatever there is to say about other maps.
    let noisy: Vec<_> = (0..40).map(|i| format!("@m{i}: 1\n")).collect();
    assert_eq!(read(&(noisy.concat() + &text)).unwrap().notes()[1], note);
    // json has an event for each print: one that repeats a key is of
    // several processes.
    let event = r#"{"type":"map","data":{"@a":{"\nf+1\n":2,"\nf+1\n":3}}}"#;
    let p = read(event).unwrap();
    assert_eq!(
        (p.tracks()[0].total(), p.notes()),
        (5, &[UNITS.to_owned()][..])
    );
}

#[test]
fn what_bpftrace_lost_is_said() {
    let lost = "bpftrace reported lost events or values 2 times: whether the maps are \
         complete is not known.";
    for text in [
        "@a[\n        f+1\n]: 1\nLost 3 events\nstdin:1:1-2: WARNING: Map full\n\
         Additional Info - helper: map_update_elem, retcode: -7\n",
        "{\"type\":\"helper_error\",\"msg\":\"x\",\"helper\":\"map_update_elem\"}\n\
         {\"type\":\"lost_events\",\"data\":{\"events\":3}}\n\
         {\"type\":\"map\",\"data\":{\"@a\":{\"\\nf+1\\n\":1}}}\n",
    ] {
        let p = read(text).unwrap();
        assert_eq!(p.notes()[..2], [UNITS, lost]);
    }
    let p = read("@a[\n        0x1000\n]: 1\n").unwrap();
    assert!(p.notes()[1].contains("the process must still run"));
}

// ---- detection and damage ----

#[test]
fn no_other_format_loses_a_recording() {
    let map = "@a[\n        f+1\n]: 1\n";
    for (text, format) in [
        // each of these holds a line that starts a map.
        (format!("main;f 3\n{map}"), "folded"),
        (format!("# a comment\n\nmain;f 3\n{map}"), "folded"),
        (format!("@items[0];f 3\nmain;f 3\n{map}"), "folded"),
        (
            format!("app 1 1.0: cpu:\n 1 main (app)\n\n{map}"),
            "perf-script",
        ),
    ] {
        match read(&text) {
            Ok(p) => assert_eq!(p.format(), format),
            Err(error) => assert!(error.to_string().starts_with(format), "{error}"),
        }
    }
    let event = r#"{"type":"map","data":{},"traceEvents":[]}"#;
    assert!(
        read(event)
            .unwrap_err()
            .to_string()
            .starts_with("chrome-trace")
    );
    for other in [
        "@a: 1\n",
        "@a b[\n",
        "x @a[\n",
        "@foo[1] = 3\n",
        "@foo[1]; x\n@foo[\n",
    ] {
        if other.contains(';') {
            assert!(read(other).unwrap_err().to_string().starts_with("folded"));
            continue;
        }
        assert!(matches!(read(other), Err(ImportError::Unrecognized)));
    }
    for other in [
        r#"{"type":"map"}"#,
        r#"{"type":1,"data":{}}"#,
        r#"{"type":"x","data":{"a":1}}"#,
    ] {
        assert!(read(other).unwrap_err().to_string().starts_with("json"));
    }
}

#[test]
fn a_semicolon_does_not_make_maps_folded_stacks() {
    for text in [
        // in the key of the first entry, and in what was printed before.
        "@a[x;y, \n        f+1\n]: 3\n",
        "\nTracing; hit Ctrl-C to end.\n@a[\n        f+1\n]: 3\n",
        "@n[x;y]: 2\n@a[\n        f+1\n]: 3\n",
        "x;y\n@a[\n, \n        f+1\n]: 3\n",
    ] {
        let p = read(text).unwrap_or_else(|error| panic!("{text}: {error}"));
        assert_eq!((p.format(), p.tracks()[0].total()), ("bpftrace", 3));
    }
}

#[test]
fn damage_is_told_with_its_line() {
    for (text, part) in [
        ("@a[\n        f+1\n", "map entry on line 1 has no end"),
        (
            "\n@a[\n        f+1\n@b[\n        f+1\n]: 1\n",
            "map entry on line 2 has no end",
        ),
        (
            "{\"type\":\"map\",\"data\":{}}\n{\"type\":\"map\",",
            "invalid bpftrace JSON at line 2",
        ),
        ("{\"data\":{}}", "invalid bpftrace JSON at line 1, column 1"),
    ] {
        let error = flaw(text);
        assert!(error.contains(part), "{error}");
    }
    let long = format!("@{}[\n        f+1\n]: 1\n", "a".repeat(300));
    assert!(flaw(&long).contains("longer than 256 bytes"));
    // digits that no integer holds are no weight.
    assert!(flaw("@a[\n        f+1\n]: 99999999999999999999\n").contains("not integers"));
}

#[test]
fn a_large_recording_stays_within_the_limits() {
    let limits = Limits {
        records: 3,
        tracks: 2,
        depth: 4,
        ..Limits::default()
    };
    let read = |text: &str| decode_as(Format::Bpftrace, text.as_bytes(), limits);
    let entry = "@a[\n        f+1\n]: 1\n";
    assert!(read(&entry.repeat(3)).is_ok());
    let error = read(&entry.repeat(4)).unwrap_err().to_string();
    assert_eq!(error, "bpftrace: more than 3 entries of bpftrace maps");
    let error = read("@a: 1\n@b: 1\n@c: 1\n").unwrap_err().to_string();
    assert_eq!(error, "bpftrace: more than 2 bpftrace maps");
    let deep = format!("\n@a[\n{}]: 1\n", "        f+1\n".repeat(5));
    assert!(matches!(
        read(&deep),
        Err(ImportError::Build {
            line: Some(2),
            error: BuildError::Limit {
                limit: Limit::Depth,
                ..
            },
            ..
        })
    ));
}
