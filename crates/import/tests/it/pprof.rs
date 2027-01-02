//! pprof messages built by hand.
// fixtures name a profile and tracks with one letter.
#![allow(clippy::many_single_char_names)]

use evp_analysis::{Costs, Selection};
use evp_import::{
    Format, ImportError, LabelPredicate, Limits, NumericLabelPredicate, Options, decode, decode_as,
};
use evp_model::{Kind, Profile, Unit};

/// A protobuf writer for the tests.
#[derive(Default, Clone)]
struct Message(Vec<u8>);

impl Message {
    fn raw(mut self, mut n: u64) -> Self {
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                self.0.push(byte);
                return self;
            }
            self.0.push(byte | 0x80);
        }
    }

    fn number(self, field: u64, n: u64) -> Self {
        self.raw(field << 3).raw(n)
    }

    #[allow(clippy::cast_sign_loss)]
    fn signed(self, field: u64, n: i64) -> Self {
        self.number(field, n as u64)
    }

    fn bytes(self, field: u64, bytes: &[u8]) -> Self {
        let mut out = self.raw(field << 3 | 2).raw(bytes.len() as u64);
        out.0.extend_from_slice(bytes);
        out
    }

    fn message(self, field: u64, message: &Message) -> Self {
        self.bytes(field, &message.0)
    }

    fn packed(self, field: u64, numbers: &[u64]) -> Self {
        let body = numbers.iter().fold(Message::default(), |m, &n| m.raw(n));
        self.bytes(field, &body.0)
    }
}

fn value_type(kind: u64, unit: u64) -> Message {
    Message::default().number(1, kind).number(2, unit)
}

fn sample(locations: &[u64], values: &[u64]) -> Message {
    Message::default().packed(1, locations).packed(2, values)
}

fn function(id: u64, name: u64, file: u64, start_line: u64) -> Message {
    Message::default()
        .number(1, id)
        .number(2, name)
        .number(4, file)
        .number(5, start_line)
}

fn location(id: u64, mapping: u64, address: u64, functions: &[u64]) -> Message {
    let head = Message::default()
        .number(1, id)
        .number(2, mapping)
        .number(3, address);
    functions.iter().fold(head, |m, &f| {
        m.message(4, &Message::default().number(1, f).number(2, 99))
    })
}

const STRINGS: [&str; 12] = [
    "",
    "samples",
    "count",
    "cpu",
    "nanoseconds",
    "main.main",
    "main.work",
    "main.inlined",
    "/src/app/main.go",
    "/usr/local/bin/app",
    "alloc_space",
    "bytes",
];

fn strings(m: Message) -> Message {
    STRINGS.iter().fold(m, |m, s| m.bytes(6, s.as_bytes()))
}

/// main.main > main.work > main.inlined, where the last two share one
/// location because the compiler inlined the callee.
fn cpu() -> Message {
    let m = Message::default()
        .message(1, &value_type(1, 2))
        .message(1, &value_type(3, 4))
        .message(2, &sample(&[2, 1], &[3, 30_000_000]))
        .message(2, &sample(&[1], &[1, 10_000_000]))
        .message(3, &Message::default().number(1, 1).number(5, 9))
        .message(4, &location(1, 1, 0x1000, &[1]))
        .message(4, &location(2, 1, 0x2000, &[3, 2]))
        .message(5, &function(1, 5, 8, 10))
        .message(5, &function(2, 6, 8, 20))
        .message(5, &function(3, 7, 8, 30));
    strings(m)
        .signed(10, 2_500_000_000)
        .message(11, &value_type(3, 4))
        .signed(12, 10_000_000)
}

fn read(m: &Message) -> Result<Profile, ImportError> {
    decode_as(Format::Pprof, &m.0, Limits::default())
}

fn flaw(m: &Message) -> String {
    match read(m).unwrap_err() {
        ImportError::Malformed {
            format: "pprof",
            what,
        } => what.into_owned(),
        other => panic!("{other}"),
    }
}

fn names(p: &Profile, path: evp_model::PathId) -> Vec<&str> {
    p.frames(path).iter().map(|&s| &*p.symbol(s).name).collect()
}

#[test]
fn exact_string_label_filter_distinguishes_samples_sharing_one_path() {
    // All samples share location 1, even when their labels differ. A
    // stack-path filter could not produce these two independent answers.
    let parse = Message::default().number(1, 12).number(2, 13);
    let render = Message::default().number(1, 12).number(2, 14);
    let other_numeric = Message::default().number(1, 15).number(3, 7);
    let wrong_index = Message::default().number(1, 999).number(2, 13);
    let requested_numeric = Message::default().number(1, 12).number(3, 13);
    let mixed = parse.clone().number(3, 9);
    let empty = Message::default().number(1, 12).number(2, 0);
    let rows = [
        sample(&[1], &[3, 30]).message(3, &parse),
        sample(&[1], &[2, 20]).message(3, &render),
        sample(&[1], &[1, 10]),
        sample(&[1], &[4, 40])
            .message(3, &parse)
            .message(3, &other_numeric)
            // Both encodings of the legitimate empty unrelated key.
            .message(3, &Message::default().number(2, 13))
            .message(3, &Message::default().number(1, 0).number(2, 14)),
        sample(&[1], &[5, 50]).message(3, &parse).message(3, &parse),
        sample(&[1], &[6, 60])
            .message(3, &parse)
            .message(3, &wrong_index),
        sample(&[1], &[7, 70]).message(3, &requested_numeric),
        sample(&[1], &[8, 80]).message(3, &mixed),
        sample(&[1], &[0, 0]).message(3, &parse),
        sample(&[1], &[u64::MAX, u64::MAX]).message(3, &parse),
        sample(&[1], &[1, 10]).message(3, &empty),
    ];
    let m = strings(
        rows.iter().fold(
            Message::default()
                .message(1, &value_type(1, 2))
                .message(1, &value_type(3, 4))
                .message(4, &location(1, 0, 0, &[1]))
                .message(5, &function(1, 6, 8, 20)),
            |m, row| m.message(2, row),
        ),
    )
    .bytes(6, b"phase")
    .bytes(6, b"parse")
    .bytes(6, b"render")
    .bytes(6, b"other");
    let selected = |value| {
        decode(
            "profile.pprof",
            &m.0,
            &Options {
                format: Some(Format::Pprof),
                pprof_label: Some(LabelPredicate {
                    key: "phase",
                    value,
                }),
                ..Options::default()
            },
        )
    };
    let plain = read(&m).unwrap();
    assert!(plain.pprof().unwrap().label_filter.is_none());
    assert_eq!(plain.tracks()[0].total(), 37);
    let p = selected("parse").unwrap();
    assert_eq!(p.symbols(), plain.symbols());
    assert_eq!(
        p.tracks()
            .iter()
            .map(evp_model::Track::total)
            .collect::<Vec<_>>(),
        [7, 70]
    );
    let first = p.tracks()[1].samples()[0].path;
    assert!(p.tracks()[1].samples().iter().all(|s| s.path == first));
    let f = p.pprof().unwrap().label_filter.as_ref().unwrap();
    assert_eq!(
        (&*f.key, &*f.value, f.matched, f.discarded, f.unresolved),
        ("phase", "parse", 4, 7, 3)
    );
    let render = selected("render").unwrap();
    assert_eq!(
        render
            .tracks()
            .iter()
            .map(evp_model::Track::total)
            .collect::<Vec<_>>(),
        [2, 20]
    );
    assert!(
        selected("missing")
            .unwrap_err()
            .to_string()
            .contains("no pprof sample messages match")
    );
}

#[test]
fn independent_string_label_marginals_do_not_define_an_intersection() {
    // All samples have the same path. Two independent dimensions still
    // produce different marginal totals, neither of which is their joint cell.
    let label = |key, value| Message::default().number(1, key).number(2, value);
    let mut message = Message::default()
        .message(1, &value_type(1, 2))
        .message(4, &location(1, 0, 0, &[1]))
        .message(5, &function(1, 6, 8, 20));
    for (weight, phase, lane) in [(3, 13, 16), (5, 13, 17), (7, 14, 16), (11, 14, 17)] {
        let row = sample(&[1], &[weight])
            .message(3, &label(12, phase))
            .message(3, &label(15, lane));
        message = message.message(2, &row);
    }
    let message = strings(message.message(2, &sample(&[1], &[2])))
        .bytes(6, b"phase")
        .bytes(6, b"parse")
        .bytes(6, b"render")
        .bytes(6, b"lane")
        .bytes(6, b"a")
        .bytes(6, b"b");
    let plain = read(&message).unwrap();
    assert_eq!(plain.tracks()[0].total(), 28);
    assert_eq!(plain.tracks()[0].samples().len(), 5);
    for (key, value, weight) in [
        ("phase", "parse", 8),
        ("phase", "render", 18),
        ("lane", "a", 10),
        ("lane", "b", 16),
    ] {
        let selected = decode(
            "profile.pprof",
            &message.0,
            &Options {
                format: Some(Format::Pprof),
                pprof_label: Some(LabelPredicate { key, value }),
                ..Options::default()
            },
        )
        .unwrap();
        assert_eq!(selected.tracks()[0].total(), weight);
        assert_eq!(selected.symbols(), plain.symbols());
        assert_eq!(selected.tracks()[0].samples().len(), 2);
        let scope = selected.pprof().unwrap().label_filter.as_ref().unwrap();
        assert_eq!((&*scope.key, &*scope.value), (key, value));
        assert_eq!(
            (
                scope.labelled,
                scope.matched,
                scope.discarded,
                scope.unresolved
            ),
            (4, 2, 3, 0)
        );
    }
}

