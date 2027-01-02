use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Ran {
    status: i32,
    out: String,
    err: String,
}

fn run_with(args: &[&str], stdin: &[u8]) -> Ran {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../import/tests/fixtures/pprof");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ev-profiler-pprof-weights"))
        .args(args)
        .current_dir(fixtures)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let output = child.wait_with_output().unwrap();
    Ran {
        status: output.status.code().unwrap(),
        out: String::from_utf8(output.stdout).unwrap(),
        err: String::from_utf8(output.stderr).unwrap(),
    }
}

fn run(args: &[&str]) -> Ran {
    run_with(args, b"")
}

#[test]
fn pprof_weights_preserves_native_signed_totals_and_empty_measurements() {
    let read = |ran: Ran| {
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    let signed = read(run(&["signed-heap-delta.pprof", "--json"]));
    assert_eq!(signed["command"], "pprof-weights");
    assert_eq!(signed["sample_messages"], 122);
    assert_eq!(signed["capture_time_unix_ns"], "1798829177314296881");
    assert!(signed.get("capture_duration_ns").is_none());
    let cpu = read(run(&["cpu.pprof", "--json"]));
    assert_eq!(cpu["capture_time_unix_ns"], "1797771988661946000");
    assert_eq!(cpu["capture_duration_ns"], "2028542791");
    let rows = signed["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for (i, (name, unit, positive, negative, net, p, n, z)) in [
        ("alloc_objects", "count", "485", "0", "485", 121, 0, 1),
        ("alloc_space", "bytes", "1201096", "0", "1201096", 121, 0, 1),
        ("inuse_objects", "count", "5", "1", "4", 5, 1, 116),
        (
            "inuse_space",
            "bytes",
            "270704",
            "524288",
            "-253584",
            5,
            1,
            116,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let row = &rows[i];
        assert_eq!(row["sample_type_number"], i + 1);
        assert_eq!(row["sample_type"], name);
        assert_eq!(row["raw_unit"], unit);
        assert_eq!(row["positive_weight"], positive);
        assert_eq!(row["negative_magnitude"], negative);
        assert_eq!(row["net_weight"], net);
        assert_eq!(row["positive_messages"], p);
        assert_eq!(row["negative_messages"], n);
        assert_eq!(row["zero_messages"], z);
    }
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../import/tests/fixtures/pprof/signed-heap-delta.pprof");
    let compressed = std::fs::read(fixture).unwrap();
    assert_eq!(read(run_with(&["-", "--json"], &compressed)), signed);

    for mode in ["idle", "disabled"] {
        for kind in ["block", "mutex"] {
            let path = format!("contention-{mode}-{kind}.pprof");
            let empty = read(run(&[&path, "--json"]));
            assert_eq!(empty["sample_messages"], 0);
            assert!(empty["capture_time_unix_ns"].as_str().is_some());
            assert!(empty.get("capture_duration_ns").is_none());
            let rows = empty["rows"].as_array().unwrap();
            assert_eq!(rows.len(), 2);
            for (row, name, unit) in [
                (&rows[0], "contentions", "count"),
                (&rows[1], "delay", "nanoseconds"),
            ] {
                assert_eq!(row["sample_type"], name);
                assert_eq!(row["raw_unit"], unit);
                assert_eq!(row["net_weight"], "0");
                assert_eq!(row["positive_messages"], 0);
                assert_eq!(row["negative_messages"], 0);
                assert_eq!(row["zero_messages"], 0);
            }
        }
    }
    for (kind, count, delay) in [("block", "80", "337420023"), ("mutex", "79", "250412942")] {
        let path = format!("contention-contended-{kind}.pprof");
        let positive = read(run(&[&path, "--json"]));
        assert_eq!(positive["rows"][0]["net_weight"], count);
        assert_eq!(positive["rows"][1]["net_weight"], delay);
    }
    assert_eq!(
        run(&["signed-heap-delta.pprof", "--track", "all"]).status,
        2
    );
    assert_eq!(
        run(&["signed-heap-delta.pprof", "--sample-type", "inuse_space"]).status,
        2
    );
}

#[test]
fn pprof_weights_reports_raw_period_without_interpreting_it() {
    for (name, value, raw_type, raw_unit) in [
        ("cpu.pprof", "10000000", "cpu", "nanoseconds"),
        ("allocs.pprof", "4096", "space", "bytes"),
        ("signed-heap-delta.pprof", "1", "space", "bytes"),
        ("contention-idle-block.pprof", "1", "contentions", "count"),
        (
            "contention-disabled-block.pprof",
            "1",
            "contentions",
            "count",
        ),
        ("contention-idle-mutex.pprof", "1", "contentions", "count"),
        (
            "contention-disabled-mutex.pprof",
            "1",
            "contentions",
            "count",
        ),
    ] {
        let ran = run(&[name, "--json"]);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let parsed: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(
            parsed["recorded_period"],
            serde_json::json!({
                "value": value, "raw_type": raw_type, "raw_unit": raw_unit,
            })
        );
    }
    let text = run(&["cpu.pprof"]);
    assert_eq!(text.status, 0);
    assert!(
        text.out
            .contains("Recorded period: 10000000 nanoseconds of cpu (advisory)")
    );

    // Minimal declared empty pprof: value type t/u, exact signed max period.
    let mut bytes = vec![
        0x0a, 4, 8, 1, 16, 2, 0x32, 0, 0x32, 1, b't', 0x32, 1, b'u', 0x5a, 4, 8, 1, 16, 2, 0x60,
    ];
    bytes.extend_from_slice(&[0xff; 8]);
    bytes.push(0x7f);
    let ran = run_with(&["-", "--json"], &bytes);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let parsed: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(parsed["sample_messages"], 0);
    assert_eq!(parsed["recorded_period"]["value"], "9223372036854775807");
    assert_eq!(parsed["rows"][0]["net_weight"], "0");
}

#[test]
fn raw_period_text_is_inert_but_json_preserves_the_declaration() {
    let bytes = [
        0x0a, 4, 8, 1, 16, 2, 0x32, 0, 0x32, 1, b't', 0x32, 1, b'u', 0x32, 3, b'a', b'\n', b'b',
        0x32, 3, b'c', 0x1b, b'd', 0x5a, 4, 8, 3, 16, 4, 0x60, 1,
    ];
    let json = run_with(&["-", "--json"], &bytes);
    assert_eq!(json.status, 0);
    let parsed: serde_json::Value = serde_json::from_str(&json.out).unwrap();
    assert_eq!(parsed["recorded_period"]["raw_type"], "a\nb");
    assert_eq!(parsed["recorded_period"]["raw_unit"], "c\u{1b}d");
    let text = run_with(&["-"], &bytes);
    assert_eq!(text.status, 0);
    assert!(
        text.out
            .contains("Recorded period: 1 c�d of a�b (advisory)")
    );
    assert!(!text.out.contains('\u{1b}'));
    assert!(!text.out.contains("a\nb"));
}