#[test]
fn exact_unitless_numeric_label_requires_explicit_signed_value() {
    let num = |value| Message::default().number(1, 11).signed(3, value);
    let rows = [
        sample(&[1], &[1]).message(3, &num(0)),
        sample(&[1], &[2]).message(3, &num(0).number(4, 0)),
        sample(&[1], &[4]).message(3, &num(-7)),
        sample(&[1], &[8]).message(3, &num(i64::MIN)),
        sample(&[1], &[16]).message(3, &num(i64::MAX)),
        // No numeric value, even if the producer omitted a default zero.
        sample(&[1], &[32]).message(3, &Message::default().number(1, 11)),
        // Neither an empty string nor numeric-looking string is a number.
        sample(&[1], &[64]).message(3, &Message::default().number(1, 11).number(2, 0)),
        sample(&[1], &[128]).message(3, &Message::default().number(1, 11).number(2, 12)),
        // A nonempty unit is not the requested raw unitless class.
        sample(&[1], &[256]).message(3, &num(0).number(4, 13)),
        // Ambiguity/malformed label cases must not match.
        sample(&[1], &[512]).message(3, &num(0)).message(3, &num(0)),
        sample(&[1], &[1024]).message(3, &num(0).number(2, 0)),
        sample(&[1], &[2048]).message(3, &num(0).number(3, 0)),
        sample(&[1], &[4096]).message(3, &num(0).number(4, 999)),
        sample(&[1], &[8192]).message(3, &Message::default().number(1, 11).bytes(3, b"0")),
        sample(&[1], &[16384])
            .message(3, &num(0))
            .message(3, &Message::default().number(3, 0)),
        sample(&[1], &[0]).message(3, &num(0)),
        sample(&[1], &[u64::MAX]).message(3, &num(0)),
        sample(&[1], &[1]),
    ];
    let m = strings(
        rows.iter().fold(
            Message::default()
                .message(1, &value_type(1, 2))
                .message(4, &location(1, 0, 0, &[1]))
                .message(5, &function(1, 6, 8, 20)),
            |m, row| m.message(2, row),
        ),
    )
    .bytes(6, b"0")
    .bytes(6, b"kilobytes");
    let options = |value| Options {
        format: Some(Format::Pprof),
        pprof_numeric_label: Some(NumericLabelPredicate {
            key: "bytes",
            value,
        }),
        ..Options::default()
    };
    let plain = read(&m).unwrap();
    assert!(plain.pprof().unwrap().label_filter.is_none());
    for (value, weight) in [(0, 16387), (-7, 4), (i64::MIN, 8), (i64::MAX, 16)] {
        let p = decode("profile.pprof", &m.0, &options(value)).unwrap();
        assert_eq!(p.tracks()[0].total(), weight);
        assert_eq!(p.symbols(), plain.symbols());
        let f = p.pprof().unwrap().label_filter.as_ref().unwrap();
        assert_eq!(
            (&*f.key, &*f.value, f.numeric_unitless),
            ("bytes", value.to_string().as_str(), true)
        );
        if value == 0 {
            assert_eq!(
                (f.matched, f.labelled, f.discarded, f.unresolved),
                (5, 17, 13, 5)
            );
        }
    }
    assert!(
        decode("profile.pprof", &m.0, &options(42))
            .unwrap_err()
            .to_string()
            .contains("unitless numeric label")
    );
    let both = Options {
        pprof_label: Some(LabelPredicate {
            key: "bytes",
            value: "0",
        }),
        ..options(0)
    };
    assert!(
        decode("profile.pprof", &m.0, &both)
            .unwrap_err()
            .to_string()
            .contains("mutually exclusive")
    );
    assert!(
        decode(
            "folded",
            b"work 2\n",
            &Options {
                format: Some(Format::Folded),
                ..options(0)
            }
        )
        .unwrap_err()
        .to_string()
        .contains("requires pprof input")
    );
}

#[test]
fn numeric_label_bounds_canonical_signed_width() {
    // The entire typed predicate, including the canonical decimal value,
    // obeys the same 4096-byte limit as the CLI.
    let m = cpu();
    for (len, error) in [
        (4076, "no pprof sample messages match"),
        (4077, "at most 4096"),
    ] {
        let key = "k".repeat(len);
        let bounded = Options {
            format: Some(Format::Pprof),
            pprof_numeric_label: Some(NumericLabelPredicate {
                key: &key,
                value: i64::MIN,
            }),
            ..Options::default()
        };
        assert!(
            decode("profile.pprof", &m.0, &bounded)
                .unwrap_err()
                .to_string()
                .contains(error)
        );
    }
}

#[test]
fn numeric_label_native_allocation_fixture_preserves_each_measurement() {
    // Runtime Go records raw allocation sizes, but the four profile
    // measurements are separately sampled estimates. Do not divide them.
    let bytes = include_bytes!("../fixtures/pprof/allocs.pprof");
    let p = decode(
        "allocs.pprof",
        bytes,
        &Options {
            pprof_numeric_label: Some(NumericLabelPredicate {
                key: "bytes",
                value: 4096,
            }),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(
        p.tracks()
            .iter()
            .map(evp_model::Track::total)
            .collect::<Vec<_>>(),
        [1991, 8_158_037, 1990, 8_151_558]
    );
    let f = p.pprof().unwrap().label_filter.as_ref().unwrap();
    assert_eq!(
        (f.matched, f.labelled, f.discarded, f.unresolved),
        (2, 39, 37, 0)
    );
}

#[test]
fn label_filter_matching_every_sample_keeps_measurements_and_physical_sites() {
    let label = Message::default().number(1, 12).number(2, 13);
    let m = strings(
        Message::default()
            .message(1, &value_type(1, 2))
            .message(1, &value_type(3, 4))
            .message(2, &sample(&[2, 1], &[3, 30]).message(3, &label))
            .message(2, &sample(&[1], &[2, 20]).message(3, &label))
            .message(2, &sample(&[1], &[0, u64::MAX]).message(3, &label))
            .message(4, &location(1, 0, 0, &[1]))
            .message(4, &location(2, 0, 0, &[2]))
            .message(5, &function(1, 5, 8, 10))
            .message(5, &function(2, 6, 8, 20)),
    )
    .bytes(6, b"phase")
    .bytes(6, b"parse");
    let plain = read(&m).unwrap();
    let filtered = decode(
        "profile.pprof",
        &m.0,
        &Options {
            format: Some(Format::Pprof),
            pprof_label: Some(LabelPredicate {
                key: "phase",
                value: "parse",
            }),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(filtered.symbols(), plain.symbols());
    assert_eq!(filtered.path_count(), plain.path_count());
    for (a, b) in plain.tracks().iter().zip(filtered.tracks()) {
        assert_eq!(a.total(), b.total());
        assert_eq!(a.samples(), b.samples());
        for sample in a.samples() {
            assert_eq!(
                plain.frame_location(sample.path),
                filtered.frame_location(sample.path)
            );
        }
    }
    assert_eq!(
        filtered
            .pprof()
            .unwrap()
            .label_filter
            .as_ref()
            .unwrap()
            .matched,
        3
    );
}

#[test]
fn pprof_filter_does_not_resolve_discarded_paths_but_selected_bad_paths_fail() {
    let parse = Message::default().number(1, 12).number(2, 13);
    let render = Message::default().number(1, 12).number(2, 14);
    let m = strings(
        Message::default()
            .message(1, &value_type(3, 4))
            .message(2, &sample(&[1], &[10]).message(3, &parse))
            .message(2, &sample(&[999], &[20]).message(3, &render))
            .message(4, &location(1, 0, 0, &[1]))
            .message(5, &function(1, 6, 8, 20)),
    )
    .bytes(6, b"phase")
    .bytes(6, b"parse")
    .bytes(6, b"render");
    assert!(read(&m).is_err());
    let selected = |value| {
        decode(
            "profile.pprof",
            &m.0,
            &Options {
                format: Some(Format::Pprof),
                pprof_label: Some(LabelPredicate {
                    key: "phase",
                    value,
                }),
                ..Options::default()
            },
        )
    };
    assert_eq!(selected("parse").unwrap().tracks()[0].total(), 10);
    assert!(selected("render").is_err());
}

#[test]
fn pprof_label_rejects_nonmatching_empty_measurements_and_other_formats() {
    let m = strings(Message::default().message(1, &value_type(3, 4)).message(
        2,
        &sample(&[], &[0]).message(3, &Message::default().number(1, 12).number(2, 13)),
    ))
    .bytes(6, b"phase")
    .bytes(6, b"parse");
    let opts = Options {
        format: Some(Format::Pprof),
        pprof_label: Some(LabelPredicate {
            key: "phase",
            value: "parse",
        }),
        ..Options::default()
    };
    assert!(
        decode("profile.pprof", &m.0, &opts)
            .unwrap_err()
            .to_string()
            .contains("no positive measurements")
    );
    let empty = Options {
        pprof_label: Some(LabelPredicate {
            key: "phase",
            value: "",
        }),
        ..opts
    };
    assert!(
        decode("profile.pprof", &m.0, &empty)
            .unwrap_err()
            .to_string()
            .contains("nonempty")
    );
    let other = Options {
        format: Some(Format::Folded),
        ..opts
    };
    assert!(
        decode("folded", b"work 2\n", &other)
            .unwrap_err()
            .to_string()
            .contains("requires pprof input")
    );
}

#[test]
fn sampled_lines_keep_distinct_sites_of_one_logical_function() {
    let site = |id, line| {
        Message::default()
            .number(1, id)
            .message(4, &Message::default().number(1, 1).signed(2, line))
    };
    let m = strings(
        Message::default()
            .message(1, &value_type(10, 11))
            .message(2, &sample(&[1], &[64]))
            .message(2, &sample(&[2], &[128]))
            .message(2, &sample(&[3], &[16]))
            .message(2, &sample(&[4], &[8]))
            .message(4, &site(1, 21))
            .message(4, &site(2, 22))
            .message(4, &site(3, 0))
            .message(4, &site(4, -1))
            .message(5, &function(1, 6, 8, 20)),
    );
    let p = read(&m).unwrap();
    let track = &p.tracks()[0];
    let samples = track.samples();
    assert_eq!(p.symbols().len(), 1);
    assert_eq!(p.symbol(p.leaf(samples[0].path).unwrap()).line, 20);
    assert_ne!(samples[0].path, samples[1].path);
    for (sample, line) in samples.iter().zip([21, 22, 20, 20]) {
        assert_eq!(
            p.frame_location(sample.path),
            Some(("/src/app/main.go", line))
        );
        assert_eq!(p.logical_path(sample.path), p.logical_path(samples[0].path));
    }
    assert_eq!(track.total(), 216);
}

#[test]
fn each_sample_type_is_an_aggregate_track() {
    let p = read(&cpu()).unwrap();
    assert_eq!(p.format(), "pprof");
    let [samples, cpu] = p.tracks() else { panic!() };
    assert_eq!(
        (samples.name(), samples.kind(), samples.unit()),
        ("samples", Kind::Aggregate, Unit::Samples)
    );
    assert_eq!(
        (cpu.name(), cpu.kind(), cpu.unit()),
        ("cpu", Kind::Aggregate, Unit::Time)
    );
    assert_eq!((samples.total(), cpu.total()), (4, 40_000_000));
    assert_eq!(p.duration(), 0);
}

#[test]
fn the_last_track_is_preferred_unless_the_file_names_one() {
    let p = read(&cpu()).unwrap();
    assert_eq!(p.track(p.preferred().unwrap()).name(), "cpu");
    let chosen = read(&cpu().signed(14, 1)).unwrap();
    assert_eq!(chosen.track(chosen.preferred().unwrap()).name(), "samples");
    // a name that is no sample type changes nothing.
    let other = read(&cpu().signed(14, 5)).unwrap();
    assert_eq!(other.track(other.preferred().unwrap()).name(), "cpu");
}

#[test]
fn paths_run_outermost_first_through_inlined_lines() {
    let p = read(&cpu()).unwrap();
    let track = &p.tracks()[1];
    let [deep, shallow] = track.samples() else {
        panic!()
    };
    assert_eq!(
        names(&p, deep.path),
        ["main.main", "main.work", "main.inlined"]
    );
    assert_eq!(names(&p, shallow.path), ["main.main"]);
    assert_eq!((deep.weight, shallow.weight), (30_000_000, 10_000_000));
    let leaf = p.symbol(p.leaf(deep.path).unwrap());
    assert_eq!(
        (&*leaf.module, &*leaf.file, leaf.line),
        ("app", "/src/app/main.go", 30)
    );
    assert_eq!(p.frame_location(deep.path), Some(("/src/app/main.go", 99)));
    assert_eq!(
        p.frame_location(p.parent(deep.path)),
        Some(("/src/app/main.go", 99))
    );
    let costs = Costs::of(&Selection::track(&p, p.preferred().unwrap()));
    assert_eq!(costs.total(), 40_000_000);
    assert_eq!(costs.functions().len(), 3);
}

#[test]
fn a_stack_is_its_own_whatever_stack_came_before_it() {
    // each stack shares a different part of the one before it: all of
    // it, its callers, only its callees, or nothing. location 2 holds
    // two frames.
    let stacks: [(&[u64], &[&str]); 8] = [
        (&[2, 1], &["main.main", "main.work", "main.inlined"]),
        (&[2, 1], &["main.main", "main.work", "main.inlined"]),
        (&[1], &["main.main"]),
        (&[1, 1], &["main.main", "main.main"]),
        (&[1, 2], &["main.work", "main.inlined", "main.main"]),
        (&[], &["[no stack]"]),
        (&[2], &["main.work", "main.inlined"]),
        (
            &[1, 2, 1],
            &["main.main", "main.work", "main.inlined", "main.main"],
        ),
    ];
    let m = Message::default().message(1, &value_type(1, 2));
    let m = (1u64..).zip(&stacks).fold(m, |m, (weight, (ids, _))| {
        m.message(2, &sample(ids, &[weight]))
    });
    let m = m
        .message(4, &location(1, 0, 0x1000, &[1]))
        .message(4, &location(2, 0, 0x2000, &[3, 2]))
        .message(5, &function(1, 5, 8, 10))
        .message(5, &function(2, 6, 8, 20))
        .message(5, &function(3, 7, 8, 30));
    let p = read(&strings(m)).unwrap();
    let samples = p.tracks()[0].samples();
    assert_eq!(samples.len(), stacks.len());
    for (weight, (sample, (_, expected))) in (1u64..).zip(samples.iter().zip(&stacks)) {
        assert_eq!(names(&p, sample.path), *expected, "{weight}");
        assert_eq!(sample.weight, weight);
    }
    // equal stacks are one path.
    assert_eq!(samples[0].path, samples[1].path);
}

#[test]
fn recorded_inline_frames_split_physical_not_logical_paths() {
    use evp_analysis::Sort;
    use evp_query::{GroupBy, RowLimit, groups};

    // Both the recorded inline expansion and separate locations describe
    // the same logical stack and observed files/lines. The single-line
    // locations must stay unknown even if their mapping advertises inline
    // frames; the source-free inline chain still has positive evidence.
    let m = strings(
        Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[1], &[5]))
            .message(2, &sample(&[2, 3, 4], &[7]))
            .message(2, &sample(&[1], &[11]))
            .message(2, &sample(&[5], &[13]))
            .message(2, &sample(&[6], &[17]))
            .message(2, &sample(&[7, 4], &[19]))
            .message(
                3,
                &Message::default().number(1, 1).number(5, 9).number(10, 1),
            )
            .message(4, &location(1, 1, 0x1000, &[3, 2, 1]).number(5, 1))
            .message(4, &location(2, 1, 0x1000, &[3]))
            .message(4, &location(3, 1, 0x1000, &[2]))
            .message(4, &location(4, 1, 0x1000, &[1]))
            .message(4, &location(5, 1, 0x5000, &[]))
            .message(4, &location(6, 1, 0x6000, &[4, 1]))
            .message(4, &location(7, 1, 0x6000, &[4]))
            .message(5, &function(1, 5, 8, 10))
            .message(5, &function(2, 6, 8, 20))
            .message(5, &function(3, 7, 8, 30))
            .message(5, &function(4, 7, 0, 0)),
    );
    let p = read(&m).unwrap();
    let [track] = p.tracks() else { panic!() };
    let [
        expanded,
        separate,
        repeated,
        unresolved,
        source_free_inline,
        source_free_single,
    ] = track.samples()
    else {
        panic!()
    };
    let leaf_first = |mut path| {
        let mut evidence = Vec::new();
        while let Some(frame) = p.frame_site(path) {
            evidence.push(p.site(frame).recorded_inlined);
            path = p.parent(path);
        }
        evidence
    };
    assert_eq!(leaf_first(expanded.path), [true, true, false]);
    assert_eq!(leaf_first(separate.path), [false, false, false]);
    assert_eq!(leaf_first(repeated.path), [true, true, false]);
    assert_eq!(leaf_first(unresolved.path), [false]);
    assert_eq!(leaf_first(source_free_inline.path), [true, false]);
    assert_eq!(leaf_first(source_free_single.path), [false, false]);

    assert_eq!(expanded.path, repeated.path);
    assert_ne!(expanded.path, separate.path);
    assert_eq!(p.logical_path(expanded.path), p.logical_path(separate.path));
    assert_ne!(source_free_inline.path, source_free_single.path);
    assert_eq!(
        p.logical_path(source_free_inline.path),
        p.logical_path(source_free_single.path)
    );
    let inline = p.site(p.frame_site(source_free_inline.path).unwrap());
    assert_eq!(
        (inline.source_file, inline.file, inline.line),
        (None, "", 0)
    );

    let costs = Costs::of(&Selection::track(&p, p.preferred().unwrap()));
    assert_eq!(costs.total(), 72);
    assert_eq!(costs.function(p.leaf(expanded.path).unwrap()).own, 23);
    assert_eq!(
        costs.function(p.leaf(source_free_inline.path).unwrap()).own,
        36
    );
    let rows = groups(&p, &costs, GroupBy::Line, Sort::Name, RowLimit::NONE);
    assert_eq!(
        rows.rows
            .iter()
            .map(|r| (r.name, r.line, r.own, r.total))
            .collect::<Vec<_>>(),
        [
            ("", Some(0), 49, 49),
            ("/src/app/main.go", Some(99), 23, 59)
        ]
    );
}

#[test]
fn a_multiline_location_still_requires_defined_functions() {
    let m = strings(
        Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[1], &[1]))
            .message(4, &location(1, 0, 0x1000, &[2, 1]))
            .message(5, &function(1, 5, 8, 10)),
    );
    assert_eq!(flaw(&m), "function 2 is not defined");
}

#[test]
fn notes_state_the_period_and_the_duration() {
    let p = read(&cpu()).unwrap();
    assert_eq!(
        p.notes(),
        [
            "Period (raw): 10000000 nanoseconds of cpu.",
            "The profile covers 2.500 s."
        ]
    );
}

#[test]
fn count_period_is_reported_without_claiming_a_sampling_interval() {
    // Go trace projections use trace/count; native block and mutex
    // profiles use contentions/count regardless of actual sampling rate.
    let header = strings(
        Message::default()
            .message(1, &value_type(13, 2))
            .message(1, &value_type(14, 4))
            .message(4, &location(1, 0, 0, &[1]))
            .message(5, &function(1, 6, 8, 20)),
    )
    .bytes(6, b"trace")
    .bytes(6, b"contentions")
    .bytes(6, b"delay");
    for (kind_id, kind, note) in [
        (12, "trace", "Recorded pprof period:"),
        (13, "contentions", "Period (raw):"),
    ] {
        let header = header.clone().message(11, &value_type(kind_id, 2));
        for period in [1, 7] {
            let m = header
                .clone()
                .number(12, period)
                .message(2, &sample(&[1], &[3, 23]));
            let p = read(&m).unwrap();
            assert_eq!(p.notes(), [format!("{note} {period} count of {kind}.")]);
            let metadata = p.pprof().unwrap();
            assert_eq!(metadata.period, Some(period));
            assert_eq!(metadata.period_type.as_deref(), Some(kind));
            assert_eq!(metadata.period_unit.as_deref(), Some("count"));
            assert_eq!(metadata.capture_duration_ns, None);
            assert_eq!(
                p.tracks()
                    .iter()
                    .map(evp_model::Track::total)
                    .collect::<Vec<_>>(),
                [3, 23]
            );
            assert!(p.tracks().iter().all(|t| t.kind() == Kind::Aggregate));
        }
        // Neither header opts an empty profile into the specialized
        // zero-result goroutine-leak import.
        assert!(read(&header.number(12, 1)).is_err());
    }
}

#[test]
fn repeated_numbers_may_be_unpacked() {
    let unpacked = Message::default()
        .number(1, 2)
        .number(1, 1)
        .number(2, 3)
        .number(2, 30_000_000);
    let m = Message::default()
        .message(1, &value_type(1, 2))
        .message(1, &value_type(3, 4))
        .message(2, &unpacked)
        .message(4, &location(1, 0, 0x1000, &[1]))
        .message(4, &location(2, 0, 0x2000, &[3, 2]))
        .message(5, &function(1, 5, 8, 10))
        .message(5, &function(2, 6, 8, 20))
        .message(5, &function(3, 7, 8, 30));
    let p = read(&strings(m)).unwrap();
    let sample = p.tracks()[1].samples()[0];
    assert_eq!(
        names(&p, sample.path),
        ["main.main", "main.work", "main.inlined"]
    );
    // without a mapping the module is not known.
    assert_eq!(&*p.symbol(p.leaf(sample.path).unwrap()).module, "");
}

#[test]
fn units_scale_weights_and_choose_the_track_unit() {
    let build = |kind: &str, unit: &str, value: u64| {
        let m = Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[1], &[value]))
            .message(4, &location(1, 0, 0x10, &[]))
            .bytes(6, b"")
            .bytes(6, kind.as_bytes())
            .bytes(6, unit.as_bytes());
        read(&m).map(|p| (p.tracks()[0].unit(), p.tracks()[0].total()))
    };
    for (kind, unit, expected) in [
        ("cpu", "nanoseconds", (Unit::Time, 7)),
        ("cpu", "Microseconds", (Unit::Time, 7_000)),
        ("delay", "ms", (Unit::Time, 7_000_000)),
        ("wall", "seconds", (Unit::Time, 7_000_000_000)),
        ("inuse_space", "bytes", (Unit::Bytes, 7)),
        ("space", "kilobytes", (Unit::Bytes, 7 << 10)),
        ("space", "MB", (Unit::Bytes, 7 << 20)),
        ("samples", "count", (Unit::Samples, 7)),
        ("alloc_objects", "count", (Unit::Count, 7)),
        ("contentions", "", (Unit::Count, 7)),
        ("goroutine", "goroutines", (Unit::Count, 7)),
    ] {
        assert_eq!(build(kind, unit, 7).unwrap(), expected, "{kind} {unit}");
    }
    assert!(matches!(
        build("wall", "seconds", u64::MAX / 2),
        Err(ImportError::Malformed { .. })
    ));
}

#[test]
fn an_unnamed_sample_type_is_numbered() {
    let m = Message::default()
        .message(1, &value_type(0, 0))
        .message(2, &sample(&[1], &[1]))
        .message(4, &location(1, 0, 0x10, &[]))
        .bytes(6, b"");
    let p = read(&m).unwrap();
    assert_eq!(p.tracks()[0].name(), "value 1");
}

#[test]
#[allow(clippy::cast_sign_loss)]
fn zero_and_negative_values_add_nothing() {
    let m = Message::default()
        .message(1, &value_type(1, 2))
        .message(1, &value_type(3, 4))
        .message(1, &value_type(10, 11))
        .message(2, &sample(&[1], &[0, 5, 0]))
        .message(2, &sample(&[1], &[-3i64 as u64, 0, 0]))
        .message(2, &sample(&[1], &[2, -9i64 as u64, 0]))
        .message(4, &location(1, 0, 0x10, &[1]))
        .message(5, &function(1, 5, 8, 10));
    let p = read(&strings(m)).unwrap();
    // alloc_space received nothing and is gone.
    let totals: Vec<_> = p.tracks().iter().map(|t| (t.name(), t.total())).collect();
    assert_eq!(totals, [("samples", 2), ("cpu", 5)]);
    assert_eq!(
        p.notes(),
        ["Skipped 2 negative values. This may be a difference of two profiles."]
    );
    // the preferred track was the dropped one.
    assert_eq!(p.preferred(), None);

    let empty = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[1], &[0]))
        .message(4, &location(1, 0, 0x10, &[]))
        .bytes(6, b"")
        .bytes(6, b"samples")
        .bytes(6, b"count");
    assert!(matches!(
        read(&empty),
        Err(ImportError::Build {
            format: "pprof",
            ..
        })
    ));
}

#[test]
fn only_a_declared_empty_leak_profile_has_zero_recorded_weight() {
    let profile = |kind: &[u8], period: u64| {
        Message::default()
            .message(1, &value_type(1, 2))
            .bytes(6, b"")
            .bytes(6, kind)
            .bytes(6, b"count")
            .message(11, &value_type(1, 2))
            .number(12, period)
    };
    let zero = profile(b"goroutineleak", 1);
    // A full snapshot and an empty interval delta can have the same
    // type and period. Retain the declared zero track without inferring
    // that the endpoints of a delta had no detected leaked goroutines.
    for m in [zero.clone(), zero.clone().number(10, 1_000_000_000)] {
        let p = read(&m).unwrap();
        assert_eq!(p.tracks().len(), 1);
        assert_eq!(p.tracks()[0].total(), 0);
        assert!(
            p.notes()
                .iter()
                .any(|note| note.contains("deltas may cancel nonzero rows"))
        );
    }

    for m in [
        profile(b"goroutine", 1),
        profile(b"goroutineleak", 0),
        profile(b"goroutineleak", 2),
        zero.clone().message(11, &value_type(2, 2)),
        zero.clone().message(2, &sample(&[], &[0])),
        zero.message(2, &sample(&[], &[u64::MAX])),
    ] {
        assert!(matches!(
            read(&m),
            Err(ImportError::Build {
                format: "pprof",
                ..
            })
        ));
    }
}

#[test]
fn unsymbolized_and_empty_stacks_still_have_a_name() {
    let m = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[7], &[1]))
        .message(2, &sample(&[], &[2]))
        .message(2, &sample(&[8], &[4]))
        .message(3, &Message::default().number(1, 1).number(5, 9))
        .message(4, &location(7, 1, 0xDEAD_BEEF, &[]))
        // a function without any name falls back to the address too.
        .message(4, &location(8, 0, 0x42, &[4]))
        .message(5, &function(4, 0, 0, 0));
    let p = read(&strings(m)).unwrap();
    let [raw, none, unnamed] = p.tracks()[0].samples() else {
        panic!()
    };
    assert_eq!(names(&p, raw.path), ["0xdeadbeef"]);
    assert_eq!(&*p.symbol(p.leaf(raw.path).unwrap()).module, "app");
    assert_eq!(names(&p, none.path), ["[no stack]"]);
    assert_eq!(names(&p, unnamed.path), ["0x42"]);
    assert_eq!(
        p.notes(),
        ["Locations using addresses for missing function names: 2."]
    );
}

#[test]
fn a_blank_name_is_no_name() {
    let named = |name: u64, system: u64| function(4, name, 0, 0).number(3, system);
    for (row, expected) in [
        (named(12, 5), "main.main"),
        (named(0, 12), "0x42"),
        (named(12, 12), "0x42"),
    ] {
        let m = Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[8], &[4]))
            .message(4, &location(8, 0, 0x42, &[4]))
            .message(5, &row);
        let p = read(&strings(m).bytes(6, b" \t")).unwrap();
        assert_eq!(names(&p, p.tracks()[0].samples()[0].path), [expected]);
    }
}

#[test]
fn mapped_addresses_use_exact_build_ids_and_checked_file_offsets() {
    let mapped = |start, limit, offset, addr, build: &[u8]| {
        let mapping = Message::default()
            .number(1, 1)
            .number(2, start)
            .number(3, limit)
            .number(4, offset)
            .number(5, 9)
            .number(6, 12);
        let m = Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[1, 2, 3], &[5]))
            .message(3, &mapping)
            .message(4, &location(1, 1, addr, &[]))
            .message(4, &location(2, 1, addr, &[1]))
            .message(4, &location(3, 1, addr, &[2]))
            .message(5, &function(1, 0, 0, 0))
            .message(5, &function(2, 5, 8, 10));
        let p = read(&strings(m).bytes(6, build)).unwrap();
        let path = p.tracks()[0].samples()[0].path;
        let frames = p.frames(path);
        assert_eq!(frames[1], frames[2]);
        assert_eq!(names(&p, path)[0], "main.main");
        let symbol = p.symbol(frames[2]);
        assert_eq!(&*symbol.module, "app");
        symbol.name.to_string()
    };
    assert_eq!(mapped(10, 20, 16, 10, b"abc/123"), "+0x10 (build abc/123)");
    assert_eq!(mapped(0, 20, 16, 19, b"ABC"), "+0x23 (build ABC)");
    assert_eq!(mapped(10, 20, 0, 9, b"abc"), "0x9");
    assert_eq!(mapped(10, 20, 0, 20, b"abc"), "0x14");
    assert_eq!(mapped(10, 0, 0, 12, b"abc"), "0xc");
    assert_eq!(mapped(10, 20, u64::MAX, 11, b"abc"), "0xb");
    for bad in [
        b"".as_slice(),
        b"abc def",
        b"abc\n",
        b"abc\xff",
        &[b'x'; 97],
    ] {
        assert_eq!(mapped(10, 20, 16, 10, bad), "0xa");
    }
    // the longest id that is kept.
    let longest = "x".repeat(96);
    assert_eq!(
        mapped(10, 20, 16, 10, longest.as_bytes()),
        format!("+0x10 (build {longest})")
    );
}

#[test]
fn a_literal_hex_name_does_not_intern_as_an_address() {
    let m = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[1], &[1]))
        .message(2, &sample(&[2], &[2]))
        .message(2, &sample(&[3], &[4]))
        .message(4, &location(1, 0, 0x42, &[]))
        .message(4, &location(2, 0, 0x42, &[2]))
        .message(4, &location(3, 0, 0x42, &[3]))
        .message(5, &function(2, 12, 0, 0))
        .message(5, &function(3, 0, 0, 0));
    let p = read(&strings(m).bytes(6, b"0x42")).unwrap();
    let [raw, named, unnamed] = p.tracks()[0].samples() else {
        panic!()
    };
    assert_eq!(raw.path, unnamed.path);
    assert_ne!(raw.path, named.path);
}

#[test]
fn address_fallback_counts_each_used_location_once() {
    let m = Message::default()
        .message(1, &value_type(1, 2))
        .message(1, &value_type(3, 4))
        .message(2, &sample(&[1, 2], &[1, 2]))
        .message(2, &sample(&[1], &[3, 0]))
        .message(2, &sample(&[3], &[0, u64::MAX]))
        .message(4, &location(1, 0, 0x10, &[1, 1]))
        .message(4, &location(2, 0, 0x20, &[2]))
        .message(4, &location(3, 0, 0x30, &[]))
        .message(4, &location(4, 0, 0x40, &[]))
        .message(5, &function(1, 0, 0, 0))
        .message(5, &function(2, 0, 0, 0).number(3, 5));
    let p = read(&strings(m)).unwrap();
    assert_eq!(
        p.notes().last().unwrap(),
        "Locations using addresses for missing function names: 1."
    );
}

#[test]
fn cached_first_fallback_and_adjacent_inline_frames_stay_distinct() {
    let m = Message::default()
        .message(1, &value_type(1, 2))
        // resolve 0..1 then 1..3; reuse both under different callers.
        .message(2, &sample(&[2, 1], &[1]))
        .message(2, &sample(&[1, 2], &[1]))
        .message(4, &location(1, 0, 0x10, &[]))
        .message(4, &location(2, 0, 0, &[2, 1]))
        .message(5, &function(1, 6, 0, 0))
        .message(5, &function(2, 7, 0, 0));
    let p = read(&strings(m)).unwrap();
    let [first, second] = p.tracks()[0].samples() else {
        panic!()
    };
    assert_eq!(names(&p, first.path), ["0x10", "main.work", "main.inlined"]);
    assert_eq!(
        names(&p, second.path),
        ["main.work", "main.inlined", "0x10"]
    );
    assert_eq!(
        p.notes(),
        ["Locations using addresses for missing function names: 1."]
    );
}

#[test]
fn ids_need_not_be_dense_but_must_be_defined_once() {
    let sparse = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[900, 5], &[1]))
        .message(4, &location(900, 0, 0x10, &[77]))
        .message(4, &location(5, 0, 0x20, &[u64::MAX]))
        .message(5, &function(u64::MAX, 5, 8, 1))
        .message(5, &function(77, 6, 8, 2));
    let p = read(&strings(sparse.clone())).unwrap();
    assert_eq!(
        names(&p, p.tracks()[0].samples()[0].path),
        ["main.main", "main.work"]
    );

    let twice = sparse.clone().message(4, &location(5, 0, 0x30, &[77]));
    assert_eq!(flaw(&strings(twice)), "location 5 is defined twice");
    let twice = sparse.message(5, &function(77, 5, 8, 3));
    assert_eq!(flaw(&strings(twice)), "function 77 is defined twice");

    let base = || Message::default().message(1, &value_type(1, 2));
    let missing = base().message(2, &sample(&[3], &[1]));
    assert_eq!(flaw(&strings(missing)), "location 3 is not defined");
    let zero = base().message(2, &sample(&[0], &[1]));
    assert_eq!(flaw(&strings(zero)), "location 0 is not defined");
    let no_function = base()
        .message(2, &sample(&[1], &[1]))
        .message(4, &location(1, 0, 0x10, &[2]));
    assert_eq!(flaw(&strings(no_function)), "function 2 is not defined");
}

#[test]
fn strings_are_checked_and_decoded_leniently() {
    let base = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[1], &[1]))
        .message(4, &location(1, 0, 0x10, &[1]));
    let past = base.clone().message(5, &function(1, 40, 0, 0));
    assert_eq!(flaw(&strings(past)), "string 40 is not in the string table");
    let negative = base
        .clone()
        .message(5, &Message::default().number(1, 1).signed(2, -1));
    assert_eq!(
        flaw(&strings(negative)),
        "string -1 is not in the string table"
    );
    let first = base
        .clone()
        .message(5, &function(1, 1, 0, 0))
        .bytes(6, b"oops")
        .bytes(6, b"samples");
    assert_eq!(
        flaw(&first),
        "the string table does not start with an empty string"
    );
    let lossy = base
        .message(5, &function(1, 3, 0, 0))
        .bytes(6, b"")
        .bytes(6, b"samples")
        .bytes(6, b"count")
        .bytes(6, b"caf\xff");
    let p = read(&lossy).unwrap();
    assert_eq!(names(&p, p.tracks()[0].samples()[0].path), ["caf\u{fffd}"]);
}

#[test]
fn a_sample_has_one_value_per_sample_type() {
    for values in [&[1][..], &[1, 2, 3]] {
        let m = Message::default()
            .message(1, &value_type(1, 2))
            .message(1, &value_type(3, 4))
            .message(2, &sample(&[1], values))
            .message(4, &location(1, 0, 0x10, &[]));
        assert_eq!(
            flaw(&strings(m)),
            format!("a sample has {} values for 2 sample types", values.len())
        );
    }
    let none = strings(Message::default().message(2, &sample(&[], &[])));
    assert_eq!(flaw(&none), "the profile has no sample types");
}

#[test]
fn names_are_demangled_before_interning() {
    let m = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[1], &[1]))
        .message(2, &sample(&[2], &[1]))
        .message(4, &location(1, 0, 0x10, &[1]))
        .message(4, &location(2, 0, 0x20, &[2]))
        .message(5, &function(1, 3, 0, 0))
        .message(5, &function(2, 4, 0, 0))
        .bytes(6, b"")
        .bytes(6, b"samples")
        .bytes(6, b"count")
        .bytes(6, b"_ZN3foo3bar17h0123456789abcdefE")
        .bytes(6, b"_ZN3foo3bar17hfedcba9876543210E");
    let p = read(&m).unwrap();
    assert_eq!(p.symbols().len(), 1);
    assert_eq!(&*p.symbols()[0].name, "foo::bar");
    let costs = Costs::of(&Selection::track(&p, p.preferred().unwrap()));
    assert_eq!(costs.function(p.symbol_ids().next().unwrap()).own, 2);
}

#[test]
fn labels_are_counted_and_not_used() {
    let label = Message::default().number(1, 3).number(2, 5);
    let m = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[1], &[1]).message(3, &label).message(3, &label))
        .message(2, &sample(&[1], &[1]))
        .message(4, &location(1, 0, 0x10, &[]));
    let p = read(&strings(m)).unwrap();
    assert_eq!(
        p.notes(),
        [
            "1 samples carry labels. Labels are not used.",
            "Locations using addresses for missing function names: 1."
        ]
    );
}

#[test]
fn wrong_wire_types_and_truncation_are_errors() {
    let wrong = strings(Message::default().number(1, 7));
    assert!(matches!(read(&wrong), Err(ImportError::Malformed { .. })));
    let whole = cpu().0;
    assert!(decode_as(Format::Pprof, &whole, Limits::default()).is_ok());
    let mut failures = 0;
    for cut in 0..whole.len() {
        // a cut at a field boundary can still parse. it must not panic.
        failures +=
            usize::from(decode_as(Format::Pprof, &whole[..cut], Limits::default()).is_err());
    }
    assert!(
        failures > whole.len() * 9 / 10,
        "{failures} of {}",
        whole.len()
    );
}

#[test]
fn the_models_limits_apply() {
    let limits = Limits {
        symbols: 2,
        ..Limits::default()
    };
    let error = decode_as(Format::Pprof, &cpu().0, limits).unwrap_err();
    assert_eq!(error.to_string(), "pprof: the recording exceeds 2 symbols");
}

/// The message of a profile that reads well, without its samples: two
/// strings more than `STRINGS` may follow.
fn one_function() -> Message {
    strings(Message::default().message(1, &value_type(1, 2))).message(5, &function(1, 5, 8, 10))
}

#[test]
fn a_flood_of_empty_rows_is_refused_by_its_count() {
    // an empty field is two bytes of the file. kept as a row it is 16
    // to 40 bytes, and a file of the largest size would hold 128 million.
    for (field, flood, what) in [
        (3, 2_000_001, "more than 2000000 pprof mappings"),
        (4, 2_000_001, "more than 2000000 pprof locations"),
        (5, 2_000_001, "more than 2000000 pprof functions"),
        (6, 4_000_001, "more than 4000000 pprof strings"),
    ] {
        let mut m = one_function();
        for _ in 0..flood {
            m.0.extend_from_slice(&[field << 3 | 2, 0]);
        }
        assert_eq!(flaw(&m), what);
    }
    // the lines of one location.
    let mut location = Message::default().number(1, 1);
    for _ in 0..4_000_001 {
        location.0.extend_from_slice(&[4 << 3 | 2, 0]);
    }
    let m = one_function().message(4, &location);
    assert_eq!(flaw(&m), "more than 4000000 pprof lines");
    // a sample type is a track, and the limit on tracks is the model's.
    let mut m = one_function();
    for _ in 0..8192 {
        m.0.extend_from_slice(&[1 << 3 | 2, 0]);
    }
    assert_eq!(
        read(&m).unwrap_err().to_string(),
        "pprof: the recording exceeds 8192 tracks"
    );
    // samples are not kept: a flood of them is read one at a time, and
    // the first is wrong.
    let mut m = one_function();
    for _ in 0..1_000_000 {
        m.0.extend_from_slice(&[2 << 3 | 2, 0]);
    }
    assert_eq!(flaw(&m), "a sample has 0 values for 1 sample types");
}

/// How long `m` takes to read. A quadratic reading of these inputs takes
/// minutes; the bound is far from both.
fn read_in_time(m: &Message) -> Profile {
    let started = std::time::Instant::now();
    let profile = read(m).unwrap_or_else(|error| panic!("{error}"));
    let elapsed = started.elapsed();
    assert!(elapsed.as_secs() < 5, "{elapsed:?}");
    profile
}

#[test]
fn a_long_mapping_name_is_not_read_again_for_every_location() {
    // 4 MB of directories, then the name of the module.
    let mut name = vec![b'a'; 4_000_000];
    name.extend_from_slice(b"/app");
    let mut m = one_function()
        .bytes(6, &name)
        .message(3, &Message::default().number(1, 1).number(5, 12));
    for id in 1..=20_000 {
        m = m
            .message(4, &location(id, 1, 0x1000 + id, &[1]))
            .message(2, &sample(&[id], &[1]));
    }
    let p = read_in_time(&m);
    assert_eq!(p.symbols().len(), 1);
    assert_eq!(&*p.symbols()[0].module, "app");
    assert_eq!(p.tracks()[0].samples().len(), 20_000);
}

#[test]
fn a_long_unit_is_not_read_again_for_every_sample_type() {
    // 8,000 sample types of one unit that is 8 MB long and no unit
    // that is known.
    let mut m = Message::default();
    for _ in 0..8000 {
        m = m.message(1, &value_type(1, 12));
    }
    let m = strings(m)
        .bytes(6, &vec![b'u'; 8_000_000])
        .message(5, &function(1, 5, 8, 10))
        .message(4, &location(1, 0, 0x1000, &[1]))
        .message(2, &sample(&[1], &vec![1; 8000]))
        // the type that the file prefers is named by a string as long.
        .signed(14, 12);
    let p = read_in_time(&m);
    assert_eq!(p.tracks().len(), 8000);
    assert!(p.tracks().iter().all(|t| t.unit() == Unit::Count));
}

#[test]
fn a_location_of_many_frames_is_walked_once_from_each_path() {
    // one location that holds 1,000 inlined calls, and 500,000 samples
    // that name it in one byte each.
    let m = one_function().message(4, &location(1, 0, 0x1000, &[1; 1000]));
    let mut m = m.message(4, &location(2, 0, 0x2000, &[1]));
    for i in 0..500_000 {
        let stack: &[u64] = if i % 2 == 0 { &[1] } else { &[2, 1] };
        m = m.message(2, &sample(stack, &[1]));
    }
    let p = read_in_time(&m);
    assert_eq!(p.path_count(), 1002);
    let [t] = p.tracks() else { panic!() };
    assert_eq!(t.samples().len(), 500_000);
    let depths: Vec<_> = t.samples()[..2]
        .iter()
        .map(|s| p.frames(s.path).len())
        .collect();
    assert_eq!(depths, [1000, 1001]);
}

#[test]
fn mapping_catalog_keeps_opaque_ids_and_unused_definitions() {
    let mut m = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[], &[3]));
    for (i, file, id) in [
        (1, 3, 4),
        (2, 5, 6),
        (3, 0, 7),
        (4, -1, 99),
        (5, 8, 9),
        (6, 3, 10),
    ] {
        m = m.message(
            3,
            &Message::default()
                .number(1, i)
                .signed(5, file)
                .signed(6, id),
        );
    }
    for s in [
        &b""[..],
        b"samples",
        b"count",
        b"/private/a/app",
        b"Opaque/id-1",
        b"C:\\private\\app",
        b"Opaque/id-2",
        b"bad\x00id",
        b"invalid\xff",
        b"invalid\xff",
        b"   ",
    ] {
        m = m.bytes(6, s);
    }
    let p = read(&m).unwrap();
    let catalog = p.pprof().unwrap().mappings.as_deref().unwrap();
    let rows: Vec<_> = catalog
        .entries()
        .iter()
        .map(|m| (m.module.as_deref(), m.build_id.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            (Some("app"), Some("Opaque/id-1")),
            (Some("app"), Some("Opaque/id-2")),
            (None, None),
            (None, None),
            (None, None),
            (Some("app"), None),
        ]
    );
    assert_eq!(catalog.omitted(), 0);
    assert_eq!(p.tracks()[0].total(), 3);
}

#[test]
fn mapping_catalog_caps_definitions_and_text_without_losing_samples() {
    for (name, total, retained) in [
        ("app".to_string(), 1030, 1024),
        ("x".repeat(4096), 270, 255),
    ] {
        let mut m = Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[], &[17]));
        for i in 1..=total {
            m = m.message(
                3,
                &Message::default().number(1, i).number(5, 3).number(6, 4),
            );
        }
        for s in ["", "samples", "count", &name, "x"] {
            m = m.bytes(6, s.as_bytes());
        }
        let p = read(&m).unwrap();
        let catalog = p.pprof().unwrap().mappings.as_deref().unwrap();
        assert_eq!(catalog.entries().len() as u64, retained);
        assert_eq!(catalog.omitted() as u64, total - retained);
        assert_eq!(p.tracks()[0].total(), 17);
    }
}

#[test]
fn mapping_catalog_bounds_unused_long_strings_and_preserves_basename() {
    let long = "x".repeat(1024 * 1024);
    let path = format!("{long}/app");
    let mut m = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[], &[5]))
        .message(
            3,
            &Message::default().number(1, 1).number(5, 3).number(6, 3),
        )
        .message(
            3,
            &Message::default().number(1, 2).number(5, 4).number(6, 5),
        );
    for s in ["", "samples", "count", &long, &path, &"i".repeat(256)] {
        m = m.bytes(6, s.as_bytes());
    }
    let p = read(&m).unwrap();
    let catalog = p.pprof().unwrap().mappings.as_deref().unwrap();
    assert_eq!(catalog.entries()[0].module.as_deref(), None);
    assert_eq!(catalog.entries()[0].build_id.as_deref(), None);
    assert_eq!(catalog.entries()[1].module.as_deref(), Some("app"));
    assert_eq!(catalog.entries()[1].build_id.as_deref().unwrap().len(), 256);
    assert_eq!(p.tracks()[0].total(), 5);
}

fn inventory(
    message: &Message,
    key: &str,
    sample_type: Option<&str>,
) -> Result<evp_import::NumericLabelInventory, ImportError> {
    evp_import::read_pprof_num_labels(
        message.0.as_slice(),
        evp_import::NumericLabelsQuery { key, sample_type },
        Limits::default(),
        evp_import::MAX_BYTES,
    )
}

#[test]
fn numeric_inventory_partitions_messages_and_positive_weights_without_locations() {
    use evp_import::NumericWeight;
    let num = |n| Message::default().number(1, 11).signed(3, n);
    let rows = [
        sample(&[999], &[1, 10]).message(3, &num(0)), // unresolved stack deliberately not read
        sample(&[], &[2, 20]).message(3, &num(0).number(4, 0)),
        sample(&[], &[3, 0]).message(3, &num(-7)),
        sample(&[], &[4, u64::MAX]).message(3, &num(i64::MIN)),
        sample(&[], &[5, 5]).message(3, &num(i64::MAX)),
        sample(&[], &[6, 6]).message(3, &Message::default().number(1, 11)),
        sample(&[], &[7, 7]).message(3, &Message::default().number(1, 11).number(2, 12)),
        sample(&[], &[8, 8]).message(3, &num(0).number(4, 13)),
        sample(&[], &[9, 9]).message(3, &num(0)).message(3, &num(0)),
        sample(&[], &[10, 10]).message(3, &num(0).number(2, 0)),
        sample(&[], &[11, 11]).message(3, &num(0).number(4, 999)),
        sample(&[], &[12, 12]).message(3, &Message::default().number(1, 11).bytes(3, b"0")),
        sample(&[], &[13, 13])
            .message(3, &num(0))
            .message(3, &Message::default().number(3, 0)),
        sample(&[], &[14, 14]),
    ];
    let m = strings(
        rows.iter().fold(
            Message::default()
                .message(1, &value_type(1, 2))
                .message(1, &value_type(3, 4)),
            |m, row| m.message(2, row),
        ),
    )
    .bytes(6, b"0")
    .bytes(6, b"kilobytes");
    let out = inventory(&m, "bytes", None).unwrap();
    assert_eq!(
        (&*out.sample_type, out.sample_type_number, out.unit),
        ("cpu", 2, Unit::Time)
    );
    let cost = |messages, weight| NumericWeight { messages, weight };
    assert_eq!(out.total, cost(14, 125));
    assert_eq!(out.matched, cost(6, 48));
    assert_eq!(out.unmatched, cost(4, 35));
    assert_eq!(out.unresolved, cost(4, 42));
    assert_eq!((out.zero_messages, out.negative_messages), (1, 1));
    assert_eq!(
        out.rows
            .iter()
            .map(|r| (r.value, r.cost.messages, r.cost.weight))
            .collect::<Vec<_>>(),
        [(0, 3, 43), (i64::MAX, 1, 5), (i64::MIN, 1, 0), (-7, 1, 0)]
    );
    let selected = inventory(&m, "bytes", Some("samples")).unwrap();
    assert_eq!(
        (
            selected.sample_type_number,
            selected.unit,
            selected.total.weight
        ),
        (1, Unit::Samples, 105)
    );
    assert_eq!(selected.matched.weight, 28);
    let unknown = inventory(&m, "unrecorded", None).unwrap();
    assert_eq!(unknown.rows.len(), 0);
    assert_eq!(
        (
            unknown.matched.weight,
            unknown.unmatched.weight,
            unknown.unresolved.weight
        ),
        (0, 92, 33)
    );
    assert!(inventory(&m, "bytes", Some("missing")).is_err());
    assert!(inventory(&m, "", None).is_err());
}

#[test]
fn numeric_inventory_default_and_explicit_raw_sample_type() {
    let label = Message::default().number(1, 11).number(3, 4);
    let m = strings(
        Message::default()
            .message(1, &value_type(1, 2))
            .message(1, &value_type(3, 4))
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[], &[5, 7, 9]).message(3, &label))
            .number(14, 1),
    );
    let default = inventory(&m, "bytes", None).unwrap();
    assert_eq!((default.sample_type_number, default.total.weight), (3, 9));
    assert!(
        inventory(&m, "bytes", Some("samples"))
            .unwrap_err()
            .to_string()
            .contains("ambiguous")
    );
    let distinct = inventory(&m, "bytes", Some("cpu")).unwrap();
    assert_eq!((distinct.sample_type_number, distinct.total.weight), (2, 7));
}

#[test]
fn numeric_inventory_bounds_exact_cardinality_and_checks_measurement_overflow() {
    let rows = (0..4096u64).fold(Message::default().message(1, &value_type(1, 2)), |m, n| {
        m.message(
            2,
            &sample(&[], &[1]).message(3, &Message::default().number(1, 11).number(3, n)),
        )
    });
    let valid = strings(rows.clone().message(
        2,
        &sample(&[], &[2]).message(3, &Message::default().number(1, 11).number(3, 0)),
    ));
    let out = inventory(&valid, "bytes", None).unwrap();
    assert_eq!(out.rows.len(), 4096);
    assert_eq!(
        (out.rows[0].value, out.rows[0].cost.weight, out.total.weight),
        (0, 3, 4098)
    );
    let excess = strings(rows.message(
        2,
        &sample(&[], &[0]).message(3, &Message::default().number(1, 11).number(3, 4096)),
    ));
    assert!(
        inventory(&excess, "bytes", None)
            .unwrap_err()
            .to_string()
            .contains("4096 distinct")
    );
    let label = Message::default().number(1, 11).number(3, 8);
    let overflow = strings(
        Message::default()
            .message(1, &value_type(3, 12))
            .message(2, &sample(&[], &[u64::MAX >> 1]).message(3, &label)),
    )
    .bytes(6, b"seconds");
    assert!(
        inventory(&overflow, "bytes", None)
            .unwrap_err()
            .to_string()
            .contains("overflows")
    );
    let overflow_total = strings(
        (0..3).fold(Message::default().message(1, &value_type(1, 2)), |m, _| {
            m.message(2, &sample(&[], &[u64::MAX >> 1]).message(3, &label))
        }),
    );
    assert!(
        inventory(&overflow_total, "bytes", None)
            .unwrap_err()
            .to_string()
            .contains("overflows")
    );
    let wrong_width = strings(
        Message::default()
            .message(1, &value_type(3, 4))
            .message(2, &sample(&[], &[1, 2])),
    );
    assert!(
        inventory(&wrong_width, "bytes", None)
            .unwrap_err()
            .to_string()
            .contains("2 values")
    );
}

#[test]
fn numeric_inventory_go_fixture_and_input_limits() {
    let bytes = include_bytes!("../fixtures/pprof/allocs.pprof");
    let query = evp_import::NumericLabelsQuery {
        key: "bytes",
        sample_type: Some("inuse_space"),
    };
    let read = |data: &[u8], limit| {
        evp_import::read_pprof_num_labels(data, query, Limits::default(), limit)
    };
    let out = read(bytes, evp_import::MAX_BYTES).unwrap();
    assert_eq!(out.rows.len(), 29);
    assert_eq!((out.total.messages, out.total.weight), (39, 8_254_603));
    assert_eq!(
        (out.matched, out.unmatched, out.unresolved),
        (
            out.total,
            evp_import::NumericWeight::default(),
            evp_import::NumericWeight::default()
        )
    );
    assert_eq!(
        out.rows.iter().filter(|row| row.cost.weight != 0).count(),
        8
    );
    assert_eq!(
        (
            out.rows[0].value,
            out.rows[0].cost.messages,
            out.rows[0].cost.weight
        ),
        (4096, 2, 8_151_558)
    );
    assert!(read(bytes, 1).is_err());
    assert!(
        read(b"root;work 2\n", evp_import::MAX_BYTES)
            .unwrap_err()
            .to_string()
            .contains("requires a pprof")
    );
}

#[test]
fn numeric_inventory_read_limit_bounds_initial_stream_read() {
    use std::io::Read;
    struct Counted<'a> {
        bytes: &'a [u8],
        delivered: usize,
    }
    impl Read for Counted<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let n = self.bytes.read(out)?;
            self.delivered += n;
            Ok(n)
        }
    }
    let gzip = include_bytes!("../fixtures/pprof/allocs.pprof");
    let plain = vec![b'x'; 32 * 1024];
    for bytes in [&plain[..], &gzip[..]] {
        for limit in [0, 1, 16] {
            let mut source = Counted {
                bytes,
                delivered: 0,
            };
            let error = evp_import::read_pprof_num_labels(
                &mut source,
                evp_import::NumericLabelsQuery {
                    key: "bytes",
                    sample_type: None,
                },
                Limits::default(),
                limit,
            )
            .unwrap_err();
            assert!(matches!(
                error,
                ImportError::TooLarge { .. } | ImportError::ExpandsTooLarge { .. }
            ));
            assert!(
                source.delivered as u64 <= limit + 1,
                "read {} bytes at limit {limit}",
                source.delivered
            );
        }
    }
}

#[test]
fn numeric_inventory_raw_message_cap_counts_zero_negative_and_unmatched() {
    let label = Message::default().number(1, 11).number(3, 7);
    let rows = Message::default()
        .message(1, &value_type(1, 2))
        .message(2, &sample(&[], &[0]).message(3, &label))
        .message(2, &sample(&[], &[u64::MAX]));
    let exact = strings(rows.clone());
    let excess = strings(rows.message(2, &sample(&[], &[1])));
    let read = |m: &Message, max| {
        evp_import::read_pprof_num_labels(
            m.0.as_slice(),
            evp_import::NumericLabelsQuery {
                key: "bytes",
                sample_type: None,
            },
            Limits {
                records: max,
                ..Limits::default()
            },
            evp_import::MAX_BYTES,
        )
    };
    let out = read(&exact, 2).unwrap();
    assert_eq!((out.total.messages, out.total.weight), (2, 0));
    let error = read(&excess, 2).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("more than 2 pprof numeric inventory sample messages")
    );
    assert!(read(&exact, 1).is_err());
}

#[test]
fn numeric_inventory_repeated_label_bytes_do_not_reuse_sample_class() {
    use evp_import::NumericWeight;
    let valid = Message::default().number(1, 11).number(3, 64);
    let other = Message::default().number(1, 12).number(3, 64);
    // This extends the valid bytes; matching a prefix would be wrong.
    let unit = valid.clone().number(4, 12);
    let invalid = valid.clone().number(3, 64);
    let omitted = Message::default().number(1, 11);
    let zero = Message::default().number(1, 11).number(3, 0);
    // Same bytes consecutively, but duplicate requested keys invalidate a
    // *sample*, while repeated unrelated keys do not. The next sample starts
    // with fresh ambiguity state, regardless of its preceding label bytes.
    let rows = [
        (1, vec![&valid]),
        (2, vec![&valid]),
        (3, vec![&valid, &valid]),
        (4, vec![&valid]),
        (5, vec![]),
        (6, vec![&other, &other]),
        (7, vec![&other]),
        (8, vec![&invalid]),
        (9, vec![&invalid]),
        (10, vec![&valid, &invalid]),
        (11, vec![&valid]),
        (12, vec![&unit]),
        (13, vec![&unit]),
        (14, vec![&omitted]),
        (15, vec![&zero]),
        (0, vec![&zero]),
        (u64::MAX, vec![&zero]),
        (16, vec![&zero, &other]),
        (17, vec![&valid]),
        (18, vec![&other, &valid]),
        (19, vec![&other]),
    ];
    let data = strings(rows.into_iter().fold(
        Message::default().message(1, &value_type(1, 2)),
        |m, (weight, labels)| {
            let row = labels
                .into_iter()
                .fold(sample(&[], &[weight]), |r, label| r.message(3, label));
            m.message(2, &row)
        },
    ))
    .bytes(6, b"other");
    let out = inventory(&data, "bytes", None).unwrap();
    let cost = |messages, weight| NumericWeight { messages, weight };
    assert_eq!(out.total, cost(21, 190));
    assert_eq!(out.matched, cost(10, 84));
    assert_eq!(out.unmatched, cost(7, 76));
    assert_eq!(out.unresolved, cost(4, 30));
    assert_eq!((out.zero_messages, out.negative_messages), (1, 1));
    assert_eq!(
        out.rows
            .iter()
            .map(|row| (row.value, row.cost.messages, row.cost.weight))
            .collect::<Vec<_>>(),
        [(64, 6, 53), (0, 4, 31)]
    );
    // Same raw label bytes, a different requested key: decisions must not
    // survive across inventory operations.
    let unrelated = inventory(&data, "other", None).unwrap();
    assert_eq!(unrelated.matched, cost(4, 60));
    assert_eq!(unrelated.unresolved, cost(4, 33));
    assert_eq!(unrelated.rows.len(), 1);
    assert_eq!(
        (unrelated.rows[0].value, unrelated.rows[0].cost),
        (64, cost(4, 60))
    );
}

#[test]
fn numeric_inventory_cycling_label_values_keeps_signed_identity_and_exact_totals() {
    // Multiple signed values with identical weights, repeated once in a
    // later pass and twice consecutively. Negative measurements remain
    // messages, but never add positive weight.
    let mut message = Message::default().message(1, &value_type(1, 2));
    for pass in [1, 2] {
        for raw in -128i64..=128 {
            let label = Message::default().number(1, 11).signed(3, raw);
            message = message
                .message(2, &sample(&[], &[pass]).message(3, &label))
                .message(2, &sample(&[], &[u64::MAX]).message(3, &label));
        }
    }
    let data = strings(message);
    let out = inventory(&data, "bytes", None).unwrap();
    assert_eq!((out.total.messages, out.total.weight), (1028, 771));
    assert_eq!(out.matched, out.total);
    assert_eq!((out.unmatched.messages, out.unresolved.messages), (0, 0));
    assert_eq!((out.zero_messages, out.negative_messages), (0, 514));
    assert_eq!(out.rows.len(), 257);
    for (expected, row) in (-128i64..=128).zip(&out.rows) {
        assert_eq!(
            (row.value, row.cost.messages, row.cost.weight),
            (expected, 4, 3)
        );
    }
}

#[test]
fn numeric_inventory_short_labels_and_fallback_match_exact_filter() {
    // Cover each canonical length boundary, an explicit zero key
    // (unrelated), invalid index, and valid noncanonical/reordered forms.
    // The ordinary numeric filter remains an independent parser oracle.
    let mut rows = Vec::new();
    for raw in [
        0,
        127,
        128,
        16_383,
        16_384,
        2_097_151,
        2_097_152,
        -1,
        i64::MAX,
        i64::MIN,
    ] {
        rows.push(Message::default().number(1, 11).signed(3, raw));
    }
    rows.extend([
        Message(vec![8, 11, 24, 128, 0]),                // noncanonical zero
        Message(vec![8, 139, 0, 24, 127]),               // noncanonical key
        Message::default().number(3, 128).number(1, 11), // reordered
        Message::default()
            .number(1, 11)
            .number(3, 16_383)
            .number(4, 0), // explicit unitless
        Message::default().number(1, 0).number(3, 10),   // unrelated empty key
        Message::default().number(1, 127).number(3, 10), // unknown key index
        Message::default().number(1, 11).number(3, 1).number(3, 2), // duplicate
        Message(vec![8, 11, 24, 128]),                   // truncated varint
        Message::default().number(1, 11).number(3, 64).number(99, 1), // unknown field
    ]);
    let m = strings(rows.iter().enumerate().fold(
        Message::default().message(1, &value_type(1, 2)),
        |m, (i, label)| {
            m.message(
                2,
                &sample(&[], &[u64::try_from(i).unwrap() + 1]).message(3, label),
            )
        },
    ));
    let out = inventory(&m, "bytes", None).unwrap();
    assert_eq!((out.total.messages, out.total.weight), (19, 190));
    assert_eq!(
        (
            out.matched.messages,
            out.unmatched.messages,
            out.unresolved.messages
        ),
        (15, 1, 3)
    );
    for row in out.rows {
        let profile = decode(
            "profile.pprof",
            &m.0,
            &Options {
                pprof_numeric_label: Some(NumericLabelPredicate {
                    key: "bytes",
                    value: row.value,
                }),
                ..Options::default()
            },
        )
        .unwrap();
        assert_eq!(profile.tracks()[0].total(), row.cost.weight);
        assert_eq!(
            profile
                .pprof()
                .unwrap()
                .label_filter
                .as_ref()
                .unwrap()
                .matched,
            row.cost.messages
        );
    }
}

#[test]
fn adjacent_samples_keep_exact_outer_paths_and_inline_sites() {
    // Location IDs are leaf-first and intentionally sparse. The alternate
    // root has the same logical function but a different observed line.
    let m = strings(
        Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[17, 300, 100], &[1]))
            .message(2, &sample(&[2, 300, 100], &[2]))
            .message(2, &sample(&[100], &[3]))
            .message(2, &sample(&[17, 300, 100], &[4]))
            .message(2, &sample(&[], &[5]))
            .message(2, &sample(&[100, 100], &[6]))
            .message(2, &sample(&[17, 300, u64::MAX], &[7]))
            .message(2, &sample(&[300, 100], &[8]))
            .message(2, &sample(&[300, 100], &[9]))
            .message(
                2,
                &sample(&[17, 100, 100, 100, 100, 100, 100, 100, 100, 100], &[10]),
            )
            .message(
                2,
                &sample(&[2, 100, 100, 100, 100, 100, 100, 100, 100, 100], &[11]),
            )
            .message(2, &sample(&[100], &[12]))
            .message(
                2,
                &sample(&[17, 100, 100, 100, 100, 100, 100, 100, 100, 100], &[13]),
            )
            .message(4, &location(100, 0, 0x10, &[1]))
            .message(4, &location(300, 0, 0x20, &[3, 2]))
            .message(4, &location(17, 0, 0x30, &[3]))
            .message(4, &location(2, 0, 0x40, &[2]))
            .message(
                4,
                &location(u64::MAX, 0, 0x50, &[])
                    .message(4, &Message::default().number(1, 1).number(2, 101)),
            )
            .message(5, &function(1, 5, 8, 10))
            .message(5, &function(2, 6, 8, 20))
            .message(5, &function(3, 7, 8, 30)),
    );
    let p = read(&m).unwrap();
    let [track] = p.tracks() else { panic!() };
    let samples = track.samples();
    assert_eq!(samples.len(), 13);
    assert_eq!(track.total(), 91);
    let main = "main.main";
    let work = "main.work";
    let inline = "main.inlined";
    let expected = [
        vec![main, work, inline, inline],
        vec![main, work, inline, work],
        vec![main],
        vec![main, work, inline, inline],
        vec!["[no stack]"],
        vec![main, main],
        vec![main, work, inline, inline],
        vec![main, work, inline],
        vec![main, work, inline],
        [vec![main; 9], vec![inline]].concat(),
        [vec![main; 9], vec![work]].concat(),
        vec![main],
        [vec![main; 9], vec![inline]].concat(),
    ];
    for (index, (sample, expected)) in samples.iter().zip(expected).enumerate() {
        assert_eq!(sample.weight, index as u64 + 1);
        assert_eq!(names(&p, sample.path), expected, "sample {index}");
        let mut path = sample.path;
        let mut evidence = Vec::new();
        while let Some(frame) = p.frame_site(path) {
            let site = p.site(frame);
            evidence.push((site.line, site.recorded_inlined));
            path = p.parent(path);
        }
        evidence.reverse();
        if index != 4 {
            let mut expected = vec![(99, false); expected.len()];
            if matches!(index, 0 | 1 | 3 | 6 | 7 | 8) {
                expected[2].1 = true;
            }
            if index == 6 {
                expected[0].0 = 101;
            }
            assert_eq!(evidence, expected, "sample {index}");
        }
    }
    for (a, b) in [(0, 3), (7, 8), (2, 11), (9, 12)] {
        assert_eq!(samples[a].path, samples[b].path);
    }
    assert_ne!(samples[0].path, samples[6].path);
    assert_eq!(
        p.logical_path(samples[0].path),
        p.logical_path(samples[6].path)
    );
}

#[test]
fn outer_path_reuse_preserves_filtered_and_zero_sample_validation() {
    let keep = Message::default().number(1, 12).number(2, 13);
    let discard = Message::default().number(1, 12).number(2, 14);
    let base = strings(
        Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[2, 1], &[3]).message(3, &keep))
            .message(2, &sample(&[999, 1], &[5]).message(3, &discard))
            .message(2, &sample(&[998, 1], &[0]).message(3, &keep))
            .message(2, &sample(&[3, 1], &[7]).message(3, &keep))
            .message(4, &location(1, 0, 0x10, &[1]))
            .message(4, &location(2, 0, 0x20, &[2]))
            .message(4, &location(3, 0, 0x30, &[3]))
            .message(5, &function(1, 5, 8, 10))
            .message(5, &function(2, 6, 8, 20))
            .message(5, &function(3, 7, 8, 30)),
    )
    .bytes(6, b"phase")
    .bytes(6, b"keep")
    .bytes(6, b"discard");
    let selected = |m: &Message, value| {
        decode(
            "profile.pprof",
            &m.0,
            &Options {
                format: Some(Format::Pprof),
                pprof_label: Some(LabelPredicate {
                    key: "phase",
                    value,
                }),
                ..Options::default()
            },
        )
    };
    assert_eq!(flaw(&base), "location 999 is not defined");
    let p = selected(&base, "keep").unwrap();
    let [first, second] = p.tracks()[0].samples() else {
        panic!()
    };
    assert_eq!((first.weight, second.weight), (3, 7));
    assert_eq!(names(&p, first.path), ["main.main", "main.work"]);
    assert_eq!(names(&p, second.path), ["main.main", "main.inlined"]);
    let label = p.pprof().unwrap().label_filter.as_ref().unwrap();
    assert_eq!(
        (label.matched, label.discarded, label.unresolved),
        (3, 1, 0)
    );
    let malformed = base.message(2, &sample(&[997, 1], &[1]).message(3, &keep));
    assert_eq!(
        selected(&malformed, "keep").unwrap_err().to_string(),
        "pprof: location 997 is not defined"
    );
}

#[test]
fn adjacent_outer_locations_accept_defined_zero_and_reject_undefined_outer_id() {
    // The existing sparse lookup accepts a defined ID of zero. It is not
    // a sentinel for an empty cache or a reason to skip location lookup.
    let m = strings(
        Message::default()
            .message(1, &value_type(1, 2))
            .message(2, &sample(&[2, 1, 1, 1, 0], &[3]))
            .message(2, &sample(&[3, 1, 1, 1, 0], &[7]))
            .message(4, &location(0, 0, 0x10, &[1]))
            .message(4, &location(1, 0, 0x20, &[1]))
            .message(4, &location(2, 0, 0x30, &[2]))
            .message(4, &location(3, 0, 0x40, &[3]))
            .message(5, &function(1, 5, 8, 10))
            .message(5, &function(2, 6, 8, 20))
            .message(5, &function(3, 7, 8, 30)),
    );
    let p = read(&m).unwrap();
    let [a, b] = p.tracks()[0].samples() else {
        panic!()
    };
    assert_eq!((a.weight, b.weight), (3, 7));
    assert_eq!(
        names(&p, a.path),
        [
            "main.main",
            "main.main",
            "main.main",
            "main.main",
            "main.work"
        ]
    );
    assert_eq!(
        names(&p, b.path),
        [
            "main.main",
            "main.main",
            "main.main",
            "main.main",
            "main.inlined"
        ]
    );
    let bad = m.message(2, &sample(&[3, 1, 1, 1, 999], &[1]));
    assert_eq!(flaw(&bad), "location 999 is not defined");
}
