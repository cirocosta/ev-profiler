//! The binary from the outside: exit status, the two streams, and the
//! exact text and JSON for recordings in the repository.
//!
//! The expected outputs are files in tests/golden. To rewrite them
//! after a deliberate change, run the tests with `UPDATE_GOLDEN=1`, read
//! the diff, and remember that a member that is removed, renamed or
//! changes meaning raises `schema`.

use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Ran {
    status: i32,
    out: String,
    err: String,
}

/// Run in the directory of the Go profiles, so that paths in the output
/// are short and the same on every machine.
fn run_with(args: &[&str], stdin: &[u8]) -> Ran {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../import/tests/fixtures/pprof");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ev-profiler"))
        .args(args)
        .current_dir(fixtures)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let written = child.stdin.take().unwrap().write_all(stdin);
    let output = child.wait_with_output().unwrap();
    // An expected usage/import error may exit before reading all its
    // input. Preserve its actual status and diagnostics for the caller;
    // a successful child or any other write failure is not acceptable.
    if let Err(error) = written {
        assert!(
            error.kind() == std::io::ErrorKind::BrokenPipe
                && output.status.code().is_some_and(|code| code != 0),
            "stdin write failed for {args:?}: {error} (child status {})",
            output.status
        );
    }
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
fn usage_error_can_close_stdin_before_the_test_input_is_written() {
    // More than a pipe can buffer: this command rejects its option
    // before opening stdin, so the helper cannot write the entire input.
    let input = vec![b'x'; 2 * 1024 * 1024];
    let ran = run_with(&["top", "-", "--depth", "1"], &input);
    assert_eq!(ran.status, 2);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        "ev-profiler: top does not take --depth\nTry: ev-profiler help\n"
    );
}

#[test]
#[should_panic(expected = "stdin write failed")]
fn successful_early_exit_does_not_hide_incomplete_test_input() {
    // formats also exits before reading stdin, but successfully. Keep its
    // stdout small so this tests stdin rather than pipe capacity. A broken
    // write must never turn that into a successful test-helper result.
    let input = vec![b'x'; 2 * 1024 * 1024];
    run_with(&["formats"], &input);
}

/// A successful run whose standard output is the golden file `name`.
fn golden(name: &str, args: &[&str], stdin: &[u8]) {
    let ran = run_with(args, stdin);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
    // text ends with a line feed, and no line ends in a space.
    assert!(
        ran.out.ends_with('\n') && !ran.out.contains(" \n"),
        "{args:?}"
    );
    if ran.out.starts_with('{') {
        let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(value["schema"], 2, "{args:?}");
    }
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &ran.out).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        ran.out,
        expected,
        "{args:?} differs from {}",
        path.display()
    );
}

#[test]
fn marks_cli_preserves_exact_clock_scope_and_raw_names() {
    let input = br#"{"traceEvents":[
      {"ph":"M","pid":1,"tid":7,"name":"thread_name","args":{"name":"one"}},
      {"ph":"M","pid":1,"tid":8,"name":"thread_name","args":{"name":"two"}},
      {"ph":"i","pid":1,"tid":7,"ts":9007199254740.993,"name":"phase=sent","cat":"go.log"},
      {"ph":"i","pid":1,"tid":8,"ts":9007199254740.994,"name":"phase=reply","cat":"go.log"},
      {"ph":"i","pid":1,"tid":7,"ts":9007199254740.994,"name":"control\u001b\nrow"},
      {"ph":"i","pid":1,"tid":8,"ts":9007199254740.995,"name":"last"}]}"#;
    let ran = run_with(&["marks", "-", "--json"], input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let j: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(j["schema"], 2);
    assert_eq!(j["command"], "marks");
    assert_eq!(j["recording"]["origin_ns"], "9007199254740993");
    assert!(j.get("selection").is_none());
    assert_eq!(j["marks"]["tracks"], serde_json::json!([1, 2]));
    assert_eq!(j["marks"]["range_ns"], serde_json::json!([0, 3]));
    assert_eq!(j["marks"]["total"], 4);
    assert_eq!(
        j["marks"]["rows"],
        serde_json::json!([
            {"at_ns":0,"track":1,"name":"phase=sent","module":"go.log"},
            {"at_ns":1,"track":1,"name":"control\u{1b}\nrow","module":""},
            {"at_ns":1,"track":2,"name":"phase=reply","module":"go.log"},
            {"at_ns":2,"track":2,"name":"last","module":""}
        ])
    );
    let selection = run_with(
        &[
            "marks", "-", "--track", "2,1,2", "--range", "1ns..2ns", "--limit", "1", "--json",
        ],
        input,
    );
    assert_eq!((selection.status, selection.err.as_str()), (0, ""));
    let selected: serde_json::Value = serde_json::from_str(&selection.out).unwrap();
    assert_eq!(selected["marks"]["total"], 2);
    assert_eq!(
        selected["marks"]["rows"],
        serde_json::json!([j["marks"]["rows"][1]])
    );
    let text = run_with(&["marks", "-"], input);
    assert_eq!((text.status, text.err.as_str()), (0, ""));
    assert!(
        text.out
            .contains("Marks by time (4 of 4, range 0..3 ns; no elapsed weight)")
    );
    assert!(
        text.out
            .contains("Original clock origin: 9007199254740993 ns")
    );
    assert!(!text.out.contains('\u{1b}'));
    assert!(!text.out.contains("control\u{1b}\nrow"));
}

#[test]
fn marks_cli_exposes_raw_go_task_ids_as_exact_decimal_text() {
    let input=br#"[
        {"ph":"i","ts":1,"name":"phase=sent","cat":"go.log","args":{"task_id":9007199254740993}},
        {"ph":"i","ts":2,"name":"phase=reply","cat":"go.log","args":{"task_id":18446744073709551615}},
        {"ph":"i","ts":3,"name":"other","cat":"go.log","args":{"task_id":"5"}}
    ]"#;
    let ran = run_with(&["marks", "-", "--json"], input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let j: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(j["marks"]["rows"][0]["go_task_id"], "9007199254740993");
    assert_eq!(j["marks"]["rows"][1]["go_task_id"], "18446744073709551615");
    assert!(j["marks"]["rows"][2].get("go_task_id").is_none());
    let text = run_with(&["marks", "-"], input);
    assert_eq!((text.status, text.err.as_str()), (0, ""));
    assert!(text.out.contains("Go task"));
    assert!(text.out.contains("18446744073709551615"));
}
#[test]
fn marks_cli_filters_exact_task_across_emitters_and_prints_empty_scope() {
    let input=br#"[
        {"ph":"i","pid":1,"tid":7,"ts":1,"name":"sent","cat":"go.log","args":{"task_id":9007199254740993}},
        {"ph":"i","pid":1,"tid":8,"ts":2,"name":"reply","cat":"go.log","args":{"task_id":9007199254740993}},
        {"ph":"i","pid":1,"tid":8,"ts":2,"name":"other","cat":"go.log","args":{"task_id":18446744073709551615}},
        {"ph":"i","pid":1,"tid":8,"ts":3,"name":"ordinary"}
    ]"#;
    let ran = run_with(
        &[
            "marks",
            "-",
            "--go-task",
            "9007199254740993",
            "--limit",
            "1",
            "--json",
        ],
        input,
    );
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(value["marks"]["go_task"], "9007199254740993");
    assert_eq!(value["marks"]["total"], 2);
    assert_eq!(value["marks"]["rows"][0]["name"], "sent");
    let second = run_with(
        &[
            "marks",
            "-",
            "--go-task",
            "9007199254740993",
            "--range",
            "1us..2us",
            "--json",
        ],
        input,
    );
    let j: serde_json::Value = serde_json::from_str(&second.out).unwrap();
    assert_eq!(j["marks"]["total"], 1);
    assert_eq!(j["marks"]["rows"][0]["track"], 2);
    let empty = run_with(&["marks", "-", "--go-task", "0"], input);
    assert_eq!((empty.status, empty.err.as_str()), (0, ""));
    assert!(empty.out.contains("Go task filter: 0"));
    assert!(empty.out.contains("Marks by time (0 of 0"));
    let maximum = run_with(
        &["marks", "-", "--go-task", "18446744073709551615", "--json"],
        input,
    );
    assert_eq!((maximum.status, maximum.err.as_str()), (0, ""));
    let j: serde_json::Value = serde_json::from_str(&maximum.out).unwrap();
    assert_eq!(j["marks"]["go_task"], "18446744073709551615");
    assert_eq!(j["marks"]["total"], 1);
    for value in ["", "-1", "+1", "1.0", "1e0", "18446744073709551616"] {
        let invalid = run(&["marks", "a", "--go-task", value]);
        assert_eq!(invalid.status, 2, "{value}: {}", invalid.err);
    }
    for flags in [
        vec!["top", "a", "--go-task", "1"],
        vec!["marks", "a", "--go-task", "1", "--go-task", "2"],
    ] {
        let invalid = run(&flags);
        assert_eq!(invalid.status, 2, "{flags:?}: {}", invalid.err);
        assert_eq!(invalid.out, "");
    }
}

#[test]
fn marks_cli_bounds_default_rows_and_refuses_cost_filters() {
    let input = format!(
        "[{}]",
        (0..25)
            .map(|i| format!(r#"{{"ph":"i","pid":1,"tid":7,"ts":{i},"name":"point"}}"#))
            .collect::<Vec<_>>()
            .join(",")
    );
    for (options, count) in [
        (vec!["marks", "-", "--json"], 20),
        (vec!["marks", "-", "--limit", "0", "--json"], 25),
    ] {
        let ran = run_with(&options, input.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let j: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(j["marks"]["total"], 25);
        assert_eq!(j["marks"]["rows"].as_array().unwrap().len(), count);
    }
    for flag in [
        "--focus",
        "--ignore",
        "--skip",
        "--during",
        "--pprof-keep-label",
        "--cost",
        "--spans",
    ] {
        let ran = run(&["marks", "missing", flag, "name"]);
        assert_eq!(ran.status, 2, "{flag} {}", ran.err);
        assert!(ran.err.contains("marks does not take"), "{}", ran.err);
        assert_eq!(ran.out, "");
    }
    let aggregate = run(&["marks", "cpu.pprof", "--json"]);
    assert_eq!(aggregate.status, 1);
    assert_eq!(aggregate.out, "");
    assert!(aggregate.err.contains("mark query needs a clock"));
}

#[test]
fn instruments_real_recording_image_identity_is_advisory() {
    let ran = run(&[
        "summary",
        "../instruments/workload.time-profile.xml.gz",
        "--json",
    ]);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let result: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let images = &result["recording"]["image_catalog"];
    assert_eq!(images["omitted"], 0);
    assert_eq!(images["entries"].as_array().unwrap().len(), 5);
    assert_eq!(
        images["entries"][1],
        serde_json::json!({
            "module": "workload",
            "mach_o_uuid": "BAD79F53-22D5-3A4A-93C9-19A4ED747996",
            "architecture": "arm64",
        })
    );
    assert_eq!(images["entries"][0]["architecture"], "arm64e.x1");
    assert!(!images.to_string().contains("/work/"));
    assert!(!images.to_string().contains("load-addr"));
    assert_eq!(result["recording"]["functions"], 24);
    assert_eq!(
        result["recording"]["tracks"][0]["weight"],
        2_479_000_000_u64
    );
    assert_eq!(
        result["recording"]["tracks"][1]["weight"],
        2_489_000_000_u64
    );

    let other = run(&["summary", "cpu.pprof", "--json"]);
    let other: serde_json::Value = serde_json::from_str(&other.out).unwrap();
    assert!(other["recording"].get("image_catalog").is_none());
}

#[test]
fn sample_report_image_identity_is_advisory() {
    let ran = run(&["summary", "../sample/workload.sample.txt", "--json"]);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let result: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let catalog = &result["recording"]["image_catalog"];
    assert_eq!(catalog["omitted"], 0);
    assert_eq!(catalog["entries"].as_array().unwrap().len(), 5);
    assert_eq!(
        catalog["entries"][0],
        serde_json::json!({
            "module":"workload",
            "mach_o_uuid":"BAD79F53-22D5-3A4A-93C9-19A4ED747996",
            "architecture":null
        })
    );
    assert!(!catalog.to_string().contains("/work/"));
    assert!(!catalog.to_string().contains("0x1004e4000"));
}

#[test]
fn instruments_observed_lines_in_real_export_are_not_function_definitions() {
    let file = "../instruments/workload.time-profile.xml.gz";
    let ran = run(&["top", file, "--by", "line", "--limit", "0", "--json"]);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let result: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(result["recording"]["functions"], 24);
    assert_eq!(result["selection"]["weight"], 2_489_000_000_u64);
    let groups = result["groups"]["rows"].as_array().unwrap();
    assert_eq!(groups.len(), 7);
    assert_eq!(
        groups[0],
        serde_json::json!({
            "name":"workload.c","line":20,"functions":1,
            "own":2_479_000_000_u64,"total":2_479_000_000_u64
        })
    );
    assert_eq!(groups[1]["name"], "");
    assert_eq!(groups[1]["own"], 7_000_000);
    assert!(
        !groups
            .iter()
            .any(|g| g["name"].as_str().unwrap_or_default().contains('/'))
    );
    let logical = run(&["top", file, "--limit", "1", "--json"]);
    let logical: serde_json::Value = serde_json::from_str(&logical.out).unwrap();
    assert_eq!(
        logical["functions"]["rows"][0],
        serde_json::json!({
            "name":"mix","module":"workload","file":"workload.c","line":0,
            "own":2_479_000_000_u64,"total":2_479_000_000_u64
        })
    );
}

#[test]
fn instruments_frame_address_origin() {
    let ran = run(&[
        "top",
        "../instruments/address-origin.xml",
        "--track",
        "all",
        "--json",
    ]);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let top: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(top["schema"], 2);
    assert_eq!(top["selection"]["samples"], 5);
    assert_eq!(top["selection"]["weight"], 5);
    let rows = top["functions"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (name, address, weight) in [
        ("0x1234", Some("absolute"), 3), // addr-only, its ref, and empty name
        ("0x1234", None, 1),
        ("resolved", None, 1),
    ] {
        let row = rows
            .iter()
            .find(|r| r["name"] == name && r.get("address").map(|v| v.as_str().unwrap()) == address)
            .unwrap();
        assert_eq!(row["module"], "unit");
        assert_eq!(row["own"], weight);
        assert_eq!(row["total"], weight);
    }
}

/// Recursive call sites on a line must not double count the sample.
/// Physical sites retain attribution while function answers use logical IDs.
#[test]
fn perf_lines_group_recursive_sites_and_unknown_locations() {
    let mut input = String::new();
    for tick in 1..=10 {
        let (work_line, driver_line) = if (5..=7).contains(&tick) {
            (11, 9)
        } else {
            (10, 7)
        };
        writeln!(input, "task 7 {tick}.0: cycles:").unwrap();
        writeln!(input, "  1 work+0x1 (/bin/app)\n    work.rs:{work_line}").unwrap();
        if tick >= 8 {
            input.push_str("  2 work+0x2 (/bin/app)\n    expansion.rs:22\n  3 work+0x3 (/bin/app)\n    expansion.rs:22\n");
        }
        writeln!(
            input,
            "  4 driver+0x1 (/bin/app)\n    driver.rs:{driver_line}"
        )
        .unwrap();
    }
    input.push_str("task 7 11.0: cycles:\n  5 other (/bin/app)\n    work.rs:10\n");
    input.push_str("task 7 12.0: cycles:\n  1 work (/bin/app)\n    work.rs:0\n");
    input.push_str("task 7 13.0: cycles:\n  1 work (/bin/app)\n    ??:0\n");
    let query = |args: &[&str]| -> serde_json::Value {
        let ran = run_with(args, input.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
        serde_json::from_str(&ran.out).unwrap()
    };
    let result = query(&["top", "-", "--json", "--by", "line", "--limit", "0"]);
    assert_eq!(result["schema"], 2);
    assert_eq!(result["groups"]["by"], "line");
    assert_eq!(
        result["groups"]["source_line_evidence"],
        serde_json::json!({
            "observed": 11, "symbol": 0, "unknown": 2
        })
    );
    let rows = result["groups"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 7);
    for (name, line, functions, own, total) in [
        ("work.rs", 10, 2, 8, 8),
        ("work.rs", 11, 1, 3, 3),
        ("driver.rs", 7, 1, 0, 7),
        ("driver.rs", 9, 1, 0, 3),
        ("expansion.rs", 22, 1, 0, 3),
        ("work.rs", 0, 1, 1, 1),
        ("", 0, 1, 1, 1),
    ] {
        let row = rows
            .iter()
            .find(|r| r["name"] == name && r["line"] == line)
            .unwrap();
        assert_eq!(row["functions"], functions);
        assert_eq!(row["own"], own);
        assert_eq!(row["total"], total);
    }
    let text = run_with(&["top", "-", "--by", "line"], input.as_bytes());
    assert_eq!(text.status, 0);
    assert!(text.out.contains("Own source-line evidence:"));
    assert!(!text.out.contains("No own cost has a source line."));
    // folded text has no lines at all, and the answer says so.
    let bare = run_with(&["top", "-", "--by", "line"], b"a;b 3\n");
    assert!(
        bare.out
            .contains("0 observed, 0 symbol metadata, 3 unknown\nNo own cost has a source line."),
        "{}",
        bare.out
    );
    assert!(text.out.contains("work.rs:?"));
    assert!(text.out.contains("(unknown)"));

    // A bounded answer is the prefix of the unrestricted answer for every order.
    for sort in ["own", "total", "name"] {
        let full = query(&[
            "top", "-", "--json", "--by", "line", "--sort", sort, "--limit", "0",
        ]);
        for (limit, n) in [("2", 2), ("5", 5)] {
            let short = query(&[
                "top", "-", "--json", "--by", "line", "--sort", sort, "--limit", limit,
            ]);
            let rows = full["groups"]["rows"].as_array().unwrap();
            assert_eq!(short["groups"]["rows"].as_array().unwrap(), &rows[..n]);
            assert_eq!(short["groups"]["count"], 7);
            assert_eq!(
                short["groups"]["source_line_evidence"],
                full["groups"]["source_line_evidence"]
            );
        }
    }
    let files = query(&["top", "-", "--json", "--by", "file"]);
    assert!(files["groups"].get("source_line_evidence").is_none());
    let rows = files["groups"]["rows"].as_array().unwrap();
    assert!(rows.iter().all(|row| row.get("line").is_none()));
    let input = query(&["top", "-", "--json"]);
    assert_eq!(input["recording"]["functions"], 3); // logical functions, not source sites
}

#[test]
fn perf_location_changes_do_not_split_function_answers() {
    let mut plain = String::new();
    let mut located = String::new();
    for tick in 1..=10 {
        let (work_line, driver_line) = if (5..=7).contains(&tick) {
            (11, 9)
        } else {
            (10, 7)
        };
        let header = format!("task 7 {tick}.0: cycles:\n");
        plain.push_str(&header);
        located.push_str(&header);
        let mut frames = vec![("work", "work.rs", work_line)];
        if tick >= 8 {
            frames.extend([("work", "expansion.rs", 23), ("work", "expansion.rs", 22)]);
        }
        frames.push(("driver", "driver.rs", driver_line));
        for (index, (name, file, line)) in frames.into_iter().enumerate() {
            let frame = format!("  {index:x} {name}+0x1 (/bin/app)\n");
            plain.push_str(&frame);
            located.push_str(&frame);
            writeln!(located, "    {file}:{line}").unwrap();
        }
    }
    let query = |args: &[&str], input: &str| -> serde_json::Value {
        let ran = run_with(args, input.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
        serde_json::from_str(&ran.out).unwrap()
    };
    for (command, key) in [
        ("top", "functions"),
        ("summary", "functions"),
        ("tree", "tree"),
        ("callers", "callers"),
    ] {
        let args = [command, "-", "--json"];
        let expected = query(&args, &plain);
        let actual = query(&args, &located);
        assert_eq!(actual["recording"]["functions"], 2);
        assert_eq!(actual[key], expected[key], "{command}");
    }
    for (command, key) in [("tree", "tree"), ("callers", "callers")] {
        for limit in ["1", "2", "0"] {
            let args = [command, "-", "--json", "--limit", limit, "--depth", "2"];
            assert_eq!(
                query(&args, &located)[key],
                query(&args, &plain)[key],
                "{command} {limit}"
            );
        }
    }
    let files = query(&["top", "-", "--json", "--by", "file"], &located);
    let rows = files["groups"]["rows"].as_array().unwrap();
    for (name, own, total) in [
        ("work.rs", 10, 10),
        ("driver.rs", 0, 10),
        ("expansion.rs", 0, 3),
    ] {
        let row = rows.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(row["own"], own);
        assert_eq!(row["total"], total);
        assert_eq!(row["functions"], 1);
    }
    let stacks = query(&["stacks", "-", "--json"], &located);
    assert_eq!(stacks["stacks"]["count"], 3);
    assert_eq!(stacks["stacks"]["rows"][0]["frames"][0]["line"], 10);
    assert_eq!(stacks["stacks"]["rows"][0]["frames"][1]["line"], 7);

    let before = std::env::temp_dir().join(format!("ev-source-before-{}.perf", std::process::id()));
    let after = std::env::temp_dir().join(format!("ev-source-after-{}.perf", std::process::id()));
    std::fs::write(&before, &located).unwrap();
    std::fs::write(&after, located.replace("expansion.rs", "other.rs")).unwrap();
    let args = [
        "diff",
        before.to_str().unwrap(),
        after.to_str().unwrap(),
        "--json",
        "--cost",
        "total",
    ];
    let logical = run(&args);
    let files = run(&[&args[..], &["--by", "file"]].concat());
    std::fs::remove_file(&before).unwrap();
    std::fs::remove_file(&after).unwrap();
    assert_eq!((logical.status, files.status), (0, 0));
    let logical: serde_json::Value = serde_json::from_str(&logical.out).unwrap();
    assert_eq!(logical["diff"]["changed"], 0);
    let files: serde_json::Value = serde_json::from_str(&files.out).unwrap();
    assert_eq!(files["diff"]["changed"], 2);
    let rows = files["diff"]["rows"].as_array().unwrap();
    for (name, before, after) in [("expansion.rs", 3, 0), ("other.rs", 0, 3)] {
        let row = rows.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(row["before"]["total"], before);
        assert_eq!(row["after"]["total"], after);
    }
}

#[test]
fn logical_tree_ties_keep_first_stored_path_across_track_cuts() {
    let input = "task 7 1.0: cycles:\n  1 A (/bin/app)\n    a.rs:1\ntask 8 2.0: cycles:\n  2 B (/bin/app)\ntask 8 3.0: cycles:\n  1 A (/bin/app)\n    a.rs:2\n";
    let plain = input
        .lines()
        .filter(|line| !line.starts_with("    "))
        .collect::<Vec<_>>()
        .join("\n");
    for recording in [input, &plain] {
        let ran = run_with(
            &["tree", "-", "--track", "2", "--limit", "1", "--json"],
            recording.as_bytes(),
        );
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(value["tree"]["rows"][0]["name"], "A");
        assert_eq!(value["tree"]["count"], 2);
        assert_eq!(value["tree"]["omitted"]["weight"], 1);
    }
}

#[test]
fn line_groups_only_read_selected_sites_even_at_high_ids() {
    for scattered in [false, true] {
        let mut input = String::new();
        for index in 1..=128 {
            writeln!(
                input,
                "old 7 {index}.0: cycles:\n  {index:x} f{index} (/bin/app)\n    old.rs:{index}"
            )
            .unwrap();
            if scattered && index == 1 {
                input.push_str("new 8 1.5: cycles:\n  2 parent (/bin/app)\n    new.rs:20\n");
            }
        }
        input.push_str("new 8 129.0: cycles:\n  1 leaf (/bin/app)\n    new.rs:10\n  2 parent (/bin/app)\n    new.rs:20\n");
        let ran = run_with(
            &["top", "-", "--track", "2", "--by", "line", "--json"],
            input.as_bytes(),
        );
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        let rows = value["groups"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for (line, own, total) in [
            (10, 1, 1),
            (20, u64::from(scattered), 1 + u64::from(scattered)),
        ] {
            let row = rows.iter().find(|row| row["line"] == line).unwrap();
            assert_eq!(row["name"], "new.rs");
            assert_eq!(row["own"], own);
            assert_eq!(row["total"], total);
        }
    }
}

#[test]
fn other_readers_group_definition_lines_without_changing_schema() {
    let result = run(&["top", "cpu.pprof", "--by", "line", "--json", "--limit", "0"]);
    assert_eq!((result.status, result.err.as_str()), (0, ""));
    let value: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(value["schema"], 2);
    assert_eq!(value["groups"]["by"], "line");
    let rows = value["groups"]["rows"].as_array().unwrap();
    assert!(rows.iter().any(
        |row| row["name"].as_str().is_some_and(|name| !name.is_empty())
            && row["line"].as_u64().is_some_and(|line| line != 0)
    ));
    assert!(rows.iter().all(|row| row["line"].is_u64()));
}

#[test]
fn line_groups_deduplicate_cost_not_distinct_functions_and_order_numbers() {
    let input = b"task 7 1.0: cycles:\n  1 work (/bin/a)\n    shared.rs:2\n  2 work (/bin/b)\n    shared.rs:2\ntask 7 2.0: cycles:\n  1 work (/bin/a)\n    shared.rs:10\n";
    for sort in ["own", "total", "name"] {
        for limit in ["0", "1"] {
            let ran = run_with(
                &[
                    "top", "-", "--json", "--by", "line", "--sort", sort, "--limit", limit,
                ],
                input,
            );
            assert_eq!((ran.status, ran.err.as_str()), (0, ""));
            let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
            assert_eq!(value["groups"]["count"], 2);
            let rows = value["groups"]["rows"].as_array().unwrap();
            assert_eq!(rows[0]["line"], 2);
            assert_eq!(rows[0]["functions"], 2);
            assert_eq!(rows[0]["own"], 1);
            assert_eq!(rows[0]["total"], 1);
            if limit == "0" {
                assert_eq!(rows[1]["line"], 10);
            } else {
                assert_eq!(rows.len(), 1);
            }
        }
    }
}

#[test]
fn exported_stack_lines_distinguish_symbol_metadata_from_unknown() {
    // Speedscope provides frame-level names and source metadata, not a
    // distinct sampled-site table. Do not claim an instruction location.
    let input = br#"{"$schema":"https://www.speedscope.app/file-format-schema.json","shared":{"frames":[{"name":"known","file":"work.rs","line":7},{"name":"no_file","line":8},{"name":"no_line","file":"work.rs"},{"name":"unknown"},{"name":"no_basename","file":"/","line":9}]},"profiles":[{"type":"sampled","name":"thread","unit":"none","startValue":0,"endValue":5,"samples":[[0],[1],[2],[3],[4]],"weights":[1,1,1,1,1]}]}"#;
    let ran = run_with(&["stacks", "-", "--json"], input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let frames: Vec<_> = json["stacks"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["frames"][0])
        .collect();
    assert_eq!(frames.len(), 5);
    for frame in frames {
        if frame["name"] == "known" || frame["name"] == "no_basename" {
            assert_eq!(frame["source_line_origin"], "symbol");
        } else {
            assert!(frame.get("source_line_origin").is_none(), "{frame}");
        }
    }
    for command in ["stacks", "report"] {
        let rendered = run_with(&[command, "-"], input);
        assert_eq!((rendered.status, rendered.err.as_str()), (0, ""));
        assert!(rendered.out.contains("(symbol line)"));
        assert_eq!(rendered.out.matches("(symbol line)").count(), 1);
    }
}

#[test]
fn line_numbers_without_a_file_are_one_unknown_group() {
    let input = br#"{"$schema":"https://www.speedscope.app/file-format-schema.json","shared":{"frames":[{"name":"a","line":7},{"name":"b","line":12},{"name":"c"}]},"profiles":[{"type":"sampled","name":"thread","unit":"none","startValue":0,"endValue":3,"samples":[[0],[1],[2]],"weights":[1,1,1]}]}"#;
    let ran = run_with(&["top", "-", "--json", "--by", "line"], input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(
        value["groups"]["source_line_evidence"],
        serde_json::json!({
            "observed": 0, "symbol": 0, "unknown": 3
        })
    );
    let rows = value["groups"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "");
    assert_eq!(rows[0]["line"], 0);
    assert_eq!(rows[0]["functions"], 3);
    assert_eq!(rows[0]["own"], 3);
    assert_eq!(rows[0]["total"], 3);
}

#[test]
fn native_sample_line_groups_keep_physical_sites_and_logical_totals() {
    let input = b"Call graph:\n  10 Thread_1\n    5 check (in fixture) + 1 [0x10] check.rs:8\n    3 check (in fixture) + 2 [0x11] check.rs:6\n    1 ??? (in fixture) + 1 [0x12] check.rs:8\n    1 check (in fixture) + 1 [0x10] check.rs:0\n";
    let run = |args: &[&str]| {
        let ran = run_with(args, input);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    let got = run(&["top", "-", "--by", "line", "--json"]);
    assert_eq!(
        got["groups"]["source_line_evidence"],
        serde_json::json!({
            "observed":9, "symbol":0, "unknown":1
        })
    );
    let rows = got["groups"]["rows"].as_array().unwrap();
    let line8 = rows.iter().find(|r| r["line"] == 8).unwrap();
    assert_eq!(
        (line8["own"].as_u64(), line8["functions"].as_u64()),
        (Some(6), Some(2))
    );
    let logical = run(&["top", "-", "--json"]);
    let logical = logical["functions"]["rows"].as_array().unwrap();
    let check = logical.iter().find(|r| r["name"] == "check").unwrap();
    assert_eq!(check["line"], 0);
    assert_eq!(check["own"], 9);
    let stacks = run(&["stacks", "-", "--json"]);
    let frames = stacks["stacks"]["rows"].as_array().unwrap();
    let address = frames
        .iter()
        .find(|r| r["frames"][0]["name"] == "0x12")
        .unwrap();
    assert_eq!(address["frames"][0]["source_line_origin"], "observed");
    assert_eq!(address["frames"][0]["line"], 8);
    assert!(address["frames"][0].get("address").is_some());
}

#[test]
fn go_trace_source_metadata_is_optional_and_only_used_for_complete_span_frames() {
    let input = br#"{"traceEvents":[
      {"ph":"B","cat":"go.syscall","name":"same","tid":1,"ts":0,"args":{"ev_profiler_source_file":"fixture.go","ev_profiler_source_line":6}},
      {"ph":"E","tid":1,"ts":1},
      {"ph":"B","cat":"go.syscall","name":"same","tid":1,"ts":1,"args":{"ev_profiler_source_file":"fixture.go","ev_profiler_source_line":8}},
      {"ph":"E","tid":1,"ts":2},
      {"ph":"B","cat":"go.syscall","name":"same","tid":1,"ts":2,"args":{"ev_profiler_source_file":"fixture.go","ev_profiler_source_line":0}},
      {"ph":"E","tid":1,"ts":3},
      {"ph":"B","cat":"go.syscall","name":"same","tid":1,"ts":3,"args":{"ev_profiler_source_file":"fixture.go","ev_profiler_source_line":9,"ev_profiler_source_line":10}},
      {"ph":"E","tid":1,"ts":4},
      {"ph":"B","cat":"other","name":"same","tid":1,"ts":4,"args":{"ev_profiler_source_file":"fixture.go","ev_profiler_source_line":11}},
      {"ph":"E","tid":1,"ts":5},
      {"ph":"B","cat":"go.syscall","name":"zero","tid":1,"ts":5,"args":{"ev_profiler_source_file":"fixture.go","ev_profiler_source_line":12}},
      {"ph":"E","tid":1,"ts":5},
      {"ph":"B","cat":"go.syscall","name":"unfinished","tid":1,"ts":6,"args":{"ev_profiler_source_file":"fixture.go","ev_profiler_source_line":13}}
    ]}"#;
    let result = run_with(
        &["top", "-", "--by", "line", "--json", "--limit", "0"],
        input,
    );
    assert_eq!((result.status, result.err.as_str()), (0, ""));
    let got: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(
        got["groups"]["source_line_evidence"],
        serde_json::json!({
            "observed": 2000, "symbol": 0, "unknown": 3000
        })
    );
    let rows = got["groups"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for line in [6, 8] {
        let row = rows.iter().find(|r| r["line"] == line).unwrap();
        assert_eq!(row["own"], 1000);
        assert_eq!(row["name"], "fixture.go");
    }
    let logical = run_with(&["top", "-", "--json", "--limit", "0"], input);
    let logical: serde_json::Value = serde_json::from_str(&logical.out).unwrap();
    let rows = logical["functions"]["rows"].as_array().unwrap();
    let row = rows
        .iter()
        .find(|row| row["name"] == "same" && row["module"] == "go.syscall")
        .unwrap();
    assert_eq!(row["own"], 4000);
    assert_eq!(row["file"], "");
}

#[test]
fn go_block_source_metadata_preserves_only_the_exact_category() {
    let input = br#"{"traceEvents":[
      {"ph":"B","cat":"go.block","name":"runtime.chanrecv1","tid":7,"ts":0,"args":{"ev_profiler_source_file":"chan.go","ev_profiler_source_line":509}},
      {"ph":"E","tid":7,"ts":1},
      {"ph":"B","cat":"go.blocked","name":"unrelated","tid":7,"ts":1,"args":{"ev_profiler_source_file":"other.go","ev_profiler_source_line":4}},
      {"ph":"E","tid":7,"ts":2}
    ]}"#;
    let result = run_with(
        &["top", "-", "--by", "line", "--json", "--limit", "0"],
        input,
    );
    assert_eq!((result.status, result.err.as_str()), (0, ""));
    let got: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(
        got["groups"]["source_line_evidence"],
        serde_json::json!({
            "observed": 1000, "symbol": 0, "unknown": 1000
        })
    );
    let rows = got["groups"]["rows"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["name"] == "chan.go" && r["line"] == 509 && r["own"] == 1000)
    );
}

#[test]
fn line_group_comparisons_are_explicitly_rejected() {
    for command in ["diff", "report"] {
        let ran = run(&[command, "before", "after", "--by", "line"]);
        assert_eq!(ran.status, 2);
        assert_eq!(ran.out, "");
        assert!(ran.err.contains("--by line is available for top only"));
    }
}

/// Two threads under one event, one under another, and a period column.
const PERF: &str = "\
main 10/10 [000] 5.000000000: 1 cycles:u:
    1 parse (/bin/app)
    2 main (/bin/app)

main 10/10 [000] 5.001000000: 1 cycles:u:
    3 render (/bin/app)
    2 main (/bin/app)

main 10/10 [000] 5.002500000: 1 cycles:u:
    3 render (/bin/app)
    2 main (/bin/app)

pool 10/11 [001] 5.001500000: 1 cycles:u:
    4 work (/bin/app)
    5 start (/lib/libc.so.6)

pool 10/11 [001] 5.003000000: 1 instructions:u:
    4 work (/bin/app)
    5 start (/lib/libc.so.6)
";

#[test]
fn summary_of_a_go_cpu_profile() {
    golden("summary-cpu.txt", &["cpu.pprof"], b"");
    golden(
        "summary-cpu.json",
        &["summary", "cpu.pprof", "--json", "--limit", "3"],
        b"",
    );
}

// one 1 ns sample at an unnamed location (0x42), without capture metadata.
const PPROF_SAMPLE: &[u8] = b"\x0a\x04\x08\x01\x10\x02\x12\x04\x08\x01\x10\x01\
                              \x22\x04\x08\x01\x18\x42\x32\x00\x32\x03cpu\x32\x0bnanoseconds";

fn numeric_label_fixture() -> Vec<u8> {
    [
        PPROF_SAMPLE,
        &b"\x12\x0a\x08\x01\x10\x07\x1a\x04\x08\x03\x18\x40"[..],
        &b"\x12\x0a\x08\x01\x10\x03\x1a\x04\x08\x03\x18\x20"[..],
        &b"\x12\x0a\x08\x01\x10\x09\x1a\x04\x08\x03\x10\x04\x32\x05bytes\x32\x02\x36\x34"[..],
    ]
    .concat()
}
#[test]
fn pprof_keep_numeric_label_is_unitless_and_distinct_from_string_scope() {
    let input = numeric_label_fixture();
    let selected = run_with(
        &["top", "-", "--pprof-keep-num-label", "bytes=64", "--json"],
        &input,
    );
    assert_eq!((selected.status, selected.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&selected.out).unwrap();
    assert_eq!(json["selection"]["weight"], 7);
    assert_eq!(
        json["recording"]["pprof"]["label_filter"],
        serde_json::json!({
            "key": "bytes", "value": "64", "numeric_unitless": true,
            "matched": 1, "labelled": 3, "discarded": 3, "unresolved": 0
        })
    );
    let string = run_with(
        &["top", "-", "--pprof-keep-label", "bytes=64", "--json"],
        &input,
    );
    assert_eq!((string.status, string.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&string.out).unwrap();
    assert_eq!(json["selection"]["weight"], 9);
    assert!(
        json["recording"]["pprof"]["label_filter"]
            .get("numeric_unitless")
            .is_none()
    );
    for command in ["top", "summary", "report"] {
        let shown = run_with(
            &[command, "-", "--pprof-keep-num-label", "bytes=64"],
            &input,
        );
        assert_eq!((shown.status, shown.err.as_str()), (0, ""));
        assert!(shown.out.contains("pprof input label (unitless numeric)"));
    }
}
#[test]
fn pprof_numeric_label_compares_exact_independent_scopes() {
    let input = numeric_label_fixture();
    let file =
        std::env::temp_dir().join(format!("ev-pprof-num-label-{}.pprof", std::process::id()));
    let mut disk = std::fs::File::create_new(&file).unwrap();
    disk.write_all(&input).unwrap();
    drop(disk);
    for (before_flag, before_value) in [
        ("--before-pprof-keep-num-label", "bytes=32"),
        ("--before-pprof-keep-label", "bytes=64"),
    ] {
        let args = [
            "diff",
            file.to_str().unwrap(),
            "-",
            before_flag,
            before_value,
            "--pprof-keep-num-label",
            "bytes=64",
            "--json",
        ];
        let diff = run_with(&args, &input);
        assert_eq!((diff.status, diff.err.as_str()), (0, ""));
        let json: serde_json::Value = serde_json::from_str(&diff.out).unwrap();
        let before_numeric = before_flag.contains("num-label");
        assert_eq!(
            json["before"]["selection"]["weight"],
            if before_numeric { 3 } else { 9 }
        );
        assert_eq!(json["after"]["selection"]["weight"], 7);
        let before = &json["before"]["recording"]["pprof"]["label_filter"];
        assert_eq!(before["value"], if before_numeric { "32" } else { "64" });
        assert_eq!(before.get("numeric_unitless").is_some(), before_numeric);
        assert_eq!(
            json["after"]["recording"]["pprof"]["label_filter"]["numeric_unitless"],
            true
        );
        let shown = run_with(
            &[
                "report",
                file.to_str().unwrap(),
                "-",
                before_flag,
                before_value,
                "--pprof-keep-num-label",
                "bytes=64",
            ],
            &input,
        );
        assert_eq!((shown.status, shown.err.as_str()), (0, ""));
        assert!(shown.out.contains("pprof input label (unitless numeric)"));
    }
    std::fs::remove_file(file).unwrap();
}
#[test]
fn pprof_numeric_label_rejects_ambiguous_or_invalid_options() {
    let input = numeric_label_fixture();
    let missing = run_with(&["top", "-", "--pprof-keep-num-label", "bytes=0"], &input);
    assert_eq!(missing.status, 1);
    assert!(missing.err.contains("unitless numeric label"));
    let folded = run_with(
        &["top", "-", "--pprof-keep-num-label", "bytes=64"],
        b"root;work 2\n",
    );
    assert_eq!(folded.status, 1);
    assert!(folded.err.contains("requires pprof input"));
    for args in [
        vec!["top", "-", "--pprof-keep-num-label", "bytes=1.5"],
        vec![
            "top",
            "-",
            "--pprof-keep-num-label",
            "bytes=9223372036854775808",
        ],
        vec![
            "top",
            "-",
            "--pprof-keep-num-label",
            "bytes=-9223372036854775809",
        ],
        vec!["top", "-", "--pprof-keep-num-label", "bytes="],
        vec!["top", "-", "--pprof-keep-num-label", "=1"],
        vec!["top", "-", "--pprof-keep-num-label", "bytes=1KiB"],
        vec![
            "top",
            "-",
            "--pprof-keep-label",
            "bytes=64",
            "--pprof-keep-num-label",
            "bytes=64",
        ],
        vec![
            "top",
            "-",
            "--pprof-keep-num-label",
            "bytes=64",
            "--pprof-keep-label",
            "bytes=64",
        ],
        vec![
            "diff",
            "a",
            "b",
            "--before-pprof-keep-num-label",
            "bytes=64",
        ],
        vec![
            "report",
            "-",
            "--before-pprof-keep-num-label",
            "bytes=64",
            "--pprof-keep-num-label",
            "bytes=64",
        ],
        vec![
            "diff",
            "a",
            "b",
            "--before-pprof-keep-num-label",
            "bytes=64",
            "--before-pprof-keep-label",
            "x=y",
            "--pprof-keep-num-label",
            "bytes=64",
        ],
        vec![
            "top",
            "-",
            "--run",
            "1",
            "--pprof-keep-num-label",
            "bytes=64",
        ],
    ] {
        let invalid = run(&args);
        assert_eq!(invalid.status, 2, "{args:?}: {}", invalid.err);
    }
}

#[test]
fn pprof_keep_label_is_an_input_scope_not_a_stack_filter() {
    // Same physical location: an original unlabeled sample of weight 1,
    // then a labeled sample of weight 7 with key "phase", value "parse".
    let input = [
        PPROF_SAMPLE,
        &b"\x12\x0a\x08\x01\x10\x07\x1a\x04\x08\x03\x10\x04\x32\x05phase\x32\x05parse"[..],
    ]
    .concat();
    let plain = run_with(&["top", "-", "--json"], &input);
    assert_eq!((plain.status, plain.err.as_str()), (0, ""));
    let plain: serde_json::Value = serde_json::from_str(&plain.out).unwrap();
    assert_eq!(plain["selection"]["weight"], 8);
    assert!(plain["recording"]["pprof"].get("label_filter").is_none());
    let selected = run_with(
        &["top", "-", "--pprof-keep-label", "phase=parse", "--json"],
        &input,
    );
    assert_eq!((selected.status, selected.err.as_str()), (0, ""));
    let selected: serde_json::Value = serde_json::from_str(&selected.out).unwrap();
    assert_eq!(selected["selection"]["weight"], 7);
    assert_eq!(
        selected["functions"]["rows"][0]["name"],
        plain["functions"]["rows"][0]["name"]
    );
    assert_eq!(
        selected["recording"]["pprof"]["label_filter"],
        serde_json::json!({
            "key":"phase","value":"parse","labelled":1,"matched":1,"discarded":1,"unresolved":0
        })
    );
    for command in ["top", "summary", "report"] {
        let text = run_with(&[command, "-", "--pprof-keep-label", "phase=parse"], &input);
        assert_eq!((text.status, text.err.as_str()), (0, ""));
        assert!(text.out.contains("pprof input label"));
        assert!(text.out.contains("1 matched, 1 discarded, 0 unresolved"));
    }
    let missing = run_with(&["top", "-", "--pprof-keep-label", "phase=render"], &input);
    assert_eq!(missing.status, 1);
    assert_eq!(missing.out, "");
    assert!(missing.err.contains("no pprof sample messages match"));
    let wrong = run_with(
        &["top", "-", "--pprof-keep-label", "phase=parse"],
        b"main;work 2\n",
    );
    assert_eq!(wrong.status, 1);
    assert!(wrong.err.contains("requires pprof input"));
    for args in [
        vec!["top", "-", "--pprof-keep-label", "phase="],
        vec!["top", "-", "--pprof-keep-label", "=parse"],
        vec!["top", "-", "--pprof-keep-label", "phase"],
        vec![
            "top",
            "-",
            "--format",
            "folded",
            "--pprof-keep-label",
            "phase=parse",
        ],
        vec![
            "summary",
            "-",
            "--hitches-run",
            "1",
            "--pprof-keep-label",
            "phase=parse",
        ],
    ] {
        let invalid = run(&args);
        assert_eq!(invalid.status, 2, "{args:?}: {}", invalid.err);
    }
    let before = std::env::temp_dir().join(format!("ev-pprof-label-{}.pprof", std::process::id()));
    let mut file = std::fs::File::create_new(&before).unwrap();
    file.write_all(&input).unwrap();
    drop(file);
    let diff = run_with(
        &[
            "diff",
            before.to_str().unwrap(),
            "-",
            "--pprof-keep-label",
            "phase=parse",
            "--json",
        ],
        &input,
    );
    std::fs::remove_file(before).unwrap();
    assert_eq!((diff.status, diff.err.as_str()), (0, ""));
    let diff: serde_json::Value = serde_json::from_str(&diff.out).unwrap();
    assert_eq!(diff["diff"]["changed"], 0);
}

fn label_comparison_fixture(suffix: &str) -> PathBuf {
    // Three samples at the same physical location, with distinct recorded
    // weights: 1 unlabelled, 7 parse, 11 render.
    let input = [
        PPROF_SAMPLE,
        &b"\x12\x0a\x08\x01\x10\x07\x1a\x04\x08\x03\x10\x04\x32\x05phase\x32\x05parse"[..],
        &b"\x12\x0a\x08\x01\x10\x0b\x1a\x04\x08\x03\x10\x05\x32\x06render"[..],
    ]
    .concat();
    let path = std::env::temp_dir().join(format!(
        "ev-pprof-before-label-{}-{suffix}.pprof",
        std::process::id()
    ));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(&input).unwrap();
    drop(file);
    path
}

#[test]
fn pprof_comparison_can_select_distinct_recorded_labels() {
    let path = label_comparison_fixture("valid");
    let path_str = path.to_str().unwrap();
    let compare = |options: &[&str]| {
        let mut args = vec!["diff", path_str, path_str, "--json"];
        args.extend_from_slice(options);
        let ran = run(&args);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    let common = compare(&["--pprof-keep-label", "phase=render"]);
    assert_eq!(common["before"]["selection"]["weight"], 11);
    assert_eq!(common["after"]["selection"]["weight"], 11);
    assert_eq!(common["diff"]["changed"], 0);
    let different = compare(&[
        "--before-pprof-keep-label",
        "phase=parse",
        "--pprof-keep-label",
        "phase=render",
    ]);
    for (side, value, weight) in [("before", "parse", 7), ("after", "render", 11)] {
        assert_eq!(different[side]["selection"]["weight"], weight);
        assert_eq!(
            different[side]["recording"]["pprof"]["label_filter"],
            serde_json::json!({
                "key":"phase","value":value,"labelled":2,"matched":1,"discarded":2,"unresolved":0
            })
        );
    }
    // The default is share, not weight: both selected stacks are 100%.
    assert_eq!(different["diff"]["changed"], 0);
    let weighted = compare(&[
        "--before-pprof-keep-label",
        "phase=parse",
        "--pprof-keep-label",
        "phase=render",
        "--sort",
        "weight",
    ]);
    assert_eq!(weighted["diff"]["changed"], 1);
    assert_eq!(weighted["diff"]["rows"][0]["before"]["own"], 7);
    assert_eq!(weighted["diff"]["rows"][0]["after"]["own"], 11);
    let reverse = compare(&[
        "--pprof-keep-label",
        "phase=parse",
        "--before-pprof-keep-label",
        "phase=render",
    ]);
    assert_eq!(reverse["before"]["selection"]["weight"], 11);
    assert_eq!(reverse["after"]["selection"]["weight"], 7);
    for command in ["diff", "report"] {
        let ran = run(&[
            command,
            path_str,
            path_str,
            "--before-pprof-keep-label",
            "phase=parse",
            "--pprof-keep-label",
            "phase=render",
        ]);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let (parse, render) = if command == "report" {
            ("`phase`=`parse`", "`phase`=`render`")
        } else {
            ("phase=parse", "phase=render")
        };
        let before = ran.out.find(parse).unwrap();
        let after = ran.out.find(render).unwrap();
        assert!(before < after, "{}", ran.out);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn report_no_change_names_the_actual_measure() {
    let named =
        std::env::temp_dir().join(format!("ev-report-measure-{}.folded", std::process::id()));
    let mut file = std::fs::File::create_new(&named).unwrap();
    file.write_all(b"main;work 7\n").unwrap();
    drop(file);
    let path = named.to_str().unwrap();
    let report = |samples: &[u8], sort: &str| {
        let ran = run_with(
            &["report", path, "-", "--format", "folded", "--sort", sort],
            samples,
        );
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        ran.out
    };
    let share = report(b"main;work 11\n", "share");
    assert!(share.contains("No function changed in share of own cost."));
    let weight = report(b"main;work 11\n", "weight");
    assert!(weight.contains("The largest change in own cost, by weight"));
    let same = report(b"main;work 7\n", "weight");
    assert!(same.contains("No function changed in weight of own cost."));
    let grouped = run_with(
        &["report", path, "-", "--format", "folded", "--by", "module"],
        b"main;work 11\n",
    );
    assert_eq!((grouped.status, grouped.err.as_str()), (0, ""));
    assert!(
        grouped
            .out
            .contains("No module names were recorded in either selection.")
    );
    std::fs::remove_file(named).unwrap();

    let raw = label_comparison_fixture("headline");
    let path = raw.to_str().unwrap();
    let report = |before, after, sort| {
        let ran = run(&[
            "report",
            path,
            path,
            "--before-pprof-keep-label",
            before,
            "--pprof-keep-label",
            after,
            "--sort",
            sort,
        ]);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        ran.out
    };
    assert!(
        report("phase=parse", "phase=render", "share")
            .contains("No function or address changed in share of own cost.")
    );
    assert!(
        report("phase=parse", "phase=render", "weight")
            .contains("The largest change in own cost by weight is at absolute address")
    );
    assert!(
        report("phase=parse", "phase=parse", "weight")
            .contains("No function or address changed in weight of own cost.")
    );
    std::fs::remove_file(raw).unwrap();
}

#[test]
fn pprof_comparison_refuses_unmatched_or_non_pprof_sides() {
    let path = label_comparison_fixture("invalid");
    let path_str = path.to_str().unwrap();
    for (before, after) in [
        ("phase=missing", "phase=render"),
        ("phase=parse", "phase=missing"),
    ] {
        let ran = run(&[
            "diff",
            path_str,
            path_str,
            "--before-pprof-keep-label",
            before,
            "--pprof-keep-label",
            after,
        ]);
        assert_eq!(ran.status, 1);
        assert_eq!(ran.out, "");
        assert!(ran.err.contains("no pprof sample messages match"));
    }
    for (before, after) in [("-", path_str), (path_str, "-")] {
        // Use stdin for the non-pprof capture. When BEFORE is rejected, the
        // file is read in order and no partial comparison is printed.
        let ran = run_with(
            &[
                "diff",
                before,
                after,
                "--before-pprof-keep-label",
                "phase=parse",
                "--pprof-keep-label",
                "phase=render",
            ],
            b"main;work 2\n",
        );
        assert_eq!(ran.status, 1);
        assert_eq!(ran.out, "");
        assert!(ran.err.contains("requires pprof input"));
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn pprof_before_scope_is_only_for_explicit_comparisons() {
    let cases = [
        (
            vec!["diff", "a", "b", "--before-pprof-keep-label", "phase=parse"],
            "needs --pprof-keep-label for AFTER",
        ),
        (
            vec![
                "report",
                "a",
                "--before-pprof-keep-label",
                "phase=parse",
                "--pprof-keep-label",
                "phase=render",
            ],
            "report with one file does not take --before-pprof-keep-label",
        ),
        (
            vec![
                "top",
                "a",
                "--before-pprof-keep-label",
                "phase=parse",
                "--pprof-keep-label",
                "phase=render",
            ],
            "does not take --before-pprof-keep-label",
        ),
        (
            vec![
                "diff",
                "a",
                "b",
                "--before-pprof-keep-label",
                "=parse",
                "--pprof-keep-label",
                "phase=render",
            ],
            "--before-pprof-keep-label takes a nonempty KEY=VALUE",
        ),
        (
            vec![
                "diff",
                "a",
                "b",
                "--format",
                "folded",
                "--before-pprof-keep-label",
                "phase=parse",
                "--pprof-keep-label",
                "phase=render",
            ],
            "requires pprof input",
        ),
        (
            vec![
                "diff",
                "a",
                "b",
                "--before-run",
                "1",
                "--before-pprof-keep-label",
                "phase=parse",
                "--pprof-keep-label",
                "phase=render",
            ],
            "cannot select trace bundle runs",
        ),
        (
            vec![
                "diff",
                "a",
                "b",
                "--before-pprof-keep-label",
                "phase=parse",
                "--before-pprof-keep-label",
                "phase=other",
                "--pprof-keep-label",
                "phase=render",
            ],
            "--before-pprof-keep-label is given twice",
        ),
    ];
    for (args, message) in cases {
        let ran = run(&args);
        assert_eq!(ran.status, 2, "{args:?}: {}", ran.err);
        assert!(ran.err.contains(message), "{args:?}: {}", ran.err);
        assert_eq!(ran.out, "");
    }
}

#[test]
fn pprof_input_scope_is_visible_even_at_predicate_length_limit() {
    let value = "v".repeat(4091);
    let selector = format!("phase={value}");
    let mut input = [
        PPROF_SAMPLE,
        &b"\x12\x0a\x08\x01\x10\x07\x1a\x04\x08\x03\x10\x04\x32\x05phase"[..],
    ]
    .concat();
    input.push(0x32);
    let mut n = value.len();
    while n >= 128 {
        input.push(u8::try_from(n & 127).unwrap() | 128);
        n >>= 7;
    }
    input.push(u8::try_from(n).unwrap());
    input.extend_from_slice(value.as_bytes());
    let ran = run_with(&["top", "-", "--pprof-keep-label", &selector], &input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    assert!(ran.out.contains(&format!("pprof input label: {selector}")));
}

#[test]
fn zero_leak_snapshots_compare_by_weight() {
    let read = |args: &[&str]| {
        let ran = run(args);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    let zero = read(&["summary", "no-leaks.pprof", "--json"]);
    assert_eq!(zero["selection"]["event"], "goroutineleak");
    assert_eq!(zero["selection"]["unit"], "count");
    assert_eq!(zero["selection"]["samples"], 0);
    assert_eq!(zero["selection"]["weight"], 0);
    assert_eq!(zero["recording"]["duration_ns"], 0);
    assert!(
        zero["recording"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| {
                note.as_str()
                    .is_some_and(|note| note.contains("deltas may cancel nonzero rows"))
            })
    );

    let all = read(&["top", "goroutines.pprof", "--sort", "total", "--json"]);
    assert_eq!(all["selection"]["weight"], 4);
    let leaked = read(&["top", "leaks.pprof", "--sort", "total", "--json"]);
    assert_eq!(leaked["selection"]["weight"], 2);
    let rows = leaked["functions"]["rows"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["name"] == "main.abandonedWorker" && r["total"] == 2)
    );
    assert!(!rows.iter().any(|r| r["name"] == "main.heldWorker"));

    for (before, after, status) in [
        ("no-leaks.pprof", "leaks.pprof", "new"),
        ("leaks.pprof", "no-leaks.pprof", "gone"),
    ] {
        let diff = read(&["diff", before, after, "--sort", "weight", "--json"]);
        let rows = diff["diff"]["rows"].as_array().unwrap();
        let parked = rows.iter().find(|r| r["name"] == "runtime.gopark").unwrap();
        assert_eq!(parked["status"], status);
        assert_eq!(parked["before"]["own"], if status == "new" { 0 } else { 2 });
        assert_eq!(parked["after"]["own"], if status == "new" { 2 } else { 0 });
    }
    let both = read(&[
        "diff",
        "no-leaks.pprof",
        "no-leaks.pprof",
        "--sort",
        "weight",
        "--json",
    ]);
    assert_eq!(both["diff"]["changed"], 0);
    let share = run(&["diff", "no-leaks.pprof", "leaks.pprof"]);
    assert_eq!(share.status, 1);
    assert!(share.err.contains("no share to compare"));
}

#[test]
fn signed_heap_delta_is_not_the_full_snapshot_diff() {
    let read = |args: &[&str]| {
        let ran = run(args);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    for (track, before_weight, after_weight) in [
        ("prefix:inuse_space", 524_288_u64, 262_144_u64),
        ("prefix:inuse_objects", 1, 1),
    ] {
        let signed = read(&[
            "top",
            "signed-heap-delta.pprof",
            "--track",
            track,
            "--focus",
            "main.hold",
            "--limit",
            "0",
            "--json",
        ]);
        assert_eq!(signed["selection"]["weight"], after_weight);
        assert!(
            signed["recording"]["notes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|note| note
                    .as_str()
                    .is_some_and(|text| text.contains("Skipped 2 negative values")))
        );
        let rows = signed["functions"]["rows"].as_array().unwrap();
        assert!(
            rows.iter()
                .any(|r| r["name"] == "main.holdSecond" && r["own"] == after_weight)
        );
        assert!(
            !rows
                .iter()
                .any(|r| r["name"] == "main.holdFirst" && r["own"] != 0)
        );

        let full = read(&[
            "diff",
            "signed-heap-before.pprof",
            "signed-heap-after.pprof",
            "--track",
            track,
            "--focus",
            "main.hold",
            "--sort",
            "weight",
            "--json",
        ]);
        assert_eq!(full["before"]["selection"]["weight"], before_weight);
        assert_eq!(full["after"]["selection"]["weight"], after_weight);
        let rows = full["diff"]["rows"].as_array().unwrap();
        let released = rows.iter().find(|r| r["name"] == "main.holdFirst").unwrap();
        let retained = rows
            .iter()
            .find(|r| r["name"] == "main.holdSecond")
            .unwrap();
        assert_eq!(released["status"], "gone");
        assert_eq!(released["before"]["own"], before_weight);
        assert_eq!(released["after"]["own"], 0);
        assert_eq!(retained["status"], "new");
        assert_eq!(retained["before"]["own"], 0);
        assert_eq!(retained["after"]["own"], after_weight);
    }
}

#[test]
fn pprof_mapping_catalog_serializes_opaque_build_id() {
    let data = [
        PPROF_SAMPLE,
        &b"\x1a\x06\x08\x01\x28\x03\x30\x04\x32\x03app\x32\x09opaque-id"[..],
    ]
    .concat();
    let ran = run_with(&["summary", "-", "--json"], &data);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let result: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(
        result["recording"]["pprof_mappings"],
        serde_json::json!({
            "entries": [{"module": "app", "build_id": "opaque-id"}],
            "omitted": 0,
        })
    );
    assert_eq!(result["selection"]["weight"], 1);
    let absent = run_with(&["summary", "-", "--json"], PPROF_SAMPLE);
    let absent: serde_json::Value = serde_json::from_str(&absent.out).unwrap();
    assert!(absent["recording"].get("pprof_mappings").is_none());
}

#[test]
fn pprof_capture_metadata_is_informational() {
    let cpu = run(&["summary", "cpu.pprof", "--json"]);
    assert_eq!((cpu.status, cpu.err.as_str()), (0, ""));
    let cpu: serde_json::Value = serde_json::from_str(&cpu.out).unwrap();
    assert_eq!(
        cpu["recording"]["pprof"],
        serde_json::json!({
            "capture_time_unix_ns": "1797771988661946000",
            "capture_duration_ns": 2_028_542_791_u64,
            "period": 10_000_000,
            "period_type": "cpu",
            "period_unit": "nanoseconds",
        })
    );
    assert_eq!(cpu["recording"]["duration_ns"], 0);
    assert_eq!(cpu["selection"]["weight"], 1_750_000_000);

    let heap = run(&["summary", "allocs.pprof", "--json"]);
    assert_eq!((heap.status, heap.err.as_str()), (0, ""));
    let heap: serde_json::Value = serde_json::from_str(&heap.out).unwrap();
    assert_eq!(
        heap["recording"]["pprof"],
        serde_json::json!({
            "capture_time_unix_ns": "1797771990691669000",
            "capture_duration_ns": null,
            "period": 4096,
            "period_type": "space",
            "period_unit": "bytes",
        })
    );

    for fields in [
        &b""[..],
        &b"\x50\x00\x60\x00"[..],
        &b"\x50\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01"[..],
        &b"\x60\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01"[..],
    ] {
        let input = [PPROF_SAMPLE, fields].concat();
        let ran = run_with(&["summary", "-", "--json"], &input);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let result: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(
            result["recording"]["pprof"],
            serde_json::json!({
                "capture_duration_ns": null,
                "period": null,
                "period_type": null,
                "period_unit": null,
            })
        );
        assert_eq!(result["recording"]["duration_ns"], 0);
        assert_eq!(result["selection"]["weight"], 1);
    }
    let invalid = run(&["cpu.pprof", "--range", "1..2", "--json"]);
    assert_eq!(invalid.status, 1);
    assert_eq!(invalid.out, "");
    assert!(invalid.err.contains("a range needs a clock"));
}

#[test]
fn pprof_capture_time_is_exact_advisory_and_conservative() {
    let field = |value: i64| {
        let mut v = u64::from_ne_bytes(value.to_ne_bytes());
        let mut data = vec![0x48];
        while v >= 128 {
            data.push(u8::try_from(v & 127).unwrap() | 128);
            v >>= 7;
        }
        data.push(u8::try_from(v).unwrap());
        data
    };
    for value in [1, -1, i64::MIN, i64::MAX, 1_797_771_988_661_946_001] {
        let data = [PPROF_SAMPLE, field(value).as_slice()].concat();
        let result = run_with(&["summary", "-", "--json"], &data);
        assert_eq!((result.status, result.err.as_str()), (0, ""));
        let json: serde_json::Value = serde_json::from_str(&result.out).unwrap();
        assert_eq!(
            json["recording"]["pprof"]["capture_time_unix_ns"],
            value.to_string()
        );
        assert_eq!(json["recording"]["duration_ns"], 0);
        assert_eq!(json["recording"]["origin_ns"], "0");
        assert_eq!(json["selection"]["weight"], 1);
    }
    for extra in [
        vec![],
        field(0),
        b"\x4a\x00".to_vec(),
        [field(1), field(1)].concat(),
        [field(1), field(2)].concat(),
        [field(1), b"\x4a\x00".to_vec()].concat(),
        [b"\x4a\x00".to_vec(), field(1)].concat(),
    ] {
        let data = [PPROF_SAMPLE, extra.as_slice()].concat();
        let ran = run_with(&["summary", "-", "--json"], &data);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert!(
            json["recording"]["pprof"]
                .get("capture_time_unix_ns")
                .is_none()
        );
        assert_eq!(json["selection"]["weight"], 1);
    }
    let data = [PPROF_SAMPLE, field(i64::MAX).as_slice()].concat();
    let diff = run_with(
        &["diff", "cpu.pprof", "-", "--sort", "weight", "--json"],
        &data,
    );
    assert_eq!((diff.status, diff.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&diff.out).unwrap();
    assert_eq!(
        json["before"]["recording"]["pprof"]["capture_time_unix_ns"],
        "1797771988661946000"
    );
    assert_eq!(
        json["after"]["recording"]["pprof"]["capture_time_unix_ns"],
        i64::MAX.to_string()
    );
}

#[test]
fn pprof_diff_retains_independent_capture_durations() {
    // vary only field 10 of the second input, keeping a nonempty diff.
    let diff = |duration: u8| {
        let input = [PPROF_SAMPLE, &[0x50, duration]].concat();
        let ran = run_with(&["diff", "cpu.pprof", "-", "--json"], &input);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    let control = diff(50);
    let longer = diff(100);
    assert_eq!(
        control["after"]["recording"]["pprof"]["capture_duration_ns"],
        50
    );
    assert_eq!(
        longer["before"]["recording"]["pprof"]["capture_duration_ns"],
        2_028_542_791_u64
    );
    assert_eq!(
        longer["after"]["recording"]["pprof"]["capture_duration_ns"],
        100
    );
    for (side, weight) in [("before", 1_750_000_000), ("after", 1)] {
        assert_eq!(longer[side]["recording"]["duration_ns"], 0);
        assert_eq!(longer[side]["selection"], control[side]["selection"]);
        assert_eq!(longer[side]["selection"]["weight"], weight);
    }
    assert_eq!(longer["diff"], control["diff"]);
}

#[test]
fn top_in_another_order_on_another_track() {
    let args = [
        "top",
        "allocs.pprof",
        "--sort",
        "total",
        "--limit",
        "6",
        "--track",
        "4",
    ];
    golden("top-allocs.txt", &args, b"");
    golden("top-allocs.json", &[&args[..], &["--json"]].concat(), b"");
}

#[test]
fn tree_cut_by_share_and_rows() {
    let args = ["tree", "cpu.pprof", "--min", "5", "--limit", "12"];
    golden("tree-cpu.txt", &args, b"");
    golden("tree-cpu.json", &[&args[..], &["--json"]].concat(), b"");
}

#[test]
fn callers_of_one_function() {
    let args = [
        "callers",
        "cpu.pprof",
        "--function",
        "blockSHA2",
        "--depth",
        "4",
    ];
    golden("callers-cpu.txt", &args, b"");
    golden("callers-cpu.json", &[&args[..], &["--json"]].concat(), b"");
}

#[test]
fn functions_added_up_by_module_and_by_file() {
    // the perf sample has two modules and a deleted one.
    golden(
        "top-perf-by-module.txt",
        &["top", "-", "--by", "module", "--track", "all"],
        PERF.as_bytes(),
    );
    let args = [
        "top",
        "cpu.pprof",
        "--by",
        "file",
        "--sort",
        "total",
        "--limit",
        "5",
    ];
    golden("top-cpu-by-file.txt", &args, b"");
    golden(
        "top-cpu-by-file.json",
        &[&args[..], &["--json"]].concat(),
        b"",
    );
}

#[test]
fn two_recordings_compared_by_file() {
    let diff = ["diff", "mutex.pprof", "block.pprof", "--by", "file"];
    golden("diff-mutex-block-by-file.txt", &diff, b"");
    let report = [
        "report",
        "mutex.pprof",
        "block.pprof",
        "--by",
        "file",
        "--cost",
        "total",
    ];
    golden("report-mutex-block-by-file-total.md", &report, b"");
}

#[test]
fn the_name_of_a_group_is_safe_to_print_and_is_not_taken_for_no_name() {
    // modules named as a table cell, as code, as text that runs right
    // to left, in quotes, and as the row of what has no module.
    let frame = |function: &str, module: &str| format!("\t1000 {function} (/lib/{module})\n");
    let sample = |frames: &[String]| format!("app 1 100.0: 1000 cpu-clock:\n{}\n", frames.concat());
    let odd = frame("f", "a|b`c\u{202e}.so");
    let quoted = frame("g", "\"q\".so");
    let main = frame("main", "(unknown)");
    let before = [
        sample(&[odd.clone(), main.clone()]),
        sample(&[quoted, main.clone()]),
    ]
    .concat();
    let after = [sample(&[odd.clone(), main]).repeat(2), sample(&[odd])].concat();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let (b, a) = (dir.join("names-b.perf"), dir.join("names-a.perf"));
    std::fs::write(&b, before).unwrap();
    std::fs::write(&a, after).unwrap();
    let (b, a) = (b.to_str().unwrap(), a.to_str().unwrap());
    let by_module = ["--by", "module", "--cost", "total"];
    for args in [
        [&["top", b], &by_module[..2]].concat(),
        [&["diff", b, a], &by_module[..]].concat(),
    ] {
        let ran = run(&args);
        assert_eq!(ran.status, 0, "{}", ran.err);
        // a name is quoted when it reads as the row of no name, or as
        // a quoted name. each is the end of a row, or before a status.
        for name in [r#"  "(unknown)""#, r#"  "\"q\".so""#, "  a|b`c\u{fffd}.so"] {
            assert!(ran.out.contains(name), "{name}\n{}", ran.out);
        }
    }
    let report = run(&[&["report", b, a], &by_module[..]].concat());
    assert_eq!(report.status, 0, "{}", report.err);
    for row in [
        "| 1 | `\"q\".so` | 1 | - | -1 | -50.00pp | gone |",
        "| 2 | `a\\|b\\x60c\\u{202e}.so` | 1 | 3 | +2 | +50.00pp |  |",
        // in code: the name of a module, not the row of no module.
        "| 3 | `(unknown)` | 2 | 2 | 0 | -33.33pp |  |",
    ] {
        assert!(report.out.contains(row), "{row}\n{}", report.out);
    }
    assert!(
        report.out.contains("| # | Module | Before |"),
        "{}",
        report.out
    );
}

#[test]
fn the_heaviest_stacks() {
    let args = ["stacks", "cpu.pprof", "--limit", "3", "--depth", "5"];
    golden("stacks-cpu.txt", &args, b"");
    golden("stacks-cpu.json", &[&args[..], &["--json"]].concat(), b"");
}

#[test]
fn grouped_diff_warns_when_all_file_names_are_missing() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let (before, after) = (dir.join("files-a.folded"), dir.join("files-b.folded"));
    std::fs::write(&before, "a;b 5\n").unwrap();
    std::fs::write(&after, "c 3\n").unwrap();
    let (b, a) = (before.to_str().unwrap(), after.to_str().unwrap());
    for command in ["diff", "report"] {
        let result = run(&[command, b, a, "--format", "folded", "--by", "file"]);
        assert_eq!(result.status, 0, "{}", result.err);
        assert!(
            result
                .out
                .contains("Unknown file at the leaf: 5 (100.00%) before, 3 (100.00%) after."),
            "{}",
            result.out
        );
        if command == "report" {
            assert!(
                result
                    .out
                    .contains("No file names were recorded in either selection.")
            );
        }
    }
    let result = run(&["diff", b, a, "--format", "folded", "--by", "file", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    let d = &value["diff"];
    assert_eq!(d["unknown"]["before"]["own"], 5);
    assert_eq!(d["unknown"]["after"]["total"], 3);
    assert_eq!(d["changed"], 0);
    let result = run(&[
        "diff", b, a, "--format", "folded", "--by", "module", "--cost", "total",
    ]);
    assert!(
        result
            .out
            .contains("Anywhere on the stack: 5 (100.00%) before, 3 (100.00%) after.")
    );
}

#[test]
fn grouped_comparisons_use_the_same_costs_as_top() {
    fn json(args: &[&str]) -> serde_json::Value {
        let result = run(args);
        assert_eq!(result.status, 0, "{}", result.err);
        serde_json::from_str(&result.out).unwrap()
    }
    for by in ["module", "file"] {
        let comparison = json(&[
            "diff",
            "mutex.pprof",
            "block.pprof",
            "--by",
            by,
            "--cost",
            "total",
            "--sort",
            "weight",
            "--json",
            "--limit",
            "0",
        ]);
        let diff = &comparison["diff"];
        assert_eq!(diff["by"], by);
        assert!(diff.get("raw_addresses").is_none());
        let rows = diff["rows"].as_array().unwrap();
        assert!(rows.iter().any(|row| row["before"] != row["after"]));
        for (side, file) in [("before", "mutex.pprof"), ("after", "block.pprof")] {
            let top = json(&["top", file, "--by", by, "--limit", "0", "--json"]);
            let groups = top["groups"]["rows"].as_array().unwrap();
            for row in rows {
                let group = groups.iter().find(|group| group["name"] == row["name"]);
                assert_eq!(row["module"], "");
                for cost in ["own", "total"] {
                    assert_eq!(
                        row[side][cost],
                        group.map_or(0, |g| g[cost].as_u64().unwrap())
                    );
                }
            }
        }
        let text = run(&[
            "diff",
            "mutex.pprof",
            "block.pprof",
            "--by",
            by,
            "--sort",
            "weight",
        ]);
        assert_eq!(text.status, 0, "{}", text.err);
        assert!(text.out.contains(&format!("per {by}")));
        let report = run(&[
            "report",
            "mutex.pprof",
            "block.pprof",
            "--by",
            by,
            "--sort",
            "weight",
            "--cost",
            "total",
        ]);
        assert_eq!(report.status, 0, "{}", report.err);
        assert!(report.out.contains(&format!("per {by}")));
        assert!(report.out.contains("once per group"));
        assert!(!report.out.contains("| Function | Module | Before"));
    }
}

#[test]
fn diff_two_recordings_side_by_side() {
    let args = ["diff", "mutex.pprof", "block.pprof", "--limit", "4"];
    golden("diff-mutex-block.txt", &args, b"");
    golden(
        "diff-mutex-block.json",
        &[&args[..], &["--json"]].concat(),
        b"",
    );
    golden(
        "diff-weight.txt",
        &[
            "diff",
            "mutex.pprof",
            "block.pprof",
            "--sort",
            "weight",
            "--focus",
            "sync.",
        ],
        b"",
    );
}

#[test]
fn diff_marks_absolute_addresses_even_when_rows_are_limited() {
    let input = PPROF_SAMPLE;
    for command in ["diff", "report"] {
        let ran = run_with(&[command, "cpu.pprof", "-", "--limit", "1"], input);
        assert_eq!(ran.status, 0, "{}", ran.err);
        assert!(
            ran.out.contains("1 location is an absolute address"),
            "{}",
            ran.out
        );
        assert!(ran.out.contains("0x42"));
        assert!(ran.out.contains("(absolute)"));
    }
    let ran = run_with(&["diff", "cpu.pprof", "-", "--json", "--limit", "1"], input);
    let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let diff = &value["diff"];
    assert_eq!(diff["raw_addresses"], 1);
    assert_eq!(diff["rows"][0]["address"], "absolute");
    assert_eq!(diff["rows"][0]["after"]["own"], 1);
    let ran = run_with(
        &[
            "diff",
            "cpu.pprof",
            "-",
            "--by",
            "module",
            "--sort",
            "weight",
            "--json",
        ],
        input,
    );
    assert_eq!(ran.status, 0, "{}", ran.err);
    let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let diff = &value["diff"];
    assert!(diff.get("raw_addresses").is_none());
    assert!(
        diff["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r.get("address").is_none())
    );
}

#[test]
fn diff_matches_a_relocated_address_only_in_the_same_build() {
    // one location in lib at start + 2, mapped at file offset 16.
    // all the variable fields fit in one protobuf byte.
    let profile = |start: u8, build: u8, weight: u8| {
        let mut bytes = b"\x0a\x04\x08\x01\x10\x02\x12\x04\x08\x01\x10".to_vec();
        bytes.extend([
            weight,
            0x1a,
            12,
            8,
            1,
            16,
            start,
            24,
            start + 10,
            32,
            16,
            40,
            3,
            48,
            build,
        ]);
        bytes.extend([0x22, 6, 8, 1, 16, 1, 24, start + 2]);
        bytes.extend(b"\x32\x00\x32\x03cpu\x32\x0bnanoseconds\x32\x03lib\x32\x03abc\x32\x03def");
        bytes
    };
    let path = std::env::temp_dir().join(format!("ev-relocation-{}.pprof", std::process::id()));
    let mut before = std::fs::File::create_new(&path).unwrap();
    before.write_all(&profile(32, 4, 7)).unwrap();
    drop(before);
    let file = path.to_str().unwrap();
    for (build, changes) in [(4, 1), (5, 2), (0, 2)] {
        let after = profile(88, build, 3);
        let args = ["diff", file, "-", "--sort", "weight"];
        let ran = run_with(&[&args[..], &["--json"]].concat(), &after);
        assert_eq!(ran.status, 0, "{}", ran.err);
        let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        let diff = &value["diff"];
        assert_eq!(diff["changed"], changes);
        assert_eq!(diff["rows"][0]["address"], "build_offset");
        assert_eq!(diff["rows"][0]["name"], "+0x12 (build abc)");
        assert_eq!(diff["rows"][0]["before"]["own"], 7);
        assert_eq!(diff["rows"][changes - 1]["after"]["own"], 3);
        assert_eq!(diff.get("raw_addresses").is_some(), build == 0);
        // another build of the library on the other side: two
        // locations that have no match.
        assert_eq!(diff.get("other_builds").is_some(), build == 5);
        if build == 5 {
            assert_eq!(diff["other_builds"], 2);
        }
        for command in ["diff", "report"] {
            let ran = run_with(&[command, file, "-", "--sort", "weight"], &after);
            assert_eq!(ran.status, 0, "{}", ran.err);
            assert!(ran.out.contains("+0x12 (build abc)"));
            assert_eq!(ran.out.contains("absolute address"), build == 0);
            assert_eq!(ran.out.contains("+0x12 (build def)"), build == 5);
            assert_eq!(
                ran.out.contains(
                    "2 locations are offsets in a build that the other recording does not hold."
                ),
                build == 5,
                "{}",
                ran.out
            );
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn sample_repeated_tid_headings_keep_separate_tracks_and_explicit_selection() {
    // The same numeric thread ID can appear under multiple report headings.
    // The default chooses the most retained sample rows, not the most weight
    // or distinct paths (the four startup rows share one path).
    let input = b"Call graph:
  53 Thread_23: Main Thread
    50 launch (in demo)
    1 launch (in demo)
    1 launch (in demo)
    1 launch (in demo)
  1488 Thread_23   DispatchQueue_1: com.apple.main-thread  (serial)
    1289 work (in demo)
    199 finish (in demo)
  15 Thread_42
    15 wait (in demo)
  1 Thread_99999999999999999999
    1 unknown (in demo)
";
    for (track, expected_tracks, weight, stacks) in [
        (None, vec![1], 53, 4),
        (Some("2"), vec![2], 1488, 2),
        (Some("1,2"), vec![1, 2], 1541, 6),
    ] {
        let mut args = vec!["summary", "-", "--format", "sample", "--json"];
        if let Some(track) = track {
            args.extend(["--track", track]);
        }
        let ran = run_with(&args, input);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        let tracks = json["recording"]["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 4);
        for (i, (tid, total, distinct)) in [
            (Some(23), 53, 4),
            (Some(23), 1488, 2),
            (Some(42), 15, 1),
            (None, 1, 1),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(tracks[i]["tid"], serde_json::json!(tid));
            assert_eq!(tracks[i]["weight"], total);
            assert_eq!(tracks[i]["samples"], distinct);
        }
        assert_ne!(tracks[0]["name"], tracks[1]["name"]);
        assert_eq!(
            json["selection"]["tracks"],
            serde_json::json!(expected_tracks)
        );
        assert_eq!(json["selection"]["weight"], weight);
        assert_eq!(json["selection"]["samples"], stacks);
        if track.is_none() {
            assert_eq!(json["functions"]["count"], 1);
            assert_eq!(json["functions"]["rows"][0]["own"], 53);
        }
    }
}

#[test]
fn sample_cadence_is_advisory_and_diff_warns_only_when_both_known_and_unequal() {
    let input =
        |header: &str| format!("{header}\nCall graph:\n  5 Thread_1\n    5 work (in app)\n");
    let before = input("Analysis of sampling app (pid 1) every 1 millisecond");
    let after = input("Analysis of sampling app (pid 2) every 10 milliseconds");
    let unknown = input("Analysis of sampling app (pid 3) every unknown");
    let path = std::env::temp_dir().join(format!("ev-sample-cadence-{}.txt", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(before.as_bytes()).unwrap();
    drop(file);
    let path_str = path.to_str().unwrap();
    for (other, expected) in [
        (&after, Some(10_000_000)),
        (&before, None),
        (&unknown, None),
    ] {
        let result = run_with(&["diff", path_str, "-", "--json"], other.as_bytes());
        assert_eq!((result.status, result.err.as_str()), (0, ""));
        let j: serde_json::Value = serde_json::from_str(&result.out).unwrap();
        assert_eq!(j["diff"]["changed"], 0);
        assert_eq!(j["diff"]["unchanged"], 1);
        if let Some(period) = expected {
            assert_eq!(
                j["diff"]["sample_period_mismatch"],
                serde_json::json!({"before_ns": 1_000_000, "after_ns": period})
            );
        } else {
            assert!(j["diff"].get("sample_period_mismatch").is_none());
        }
        for command in ["diff", "report"] {
            let result = run_with(&[command, path_str, "-"], other.as_bytes());
            assert_eq!((result.status, result.err.as_str()), (0, ""));
            assert_eq!(
                result
                    .out
                    .contains("Declared sample intervals differ (1 ms before, 10 ms after)."),
                expected.is_some()
            );
        }
    }
    let result = run_with(&["summary", "-", "--json"], after.as_bytes());
    assert_eq!((result.status, result.err.as_str()), (0, ""));
    let j: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(j["recording"]["sample_period_ns"], 10_000_000);
    assert_eq!(j["recording"]["duration_ns"], 0);
    assert_eq!(j["recording"]["tracks"][0]["weight"], 5);
    let result = run_with(&["summary", "-", "--json"], unknown.as_bytes());
    assert_eq!((result.status, result.err.as_str()), (0, ""));
    let j: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    assert!(j["recording"].get("sample_period_ns").is_none());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn name_origin_grouping_is_visible_and_preserves_weights() {
    let before = "Call graph:\n  10 Thread_1\n    6 0x42 (in app)\n    4 ??? (in app) [0x42]\n";
    let after = "Call graph:\n  10 Thread_1\n    10 work (in app)\n";
    let top = run_with(&["top", "-", "--by", "origin", "--json"], before.as_bytes());
    assert_eq!((top.status, top.err.as_str()), (0, ""));
    let j: serde_json::Value = serde_json::from_str(&top.out).unwrap();
    assert_eq!(j["groups"]["by"], "origin");
    assert_eq!(
        j["groups"]["rows"],
        serde_json::json!([
            {"name":"named","functions":1,"own":6,"total":6},
            {"name":"absolute","functions":1,"own":4,"total":4}
        ])
    );
    let text = run_with(&["top", "-", "--by", "origin"], before.as_bytes());
    assert_eq!((text.status, text.err.as_str()), (0, ""));
    assert!(
        text.out
            .contains("Name origin describes the retained label, not verified code identity.")
    );
    let path = std::env::temp_dir().join(format!("ev-name-origin-{}.txt", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(before.as_bytes()).unwrap();
    drop(file);
    let path_str = path.to_str().unwrap();
    let d = run_with(
        &["diff", path_str, "-", "--by", "origin", "--json"],
        after.as_bytes(),
    );
    assert_eq!((d.status, d.err.as_str()), (0, ""));
    let j: serde_json::Value = serde_json::from_str(&d.out).unwrap();
    assert_eq!(j["diff"]["by"], "origin");
    assert_eq!(j["diff"]["changed"], 2);
    assert!(j["diff"].get("raw_addresses").is_none());
    for cmd in ["diff", "report"] {
        let text = run_with(&[cmd, path_str, "-", "--by", "origin"], after.as_bytes());
        assert_eq!((text.status, text.err.as_str()), (0, ""));
        assert!(text.out.contains(
            "Name origin changes can reflect symbolization, not changes in executed code."
        ));
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn diff_reports_coalesced_named_groups_in_all_outputs() {
    let input = |one: u64, two: u64| {
        format!(
            "Call graph:\n  {} Thread_1\n    {one} work (in app) + 1 [0x1] one.rs:3\n    {two} work (in app) + 1 [0x2] two.rs:3\n",
            one + two
        )
    };
    let before = input(80, 20);
    let unchanged = input(20, 80);
    let changed = input(20, 81);
    let path = std::env::temp_dir().join(format!("ev-coalesced-names-{}.txt", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(before.as_bytes()).unwrap();
    drop(file);
    let path_str = path.to_str().unwrap();
    for (after, count) in [(&unchanged, 0), (&changed, 1)] {
        let result = run_with(
            &["diff", path_str, "-", "--sort", "weight", "--json"],
            after.as_bytes(),
        );
        assert_eq!((result.status, result.err.as_str()), (0, ""));
        let j: serde_json::Value = serde_json::from_str(&result.out).unwrap();
        assert_eq!(j["diff"]["changed"], count);
        assert_eq!(
            j["diff"]["coalesced_named_groups"],
            serde_json::json!({"before":1,"after":1})
        );
        if count == 1 {
            assert_eq!(
                j["diff"]["rows"][0]["coalesced_symbols"],
                serde_json::json!({"before":true,"after":true})
            );
        }
        for cmd in ["diff", "report"] {
            let text = run_with(&[cmd, path_str, "-", "--sort", "weight"], after.as_bytes());
            assert_eq!((text.status, text.err.as_str()), (0, ""));
            assert!(text.out.contains(
                "Named comparison keys combining distinct model symbols: 1 before, 1 after."
            ));
            assert_eq!(
                text.out.contains("(multiple symbols before and after)"),
                count == 1
            );
        }
    }
    let by_file = run_with(
        &["diff", path_str, "-", "--by", "file", "--json"],
        unchanged.as_bytes(),
    );
    assert_eq!((by_file.status, by_file.err.as_str()), (0, ""));
    let j: serde_json::Value = serde_json::from_str(&by_file.out).unwrap();
    assert_eq!(j["diff"]["changed"], 2);
    assert!(j["diff"].get("coalesced_named_groups").is_none());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn sample_report_diff_warns_for_changed_uuid_without_changing_cost() {
    let input = |uuid: &str| {
        format!(
            "Call graph:\n  5 Thread_1\n    5 work (in app) + 1 [0x1] file.rs:7\nBinary Images:\n  0x100 - 0x200 +app (0) <{uuid}> /private/path\n"
        )
    };
    let path = std::env::temp_dir().join(format!("ev-sample-identity-{}.txt", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(input("BAD79F53-22D5-3A4A-93C9-19A4ED747996").as_bytes())
        .unwrap();
    drop(file);
    let after = input("6376EAC4-A4EE-3AA2-A09C-00F2B651018B");
    let path_str = path.to_str().unwrap();
    let result = run_with(&["diff", path_str, "-", "--json"], after.as_bytes());
    assert_eq!((result.status, result.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(json["diff"]["changed"], 0);
    assert_eq!(
        json["diff"]["recorded_identity_context"]["source"],
        "sample_mach_o_uuid"
    );
    assert_eq!(
        json["diff"]["recorded_identity_context"]["shared_basenames"]["different_reported_identity"],
        serde_json::json!(["app"])
    );
    assert!(!result.out.contains("/private/path"));
    for command in ["diff", "report"] {
        let text = run_with(&[command, path_str, "-"], after.as_bytes());
        assert_eq!((text.status, text.err.as_str()), (0, ""));
        assert!(
            text.out
                .contains("Recorded sample report Mach-O UUIDs differ for 1 shared basename.")
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn diff_reports_recording_identity_changes_even_for_unchanged_rows() {
    // The mapping is unused by this sample; the warning is about the
    // recording, not an invented frame-level attribution.
    let input = |id: u8| {
        [
            PPROF_SAMPLE,
            &b"\x1a\x06\x08\x01\x28\x03\x30\x04\x32\x03app\x32\x01"[..],
            &[id],
        ]
        .concat()
    };
    let path =
        std::env::temp_dir().join(format!("ev-recorded-identity-{}.pprof", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(&input(b'A')).unwrap();
    drop(file);
    let file = path.to_str().unwrap();
    for (id, expected_equal, expected_diff) in [(b'A', 1, vec![]), (b'B', 0, vec!["app"])] {
        let after = input(id);
        let args = [
            "diff", file, "-", "--sort", "weight", "--limit", "1", "--json",
        ];
        let ran = run_with(&args, &after);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let result: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        let diff = &result["diff"];
        assert_eq!(diff["changed"], 0);
        assert_eq!(
            diff["recorded_identity_context"],
            serde_json::json!({
                "source": "pprof_build_id",
                "omitted_before": 0,
                "omitted_after": 0,
                "shared_basenames": {
                    "equal_reported_identity": expected_equal,
                    "different_reported_identity": expected_diff,
                    "unresolved": 0,
                }
            })
        );
        for command in ["diff", "report"] {
            let text = run_with(
                &[command, file, "-", "--sort", "weight", "--limit", "1"],
                &after,
            );
            assert_eq!((text.status, text.err.as_str()), (0, ""));
            assert_eq!(
                text.out
                    .contains("Recorded pprof build IDs differ for 1 shared basename."),
                id == b'B'
            );
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn diff_total_cost_is_asked_for_and_says_that_rows_overlap() {
    let args = [
        "diff",
        "mutex.pprof",
        "block.pprof",
        "--cost",
        "total",
        "--sort",
        "weight",
        "--limit",
        "6",
    ];
    golden("diff-total.txt", &args, b"");
    golden("diff-total.json", &[&args[..], &["--json"]].concat(), b"");
    golden(
        "report-mutex-block-total.md",
        &[
            "report",
            "mutex.pprof",
            "block.pprof",
            "--cost",
            "total",
            "--limit",
            "4",
        ],
        b"",
    );
    // own cost is the default, and it is written down either way.
    let ran = run(&["diff", "mutex.pprof", "block.pprof", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(value["diff"]["cost"], "own");
    let ran = run(&["top", "cpu.pprof", "--cost", "total"]);
    assert_eq!(
        (ran.status, ran.err.as_str()),
        (
            2,
            "ev-profiler: top does not take --cost\nTry: ev-profiler help\n"
        )
    );
}

/// Two profiles on one clock: one sampled, one of open and close events.
const SPEEDSCOPE: &str = r#"{"$schema":"https://www.speedscope.app/file-format-schema.json",
 "activeProfileIndex":1,
 "shared":{"frames":[{"name":"main","file":"src/main.rs","line":3},{"name":"parse"},
  {"name":"_ZN4core3fmt5write17h0123456789abcdefE"},{"name":"render","file":"src/ui.rs","line":40}]},
 "profiles":[
  {"type":"sampled","name":"worker","unit":"milliseconds","startValue":10,"endValue":20,
   "samples":[[0,1],[0,1,2],[],[0,3]],"weights":[2.5,4,1,2.5]},
  {"type":"evented","name":"ui","unit":"milliseconds","startValue":10,"endValue":22,
   "events":[{"type":"O","frame":0,"at":10},{"type":"O","frame":3,"at":12},
    {"type":"C","frame":3,"at":19.5},{"type":"C","frame":0,"at":22}]}]}"#;

#[test]
fn speedscope_is_found_by_its_content_and_puts_samples_on_the_clock() {
    golden("summary-speedscope.txt", &["-"], SPEEDSCOPE.as_bytes());
    let args = ["top", "-", "--track", "1", "--range", "2ms..", "--json"];
    golden("top-speedscope-range.json", &args, SPEEDSCOPE.as_bytes());
}

/// The maps of one real run (fixtures/bpftrace/README.md).
const BPFTRACE: &str = "../bpftrace/workload.txt";

#[test]
fn bpftrace_maps_are_tracks_with_the_unit_of_their_name() {
    golden("summary-bpftrace.txt", &["summary", BPFTRACE], b"");
    let args = ["tree", BPFTRACE, "--track", "4", "--focus", "nap"];
    golden("tree-bpftrace-offcpu.txt", &args, b"");
    // the same events compare with themselves, from the other form too.
    let json = "../bpftrace/workload.json";
    let args = ["diff", BPFTRACE, json, "--track", "1", "--json"];
    let diff = run(&args);
    assert_eq!((diff.status, diff.err.as_str()), (0, ""));
    let diff: serde_json::Value = serde_json::from_str(&diff.out).unwrap();
    assert_eq!(diff["before"]["selection"]["weight"], 1_100_000, "{diff}");
}

/// The time profile and the signposts of one real run
/// (fixtures/instruments/README.md).
const FRAMES: &str = "../instruments/frames.xml.gz";

#[test]
fn the_spans_of_a_recording_and_their_occurrences() {
    golden("spans-frames.txt", &["spans", FRAMES], b"");
    golden("spans-frames.json", &["spans", FRAMES, "--json"], b"");
    let slowest = ["spans", FRAMES, "--during", "frame", "--slowest", "4"];
    golden("spans-frames-slowest.txt", &slowest, b"");
    let json = [
        "spans", FRAMES, "--during", "frame", "--nth", "10,11", "--json",
    ];
    golden("spans-frames-nth.json", &json, b"");
    // a recording without spans says so.
    let ran = run(&["spans", "cpu.pprof"]);
    assert_eq!(ran.status, 0);
    assert!(ran.out.ends_with(
        "The recording holds no spans: nothing in it says when a named thing began and ended.\n"
    ));
}

#[test]
fn costs_during_the_slow_occurrences_of_a_span() {
    let slow = [
        "top", FRAMES, "--during", "paint", "--longer", "4ms", "--limit", "5",
    ];
    golden("top-frames-during.txt", &slow, b"");
    let json = [
        "callers",
        FRAMES,
        "--during",
        "frame",
        "--labelled",
        "serial=10",
        "--json",
    ];
    golden("callers-frames-during.json", &json, b"");
    let report = ["report", FRAMES, "--during", "paint", "--slowest", "12"];
    golden("report-frames-during.md", &report, b"");
    // the spans can be asked what they held: the phases of the frames.
    let phases = [
        "tree",
        FRAMES,
        "--track",
        "2",
        "--during",
        "frame",
        "--slowest",
        "12",
    ];
    golden("tree-frames-during.txt", &phases, b"");
    for (args, message) in [
        (
            &["top", FRAMES, "--during", "pain"][..],
            "no span is named \"pain\". The spans command lists the names",
        ),
        (
            &["top", FRAMES, "--during", "paint", "--longer", "1s"],
            "none of the 120 occurrences of \"paint\" is chosen. The spans command lists them",
        ),
        (
            &["top", "cpu.pprof", "--during", "paint"],
            "no span is named \"paint\". The spans command lists the names",
        ),
    ] {
        let ran = run(args);
        assert_eq!((ran.status, ran.out.as_str()), (1, ""), "{args:?}");
        assert!(ran.err.trim_end().ends_with(message), "{}", ran.err);
    }
}

#[test]
fn spans_of_another_file_lined_up_by_an_anchor() {
    // the workload's own log of its frames, on the uptime clock, and
    // the instant at which it read that clock and emitted a signpost:
    // 94977036182750 ns there, 702864000 ns into the trace.
    const SPANS: &str = "../instruments/frames.spans.json";
    const ANCHOR: &str = "94977036182750ns=702864000ns";
    let with = |more: &[&'static str]| {
        let mut args = vec![
            "top", FRAMES, "--during", "paint", "--longer", "4ms", "--limit", "5",
        ];
        args.extend_from_slice(more);
        args
    };
    let anchored = with(&["--spans", SPANS, "--anchor", ANCHOR]);
    golden("top-frames-anchored.txt", &anchored, b"");
    let json = with(&["--spans", SPANS, "--anchor", ANCHOR, "--json"]);
    golden("top-frames-anchored.json", &json, b"");
    // the log and the signposts of the run say the same of its samples.
    let functions = |out: &str| out[out.find("\nFunctions").unwrap()..].to_owned();
    assert_eq!(
        functions(&run(&anchored).out),
        functions(&run(&with(&[])).out)
    );
    // spans that come through a pipe are named as every other pipe is.
    let piped = with(&["--spans", "-", "--anchor", ANCHOR]);
    let spans = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../import/tests/fixtures/instruments/frames.spans.json"),
    )
    .unwrap();
    let ran = run_with(&piped, &spans);
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert!(
        ran.out
            .contains("on track 1 of \"stdin\": at least 4.00 ms\n")
            && ran.out.contains("on the clock of \"stdin\" is"),
        "{}",
        ran.out
    );
    // an anchor that is 2 ms off shows in the coverage.
    let off = with(&["--spans", SPANS, "--anchor", "94977036182750ns=704864000ns"]);
    let ran = run(&off);
    assert!(
        ran.out
            .contains("the samples weigh 77.77% of the windows' time"),
        "{}",
        ran.out
    );
    // and one that is seconds off leaves nothing to ask.
    let ran = run(&with(&[
        "--spans",
        SPANS,
        "--anchor",
        "94977036182750ns=9s",
    ]));
    assert_eq!((ran.status, ran.out.as_str()), (1, ""));
    assert!(
        ran.err
            .trim_end()
            .ends_with("no window lies inside the selection"),
        "{}",
        ran.err
    );
    let ran = run(&with(&["--spans", "missing.json", "--anchor", "0=0"]));
    assert_eq!(ran.status, 1);
    assert!(
        ran.err.starts_with("ev-profiler: missing.json: "),
        "{}",
        ran.err
    );
}

#[test]
fn perf_address_changes_are_marked_even_beyond_a_row_limit() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let (before, after) = (dir.join("moved-a.perf"), dir.join("moved-b.perf"));
    for (path, pc) in [(&before, "1234"), (&after, "5678")] {
        std::fs::write(
            path,
            format!("app 1 1.0: cycles: {pc} [unknown] (/lib/libc.so)\n"),
        )
        .unwrap();
    }
    let (a, b) = (before.to_str().unwrap(), after.to_str().unwrap());
    for command in ["diff", "report"] {
        let ran = run(&[command, a, b, "--limit", "1"]);
        assert_eq!(ran.status, 0, "{}", ran.err);
        assert!(
            ran.out.contains("2 locations are absolute addresses"),
            "{}",
            ran.out
        );
        assert!(ran.out.contains("(absolute)"));
    }
    let result = run(&["diff", a, b, "--json"]);
    let value: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(value["diff"]["raw_addresses"], 2);
    assert_eq!(value["diff"]["rows"][0]["address"], "absolute");
    assert_eq!(value["diff"]["rows"][1]["address"], "absolute");
}

#[test]
fn a_failure_is_one_safe_line_whatever_the_recording_says() {
    // the name of an event is text of the recording, and the error for
    // two different events quotes it in its message.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let perf = |event: &str| {
        format!("app 1 [000] 1.000000: 1 {event}: \n\t0000000000001000 main+0x0 (/bin/app)\n\n")
    };
    let (before, after) = (dir.join("safe-a.perf"), dir.join("safe-b.perf"));
    std::fs::write(&before, perf("cycles")).unwrap();
    std::fs::write(&after, perf("cy\u{1b}[31mcles")).unwrap();
    let ran = run(&["diff", before.to_str().unwrap(), after.to_str().unwrap()]);
    assert_eq!((ran.status, ran.out.as_str()), (1, ""));
    assert_eq!(
        ran.err,
        "ev-profiler: the selections count different events: cycles before, \
         cy\u{fffd}[31mcles after\n"
    );
}

#[test]
fn tracks_that_are_not_listed_are_counted_with_the_right_noun() {
    // thirteen threads, so the listing is cut to the selected tracks.
    let threads: Vec<String> = (1..=13)
        .map(|thread| {
            let tid = 100 + thread;
            format!(
                "t{thread:02} 10/{tid} [000] 5.00{thread:02}00000: 1 cycles:u:\n\t1 f (/bin/app)\n"
            )
        })
        .collect();
    let perf = threads.join("\n") + "\n";
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("thirteen.perf");
    std::fs::write(&path, perf).unwrap();
    let path = path.to_str().unwrap();
    let ran = run(&["top", path, "--track", "1,2,3,4,5,6,7,8,9,10,11,12"]);
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert!(
        ran.out
            .contains("\n  (1 more track; ev-profiler summary lists them)\n"),
        "{}",
        ran.out
    );
    let ran = run(&["top", path, "--track", "1"]);
    assert!(
        ran.out
            .contains("\n  (12 more tracks; ev-profiler summary lists them)\n"),
        "{}",
        ran.out
    );
    // twelve of the selected tracks are listed, and the last is not.
    let ran = run(&["top", path, "--track", "all"]);
    assert_eq!(ran.status, 0, "{}", ran.err);
    for line in [
        "  >  12  points  samples        1       1  t12 10/112  cycles:u\n",
        "\n  (1 more track, also selected; ev-profiler summary lists them)\n",
        "\nSelection: 13 tracks, all of it: 13 samples, weight 13\n",
    ] {
        assert!(ran.out.contains(line), "{line}{}", ran.out);
    }
    assert!(!ran.out.contains("t13"), "{}", ran.out);
    // `summary` does list them, and the JSON form has every number.
    let ran = run(&["summary", path, "--track", "all"]);
    assert!(ran.out.contains("  >  13  points") && !ran.out.contains("more track"));
    let ran = run(&["top", path, "--track", "all", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(json["selection"]["tracks"].as_array().unwrap().len(), 13);
}

#[test]
fn of_many_selected_tracks_the_heaviest_are_listed() {
    // twenty threads, and the last thirteen have the most samples. one
    // of another event is not selected with them.
    let mut perf = String::from("t00 10/100 [000] 5.0: cycles:u:\n\t1 f (/bin/app)\n\n");
    for thread in 1..=20 {
        for at in 0..thread {
            let sample = format!(
                "t{thread:02} 10/{} [000] 6.{at:09}: cpu-clock:u:\n\t1 f (/bin/app)\n\n",
                100 + thread
            );
            perf.push_str(&sample);
        }
    }
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("twenty.perf");
    std::fs::write(&path, perf).unwrap();
    let path = path.to_str().unwrap();
    let names = |out: &str| -> Vec<String> {
        out.lines()
            .filter_map(|line| Some(line.split_once(" 10/")?.0))
            .map(|line| line[line.len() - 3..].to_owned())
            .collect()
    };
    let heaviest: Vec<_> = (9..=20).map(|thread| format!("t{thread:02}")).collect();
    let ran = run(&["top", path, "--track", "all"]);
    assert_eq!(names(&ran.out), heaviest, "{}", ran.out);
    assert!(
        ran.out
            .contains("\n  (9 more tracks, 8 of them selected; ev-profiler summary lists them)\n")
            && ran.out.contains("\nSelection: 20 tracks, all of it: 210 "),
        "{}",
        ran.out
    );
    let ran = run(&["report", path, "--track", "all"]);
    assert!(
        ran.out.contains("\n  - track 21 `t20 10/120  cpu-clock:u`"),
        "{}",
        ran.out
    );
    assert!(ran.out.contains("\n  - and 8 more tracks\n"), "{}", ran.out);
    assert_eq!(ran.out.matches("\n  - track ").count(), 12);
}

#[test]
fn a_comparison_with_nothing_on_one_side_says_which_and_what_to_do() {
    let empty = [
        "diff",
        "cpu.pprof",
        "cpu.pprof",
        "--focus",
        "no such function",
    ];
    let ran = run(&empty);
    assert_eq!(
        (ran.status, ran.out.as_str(), ran.err.as_str()),
        (
            1,
            "",
            "ev-profiler: neither selection holds samples: there is no share to compare. \
             --sort weight compares the weights\n"
        )
    );
    // by weight there is an answer, and it says nothing of shares.
    let mut by_weight = empty.to_vec();
    by_weight.extend(["--sort", "weight"]);
    let ran = run(&by_weight);
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert!(!ran.out.contains("share shows the mix"), "{}", ran.out);
    // one side holds nothing: the lead sentence has no share to add.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let (before, after) = (dir.join("side-a.folded"), dir.join("side-b.folded"));
    std::fs::write(&before, "main;a 5\n").unwrap();
    std::fs::write(&after, "main;b 5\n").unwrap();
    let (before, after) = (before.to_str().unwrap(), after.to_str().unwrap());
    let ran = run(&["diff", before, after, "--focus", "b"]);
    assert_eq!(
        (ran.status, ran.err.as_str()),
        (
            1,
            "ev-profiler: the selection of BEFORE holds no samples: there is no share to \
             compare. --sort weight compares the weights\n"
        )
    );
    let ran = run(&["report", before, after, "--focus", "b", "--sort", "weight"]);
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert!(
        ran.out
            .contains("\nThe largest change in own cost, by weight, is `b`: +5.\n"),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("share shows the mix"), "{}", ran.out);
}

#[test]
fn the_verb_of_the_coverage_follows_the_count() {
    let ran = run(&["top", FRAMES, "--during", "paint", "--nth", "1"]);
    assert!(
        ran.out.contains("\nCoverage: 1 of 1 window holds samples;"),
        "{}",
        ran.out
    );
    let ran = run(&["top", FRAMES, "--during", "paint", "--nth", "1,2"]);
    assert!(
        ran.out.contains("\nCoverage: 2 of 2 windows hold samples;"),
        "{}",
        ran.out
    );
}

#[test]
fn no_limit_lists_every_span_and_every_occurrence() {
    let names = run(&["spans", FRAMES, "--limit", "0"]);
    assert_eq!(names.status, 0, "{}", names.err);
    assert!(
        names.out.contains("\nSpans by time (3 of 3)\n"),
        "{}",
        names.out
    );
    let one = run(&["spans", FRAMES, "--limit", "1"]);
    assert!(
        one.out.contains("\nSpans by time (1 of 3)\n"),
        "{}",
        one.out
    );
    let all = run(&[
        "spans", FRAMES, "--during", "paint", "--limit", "0", "--json",
    ]);
    let all: serde_json::Value = serde_json::from_str(&all.out).unwrap();
    assert_eq!(all["occurrences"]["total"], 120);
    assert_eq!(all["occurrences"]["rows"].as_array().unwrap().len(), 120);
}

#[test]
fn reports_in_markdown() {
    golden(
        "report-cpu.md",
        &["report", "cpu.pprof", "--limit", "6"],
        b"",
    );
    golden(
        "report-mutex-block.md",
        &[
            "report",
            "mutex.pprof",
            "block.pprof",
            "--limit",
            "4",
            "--sort",
            "weight",
        ],
        b"",
    );
    golden(
        "report-perf.md",
        &["report", "-", "--range", "1ms..", "--focus", "main"],
        PERF.as_bytes(),
    );
    golden(
        "report-empty.md",
        &["report", "-", "--focus", "nothing"],
        PERF.as_bytes(),
    );
}

#[test]
fn folded_stacks_go_out_and_come_back_in() {
    golden("folded-mutex.txt", &["folded", "mutex.pprof"], b"");
    let folded = run(&["folded", "cpu.pprof"]).out;
    let direct = run(&["top", "cpu.pprof", "--json", "--limit", "0"]).out;
    let again = run_with(
        &["top", "-", "--json", "--limit", "0", "--format", "folded"],
        folded.as_bytes(),
    )
    .out;
    let rows = |text: &str| -> Vec<(String, u64, u64)> {
        let value: serde_json::Value = serde_json::from_str(text).unwrap();
        value["functions"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap().to_owned(),
                    row["own"].as_u64().unwrap(),
                    row["total"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(rows(&direct).len(), 47);
    assert_eq!(rows(&direct), rows(&again));
}

#[test]
fn folded_root_hash_preserves_stack_weights() {
    let cases = [
        ("#render", true, "�render;paint 3\nmain 2\n"),
        ("#render", false, "�render;paint 3\n"),
        ("  #render", true, "�render;paint 3\nmain 2\n"),
        ("\u{2003}#render", true, "�render;paint 3\nmain 2\n"),
        ("#", true, "�;paint 3\nmain 2\n"),
        ("render", true, "render;paint 3\nmain 2\n"),
    ];
    let weight = |ran: Ran| {
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let answer: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        answer["selection"]["weight"].as_u64().unwrap()
    };
    for (root, mixed, expected) in cases {
        let (samples, weights, total) = if mixed {
            (vec![vec![0, 1], vec![2]], vec![3, 2], 5)
        } else {
            (vec![vec![0, 1]], vec![3], 3)
        };
        let input = serde_json::json!({
            "shared": {"frames": [{"name": root}, {"name": "paint"}, {"name": "main"}]},
            "profiles": [{"type": "sampled", "name": "rendering", "unit": "none",
                "startValue": 0, "endValue": total, "samples": samples, "weights": weights}]
        })
        .to_string();
        let top = [
            "top",
            "-",
            "--format",
            "speedscope",
            "--json",
            "--limit",
            "0",
        ];
        assert_eq!(weight(run_with(&top, input.as_bytes())), total);
        let folded = run_with(&["folded", "-", "--format", "speedscope"], input.as_bytes());
        assert_eq!((folded.status, folded.err.as_str()), (0, ""));
        assert_eq!(folded.out, expected, "{root:?}");
        let top = ["top", "-", "--format", "folded", "--json", "--limit", "0"];
        assert_eq!(weight(run_with(&top, folded.out.as_bytes())), total);
    }

    // A one-frame stack also survives, and already-lossy normalization
    // can combine two literal names without losing either stack's weight.
    let input = serde_json::json!({
        "shared": {"frames": [{"name": "#"}, {"name": "�"}]},
        "profiles": [{"type": "sampled", "name": "rendering", "unit": "none",
            "startValue": 0, "endValue": 5, "samples": [[0], [1]], "weights": [3, 2]}]
    })
    .to_string();
    let folded = run_with(&["folded", "-", "--format", "speedscope"], input.as_bytes());
    assert_eq!((folded.status, folded.err.as_str()), (0, ""));
    assert_eq!(folded.out, "� 3\n� 2\n");
    let top = ["top", "-", "--format", "folded", "--json", "--limit", "0"];
    let merged = run_with(&top, folded.out.as_bytes());
    assert_eq!((merged.status, merged.err.as_str()), (0, ""));
    let answer: serde_json::Value = serde_json::from_str(&merged.out).unwrap();
    assert_eq!(answer["selection"]["weight"], 5);
    let rows = answer["functions"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "�");
    assert_eq!(rows[0]["own"], 5);

    // The reader still interprets '#' at the start of a trimmed line as a
    // comment, even without a space. A '#' in a later frame is literal.
    let comments =
        b"# comment 12\n#no-space;name 99\n  # indented comment\nmain;#render 3\nmain 2\n";
    let folded = run_with(&["folded", "-", "--format", "folded"], comments);
    assert_eq!((folded.status, folded.err.as_str()), (0, ""));
    assert_eq!(folded.out, "main 2\nmain;#render 3\n");
    let top = ["top", "-", "--format", "folded", "--json", "--limit", "0"];
    assert_eq!(weight(run_with(&top, folded.out.as_bytes())), 5);
}

#[test]
fn folded_root_bom_preserves_stack_weights() {
    let cases = [
        ("\u{FEFF}#render", "�#render"),
        ("\u{FEFF} #render", "� #render"),
        ("\u{FEFF}\u{FEFF}#render", "�\u{FEFF}#render"),
        ("\u{FEFF}render", "�render"),
    ];
    for (root, normalized) in cases {
        for first in [true, false] {
            let (samples, weights) = if first {
                (vec![vec![0, 1], vec![2]], vec![3, 2])
            } else {
                (vec![vec![2], vec![0, 1]], vec![2, 3])
            };
            let input = serde_json::json!({
                "shared": {"frames": [{"name": root}, {"name": "paint"}, {"name": "main"}]},
                "profiles": [{"type": "sampled", "name": "rendering", "unit": "none",
                    "startValue": 0, "endValue": 5, "samples": samples, "weights": weights}]
            })
            .to_string();
            let folded = run_with(&["folded", "-", "--format", "speedscope"], input.as_bytes());
            assert_eq!((folded.status, folded.err.as_str()), (0, ""));
            let expected = if first {
                format!("{normalized};paint 3\nmain 2\n")
            } else {
                format!("main 2\n{normalized};paint 3\n")
            };
            assert_eq!(folded.out, expected, "{root:?}, first={first}");
            let top = ["top", "-", "--format", "folded", "--json", "--limit", "0"];
            let reimport = run_with(&top, folded.out.as_bytes());
            assert_eq!((reimport.status, reimport.err.as_str()), (0, ""));
            let answer: serde_json::Value = serde_json::from_str(&reimport.out).unwrap();
            assert_eq!(answer["selection"]["weight"], 5);
        }
    }
    // An actual input BOM and comment are still skipped. A U+FEFF inside
    // a later frame is a literal name, not a file marker.
    let input = "\u{FEFF}# comment 42\nmain;\u{FEFF}#paint 3\nmain 2\n";
    let folded = run_with(&["folded", "-", "--format", "folded"], input.as_bytes());
    assert_eq!((folded.status, folded.err.as_str()), (0, ""));
    assert_eq!(folded.out, "main 2\nmain;\u{FEFF}#paint 3\n");
}

#[test]
fn folded_streams_exactly_and_validates_before_output() {
    let mut input = String::new();
    for i in 0..4096 {
        writeln!(input, "root;leaf{i:04} {}", 1 + i % 19).unwrap();
    }
    let args = ["folded", "-", "--format", "folded"];
    let ran = run_with(&args, input.as_bytes());
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    assert_eq!(ran.out, input);

    let empty = run_with(
        &["folded", "-", "--format", "folded", "--focus", "absent"],
        input.as_bytes(),
    );
    assert_eq!(
        (empty.status, empty.out.as_str(), empty.err.as_str()),
        (0, "", "")
    );

    let refused = run_with(
        &["folded", "-", "--format", "folded", "--track", "99"],
        input.as_bytes(),
    );
    assert_eq!(refused.status, 1);
    assert!(refused.out.is_empty() && !refused.err.is_empty());

    input.push_str("not a valid stack\n");
    let malformed = run_with(&args, input.as_bytes());
    assert_eq!(malformed.status, 1);
    assert!(malformed.out.is_empty() && !malformed.err.is_empty());
}

#[cfg(unix)]
#[test]
fn folded_closed_pipe_is_success() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../import/tests/fixtures/pprof");
    let (read, write) = std::io::pipe().unwrap();
    drop(read);
    let result = Command::new(env!("CARGO_BIN_EXE_ev-profiler"))
        .args(["folded", "cpu.pprof"])
        .current_dir(fixtures)
        .stdout(write)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stderr, [] as [u8; 0]);
}

#[cfg(target_os = "linux")]
#[test]
fn folded_output_failure_is_not_success() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../import/tests/fixtures/pprof");
    // This recording's output fits in a BufWriter; flushing it must still
    // report failure rather than silently succeeding.
    let result = Command::new(env!("CARGO_BIN_EXE_ev-profiler"))
        .args(["folded", "block.pprof"])
        .current_dir(fixtures)
        .stdout(
            std::fs::File::options()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(
        String::from_utf8(result.stderr)
            .unwrap()
            .starts_with("ev-profiler: cannot write the answer (")
    );
}

#[test]
fn a_clocked_recording_from_standard_input() {
    golden("summary-perf.txt", &["-"], PERF.as_bytes());
    golden("summary-perf.json", &["-", "--json"], PERF.as_bytes());
    golden(
        "top-perf-range.txt",
        &[
            "top", "-", "--track", "all", "--range", "1ms..", "--ignore", "parse",
        ],
        PERF.as_bytes(),
    );
    golden(
        "tree-perf.txt",
        &["tree", "--track=1,2", "-", "--min", "0"],
        PERF.as_bytes(),
    );
    golden(
        "summary-empty.txt",
        &["-", "--focus", "nothing"],
        PERF.as_bytes(),
    );
}

/// A lock that is waited for in two ways, a callback from libc, a stack
/// of the kernel alone and a function that runs.
const WAITS: &str = "\
app 10/10 [000] 5.000000000: 1 cpu-clock:
    1 futex_do_wait ([kernel.kallsyms])
    2 do_futex ([kernel.kallsyms])
    3 pthread_mutex_lock (/lib/libc.so.6)
    4 take (/bin/app)
    5 request (/bin/app)
    6 main (/bin/app)

app 10/10 [000] 5.001000000: 1 cpu-clock:
    1 futex_do_wait ([kernel.kallsyms])
    7 syscall (/lib/libc.so.6)
    4 take (/bin/app)
    5 request (/bin/app)
    6 main (/bin/app)

app 10/10 [000] 5.002000000: 1 cpu-clock:
    8 compare (/bin/app)
    9 qsort (/lib/libc.so.6)
    5 request (/bin/app)
    6 main (/bin/app)

app 10/10 [000] 5.003000000: 1 cpu-clock:
    a idle ([kernel.kallsyms])

app 10/10 [000] 5.004000000: 1 cpu-clock:
    4 take (/bin/app)
    5 request (/bin/app)
    6 main (/bin/app)

";

const SKIP: [&str; 4] = ["--skip", "[kernel", "--skip", "libc.so"];

fn waits(args: &[&str], skip: &[&str]) -> Ran {
    let ran = run_with(&[args, skip].concat(), WAITS.as_bytes());
    assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
    ran
}

#[test]
fn skipped_frames_are_left_out_of_every_answer() {
    for (name, args) in [
        ("top-skip.txt", &["top", "-"][..]),
        ("top-skip.json", &["top", "-", "--json"]),
        ("tree-skip.txt", &["tree", "-"]),
        ("stacks-skip.txt", &["stacks", "-"]),
        ("report-skip.md", &["report", "-"]),
    ] {
        golden(name, &[args, &SKIP].concat(), WAITS.as_bytes());
    }
    assert_eq!(
        waits(&["folded", "-"], &SKIP).out,
        "main;request;take 3\nmain;request;compare 1\n[skipped] 1\n"
    );
    for args in [
        &["top", "-", "--by", "module"][..],
        &["top", "-", "--by", "line"],
        &["callers", "-"],
    ] {
        let out = waits(args, &SKIP).out;
        // below the recording, its tracks and the selection.
        let rows = out.splitn(4, "\n\n").last().unwrap();
        for name in ["kernel", "libc", "futex", "qsort", "idle"] {
            assert!(!rows.contains(name), "{args:?} {out}");
        }
    }
}

#[test]
fn groups_name_the_stacks_that_were_skipped_as_a_whole() {
    for by in [
        "module",
        "file",
        "line",
        "observed-line",
        "origin",
        "inline",
    ] {
        let out = waits(&["top", "-", "--by", by], &SKIP).out;
        let rows = out.splitn(4, "\n\n").last().unwrap();
        let skipped: Vec<_> = rows
            .lines()
            .filter(|line| line.ends_with("  [skipped]"))
            .collect();
        assert_eq!(skipped.len(), 1, "{by} {out}");
        assert!(skipped[0].trim_start().starts_with("1  20.00%"), "{out}");
        // the evidence adds up to the selection.
        let evidence = match by {
            "line" | "observed-line" => "0 observed, 0 symbol metadata, 4 unknown, 1 skipped\n",
            "inline" => "stacks containing unknown: 4; skipped: 1.\n",
            _ => "",
        };
        assert!(rows.contains(evidence), "{by} {out}");
    }
    let by_module = waits(&["top", "-", "--by", "module"], &SKIP).out;
    assert!(!by_module.contains("(unknown)"), "{by_module}");
}

/// A call on line 7 and what was called on line 17.
const CALL: &str = "\
Call graph:
  12 Thread_1
    12 caller (in app) + 1 app.rs:7
      8 work (in app) + 1 app.rs:17
";

#[test]
fn evidence_says_what_was_moved_to_the_line_of_a_call() {
    let ask = |args: &[&str]| {
        let ran = run_with(args, CALL.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
        ran.out
    };
    for (by, evidence, note) in [
        (
            "line",
            "source_line_evidence",
            "Moved by --skip: 8 (66.67%) of this own cost. It counts with the line evidence of \
             the caller, if any, not with that of the innermost frame recorded.\n",
        ),
        (
            "observed-line",
            "source_line_evidence",
            "Moved by --skip: 8 (66.67%) of this own cost. It counts with the line evidence of \
             the caller, if any, not with that of the innermost frame recorded.\n",
        ),
        (
            "inline",
            "inline_evidence",
            "Moved by --skip: 8 (66.67%) of this own cost. It counts with the inline evidence \
             of the caller, if any, not with that of the innermost frame recorded.\n",
        ),
    ] {
        let skip = ["top", "-", "--by", by, "--skip", "function:work"];
        let out = ask(&skip);
        assert!(out.contains(note), "{out}");
        let json = |args: &[&str]| -> serde_json::Value {
            serde_json::from_str(&ask(&[args, &["--json"]].concat())).unwrap()
        };
        assert_eq!(json(&skip)["groups"][evidence]["moved"], 8, "{by}");
        // nothing was moved: nothing is said.
        assert!(!ask(&skip[..4]).contains("Moved"), "{by}");
        assert!(json(&skip[..4])["groups"][evidence].get("moved").is_none());
        // what has nowhere to go is not moved to a line.
        let all = ["top", "-", "--by", by, "--skip", "app"];
        assert!(!ask(&all).contains("Moved"), "{by}");
        assert_eq!(json(&all)["groups"][evidence]["skipped"], 12);
    }
}

#[test]
fn moved_cost_is_not_said_to_have_a_line_that_the_caller_lacks() {
    let bare = "main;take;futex 5\nmain 1\n";
    // the line of `caller` is the one of its definition.
    let defined = r#"{"$schema":"https://www.speedscope.app/file-format-schema.json",
        "shared":{"frames":[{"name":"caller","file":"app.js","line":1},{"name":"futex"}]},
        "profiles":[{"type":"sampled","name":"t","unit":"none","startValue":0,"endValue":6,
        "samples":[[0,1],[0]],"weights":[5,1]}]}"#;
    for (input, by, line, evidence) in [
        (
            bare,
            "line",
            "(unknown)",
            "0 observed, 0 symbol metadata, 6",
        ),
        (
            bare,
            "observed-line",
            "(unknown)",
            "0 observed, 0 symbol metadata, 6",
        ),
        (
            defined,
            "line",
            "app.js:1",
            "0 observed, 6 symbol metadata, 0",
        ),
        (
            defined,
            "observed-line",
            "(unknown)",
            "0 observed, 6 symbol metadata, 0",
        ),
    ] {
        let args = ["top", "-", "--by", by, "--skip", "function:futex"];
        let ran = run_with(&args, input.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{by}");
        let expected = format!(
            "  {line}\nOwn source-line evidence: {evidence} unknown\n\
             Moved by --skip: 5 (83.33%) of this own cost. It counts with the line evidence of \
             the caller, if any, not with that of the innermost frame recorded.\n"
        );
        assert!(ran.out.contains(&expected), "{by}: {}", ran.out);
    }
}

#[test]
fn a_comparison_of_observed_lines_says_what_was_moved() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let (before, after) = (dir.join("call-a.txt"), dir.join("call-b.txt"));
    std::fs::write(&before, CALL).unwrap();
    std::fs::write(&after, CALL.replace("8 work", "3 work")).unwrap();
    let (before, after) = (before.to_str().unwrap(), after.to_str().unwrap());
    let files = [before, after, "--by", "observed-line"];
    let skip = ["--skip", "function:work"];
    let note = "Moved by --skip: 8 (66.67%) before, 3 (25.00%) after. It counts with the line \
                evidence of the caller, if any, not with that of the innermost frame recorded.\n";
    for command in ["diff", "report"] {
        let ran = run(&[&[command][..], &files, &skip].concat());
        assert!(ran.out.contains(note), "{} {}", ran.out, ran.err);
        let ran = run(&[&[command][..], &files].concat());
        assert!(!ran.out.contains("Moved"), "{}", ran.out);
    }
    let json = |more: &[&str]| -> serde_json::Value {
        let ran = run(&[&["diff", "--json"][..], &files, more].concat());
        serde_json::from_str(&ran.out).unwrap()
    };
    assert_eq!(
        json(&skip)["diff"]["moved"],
        serde_json::json!({"before": 8, "after": 3})
    );
    assert!(json(&[])["diff"].get("moved").is_none());
}

/// A recorded function that has the name of the made-up one.
const NAMESAKE: &str = "main;hide 7\n[skipped] 3\nhide 5\n";

/// The weight of each row named `[skipped]` and what its `skipped` says.
fn skipped_rows(rows: &serde_json::Value, weight: &str) -> Vec<(u64, Option<bool>)> {
    let rows = rows.as_array().unwrap().iter();
    rows.filter(|row| row["name"] == "[skipped]" || row["frames"][0]["name"] == "[skipped]")
        .map(|row| {
            let named = row.get("frames").map_or(row, |frames| &frames[0]);
            let mark = named.get("skipped").map(|mark| mark.as_bool().unwrap());
            (row.pointer(weight).unwrap().as_u64().unwrap(), mark)
        })
        .collect()
}

#[test]
fn json_tells_skipped_stacks_from_a_function_of_that_name() {
    let skip = ["--skip", "function:hide", "--json"];
    let ask = |args: &[&str], input: &str| -> serde_json::Value {
        let ran = run_with(args, input.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""), "{args:?}");
        serde_json::from_str(&ran.out).unwrap()
    };
    for (command, rows) in [
        ("top", "/functions/rows"),
        ("tree", "/tree/rows"),
        ("stacks", "/stacks/rows"),
    ] {
        let out = ask(&[&[command, "-"][..], &skip].concat(), NAMESAKE);
        let rows = skipped_rows(out.pointer(rows).unwrap(), "/own");
        assert_eq!(rows, [(5, Some(true)), (3, None)], "{command}");
    }
    for by in [
        "module",
        "file",
        "origin",
        "line",
        "observed-line",
        "inline",
    ] {
        let out = ask(&[&["top", "-", "--by", by][..], &skip].concat(), NAMESAKE);
        let rows = skipped_rows(&out["groups"]["rows"], "/own");
        assert_eq!(rows, [(5, Some(true))], "{by}");
    }

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let before = dir.join("namesake.folded");
    std::fs::write(&before, NAMESAKE).unwrap();
    // every share is another one: a row that did not change is not listed.
    let after = "main;hide 7\n[skipped] 6\nhide 9\n";
    let before = before.to_str().unwrap();
    let out = ask(&[&["diff", before, "-"][..], &skip].concat(), after);
    let mut rows = skipped_rows(&out["diff"]["rows"], "/after/own");
    rows.sort_unstable();
    assert_eq!(rows, [(6, None), (9, Some(true))]);
    for by in ["module", "file", "origin", "observed-line"] {
        let args = [&["diff", before, "-", "--by", by][..], &skip].concat();
        let rows = skipped_rows(&ask(&args, after)["diff"]["rows"], "/after/own");
        assert_eq!(rows, [(9, Some(true))], "{by}");
    }
}

#[test]
fn folded_stacks_do_not_keep_what_was_skipped_apart() {
    let folded = run_with(
        &["folded", "-", "--skip", "function:hide"],
        NAMESAKE.as_bytes(),
    );
    assert_eq!((folded.status, folded.err.as_str()), (0, ""));
    let top = |more: &[&str]| -> serde_json::Value {
        let ran = run_with(
            &[&["top", "-", "--format", "folded", "--json"][..], more].concat(),
            folded.out.as_bytes(),
        );
        serde_json::from_str(&ran.out).unwrap()
    };
    // the name is all that the format has: both are one function now,
    // which was recorded as far as the file says.
    let read = top(&[]);
    assert_eq!(read["selection"]["weight"], 15);
    assert_eq!(
        skipped_rows(&read["functions"]["rows"], "/own"),
        [(8, None)]
    );
    // so what is skipped next stays apart from it.
    let again = top(&["--skip", "function:main"]);
    assert_eq!(
        skipped_rows(&again["functions"]["rows"], "/own"),
        [(8, None), (7, Some(true))]
    );
}

#[test]
fn a_function_is_not_looked_for_in_the_name_of_skipped_stacks() {
    let top = waits(&["top", "-", "--function", "k"], &SKIP).out;
    assert!(
        top.contains("\nFunctions named \"k\" by own cost (1 of 1; own cost of all 3, 60.00%)\n"),
        "{top}"
    );
    for cost in ["own", "total"] {
        let callers = waits(&["callers", "-", "--function", "k", "--cost", cost], &SKIP);
        assert!(callers.out.contains("take"), "{}", callers.out);
        assert!(!callers.out.contains("[skipped]"), "{}", callers.out);
    }
    // without a name to look for every function starts a chain.
    let all = waits(&["callers", "-"], &SKIP).out;
    assert!(all.contains("[skipped]"), "{all}");
}

#[test]
fn a_skip_is_a_module_or_with_a_prefix_a_function() {
    // `take` is a function and no module.
    let folded = |skip: &[&str]| waits(&["folded", "-"], skip).out;
    assert_eq!(folded(&["--skip", "take"]), folded(&[]));
    assert!(
        waits(&["top", "-"], &["--skip", "take"])
            .out
            .contains("\nSkip: module \"take\": 0 functions left out of the stacks; ")
    );
    let out = folded(&["--skip=function:futex", "--skip=function:qsort"]);
    assert_eq!(
        out,
        "main;request;take 1\nmain;request;take;pthread_mutex_lock 1\n\
         main;request;take;syscall 1\nmain;request;compare 1\nidle 1\n"
    );
    for (args, message) in [
        (
            &["top", "-", "--skip", ""][..],
            "--skip needs text to look for",
        ),
        (
            &["top", "-", "--skip", "function:"],
            "--skip needs text to look for",
        ),
        (&["marks", "-", "--skip", "a"], "marks does not take --skip"),
        (
            &["spans", "-", "--skip", "a"],
            "spans lists the names of every span: --skip needs --during NAME",
        ),
    ] {
        let ran = run(args);
        assert_eq!(ran.status, 2, "{args:?}");
        assert!(ran.err.contains(message), "{args:?} {}", ran.err);
    }
}

#[test]
fn a_filter_sees_the_frames_that_are_skipped() {
    let skip = ["--skip", "[kernel", "--skip", "libc.so"];
    let focused = waits(&["folded", "-", "--focus", "futex"], &skip);
    assert_eq!(focused.out, "main;request;take 2\n");
    let ignored = waits(&["folded", "-", "--ignore", "qsort"], &skip);
    assert_eq!(ignored.out, "main;request;take 3\n[skipped] 1\n");
}

#[test]
fn both_sides_of_a_comparison_skip_the_same_frames() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let (before, after) = (dir.join("skip-a.perf"), dir.join("skip-b.perf"));
    std::fs::write(&before, WAITS).unwrap();
    // the lock is waited for elsewhere, and in another way.
    std::fs::write(
        &after,
        WAITS.replace("    4 take (/bin/app)\n    5", "    5"),
    )
    .unwrap();
    let (before, after) = (before.to_str().unwrap(), after.to_str().unwrap());
    for by in ["function", "module", "file", "observed-line"] {
        let ran = run(&[&["diff", before, after, "--json", "--by", by][..], &SKIP].concat());
        assert_eq!(ran.status, 0, "{}", ran.err);
        let value: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        for side in ["before", "after"] {
            assert_eq!(value[side]["selection"]["weight"], 5);
            assert_eq!(value[side]["selection"]["skip"]["functions"], 6);
        }
        let rows = value["diff"]["rows"].as_array().unwrap();
        let rows: Vec<_> = rows
            .iter()
            .map(|row| {
                let own = |side: &str| row[side]["own"].as_u64().unwrap();
                (row["name"].as_str().unwrap(), own("before"), own("after"))
            })
            .collect();
        let expected: &[_] = match by {
            "function" => &[("request", 0, 3), ("take", 3, 0)],
            _ => &[],
        };
        assert_eq!(rows, expected, "{by}");
    }
}

#[test]
fn record_needs_a_directory_and_one_target() {
    for args in [
        &["record"][..],
        &["record", "dir"],
        &["record", "dir", "program"],
        &["record", "dir", "--"],
        &["record", "--", "program"],
        &["record", "dir", "--", ""],
        &["record", "dir", "other", "--", "program"],
        &["record", "dir", "--attach", "7", "--", "program"],
        &["record", "dir", "--attach", "0"],
        &["record", "dir", "--attach", "program"],
        &["record", "dir", "--time-limit", "0", "--", "program"],
        &["record", "dir", "--time-limit", "soon", "--", "program"],
        &["record", "dir", "--time-limit"],
        &["record", "dir", "--json", "--", "program"],
    ] {
        let ran = run(args);
        assert_eq!(ran.status, 2, "{args:?}");
        assert!(ran.err.ends_with("Try: ev-profiler help\n"), "{}", ran.err);
    }
    assert_eq!(
        run(&["record", "dir", "--json", "--", "program"]).err,
        "ev-profiler: record does not take --json. expected record DIR [--time-limit TIME] [--template NAME] [--instrument NAME] \
         -- PROGRAM [ARG...] or record DIR [--time-limit TIME] [--template NAME] [--instrument NAME] [--device ID] --attach PID\n\
         Try: ev-profiler help\n"
    );
    assert_eq!(run(&["record", "--help"]).out, run(&["help"]).out);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn recorder_options_on_non_macos_are_rejected_before_capture() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("no-recorder-option-{}", std::process::id()));
    assert!(!dir.exists());
    for flag in ["--template", "--instrument", "--device"] {
        let ran = run(&[
            "record",
            dir.to_str().unwrap(),
            flag,
            "Time Profiler",
            "--attach",
            "42",
        ]);
        assert_eq!(ran.status, 2);
        assert!(
            ran.err
                .contains(&format!("record {flag} is supported only on macOS"))
        );
        assert!(!dir.exists());
    }
}

#[test]
fn the_directory_of_a_recording_is_read_as_the_export_in_it() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("recorded");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("perf.data")).unwrap();
    std::fs::write(dir.join("samples.perf"), PERF).unwrap();
    let path = dir.to_str().unwrap();
    let from_dir = run(&["top", path, "--track", "all"]);
    assert_eq!((from_dir.status, from_dir.err.as_str()), (0, ""));
    // the same answer as for the export itself, under the name given.
    let from_file = run_with(&["top", "-", "--track", "all"], PERF.as_bytes());
    assert_eq!(
        from_dir.out.replacen(path, "stdin", 1),
        from_file.out,
        "{}",
        from_dir.out
    );
    assert!(from_dir.out.starts_with(&format!("{path}: perf-script, ")));
    // it has no runs, as a file has none.
    let ran = run(&["top", path, "--run", "1"]);
    assert_eq!(ran.status, 1);
    assert_eq!(
        ran.err,
        format!("ev-profiler: {path}: run 1 was asked for, but only a .trace bundle has runs\n")
    );
    // and two of them compare.
    let ran = run(&["diff", path, path, "--track", "all"]);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
}

/// A stage for `record`: a script in the place of the system's
/// recorder, which the binary finds as it finds the real one, and
/// what the recorder's capture and export are called.
#[cfg(any(target_os = "macos", target_os = "linux"))]
struct Recorder {
    dir: PathBuf,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Recorder {
    #[cfg(target_os = "macos")]
    const FILES: (&str, &str) = ("recording.trace", "samples.xml");
    #[cfg(target_os = "linux")]
    const FILES: (&str, &str) = ("perf.data", "samples.perf");

    /// `xctrace` in a developer directory, which `xcrun` is asked for.
    /// It records by making a bundle and running the program, and it
    /// exports a time profile that Xcode wrote, without signposts.
    #[cfg(target_os = "macos")]
    const TOOL: (&str, &str) = (
        "usr/bin/xctrace",
        r#"#!/bin/sh
[ "$MODE" = device ] && echo "$1" >> calls
if [ "$1" = record ]; then
    [ "$MODE" = refused ] && { echo 'not allowed' >&2; exit 21; }
    if [ "$MODE" = device ]; then
        printf '%s\n' "$@" > argv
        for arg in "$@"; do
            [ "$arg" = "unknown device" ] && { echo 'no such device' >&2; exit 21; }
        done
    fi
    while [ "$1" != --output ]; do shift; done
    mkdir "$2"
    [ "$MODE" = device ] && exit 0
    [ "$MODE" = waits ] && {
        trap 'echo INT >> signals; stop=1' INT
        echo $$ > started.new && mv started.new started
        while [ -z "$stop" ]; do sleep 0.05; done
        exit 54
    }
    while [ "$1" != -- ]; do shift; done
    shift
    "$@"
    [ "$MODE" = stopped ] && exit 54
    exit 0
fi
case "$*" in
    *os-signpost*) echo 'error: the query did not match anything' >&2; exit 10 ;;
esac
[ "$MODE" = damaged ] && { echo 'the document is damaged' >&2; exit 3; }
[ "$MODE" = empty ] && { echo '<trace-query-result></trace-query-result>'; exit 0; }
[ "$MODE" = unreadable ] && { echo '<broken>'; exit 0; }
gunzip -c "$FIXTURES/instruments/workload.time-profile.xml.gz"
"#,
    );

    /// `perf` on the search path. It records by writing a capture and
    /// running the program, and it exports two samples.
    #[cfg(target_os = "linux")]
    const TOOL: (&str, &str) = (
        "perf",
        r#"#!/bin/sh
if [ "$1" = record ]; then
    [ "$MODE" = refused ] && { echo 'not allowed' >&2; exit 21; }
    while [ "$1" != -o ]; do shift; done
    printf raw > "$2"
    [ "$MODE" = waits ] && {
        trap 'echo INT >> signals; stop=1' INT
        echo $$ > started.new && mv started.new started
        while [ -z "$stop" ]; do sleep 0.05; done
        exit 54
    }
    while [ "$1" != -- ]; do shift; done
    shift
    "$@"
    [ "$MODE" = stopped ] && exit 54
    exit 0
fi
[ "$MODE" = damaged ] && { echo 'the document is damaged' >&2; exit 3; }
[ "$MODE" = empty ] && exit 0
[ "$MODE" = unreadable ] && { echo 'one 1/2 1.0: cpu-clock:u: not a frame'; exit 0; }
printf 'one 1/2 [000] 1.0: cpu-clock:u:\n  1 a (/bin/app)\n\ntwo 1/3 [001] 2.0: cpu-clock:u:\n  2 b (/bin/app)\n'
"#,
    );

    /// A stage of its own for each test, by its name.
    fn new(name: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let script = |name: &str, text: &str| {
            let path = dir.join("tools").join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            // written by another process: were it open for writing in
            // this one, a process that another test starts just then
            // would have it open too, and it could not be run.
            let written = Command::new("/bin/sh")
                .args(["-c", r#"printf %s "$2" > "$1""#, "sh"])
                .args([path.as_os_str(), text.as_ref()])
                .status();
            assert!(written.unwrap().success());
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script(Self::TOOL.0, Self::TOOL.1);
        // the system's `xcrun` runs the one of the developer directory.
        script(
            "usr/bin/xcrun",
            "#!/bin/sh\n[ \"$1\" = --find ] && echo \"$DEVELOPER_DIR/usr/bin/$2\"\n",
        );
        Self { dir }
    }

    /// `ev-profiler record NAME ARGS` in the stage, with the stand-in
    /// behaving as `mode` says.
    fn record(&self, name: &str, mode: &str, args: &[&str]) -> std::process::Output {
        self.command(name, mode, args).output().unwrap()
    }

    fn command(&self, name: &str, mode: &str, args: &[&str]) -> Command {
        let tools = self.dir.join("tools");
        let path = format!("{}:/usr/bin:/bin", tools.display());
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../import/tests/fixtures");
        let mut command = Command::new(env!("CARGO_BIN_EXE_ev-profiler"));
        command
            .current_dir(&self.dir)
            .env("MODE", mode)
            .env("FIXTURES", fixtures)
            .args(["record", name])
            .args(args)
            .stdin(Stdio::null());
        if cfg!(target_os = "macos") {
            command.env("DEVELOPER_DIR", tools);
        } else {
            command.env("PATH", path);
        }
        command
    }
}

#[cfg(target_os = "macos")]
#[test]
fn record_device_is_one_attach_argument_without_host_fallback() {
    let stage = Recorder::new("simulator-attach");
    let calls = stage.dir.join("calls");
    let refused = stage.record(
        "missing",
        "device",
        &["--attach", "42", "--device=unknown device"],
    );
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("no such device"));
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "record\n");
    assert!(!stage.dir.join("missing").exists());

    let ran = stage.record(
        "capture",
        "device",
        &[
            "--device",
            "iPhone Simulator",
            "--template",
            "Blank",
            "--instrument",
            "Time Profiler",
            "--attach",
            "42",
        ],
    );
    assert!(ran.status.success(), "{ran:?}");
    let capture = stage.dir.join("capture");
    assert!(capture.join("samples.xml").is_file());
    let argv = std::fs::read_to_string(stage.dir.join("argv")).unwrap();
    assert_eq!(
        argv.lines().collect::<Vec<_>>(),
        [
            "record",
            "--quiet",
            "--template",
            "Blank",
            "--instrument",
            "Time Profiler",
            "--device",
            "iPhone Simulator",
            "--output",
            capture.join("recording.trace").to_str().unwrap(),
            "--attach",
            "42",
        ]
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn record_told_to_stop_by_a_signal_of_its_own_stops_the_recorder_and_exports() {
    // a supervisor, a script or `kill` signals this process alone: the
    // recorder has to be told, or it would record on with nobody left
    // to export what it saves.
    for signal in ["-INT", "-TERM"] {
        let stage = Recorder::new(&format!("recorder{signal}"));
        let (raw, export) = Recorder::FILES;
        let mut child = stage
            .command("out", "waits", &["--", "/bin/sh", "-c", "true"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        while !stage.dir.join("started").exists() {
            assert!(child.try_wait().unwrap().is_none(), "ended before it began");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let sent = Command::new("kill")
            .args([signal, &child.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
        // a recorder that is not told would wait for ever, and this
        // test with it.
        let told = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if told.elapsed() > std::time::Duration::from_secs(30) {
                let recorder = std::fs::read_to_string(stage.dir.join("started")).unwrap();
                let _ = Command::new("kill").arg(recorder.trim()).status();
                let _ = child.kill();
                panic!("{signal}: the recorder was not told to stop");
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let ran = child.wait_with_output().unwrap();
        let err = String::from_utf8(ran.stderr).unwrap();
        assert_eq!(ran.status.code(), Some(0), "{signal}: {err}");
        assert!(
            err.starts_with(
                "ev-profiler: the program failed or was stopped \
                 (the recorder ended with exit status: 54). "
            ),
            "{err}"
        );
        let dir = stage.dir.join("out");
        assert!(dir.join(raw).exists() && dir.join(export).is_file());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        // whatever the signal was, the recorder is interrupted, once.
        assert_eq!(
            std::fs::read_to_string(stage.dir.join("signals")).unwrap(),
            "INT\n"
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn record_names_the_time_limit_that_may_have_ended_it() {
    let stage = Recorder::new("limited");
    let args = ["--time-limit", "9s", "--", "/bin/sh", "-c", "exit 3"];
    let ran = stage.record("limited", "stopped", &args);
    let err = String::from_utf8(ran.stderr).unwrap();
    assert!(
        err.starts_with("ev-profiler: the time limit was reached, or the program failed"),
        "{err}"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn record_keeps_the_capture_and_the_export_and_says_what_it_recorded() {
    let stage = Recorder::new("recorder");
    let (raw, export) = Recorder::FILES;
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    let launch = [
        "--",
        "/bin/sh",
        "-c",
        "echo \"$0 $1\"; exit 3",
        "a b",
        "$HOME",
    ];

    // standard output is the program's, and its arguments are its own.
    let ran = stage.record("first", "", &launch);
    let err = text(ran.stderr);
    assert_eq!(ran.status.code(), Some(0), "{err}");
    assert_eq!(text(ran.stdout), "a b $HOME\n");
    let dir = stage.dir.join("first");
    // as the directory was given.
    let place = "first";
    let samples = err
        .strip_prefix("ev-profiler: ")
        .and_then(|rest| {
            rest.strip_suffix(&format!(
                " samples on all tracks in {place} (the capture is {place}/{raw})\n"
            ))
        })
        .unwrap_or_else(|| panic!("{err}"));
    assert!(samples.parse::<u32>().unwrap() > 1, "{err}");
    assert!(dir.join(raw).exists() && dir.join(export).is_file());
    // the directory is then a recording to read.
    let read = run(&["top", dir.to_str().unwrap(), "--track", "all"]);
    assert_eq!((read.status, read.err.as_str()), (0, ""));
    assert!(
        read.out.contains(&format!("{samples} samples")),
        "{}",
        read.out
    );

    // a recorder that was stopped, or whose program failed, recorded.
    let ran = stage.record("stopped", "stopped", &launch);
    let err = text(ran.stderr);
    assert_eq!(ran.status.code(), Some(0), "{err}");
    assert!(
        err.starts_with(
            "ev-profiler: the program failed or was stopped \
             (the recorder ended with exit status: 54). \
             What was recorded until then is kept.\nev-profiler: "
        ),
        "{err}"
    );
    assert!(stage.dir.join("stopped").join(export).is_file());

    // a directory that exists is left as it is.
    let ran = stage.record("first", "", &launch);
    assert_eq!(ran.status.code(), Some(1));
    assert_eq!(ran.stdout, b"");
    let err = text(ran.stderr);
    assert!(
        err.starts_with(&format!(
            "ev-profiler: {place}: cannot make a new directory for the recording ("
        )) && !err.contains("capture"),
        "{err}"
    );
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn record_leaves_only_what_was_captured_when_it_fails() {
    let stage = Recorder::new("recorder-fails");
    let (raw, _) = Recorder::FILES;
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    let launch = ["--", "/bin/sh", "-c", "exit 3"];

    // nothing was captured: nothing stays, and the command can be
    // given again.
    for (mode, args, reason) in [
        ("refused", &launch[..], "left no capture (exit status: 21)"),
        (
            "",
            &["--", "/nonexistent/program"][..],
            "the program to record was not found as a file that can be run",
        ),
    ] {
        let ran = stage.record("none", mode, args);
        let err = text(ran.stderr);
        assert_eq!(ran.status.code(), Some(1), "{err}");
        assert!(err.contains(reason), "{err}");
        assert!(!stage.dir.join("none").exists());
    }

    // the export fails or holds nothing: the capture stays, without
    // an export that would read as a recording.
    for (mode, reason) in [
        ("damaged", "the document is damaged"),
        // each recorder has its own words for these.
        ("empty", ""),
        ("unreadable", ""),
    ] {
        let ran = stage.record(mode, mode, &launch);
        let err = text(ran.stderr);
        assert_eq!(ran.status.code(), Some(1), "{err}");
        let dir = stage.dir.join(mode);
        assert!(
            err.contains(reason)
                && err.ends_with(&format!(". The capture stays in {mode}/{raw}\n")),
            "{err}"
        );
        assert!(dir.join(raw).exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "{mode}");
        // such a directory is not read as a bundle of its own, and
        // says what there is in it.
        let path = dir.to_str().unwrap();
        let read = run(&["top", path]);
        assert_eq!(read.status, 1);
        let what = if cfg!(target_os = "macos") {
            format!("Its capture can be read: {path}/{raw}\n")
        } else {
            format!("Export its capture, {path}/{raw}, with: perf script --ns -i perf.data")
        };
        assert!(
            read.err.starts_with(&format!(
                "ev-profiler: {path}: the recording was not exported. {what}"
            )),
            "{}",
            read.err
        );
    }
}

#[test]
fn help_version_and_formats() {
    // the whole text is pinned: a rename in the code once reached it.
    golden("help.txt", &["--help"], b"");
    let help = run(&["--help"]);
    assert_eq!(run(&["help"]).out, help.out);
    assert_eq!(run(&["top", "cpu.pprof", "-h"]).out, help.out);
    // every option the parser knows is in the help.
    for option in [
        "format",
        "track",
        "range",
        "focus",
        "ignore",
        "skip",
        "json",
        "limit",
        "sort",
        "min",
        "depth",
        "function",
        "before-track",
        "before-range",
        "alias",
        "help",
        "version",
    ] {
        assert!(help.out.contains(&format!("--{option}")), "{option}");
    }
    let version = run(&["--version"]);
    assert_eq!(
        version.out,
        format!("ev-profiler {}\n", env!("CARGO_PKG_VERSION"))
    );
    golden("formats.txt", &["formats"], b"");
    golden("formats.json", &["formats", "--json"], b"");
}

#[test]
fn failures_say_one_line_and_print_nothing() {
    for (args, status, message) in [
        (
            &["top"][..],
            2,
            "ev-profiler: top needs a file\nTry: ev-profiler help\n",
        ),
        (
            &["cpu.pprof", "--wat"],
            2,
            "ev-profiler: unknown option --wat\nTry: ev-profiler help\n",
        ),
        (
            &["missing.pprof"],
            1,
            "ev-profiler: missing.pprof: cannot read the recording (No such file or directory (os error 2))\n",
        ),
        (
            &["cpu.pprof", "--track", "3"],
            1,
            "ev-profiler: cpu.pprof: there is no track 3: the recording has tracks 1 to 2\n",
        ),
        (
            &["cpu.pprof", "--track", "1,2"],
            1,
            "ev-profiler: cpu.pprof: tracks 1 and 2 differ in kind, unit or event and cannot be added\n",
        ),
        (
            &["cpu.pprof", "--range", "1..2"],
            1,
            "ev-profiler: cpu.pprof: a range needs a clock. No track of this recording has timestamps\n",
        ),
        (
            &["cpu.pprof", "--format", "folded"],
            1,
            "ev-profiler: cpu.pprof: folded is a text format, and the recording is not text in UTF-8\n",
        ),
        (
            &["top", ".", "--format", "pprof"],
            1,
            "ev-profiler: .: a directory is read as an Instruments .trace bundle, not as pprof\n",
        ),
        (
            &["diff", "cpu.pprof", "block.pprof"],
            1,
            "ev-profiler: the selections count different events: cpu before, delay after\n",
        ),
        (
            &["diff", "cpu.pprof", "cpu.pprof", "--alias", "nope=workload"],
            1,
            "ev-profiler: no function is in module nope\n",
        ),
    ] {
        let ran = run(args);
        assert_eq!(
            (ran.status, ran.out.as_str(), ran.err.as_str()),
            (status, "", message),
            "{args:?}"
        );
    }
    let ran = run_with(&["-", "--range", "9s.."], PERF.as_bytes());
    assert_eq!(
        (ran.status, ran.err.as_str()),
        (
            1,
            "ev-profiler: stdin: the range is outside the recording, which is 3000001 ns long\n"
        )
    );
    let ran = run_with(&["-"], b"not a profile");
    assert_eq!(ran.status, 1);
    assert!(
        ran.err
            .starts_with("ev-profiler: stdin: the recording's format was not recognized.")
    );
    assert_eq!(ran.err.lines().count(), 1);
}

#[test]
fn diff_a_recording_does_not_differ_from_itself() {
    let ran = run(&[
        "diff",
        "cpu.pprof",
        "cpu.pprof",
        "--alias",
        "workload=workload",
    ]);
    assert_eq!(ran.status, 0);
    assert!(
        ran.out
            .ends_with("\nChange in own cost, by share (0 of 0 changed; 47 unchanged)\n"),
        "{}",
        ran.out
    );
}

const FRAME_SPANS: &str = "../instruments/frames.spans.json";
const FRAME_ANCHOR: &str = "94977036182750ns=702864000ns";

/// The one line that a failed run writes, and its exit status.
fn failure(args: &[&str]) -> (i32, String) {
    let ran = run(args);
    assert_eq!(ran.out, "", "{args:?}");
    let line = ran.err.lines().next().unwrap_or_default().to_owned();
    (ran.status, line)
}

#[test]
fn spans_without_during_takes_nothing_that_selects() {
    // the listing of names is of the whole recording: an option that
    // would narrow it is not passed over without a word.
    for (option, value) in [
        ("--track", "1"),
        ("--range", "0s..1s"),
        ("--focus", "spin"),
        ("--ignore", "spin"),
    ] {
        let (status, line) = failure(&["spans", FRAMES, option, value]);
        assert_eq!(
            (status, line.as_str()),
            (
                2,
                &*format!(
                    "ev-profiler: spans lists the names of every span: {option} needs --during NAME"
                )
            )
        );
    }
    // with a span they select, as for every command.
    let ran = run(&["spans", FRAMES, "--during", "paint", "--track", "1"]);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
}

#[test]
fn standard_input_is_read_once() {
    let (status, line) = failure(&[
        "top", "-", "--during", "paint", "--spans", "-", "--anchor", "1ns=1ns",
    ]);
    assert_eq!(
        (status, line.as_str()),
        (2, "ev-profiler: only one file can be standard input")
    );
}

#[test]
fn a_failure_names_the_file_that_has_the_spans() {
    let asked = |name: &'static str, more: &[&'static str]| {
        let mut args = vec![
            "top",
            FRAMES,
            "--during",
            name,
            "--spans",
            FRAME_SPANS,
            "--anchor",
            FRAME_ANCHOR,
        ];
        args.extend(more);
        failure(&args)
    };
    assert_eq!(
        asked("nope", &[]),
        (
            1,
            format!(
                "ev-profiler: {FRAME_SPANS}: no span is named \"nope\". \
                 The spans command lists the names"
            )
        )
    );
    assert_eq!(
        asked("paint", &["--longer", "10s"]),
        (
            1,
            format!(
                "ev-profiler: {FRAME_SPANS}: none of the 120 occurrences of \"paint\" is chosen. \
                 The spans command lists them"
            )
        )
    );
    // what is wrong with the recording itself is still said of it.
    let (status, line) = asked("paint", &["--track", "9"]);
    assert_eq!(status, 1);
    assert!(
        line.starts_with(&format!("ev-profiler: {FRAMES}: ")),
        "{line}"
    );
}

#[test]
fn a_number_that_no_occurrence_has_is_an_error() {
    let (status, line) = failure(&["spans", FRAMES, "--during", "paint", "--nth", "10,500,20"]);
    assert_eq!(
        (status, line.as_str()),
        (
            1,
            "ev-profiler: ../instruments/frames.xml.gz: no occurrence of \"paint\" has the \
             number 500: there are 120. The spans command lists them"
        )
    );
}

#[test]
fn a_span_needs_a_clock_and_says_so() {
    // weights without timestamps, and spans from another file.
    let (status, line) = failure(&[
        "top",
        "cpu.pprof",
        "--during",
        "paint",
        "--spans",
        FRAME_SPANS,
        "--anchor",
        FRAME_ANCHOR,
    ]);
    assert_eq!(
        (status, line.as_str()),
        (
            1,
            "ev-profiler: cpu.pprof: a span needs a clock. \
             No track of this recording has timestamps"
        )
    );
}

#[test]
fn run_is_for_the_bundles_of_two_files() {
    // a directory named as a bundle, which no tool will export.
    let bundle = std::env::temp_dir().join(format!("ev-cli-{}.trace", std::process::id()));
    std::fs::create_dir_all(&bundle).unwrap();
    let path = bundle.to_str().unwrap();
    let (status, line) = failure(&["diff", "cpu.pprof", path, "--run", "2"]);
    std::fs::remove_dir_all(&bundle).unwrap();
    // the run is asked of the bundle, and the profile is read as it is.
    assert_eq!(status, 1);
    assert!(
        line.starts_with(&format!("ev-profiler: {path}: ")),
        "{line}"
    );
    // no bundle among the files: the option has nothing to choose from.
    let (status, line) = failure(&["diff", "cpu.pprof", "cpu.pprof", "--run", "2"]);
    assert_eq!(
        (status, line.as_str()),
        (
            1,
            "ev-profiler: cpu.pprof: run 2 was asked for, but only a .trace bundle has runs"
        )
    );
    // and the run of the first file is still an error when it has none.
    let (status, line) = failure(&["diff", "cpu.pprof", "cpu.pprof", "--before-run", "2"]);
    assert_eq!(status, 1);
    assert!(line.ends_with("only a .trace bundle has runs"), "{line}");
}

// a write that fails needs a shell to arrange: a limit on the size of
// a file, with the signal for it ignored so that the write returns.
#[cfg(unix)]
#[test]
fn an_answer_that_cannot_be_written_is_a_failure_and_a_reader_that_left_is_not() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../import/tests/fixtures/pprof");
    let cut = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cut-short.json");
    let ran = Command::new("sh")
        .arg("-c")
        .arg(
            "trap '' XFSZ; ulimit -f 8; \
             exec \"$0\" tree cpu.pprof --limit 0 --min 0 --json > \"$1\"",
        )
        .arg(env!("CARGO_BIN_EXE_ev-profiler"))
        .arg(&cut)
        .current_dir(&fixtures)
        .output()
        .unwrap();
    let err = String::from_utf8(ran.stderr).unwrap();
    assert_eq!(ran.status.code(), Some(1), "{err}");
    assert!(
        err.starts_with("ev-profiler: cannot write the answer (") && err.ends_with(")\n"),
        "{err}"
    );
    // `ev-profiler tree FILE | head -1`: the reader leaves early.
    let mut child = Command::new(env!("CARGO_BIN_EXE_ev-profiler"))
        .args(["tree", "cpu.pprof", "--limit", "0", "--min", "0"])
        .current_dir(&fixtures)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let ran = child.wait_with_output().unwrap();
    assert_eq!(
        (ran.status.code(), String::from_utf8(ran.stderr).unwrap()),
        (Some(0), String::new())
    );
}

/// The command of an example as its arguments and what it reads from
/// standard input: `ev-profiler ARGS`, or `printf 'TEXT' | ev-profiler
/// ARGS`. Quotes group, as in a shell, and nothing else of a shell is
/// understood.
fn example(command: &str) -> (Vec<String>, Vec<u8>) {
    let (stdin, command) = match command.strip_prefix("printf '") {
        Some(rest) => {
            let (text, command) = rest.split_once("' | ").expect("printf 'TEXT' | COMMAND");
            (text.replace("\\n", "\n").replace("\\t", "\t"), command)
        }
        None => (String::new(), command),
    };
    let rest = command
        .strip_prefix("ev-profiler")
        .unwrap_or_else(|| panic!("an example runs ev-profiler: {command}"));
    let (mut args, mut word, mut quote) = (Vec::new(), None::<String>, None);
    for c in rest.chars() {
        match (c, quote) {
            (c, Some(open)) if c == open => quote = None,
            ('"' | '\'', None) => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (c, None) if c.is_whitespace() => args.extend(word.take()),
            (c, _) => word.get_or_insert_default().push(c),
        }
    }
    args.extend(word);
    (args, stdin.into_bytes())
}

/// What a document shows of the tool is what the tool prints: every
/// line under a `$ ev-profiler ...` in a fenced block is a line of the
/// output of that command, and the lines come in that order. A
/// document may leave lines out, with `...` or without.
///
/// The commands run where every fixture is found by its name. A fence
/// that is opened with a second word, as in `json NAME`, holds the
/// file of that name.
#[test]
fn the_examples_in_the_documents_are_what_the_tool_prints() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("documents");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fixtures = root.join("crates/import/tests/fixtures");
    for format in std::fs::read_dir(fixtures).unwrap() {
        for file in std::fs::read_dir(format.unwrap().path()).unwrap() {
            let file = file.unwrap().path();
            if file.is_file() {
                std::fs::copy(&file, dir.join(file.file_name().unwrap())).unwrap();
            }
        }
    }
    let mut examples = 0;
    for document in [
        "README.md",
        "docs/cli.md",
        "docs/json.md",
        "docs/model.md",
        "docs/formats.md",
    ] {
        let text = std::fs::read_to_string(root.join(document)).unwrap();
        // the blocks: what follows the fence, and the lines inside.
        let mut blocks = Vec::<(&str, Vec<&str>)>::new();
        let mut open = false;
        for line in text.lines() {
            match (line.strip_prefix("```"), open) {
                (Some(info), false) => {
                    blocks.push((info, Vec::new()));
                    open = true;
                }
                (Some(_), true) => open = false,
                (None, true) => blocks.last_mut().unwrap().1.push(line),
                (None, false) => {}
            }
        }
        for (info, lines) in blocks {
            if let Some((_, name)) = info.split_once(' ') {
                std::fs::write(dir.join(name), lines.join("\n") + "\n").unwrap();
                continue;
            }
            let mut lines = lines.into_iter().peekable();
            while let Some(line) = lines.next() {
                let Some(command) = line.strip_prefix("$ ") else {
                    continue;
                };
                let (args, stdin) = example(command);
                let mut child = Command::new(env!("CARGO_BIN_EXE_ev-profiler"))
                    .args(&args)
                    .current_dir(&dir)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&stdin).unwrap();
                let output = child.wait_with_output().unwrap();
                let printed = String::from_utf8(output.stdout).unwrap()
                    + &String::from_utf8(output.stderr).unwrap();
                let mut printed_lines = printed.lines();
                while let Some(shown) = lines.next_if(|line| !line.starts_with("$ ")) {
                    if shown.is_empty() || shown == "..." {
                        continue;
                    }
                    assert!(
                        printed_lines.any(|line| line.trim_end() == shown.trim_end()),
                        "{document}: `{command}` does not print this line, or not in this \
                         order:\n{shown}\n\nIt prints:\n{printed}"
                    );
                }
                examples += 1;
            }
        }
    }
    // a document that lost its fences would pass with nothing checked.
    assert!(examples >= 20, "{examples} examples were found");
}

// The real EV UI selection_measure writer, at c6fc09e96bc276b4bbf115c587ab77d3c4bb0b6b,
// generated this recording from its former profiler's 13-draw parity test.
// The golden text comes from that test, not from the new implementation.
const PRESENTATION: &[u8] = include_bytes!("fixtures/presentation.json");

#[test]
fn toolkit_presentation_matches_the_former_profiler_and_reports_typed_results() {
    golden("presentation.txt", &["presentation", "-"], PRESENTATION);
    let json = run_with(&["presentation", "--json", "-"], PRESENTATION);
    assert_eq!((json.status, json.err.as_str()), (0, ""));
    let answer: serde_json::Value = serde_json::from_str(&json.out).unwrap();
    let p = &answer["presentation"];
    for (key, expected) in [
        ("draws", 13),
        ("on_time", 7),
        ("late", 2),
        ("dropped", 1),
        ("missing", 1),
        ("unsubmitted", 1),
        ("repeated", 2),
        ("no_interval", 1),
        ("not_dispatched", 2),
        ("displayed", 9),
        ("long_gap_count", 3),
        ("longest_late_run", 2),
        ("worst_late_refreshes", 1),
    ] {
        assert_eq!(p[key], expected, "{key}");
    }
    assert_eq!(p["long_gaps"][0]["serial"], 12);
    let ratio = &p["behind_target"]["p50"];
    assert_eq!(ratio["lag_ns"], ratio["interval_ns"]);
    assert!(ratio["lag_ns"].is_i64() && ratio["interval_ns"].is_u64());

    let summary = run_with(&["summary", "--json", "-"], PRESENTATION);
    assert_eq!((summary.status, summary.err.as_str()), (0, ""));
    let summary: serde_json::Value = serde_json::from_str(&summary.out).unwrap();
    assert_eq!(&summary["presentation"], p);
    let ordinary = run_with(
        &["presentation", "--json", "-"],
        br#"[{"ph":"i","name":"mark","ts":1}]"#,
    );
    assert_eq!(ordinary.status, 0);
    let ordinary: serde_json::Value = serde_json::from_str(&ordinary.out).unwrap();
    assert!(ordinary["presentation"].is_null());
    let invalid = run_with(&["presentation", "--range", "0..1", "-"], PRESENTATION);
    assert_ne!(
        invalid.status, 0,
        "a whole-recording diagnostic cannot be filtered by a CPU range"
    );
}

/// An exact 2 ms observed overlap; serial 1 belongs independently to
/// each selected window. Third window was selected but never drew.
#[test]
#[allow(clippy::too_many_lines)] // one end-to-end fixture with matched negative controls
fn multi_window_feedback_is_separate_and_overlap_is_observed_not_inferred() {
    use serde_json::{Value, json};
    let row = |window: u64,
               seq: u64,
               dispatch: u64,
               target: u64,
               begin: u64,
               end: u64,
               presented: Option<u64>,
               dropped: bool| {
        json!({
            "name":"ev_ui.multi_frame", "ph":"i", "s":"t", "pid":1, "tid":1, "ts":dispatch/1000,
            "args":{"window_id":window,"frame_seq":seq,"kind":"Clock", "target_ns":target,
                "interval_ns":8_000_000,"serial":1,"presented_ns":presented,"skipped":false,"dropped":dropped,
                "repeats":false,"cause":"clock","next":null,"build_begin_ns":begin,"render_end_ns":end}
        })
    };
    let mut doc = json!({"traceEvents":[
        {"name":"ev_ui.multi_window","ph":"M","pid":1,"tid":1,"args":{"version":1,"clock":"shared_monotonic","origin_ns":42,"incomplete":false,"windows":[
            {"window_id":10,"draws":1,"overflow":0,"evicted":0,"incomplete":false},
            {"window_id":20,"draws":1,"overflow":0,"evicted":0,"incomplete":false},
            {"window_id":30,"draws":0,"overflow":0,"evicted":0,"incomplete":false}]}},
        {"name":"ev_ui.multi_capture","ph":"i","pid":1,"tid":1,"ts":0},
        row(10,1,0,0,1_000_000,4_000_000,Some(6_000_000),false),
        row(20,2,5_000_000,2_000_000,5_000_000,6_000_000,None,true),
    ]});
    let read = |doc: &Value| -> Value {
        let run = run_with(&["presentation", "--json", "-"], doc.to_string().as_bytes());
        assert_eq!((run.status, run.err.as_str()), (0, ""));
        serde_json::from_str(&run.out).unwrap()
    };
    let original = read(&doc);
    assert!(original["presentation"].is_null());
    let windows = &original["multi_window_presentation"]["windows"];
    assert_eq!(windows[0]["presentation"]["on_time"], 1);
    assert_eq!(windows[1]["presentation"]["dropped"], 1);
    assert_eq!(windows[1]["observed_overlap"]["sum_ns"], 2_000_000);
    assert_eq!(windows[1]["observed_overlap"]["max_frame_seq"], 2);
    assert_eq!(windows[0]["observed_overlap"]["sum_ns"], 0);
    assert!(windows[2]["presentation"].is_null());
    assert!(windows[2]["observed_overlap"].is_null());
    let summary = run_with(&["summary", "--json", "-"], doc.to_string().as_bytes());
    assert_eq!((summary.status, summary.err.as_str()), (0, ""));
    let summary: Value = serde_json::from_str(&summary.out).unwrap();
    assert_eq!(
        summary["multi_window_presentation"],
        original["multi_window_presentation"]
    );
    let bad = |doc: &Value| {
        let result = read(doc);
        assert!(result["multi_window_presentation"].is_null());
        assert!(result["presentation"].is_null());
        let run = run_with(&["presentation", "-"], doc.to_string().as_bytes());
        assert!(
            run.out
                .contains("Skipped the multi-window presentation table")
        );
    };
    // Mixed/unknown clocks, undeclared windows, count mismatch, missing
    // metadata, duplicate sequence, half a work pair, mixed legacy.
    for (index, key, value) in [
        (0, "clock", json!("different")),
        (2, "window_id", json!(99)),
        (3, "frame_seq", json!(1)),
        (3, "render_end_ns", Value::Null),
        (3, "render_end_ns", json!(5_000_000)), // zero-duration hull
        (3, "serial", Value::Null),             // dropped without a submission
        (3, "skipped", json!(true)),            // skipped cannot also have a serial/drop
        (3, "serial", json!(0)),
    ] {
        let mut malformed = doc.clone();
        malformed["traceEvents"][index]["args"][key] = value;
        bad(&malformed);
    }
    let mut malformed = doc.clone();
    malformed["traceEvents"].as_array_mut().unwrap().remove(0);
    bad(&malformed);
    let mut malformed = doc.clone();
    malformed["traceEvents"][0]["args"]["windows"][1]["draws"] = json!(2);
    bad(&malformed);
    let mut malformed = doc.clone();
    let mut legacy = malformed["traceEvents"][2].clone();
    legacy["name"] = json!("Clock dispatch");
    malformed["traceEvents"]
        .as_array_mut()
        .unwrap()
        .push(legacy);
    bad(&malformed);
    let mut duplicate = doc.clone();
    duplicate["traceEvents"][0]["args"]["windows"][0]["draws"] = json!(2);
    duplicate["traceEvents"][0]["args"]["windows"][1]["draws"] = json!(0);
    duplicate["traceEvents"][3]["args"]["window_id"] = json!(10);
    bad(&duplicate); // same serial within one window; cross-window collision is valid
    let mut nested = doc.clone();
    nested["traceEvents"][0]["args"]["incomplete"] = json!(true);
    nested["traceEvents"][3]["ts"] = json!(3_000);
    assert!(read(&nested)["multi_window_presentation"]["windows"][1]["observed_overlap"].is_null());
    let mut immediate = doc.clone();
    let args = &mut immediate["traceEvents"][3]["args"];
    args["kind"] = json!("Immediate");
    args["interval_ns"] = json!(0);
    args["dropped"] = json!(false);
    args["presented_ns"] = json!(7_000_000);
    let result = read(&immediate);
    let immediate = &result["multi_window_presentation"]["windows"][1];
    assert_eq!(immediate["presentation"]["no_interval"], 1);
    assert_eq!(immediate["presentation"]["on_time"], 0);
    assert_eq!(immediate["observed_overlap"]["sum_ns"], 2_000_000);
    // Skipped and missing are lawful distinct feedback states.
    let mut skipped = doc.clone();
    let args = &mut skipped["traceEvents"][3]["args"];
    args["serial"] = Value::Null;
    args["dropped"] = json!(false);
    args["skipped"] = json!(true);
    assert_eq!(
        read(&skipped)["multi_window_presentation"]["windows"][1]["presentation"]["unsubmitted"],
        1
    );
    // Missing work endpoints or incomplete/overflow metadata means no
    // attribution. Per-window complete feedback remains independent.
    let mut unknown = doc.clone();
    unknown["traceEvents"][3]["args"]["build_begin_ns"] = Value::Null;
    unknown["traceEvents"][3]["args"]["render_end_ns"] = Value::Null;
    assert!(
        read(&unknown)["multi_window_presentation"]["windows"][1]["observed_overlap"].is_null()
    );
    doc["traceEvents"][0]["args"]["windows"][0]["overflow"] = json!(1);
    let over = read(&doc);
    let windows = &over["multi_window_presentation"]["windows"];
    assert!(windows[0]["presentation"].is_null());
    assert_eq!(windows[1]["presentation"]["dropped"], 1);
    assert!(windows[1]["observed_overlap"].is_null());
    // Zero-limit/zero-draw capture remains explicit rather than an empty import.
    let events = doc["traceEvents"].as_array_mut().unwrap();
    events.truncate(2);
    let metadata = &mut events[0]["args"];
    metadata["origin_ns"] = json!(0);
    metadata["windows"][0]["draws"] = json!(0);
    metadata["windows"][1]["draws"] = json!(0);
    assert_eq!(
        read(&doc)["multi_window_presentation"]["windows"][0]["draws"],
        0
    );
}

/// Actual EV UI writer output, from deterministic scripted times. This
/// tests the exact cross-repository contract, not native display cadence.
/// Generated on EV UI 275f1feb + #73 writer candidate, by
/// `selection_measure::tests::multi_trace_preserves_one_shared_origin_and_known_work_hull`
/// with `EV_UI_MULTI_TRACE_FIXTURE` set. SHA256 9a21ce61eca6b005f27c2518ab9d9e541e54a9840becaf1be1bea16b9eff78d2.
#[test]
fn ev_ui_writer_multi_window_round_trip() {
    let input = include_bytes!("fixtures/multi-presentation.json");
    golden("multi-presentation.txt", &["presentation", "-"], input);
    let ran = run_with(&["presentation", "--json", "-"], input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let result: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert!(result["presentation"].is_null());
    assert_eq!(result["recording"]["tracks"].as_array().unwrap().len(), 3);
    let multi = &result["multi_window_presentation"];
    assert_eq!(multi["origin_ns"], 40_000_000);
    let windows = &multi["windows"];
    assert_eq!(windows[0]["presentation"]["on_time"], 2);
    assert_eq!(windows[1]["presentation"]["on_time"], 2);
    assert_eq!(windows[0]["observed_overlap"]["sum_ns"], 0);
    assert_eq!(windows[1]["observed_overlap"]["sum_ns"], 2_000_000);
    assert_eq!(windows[1]["observed_overlap"]["max_ns"], 2_000_000);
    assert_eq!(windows[1]["observed_overlap"]["max_frame_seq"], 2);
}

/// Actual EV UI #73 writer on 275f1feb + candidate, generated by
/// `selection_measure::tests::multi_immediate_without_refresh_still_records_observed_work`
/// with `EV_UI_MULTI_ZERO_FIXTURE` set. SHA256 8bdc6e13d01252b78caef6c03455d214b9c32aeef4c8a5b37b03f6207764fdfe.
#[test]
fn ev_ui_writer_immediate_without_refresh_retains_work_and_feedback() {
    let input = include_bytes!("fixtures/multi-presentation-immediate.json");
    let ran = run_with(&["presentation", "--json", "-"], input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let result: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert!(result["presentation"].is_null());
    assert_eq!(result["recording"]["notes"], serde_json::json!([]));
    let windows = &result["multi_window_presentation"]["windows"];
    for window in windows.as_array().unwrap() {
        let p = &window["presentation"];
        assert_eq!(p["no_interval"], 1);
        assert_eq!(p["on_time"], 0);
        assert_eq!(p["late"], 0);
        assert_eq!(p["not_dispatched"], 0);
        assert!(p["behind_target"].is_null());
    }
    assert_eq!(windows[0]["presentation"]["dropped"], 1);
    assert_eq!(windows[1]["presentation"]["missing"], 1);
    assert_eq!(windows[1]["presentation"]["unsubmitted"], 1);
    assert_eq!(windows[1]["observed_overlap"]["sum_ns"], 2_000_000);
    assert_eq!(windows[1]["observed_overlap"]["max_frame_seq"], 2);
}

#[test]
fn literal_track_prefix_is_equivalent_to_explicit_numbers_on_each_side() {
    let before = b"\
ev-read 10/101 [000] 5.001: 1 cycles:u:
\t1 work (/app)

main 10/102 [000] 5.002: 1 cycles:u:
\t2 start (/app)

ev-read 10/103 [000] 5.003: 1 cycles:u:
\t1 work (/app)

";
    let after = b"\
main 20/201 [000] 5.001: 1 cycles:u:
\t2 start (/app)

ev-read 20/202 [000] 5.002: 2 cycles:u:
\t1 work (/app)

ev-read 20/203 [000] 5.003: 3 cycles:u:
\t1 work (/app)

";
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("prefix-before.perf");
    std::fs::write(&path, before).unwrap();
    let filename = path.to_str().unwrap();
    for command in ["summary", "top", "report", "tree", "folded"] {
        let args = [command, "-", "--track", "1,3", "--json"];
        // report and folded have their own text formats.
        let (numeric, prefix) = if matches!(command, "report" | "folded") {
            (
                run_with(&args[..4], before),
                run_with(&[command, "-", "--track", "prefix:ev-read "], before),
            )
        } else {
            (
                run_with(&args, before),
                run_with(
                    &[command, "-", "--track", "prefix:ev-read ", "--json"],
                    before,
                ),
            )
        };
        assert_eq!((numeric.status, numeric.err.as_str()), (0, ""), "{command}");
        assert_eq!((prefix.status, prefix.err.as_str()), (0, ""), "{command}");
        assert_eq!(prefix.out, numeric.out, "{command}");
    }
    let explicit = run_with(
        &[
            "diff",
            filename,
            "-",
            "--before-track",
            "1,3",
            "--track",
            "2,3",
            "--json",
        ],
        after,
    );
    assert_eq!((explicit.status, explicit.err.as_str()), (0, ""));
    for args in [
        vec![
            "diff",
            filename,
            "-",
            "--track",
            "prefix:ev-read ",
            "--json",
        ],
        vec![
            "diff",
            filename,
            "-",
            "--before-track",
            "prefix:ev-read ",
            "--track",
            "2,3",
            "--json",
        ],
        vec![
            "diff",
            filename,
            "-",
            "--before-track",
            "1,3",
            "--track",
            "prefix:ev-read ",
            "--json",
        ],
    ] {
        let prefix = run_with(&args, after);
        assert_eq!((prefix.status, prefix.err.as_str()), (0, ""), "{args:?}");
        assert_eq!(prefix.out, explicit.out, "{args:?}");
    }
    assert_track_prefix_diff_errors(filename, after);
}

fn assert_track_prefix_diff_errors(filename: &str, after: &[u8]) {
    // Only AFTER has this exact process/thread-name prefix.
    for (selector, side) in [
        ("prefix:ev-read 20/", filename),
        ("prefix:ev-read 10/", "stdin"),
    ] {
        let ran = run_with(
            &["diff", filename, "-", "--track", selector, "--json"],
            after,
        );
        assert_eq!(ran.status, 1, "{}", ran.err);
        assert_eq!(ran.out, "");
        assert!(
            ran.err
                .starts_with(&format!("ev-profiler: {side}: no track name starts with")),
            "{}",
            ran.err
        );
    }
    let empty = run_with(&["diff", filename, "-", "--before-track", "prefix:"], after);
    assert_eq!(empty.status, 2);
    assert!(
        empty
            .err
            .contains("--before-track needs a nonempty track-name prefix")
    );
}

#[test]
fn track_prefix_refuses_empty_missing_and_incompatible_matches() {
    for (prefix, status, message) in [
        ("prefix:", 2, "--track needs a nonempty track-name prefix"),
        ("prefix:Pool", 1, "no track name starts with"),
        (
            "prefix:pool ",
            1,
            "tracks 2 and 3 differ in kind, unit or event",
        ),
    ] {
        let ran = run_with(&["top", "-", "--track", prefix, "--json"], PERF.as_bytes());
        assert_eq!(ran.status, status, "{prefix}: {}", ran.err);
        assert!(ran.out.is_empty(), "{prefix}");
        assert!(ran.err.contains(message), "{prefix}: {}", ran.err);
    }
}

#[test]
fn large_named_worker_pool_has_exact_ids_and_compact_text() {
    let mut perf = String::new();
    let mut expected = Vec::new();
    // Same track scale as issue #99, entirely synthetic.
    for i in 1usize..=1_326 {
        let worker = i % 21 != 0;
        let name = if worker { "worker" } else { "worker-extra" };
        if worker {
            expected.push(i);
        }
        let tid = 1_000 + i;
        writeln!(
            perf,
            "{name} 10/{tid} [000] 5.{i:09}: 1 cycles:u:\n\t1 work (/app)\n"
        )
        .unwrap();
    }
    assert_eq!(expected.len(), 1_263);
    let ids = expected
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let numeric = run_with(&["top", "-", "--track", &ids, "--json"], perf.as_bytes());
    let prefix = run_with(
        &["top", "-", "--track=prefix:worker ", "--json"],
        perf.as_bytes(),
    );
    assert_eq!((numeric.status, numeric.err.as_str()), (0, ""));
    assert_eq!((prefix.status, prefix.err.as_str()), (0, ""));
    assert_eq!(prefix.out, numeric.out);
    let json: serde_json::Value = serde_json::from_str(&prefix.out).unwrap();
    assert_eq!(json["selection"]["tracks"], serde_json::json!(expected));
    assert_eq!(json["selection"]["samples"], 1_263);
    let text = run_with(&["top", "-", "--track", "prefix:worker "], perf.as_bytes());
    assert_eq!((text.status, text.err.as_str()), (0, ""));
    assert!(text.out.contains("Selection: 1263 tracks"), "{}", text.out);
    assert!(text.out.lines().count() < 40, "{}", text.out);
    assert!(
        text.out.lines().all(|line| line.len() < 160),
        "{}",
        text.out
    );
}

#[test]
fn callers_total_matches_interior_and_recursive_function_cost() {
    let fixture = b"scroll;layout;draw 7\nresize;layout;text 3\npoll 2\n";
    let own = run_with(
        &[
            "callers",
            "--function",
            "layout",
            "--min",
            "0",
            "--format",
            "folded",
            "-",
            "--json",
        ],
        fixture,
    );
    assert_eq!((own.status, own.err.as_str()), (0, ""));
    let own: serde_json::Value = serde_json::from_str(&own.out).unwrap();
    assert_eq!(own["callers"]["rows"], serde_json::json!([]));
    let args = [
        "callers",
        "--function",
        "layout",
        "--cost",
        "total",
        "--min",
        "0",
        "--format",
        "folded",
        "-",
    ];
    let actual = run_with(&[&args[..], &["--json"]].concat(), fixture);
    assert_eq!((actual.status, actual.err.as_str()), (0, ""));
    let value: serde_json::Value = serde_json::from_str(&actual.out).unwrap();
    assert_eq!(value["callers"]["cost"], "total");
    let rows = |value: &serde_json::Value| {
        value["callers"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap().to_owned(),
                    row["depth"].as_u64().unwrap(),
                    row["weight"].as_u64().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rows(&value),
        [
            ("layout".into(), 0, 10),
            ("scroll".into(), 1, 7),
            ("resize".into(), 1, 3)
        ]
    );
    let text = run_with(&args, fixture);
    assert_eq!((text.status, text.err.as_str()), (0, ""));
    assert!(
        text.out.contains("total%") && text.out.contains("layout") && !text.out.contains("poll")
    );
    let recursive = b"scroll;layout;layout;draw 7\nresize;layout;text 3\nlayout;layout 5\npoll 2\n";
    let total = run_with(&[&args[..], &["--json"]].concat(), recursive);
    assert_eq!((total.status, total.err.as_str()), (0, ""));
    let value: serde_json::Value = serde_json::from_str(&total.out).unwrap();
    assert_eq!(
        rows(&value),
        [
            ("layout".into(), 0, 15),
            ("scroll".into(), 1, 7),
            ("resize".into(), 1, 3)
        ]
    );
    let top = run_with(
        &[
            "top", "--sort", "total", "--format", "folded", "-", "--json",
        ],
        recursive,
    );
    let value: serde_json::Value = serde_json::from_str(&top.out).unwrap();
    let root = value["functions"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "layout")
        .unwrap();
    assert_eq!(root["total"], 15);
}

#[test]
fn callers_total_omissions_and_filters_are_exact() {
    let fixture = b"scroll;layout;draw 7\nresize;layout;text 3\npoll 2\n";
    let query = |extra: &[&str]| {
        let args = [
            "callers",
            "--function",
            "layout",
            "--cost",
            "total",
            "--format",
            "folded",
            "-",
            "--json",
        ];
        let ran = run_with(&[&args[..], extra].concat(), fixture);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    let cut = query(&["--min", "50"]);
    assert_eq!(cut["callers"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(
        cut["callers"]["rows"][0]["omitted"],
        serde_json::json!({"count":1,"weight":3})
    );
    let focused = query(&["--focus", "draw", "--min", "0"]);
    assert_eq!(focused["callers"]["rows"][0]["weight"], 7);
    assert_eq!(focused["callers"]["rows"][1]["name"], "scroll");
    let no_match = query(&["--focus", "poll"]);
    assert_eq!(no_match["callers"]["rows"], serde_json::json!([]));
    let own = run_with(&["callers", "--format", "folded", "-", "--json"], fixture);
    let explicit = run_with(
        &[
            "callers", "--cost", "own", "--format", "folded", "-", "--json",
        ],
        fixture,
    );
    assert_eq!((own.status, explicit.status), (0, 0));
    assert_eq!(own.out, explicit.out);
}

#[test]
fn callers_with_no_row_says_why() {
    let fixture = b"scroll;layout;draw 995\nresize;layout;text 5\n";
    let query = |extra: &[&str]| {
        let args = [&["callers", "--format", "folded", "-"], extra].concat();
        let ran = run_with(&args, fixture);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        ran.out
    };
    let said = |extra: &[&str]| query(extra).lines().last().unwrap().to_owned();
    assert_eq!(
        said(&["--function", "text"]),
        "1 matching function (5) below this share: use --min 0."
    );
    assert_eq!(
        said(&["--function", "resize", "--cost", "total"]),
        "1 matching function below this share: use --min 0."
    );
    assert_eq!(
        said(&["--function", "layout"]),
        "No function with a cost of its own matches. 1 matching function with inclusive cost \
         only: use --cost total."
    );
    assert_eq!(
        said(&["--function", "Draw"]),
        "No function in the selection matches."
    );

    // JSON says the same, and nothing new when there is an answer.
    let json = |extra: &[&str]| {
        let out = query(&[extra, &["--json"]].concat());
        serde_json::from_str::<serde_json::Value>(&out).unwrap()["callers"].clone()
    };
    assert_eq!(json(&["--function", "layout"])["without_own_cost"], 1);
    for name in ["draw", "text", "Draw"] {
        assert_eq!(json(&["--function", name]).get("without_own_cost"), None);
    }
}

#[test]
fn callers_total_omitted_root_sum_can_exceed_u64() {
    let input = b"a;b;c;leaf 18446744073709551615\n";
    let args = [
        "callers", "--cost", "total", "--min", "0", "--limit", "1", "--format", "folded", "-",
    ];
    let json = run_with(&[&args[..], &["--json"]].concat(), input);
    assert_eq!((json.status, json.err.as_str()), (0, ""));
    assert!(
        json.out.contains("\"weight\": 55340232221128654845"),
        "{}",
        json.out
    );
    let text = run_with(&args, input);
    assert_eq!((text.status, text.err.as_str()), (0, ""));
    assert!(
        text.out.contains("(3 more, 55340232221128654845)"),
        "{}",
        text.out
    );
}

#[test]
fn callers_total_uses_logical_symbols_across_physical_source_locations() {
    let mut plain = String::new();
    let mut located = String::new();
    for tick in 1..=3 {
        let header = format!("task 7 {tick}.0: cycles:\n");
        plain.push_str(&header);
        located.push_str(&header);
        for (index, name) in ["draw", "layout", "layout", "driver"]
            .into_iter()
            .enumerate()
        {
            let frame = format!("  {index:x} {name}+0x1 (/bin/app)\n");
            plain.push_str(&frame);
            located.push_str(&frame);
            writeln!(located, "    {name}.rs:{}", 10 * tick + index).unwrap();
        }
    }
    let args = [
        "callers",
        "-",
        "--json",
        "--cost",
        "total",
        "--function",
        "layout",
        "--min",
        "0",
    ];
    let query = |input: &str| {
        let ran = run_with(&args, input.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    // Prove the importer did not ignore the locations: the located
    // recording has three physical stacks rather than one.
    for (input, count) in [(&plain, 1), (&located, 3)] {
        let ran = run_with(&["stacks", "-", "--json"], input.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let stacks: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(stacks["stacks"]["count"], count);
    }
    let expected = query(&plain);
    let actual = query(&located);
    assert_eq!(expected["callers"], actual["callers"]);
    let rows = actual["callers"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "layout");
    assert_eq!(rows[0]["weight"], 3);
    assert_eq!(rows[1]["name"], "driver");
    assert_eq!(rows[1]["weight"], 3);
}

#[test]
fn callers_total_wide_omitted_time_and_bytes_keep_exact_base_units() {
    for (unit, suffix) in [("nanoseconds", " ns"), ("bytes", " B")] {
        let input = format!(
            r#"{{"$schema":"https://www.speedscope.app/file-format-schema.json","shared":{{"frames":[{{"name":"a"}},{{"name":"b"}},{{"name":"c"}},{{"name":"leaf"}}]}},"profiles":[{{"type":"sampled","name":"synthetic","unit":"{unit}","startValue":0,"endValue":9223372036854775808,"samples":[[0,1,2,3]],"weights":[9223372036854775808]}}]}}"#
        );
        let args = [
            "callers", "--cost", "total", "--min", "0", "--limit", "1", "-",
        ];
        let json = run_with(&[&args[..], &["--json"]].concat(), input.as_bytes());
        assert_eq!((json.status, json.err.as_str()), (0, ""), "{unit}");
        assert!(
            json.out.contains("\"weight\": 27670116110564327424"),
            "{}",
            json.out
        );
        let text = run_with(&args, input.as_bytes());
        assert_eq!((text.status, text.err.as_str()), (0, ""), "{unit}");
        assert!(
            text.out
                .contains(&format!("(3 more, 27670116110564327424{suffix})")),
            "{}",
            text.out
        );
    }
}

#[test]
fn hitch_update_span_selects_same_clock_cpu_samples_not_hitch_time() {
    const HITCHES: &str = include_str!("../../import/tests/fixtures/instruments/hitches.xml");
    const UPDATES: &str =
        include_str!("../../import/tests/fixtures/instruments/hitches-updates.xml");
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let combined = directory.join("hitched-updates.xml");
    std::fs::write(&combined, format!("{HITCHES}{UPDATES}")).unwrap();
    let oracle = directory.join("hitched-oracle.json");
    let name = r#"hitched-update pid 42 device "TODO" display "Display 1""#;
    std::fs::write(
        &oracle,
        serde_json::json!({
            "traceEvents":[{"name":name,"ph":"X","pid":42,"tid":999,
                "ts":3_728_715.750, "dur":19_919.833}]
        })
        .to_string(),
    )
    .unwrap();
    let samples = b"app 42/1 [000] 3.728715749: 1 cycles:u:\n\t1 before (/app)\n\napp 42/1 [000] 3.728715750: 1 cycles:u:\n\t2 work (/app)\n\napp 42/1 [000] 3.740000000: 1 cycles:u:\n\t3 draw (/app)\n\napp 42/1 [000] 3.748635582: 1 cycles:u:\n\t2 work (/app)\n\napp 42/1 [000] 3.748635583: 1 cycles:u:\n\t1 after (/app)\n\napp 42/1 [000] 3.766970958: 1 cycles:u:\n\t4 hitch (/app)\n\nother 43/2 [001] 3.740000000: 1 cycles:u:\n\t5 unrelated (/app)\n\n";
    let query = |command: &str, spans: &std::path::Path| {
        let output = run_with(
            &[
                command,
                "-",
                "--track",
                "1",
                "--spans",
                spans.to_str().unwrap(),
                "--anchor",
                "0=0",
                "--during",
                name,
                "--json",
            ],
            samples,
        );
        assert_eq!((output.status, output.err.as_str()), (0, ""), "{command}");
        serde_json::from_str::<serde_json::Value>(&output.out).unwrap()
    };
    for (command, key) in [
        ("top", "functions"),
        ("tree", "tree"),
        ("callers", "callers"),
    ] {
        let actual = query(command, &combined);
        let expected = query(command, &oracle);
        assert_eq!(actual[key], expected[key], "{command}");
        assert_eq!(actual["selection"]["samples"], 3);
        assert_eq!(actual["selection"]["weight"], 3);
    }
    let spans = run(&["spans", combined.to_str().unwrap(), "--json"]);
    assert_eq!((spans.status, spans.err.as_str()), (0, ""));
    let spans: serde_json::Value = serde_json::from_str(&spans.out).unwrap();
    assert_eq!(spans["recording"]["origin_ns"], "3728715750");
    assert_eq!(spans["spans"]["names"][0]["time_ns"], 19_919_833);
    assert_eq!(spans["spans"]["names"][0]["occurrences"], 1);
    assert!(
        spans["recording"]["notes"][0]
            .as_str()
            .unwrap()
            .contains("1 unmatched")
    );
    let overlap = directory.join("hitched-overlap.xml");
    write_overlap_hitch_export(&overlap, HITCHES, UPDATES);
    let over = query("top", &overlap);
    assert_eq!(over["selection"]["samples"], 4);
    assert_eq!(over["selection"]["weight"], 4);
    let spans = run(&["spans", overlap.to_str().unwrap(), "--json"]);
    let spans: serde_json::Value = serde_json::from_str(&spans.out).unwrap();
    assert_eq!(spans["spans"]["names"][0]["occurrences"], 2);
    assert_eq!(
        spans["spans"]["names"][0]["tracks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let info = run(&["summary", combined.to_str().unwrap()]);
    assert_eq!(info.status, 0);
    assert!(info.out.contains("1 unmatched"));
}

fn write_overlap_hitch_export(path: &std::path::Path, hitches: &str, updates: &str) {
    let row = r#"<row><start-time>3735000000</start-time><duration>20000000</duration><process ref="3"/><display-name ref="6"/><uint32>3458070</uint32><uint32>93</uint32><event-concept>Green</event-concept><uint32>0</uint32><sentinel/></row>"#;
    std::fs::write(
        path,
        format!(
            "{hitches}{}",
            updates.replace("</node>", &format!("{row}</node>"))
        ),
    )
    .unwrap();
}

#[test]
fn explicit_hitch_run_requires_a_bundle_and_never_silently_changes_cpu_queries() {
    for args in [
        vec!["top", "-", "--hitches-run", "1"],
        vec!["spans", "-", "--run", "1", "--hitches-run", "1"],
        vec!["spans", "-", "--hitches-run", "0"],
        vec![
            "top",
            "-",
            "--spans",
            "source.trace",
            "--hitches-run",
            "1",
            "--during",
            "x",
        ],
    ] {
        let result = run(&args);
        assert_ne!(result.status, 0, "{args:?}");
        assert_eq!(result.out, "");
        assert!(
            result.err.contains("Try: ev-profiler help"),
            "{}",
            result.err
        );
    }
}

#[test]
fn explicit_hitch_run_refuses_a_different_or_implicit_cpu_run_of_the_same_bundle() {
    let bundle = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("hitch-run-check.trace");
    std::fs::create_dir_all(&bundle).unwrap();
    let path = bundle.to_str().unwrap();
    let alias = bundle.join("..").join(bundle.file_name().unwrap());
    let alias = alias.to_str().unwrap();
    for cpu_run in [vec![], vec!["--run", "2"]] {
        let args = [
            vec![
                "top",
                path,
                "--spans",
                alias,
                "--hitches-run",
                "1",
                "--during",
                "hitched-update",
                "--anchor",
                "0=0",
            ],
            cpu_run,
        ]
        .concat();
        let result = run(&args);
        assert_ne!(result.status, 0);
        assert_eq!(result.out, "");
        assert!(
            result.err.contains("matching --run and --hitches-run"),
            "{}",
            result.err
        );
    }
}

#[test]
fn explicit_offline_hitch_run_never_falls_back_to_an_xml_input() {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let source = directory.join("hitch-run-refuse-xml.xml");
    std::fs::write(
        &source,
        concat!(
            include_str!("../../import/tests/fixtures/instruments/hitches.xml"),
            include_str!("../../import/tests/fixtures/instruments/hitches-updates.xml"),
        ),
    )
    .unwrap();
    let path = source.to_str().unwrap();
    let name = r#"hitched-update pid 42 device "TODO" display "Display 1""#;
    assert_eq!(run(&["spans", path, "--json"]).status, 0);
    let input = b"app 42/1 [000] 3.740000000: 1 cycles:u:\n\t3 draw (/app)\n\n";
    let args = [
        "top", "-", "--spans", path, "--anchor", "0=0", "--during", name, "--json",
    ];
    assert_eq!(run_with(&args, input).status, 0);
    let standalone = run(&["spans", path, "--hitches-run", "1", "--json"]);
    let joined = run_with(&[&args[..], &["--hitches-run", "1"]].concat(), input);
    for result in [standalone, joined] {
        assert_ne!(result.status, 0);
        assert_eq!(result.out, "");
        assert!(result.err.contains(path), "{}", result.err);
        assert!(result.err.contains(".trace bundle"), "{}", result.err);
    }
}

#[test]
fn instruments_recorded_inline_is_only_a_physical_stack_annotation() {
    let input = br#"<trace-query-result><node><schema name="time-profile"/>
    <row><sample-time>1</sample-time><thread id="2" fmt="t"/><weight>3</weight>
    <backtrace><frame name="f" inlined="true"/></backtrace></row>
    <row><sample-time>2</sample-time><thread ref="2"/><weight>2</weight>
    <backtrace><frame name="f"/></backtrace></row>
    </node></trace-query-result>"#;
    let ran = run_with(&["stacks", "-", "--json"], input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let rows = json["stacks"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["own"], 3);
    assert_eq!(rows[0]["frames"][0]["recorded_inline"], true);
    assert_eq!(rows[1]["own"], 2);
    assert!(rows[1]["frames"][0].get("recorded_inline").is_none());
    let top = run_with(&["top", "-", "--json"], input);
    assert_eq!((top.status, top.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&top.out).unwrap();
    let rows = json["functions"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["own"], 5);
    assert!(rows[0].get("recorded_inline").is_none());
    for command in ["stacks", "report"] {
        let ran = run_with(&[command, "-"], input);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        assert_eq!(ran.out.matches("(recorded inline)").count(), 1);
    }
}

#[test]
fn perf_recorded_inline_is_only_a_physical_stack_annotation() {
    let input = b"task 7 1.0: cycles:\n  1 work (inlined)\n  2 outer ([unknown])\ntask 7 2.0: cycles:\n  1 work\n  ??:0 (inlined)\n  2 outer ([unknown])\ntask 7 3.0: cycles:\n  1 work ([unknown])\n  2 outer ([unknown])\n";
    let ran = run_with(&["stacks", "-", "--json"], input);
    assert_eq!((ran.status, ran.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let rows = json["stacks"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["own"], 2);
    assert_eq!(rows[0]["frames"][0]["recorded_inline"], true);
    assert_eq!(rows[1]["own"], 1);
    assert!(rows[1]["frames"][0].get("recorded_inline").is_none());
    for row in rows {
        assert!(row["frames"][1].get("recorded_inline").is_none());
    }
    let top = run_with(&["top", "-", "--json"], input);
    assert_eq!((top.status, top.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&top.out).unwrap();
    let rows = json["functions"]["rows"].as_array().unwrap();
    let work = rows.iter().find(|r| r["name"] == "work").unwrap();
    assert_eq!(work["own"], 3);
    assert!(work.get("recorded_inline").is_none());
    for command in ["stacks", "report"] {
        let ran = run_with(&[command, "-"], input);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        assert_eq!(ran.out.matches("(recorded inline)").count(), 1);
    }
}

#[test]
fn top_inline_groups_report_complete_evidence_only_when_requested() {
    let input = br#"<trace-query-result><node><schema name="time-profile"/>
    <row><sample-time>1</sample-time><thread id="2" fmt="t"/><weight>3</weight>
    <backtrace><frame name="f" inlined="true"/><frame name="f" inlined="true"/></backtrace></row>
    <row><sample-time>2</sample-time><thread ref="2"/><weight>2</weight>
    <backtrace><frame name="g"/><frame name="f" inlined="true"/></backtrace></row>
    <row><sample-time>3</sample-time><thread ref="2"/><weight>4</weight>
    <backtrace><frame name="f"/></backtrace></row>
    </node></trace-query-result>"#;
    let expected = serde_json::json!({
        "leaf_recorded_inline": 3,
        "leaf_unknown": 6,
        "stack_with_recorded_inline": 5,
        "stack_with_unknown": 6,
    });
    for limit in ["0", "1"] {
        let ran = run_with(
            &["top", "-", "--by", "inline", "--limit", limit, "--json"],
            input,
        );
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(json["groups"]["by"], "inline");
        assert_eq!(json["groups"]["count"], 2);
        assert_eq!(json["groups"]["inline_evidence"], expected);
        let rows = json["groups"]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), if limit == "0" { 2 } else { 1 });
        assert_eq!(rows[0]["name"], "unknown");
        assert_eq!(rows[0]["own"], 6);
        assert_eq!(rows[0]["total"], 6);
    }
    let filtered = run_with(
        &["top", "-", "--by", "inline", "--focus", "g", "--json"],
        input,
    );
    assert_eq!((filtered.status, filtered.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&filtered.out).unwrap();
    assert_eq!(
        json["groups"]["inline_evidence"],
        serde_json::json!({
            "leaf_recorded_inline": 0,
            "leaf_unknown": 2,
            "stack_with_recorded_inline": 2,
            "stack_with_unknown": 2,
        })
    );
    let ordinary = run_with(&["top", "-", "--by", "module", "--json"], input);
    assert_eq!((ordinary.status, ordinary.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&ordinary.out).unwrap();
    assert!(json["groups"].get("inline_evidence").is_none());
    let text = run_with(&["top", "-", "--by", "inline", "--limit", "1"], input);
    assert_eq!((text.status, text.err.as_str()), (0, ""));
    assert!(
        text.out
            .contains("Unknown means no positive inline evidence")
    );
    assert!(text.out.contains("Inclusive totals can overlap"));
    for command in ["diff", "report"] {
        let error = run(&[command, "before", "after", "--by", "inline"]);
        assert_eq!(error.status, 2);
        assert!(error.err.contains("--by inline is available for top only"));
    }
}

#[test]
fn pprof_numeric_inventory_reports_exact_values_and_totals_before_limit() {
    let input = numeric_label_fixture();
    for limit in ["0", "1"] {
        let ran = run_with(
            &[
                "pprof-num-labels",
                "-",
                "--label-key",
                "bytes",
                "--limit",
                limit,
                "--json",
            ],
            &input,
        );
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        assert_eq!(json["command"], "pprof-num-labels");
        assert_eq!(json["label_key"], "bytes");
        assert_eq!(json["sample_type"], "cpu");
        assert_eq!(json["sample_type_number"], 1);
        assert_eq!(json["unit"], "time");
        assert_eq!(json["total"], serde_json::json!({"messages":4,"weight":20}));
        assert_eq!(
            json["matched"],
            serde_json::json!({"messages":2,"weight":10})
        );
        assert_eq!(
            json["unmatched"],
            serde_json::json!({"messages":2,"weight":10})
        );
        assert_eq!(
            json["unresolved"],
            serde_json::json!({"messages":0,"weight":0})
        );
        assert_eq!(json["count"], 2);
        let rows = json["rows"].as_array().unwrap();
        assert_eq!(rows.len(), if limit == "0" { 2 } else { 1 });
        assert_eq!(
            rows[0],
            serde_json::json!({"value":"64","messages":1,"weight":7})
        );
        if limit == "0" {
            assert_eq!(
                rows[1],
                serde_json::json!({"value":"32","messages":1,"weight":3})
            );
        }
    }
    let text = run_with(
        &[
            "pprof-num-labels",
            "-",
            "--label-key",
            "bytes",
            "--sample-type",
            "cpu",
        ],
        &input,
    );
    assert_eq!((text.status, text.err.as_str()), (0, ""));
    assert!(text.out.contains("weights in ns"));
    assert!(text.out.contains("Stack references are not resolved."));
    let empty = run_with(
        &["pprof-num-labels", "-", "--label-key", "unknown", "--json"],
        &input,
    );
    assert_eq!((empty.status, empty.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&empty.out).unwrap();
    assert_eq!(json["count"], 0);
    assert_eq!(json["unmatched"]["weight"], 20);
    let missing_type = run_with(
        &[
            "pprof-num-labels",
            "-",
            "--label-key",
            "bytes",
            "--sample-type",
            "missing",
        ],
        &input,
    );
    assert_eq!(missing_type.status, 1);
    assert!(missing_type.err.contains("not recorded"));
    let folded = run_with(
        &["pprof-num-labels", "-", "--label-key", "bytes"],
        b"work 2\n",
    );
    assert_eq!(folded.status, 1);
    assert!(folded.err.contains("requires a pprof"));
}

#[test]
fn pprof_numeric_inventory_only_accepts_its_own_options() {
    for args in [
        vec!["pprof-num-labels", "-"],
        vec!["pprof-num-labels", "-", "--label-key", ""],
        vec![
            "pprof-num-labels",
            "-",
            "--label-key",
            "bytes",
            "--sample-type",
            "",
        ],
        vec![
            "pprof-num-labels",
            "-",
            "--label-key",
            "bytes",
            "--label-key",
            "other",
        ],
        vec![
            "pprof-num-labels",
            "-",
            "--label-key",
            "bytes",
            "--sample-type",
            "cpu",
            "--sample-type",
            "other",
        ],
        vec![
            "pprof-num-labels",
            "-",
            "--label-key",
            "bytes",
            "--track",
            "1",
        ],
        vec![
            "pprof-num-labels",
            "-",
            "--label-key",
            "bytes",
            "--pprof-keep-num-label",
            "bytes=64",
        ],
        vec!["top", "-", "--label-key", "bytes"],
        vec!["summary", "-", "--sample-type", "cpu"],
    ] {
        assert_eq!(run(&args).status, 2, "{args:?}");
    }
}

fn period_context_fixture(
    extra_weight: bool,
    period: Option<u8>,
    names: Option<(&[u8], &[u8])>,
) -> Vec<u8> {
    let mut bytes = PPROF_SAMPLE.to_vec();
    if extra_weight {
        bytes.extend(b"\x12\x04\x08\x01\x10\x07");
    }
    if let Some((kind, unit)) = names {
        bytes.extend([0x32, u8::try_from(kind.len()).unwrap()]);
        bytes.extend(kind);
        bytes.extend([0x32, u8::try_from(unit.len()).unwrap()]);
        bytes.extend(unit);
        bytes.extend(b"\x5a\x04\x08\x03\x10\x04");
    }
    if let Some(period) = period {
        bytes.extend([0x60, period]);
    }
    bytes
}

#[test]
fn pprof_period_mismatch_is_advisory_and_does_not_change_diff_rows() {
    let names = Some((&b"cpu"[..], &b"nanoseconds"[..]));
    let before = period_context_fixture(false, Some(1), names);
    let path = std::env::temp_dir().join(format!(
        "ev-pprof-period-context-{}.pprof",
        std::process::id()
    ));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(&before).unwrap();
    drop(file);
    let path_str = path.to_str().unwrap();
    let compare = |bytes: &[u8], limit| {
        let ran = run_with(
            &[
                "diff", path_str, "-", "--sort", "weight", "--limit", limit, "--json",
            ],
            bytes,
        );
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    for limit in ["0", "1"] {
        let same = period_context_fixture(true, Some(1), names);
        let control = compare(&same, limit);
        for (period, names, expected) in [
            (Some(64), names, true),
            (Some(1), names, false),
            (None, names, false),
            (Some(0), names, false),
            (Some(64), None, false),
            (Some(64), Some((&b""[..], &b"nanoseconds"[..])), false),
            (Some(64), Some((&b"cpu"[..], &b""[..])), false),
            (Some(64), Some((&b"cycles"[..], &b"nanoseconds"[..])), false),
            (Some(64), Some((&b"cpu"[..], &b"ns"[..])), false),
        ] {
            let after = period_context_fixture(true, period, names);
            let result = compare(&after, limit);
            assert_eq!(result["before"]["recording"]["pprof"]["period"], 1);
            assert_eq!(
                result["after"]["recording"]["pprof"]["period"],
                serde_json::json!(period.filter(|&value| value != 0))
            );
            assert_eq!(result["diff"], control["diff"]);
            assert_eq!(result["before"]["selection"]["weight"], 1);
            assert_eq!(result["after"]["selection"]["weight"], 8);
            assert_eq!(result["diff"]["rows"][0]["before"]["own"], 1);
            assert_eq!(result["diff"]["rows"][0]["after"]["own"], 8);
            for command in ["diff", "report"] {
                let ran = run_with(&[command, path_str, "-", "--sort", "weight"], &after);
                assert_eq!((ran.status, ran.err.as_str()), (0, ""));
                assert_eq!(
                    ran.out
                        .contains("Recorded pprof sampling periods differ (1 before, 64 after"),
                    expected
                );
                if expected {
                    assert!(ran.out.contains("selected weights are unchanged"));
                }
            }
        }
    }
    // Non-pprof time recording: no period comparison is inferred.
    let chrome = br#"[{"name":"work","ph":"X","ts":0,"dur":20,"pid":1,"tid":1}]"#;
    let result = compare(chrome, "0");
    assert!(result["after"]["recording"].get("pprof").is_none());
    for command in ["diff", "report"] {
        let ran = run_with(&[command, path_str, "-", "--sort", "weight"], chrome);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        assert!(!ran.out.contains("Recorded pprof sampling periods differ"));
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn pprof_period_mismatch_does_not_compare_lossily_decoded_names() {
    let path = std::env::temp_dir().join(format!(
        "ev-pprof-period-lossy-{}.pprof",
        std::process::id()
    ));
    let before = period_context_fixture(false, Some(1), Some((&b"\xff"[..], &b"bytes"[..])));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(&before).unwrap();
    drop(file);
    let after = period_context_fixture(true, Some(64), Some((&b"\xfe"[..], &b"bytes"[..])));
    let result = run_with(&["diff", path.to_str().unwrap(), "-", "--json"], &after);
    assert_eq!((result.status, result.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(json["before"]["recording"]["pprof"]["period_type"], "�");
    assert_eq!(json["after"]["recording"]["pprof"]["period_type"], "�");
    for command in ["diff", "report"] {
        let ran = run_with(
            &[command, path.to_str().unwrap(), "-", "--sort", "weight"],
            &after,
        );
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        assert!(!ran.out.contains("Recorded pprof sampling periods differ"));
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn observed_line_diff_reports_coordinates_without_changing_logical_diff() {
    let fixture = |line| {
        // Positive line after the image is an observed source location.
        format!(
            "Call graph:\n  12 Thread_1\n    8 work (in app) + 1 same.rs:{line}\n    4 work (in app) + 2\n"
        )
    };
    let before = fixture(7);
    let after = fixture(9);
    let path =
        std::env::temp_dir().join(format!("ev-observed-line-diff-{}.txt", std::process::id()));
    let mut disk = std::fs::File::create_new(&path).unwrap();
    disk.write_all(before.as_bytes()).unwrap();
    drop(disk);
    let file = path.to_str().unwrap();
    let result = run_with(
        &["diff", file, "-", "--by", "observed-line", "--json"],
        after.as_bytes(),
    );
    assert_eq!((result.status, result.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&result.out).unwrap();
    let d = &json["diff"];
    assert_eq!(d["by"], "observed-line");
    assert_eq!(d["changed"], 2);
    assert_eq!(d["unknown"]["before"]["own"], 4);
    assert_eq!(d["unknown"]["after"]["own"], 4);
    let rows = d["rows"].as_array().unwrap();
    assert_eq!(
        (rows[0]["name"].as_str(), rows[0]["line"].as_u64()),
        (Some("same.rs"), Some(7))
    );
    assert_eq!(
        (rows[1]["name"].as_str(), rows[1]["line"].as_u64()),
        (Some("same.rs"), Some(9))
    );
    for command in ["diff", "report"] {
        let result = run_with(
            &[command, file, "-", "--by", "observed-line"],
            after.as_bytes(),
        );
        assert_eq!((result.status, result.err.as_str()), (0, ""));
        assert!(result.out.contains("same.rs:7"));
        assert!(result.out.contains("same.rs:9"));
        assert!(
            result
                .out
                .contains("No build or source identity is verified")
        );
    }
    let normal = run_with(&["diff", file, "-", "--json"], after.as_bytes());
    assert_eq!((normal.status, normal.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&normal.out).unwrap();
    assert_eq!(json["diff"]["changed"], 0);
    let higher = after
        .replace("12 Thread_1", "13 Thread_1")
        .replace("8 work", "9 work");
    let normal = run_with(
        &["diff", file, "-", "--sort", "weight", "--json"],
        higher.as_bytes(),
    );
    assert_eq!((normal.status, normal.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&normal.out).unwrap();
    let rows = json["diff"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows.iter().all(|row| row.get("line").is_none()));
    for args in [
        vec![
            "diff",
            file,
            "-",
            "--by",
            "observed-line",
            "--cost",
            "total",
        ],
        vec![
            "diff",
            file,
            "-",
            "--by",
            "observed-line",
            "--alias",
            "app=other",
        ],
        vec!["report", file, "--by", "observed-line"],
    ] {
        assert_eq!(run_with(&args, after.as_bytes()).status, 2, "{args:?}");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn observed_line_top_discloses_unknown_bucket() {
    let fixture =
        b"Call graph:\n  12 Thread_1\n    8 work (in app) + 1 same.rs:9\n    4 work (in app) + 2\n";
    let top = run_with(&["top", "-", "--by", "observed-line", "--json"], fixture);
    assert_eq!((top.status, top.err.as_str()), (0, ""));
    let json: serde_json::Value = serde_json::from_str(&top.out).unwrap();
    assert_eq!(json["groups"]["rows"][0]["line"], 9);
    assert_eq!(json["groups"]["source_line_evidence"]["observed"], 8);
    let top = run_with(&["top", "-", "--by", "observed-line"], fixture);
    assert_eq!((top.status, top.err.as_str()), (0, ""));
    assert!(
        top.out.contains(
            "The unknown group combines symbol metadata and missing source-line evidence."
        )
    );
}

#[test]
fn same_file_comparison_keeps_independent_track_and_range_selections() {
    let input = br#"[{"name":"work","ph":"X","ts":0,"dur":8,"pid":1,"tid":1},
        {"name":"work","ph":"X","ts":10,"dur":12,"pid":1,"tid":2}]"#;
    let temp = |side| {
        std::env::temp_dir().join(format!(
            "ev-same-file-comparison-{}-{side}.json",
            std::process::id()
        ))
    };
    let before = temp("before");
    let duplicate = temp("duplicate");
    for path in [&before, &duplicate] {
        let mut file = std::fs::File::create_new(path).unwrap();
        file.write_all(input).unwrap();
    }
    let file = before.to_str().unwrap();
    let other = duplicate.to_str().unwrap();
    let scope = [
        "--before-track",
        "1",
        "--track",
        "2",
        "--before-range",
        "0ns..4000ns",
        "--range",
        "10000ns..17000ns",
        "--sort",
        "weight",
    ];
    for (command, json) in [("diff", true), ("diff", false), ("report", false)] {
        let compare = |after| {
            let mut args = vec![command, file, after];
            args.extend_from_slice(&scope);
            if json {
                args.push("--json");
            }
            run(&args)
        };
        let same = compare(file);
        let separate = compare(other);
        assert_eq!((same.status, same.err.as_str()), (0, ""));
        assert_eq!((separate.status, separate.err.as_str()), (0, ""));
        assert_eq!(same.out, separate.out.replace(other, file));
        if json {
            let value: serde_json::Value = serde_json::from_str(&same.out).unwrap();
            assert_eq!(value["before"]["selection"]["weight"], 4000);
            assert_eq!(value["after"]["selection"]["weight"], 7000);
            assert_eq!(value["diff"]["changed"], 1);
            assert_eq!(value["diff"]["rows"][0]["before"]["own"], 4000);
            assert_eq!(value["diff"]["rows"][0]["after"]["own"], 7000);
        }
    }
    // A run is an error for a saved JSON file; reuse must not hide it.
    // A missing track on either side must also fail on that side.
    for options in [
        &["--run", "1"][..],
        &["--before-run", "1"],
        &["--before-track", "99"],
        &["--track", "99"],
    ] {
        let compare = |after| {
            let mut args = vec!["diff", file, after];
            args.extend_from_slice(options);
            run(&args)
        };
        let same = compare(file);
        let separate = compare(other);
        assert_eq!(same.status, 1);
        assert_eq!(same.status, separate.status);
        assert_eq!(same.out, "");
        assert_eq!(separate.out, "");
        assert_eq!(same.err, separate.err.replace(other, file));
    }
    let stdin = run_with(&["diff", file, "-", "--json"], input);
    assert_eq!((stdin.status, stdin.err.as_str()), (0, ""));
    let same = run(&["diff", file, file, "--json"]);
    assert_eq!((same.status, same.err.as_str()), (0, ""));
    let mut stdin: serde_json::Value = serde_json::from_str(&stdin.out).unwrap();
    let same: serde_json::Value = serde_json::from_str(&same.out).unwrap();
    stdin["after"]["recording"]["path"] = same["after"]["recording"]["path"].clone();
    assert_eq!(stdin, same);
    std::fs::remove_file(before).unwrap();
    std::fs::remove_file(duplicate).unwrap();
}

#[test]
fn same_file_comparison_matches_duplicate_file_for_equal_pprof_filters() {
    let before = label_comparison_fixture("same-file-before");
    let duplicate = label_comparison_fixture("same-file-duplicate");
    let file = before.to_str().unwrap();
    let other = duplicate.to_str().unwrap();
    for (before_label, after_label) in [
        ("phase=render", "phase=render"),
        ("phase=parse", "phase=render"),
    ] {
        for (command, json) in [("diff", true), ("diff", false), ("report", false)] {
            let compare = |after| {
                let mut args = vec![
                    command,
                    file,
                    after,
                    "--before-pprof-keep-label",
                    before_label,
                    "--pprof-keep-label",
                    after_label,
                    "--sort",
                    "weight",
                ];
                if json {
                    args.push("--json");
                }
                run(&args)
            };
            let same = compare(file);
            let separate = compare(other);
            assert_eq!((same.status, same.err.as_str()), (0, ""));
            assert_eq!((separate.status, separate.err.as_str()), (0, ""));
            assert_eq!(same.out, separate.out.replace(other, file));
            if json {
                let value: serde_json::Value = serde_json::from_str(&same.out).unwrap();
                let weight = if before_label == after_label { 11 } else { 7 };
                assert_eq!(value["before"]["selection"]["weight"], weight);
                assert_eq!(value["after"]["selection"]["weight"], 11);
            }
        }
    }
    std::fs::remove_file(before).unwrap();
    std::fs::remove_file(duplicate).unwrap();
}

#[test]
fn top_function_chooses_rows_and_keeps_the_denominator() {
    let fixture =
        b"main;sort<A>;swap 30\nmain;sort<A> 20\nmain;sort<B> 10\nmain;sort<B>;sort<A> 15\n\
                    main;Sort 5\nmain 20\n";
    let query = |extra: &[&str]| {
        let args = [&["top", "--format", "folded", "-"], extra].concat();
        let ran = run_with(&args, fixture);
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        ran.out
    };
    let out = query(&["--function", "sort<"]);
    let (_, table) = out.split_once("\n\n").unwrap();
    assert_eq!(
        table.split_once("Functions").unwrap().1,
        concat!(
            " named \"sort<\" by own cost (2 of 2; own cost of all 45, 45.00%)\n",
            "  own    own%  total  total%  function\n",
            "   35  35.00%     65  65.00%  sort<A>\n",
            "   10  10.00%     25  25.00%  sort<B>\n",
        )
    );
    // the sum is of what matches, not of what the limit shows.
    let json = |extra: &[&str]| {
        let out = query(&[extra, &["--json"]].concat());
        serde_json::from_str::<serde_json::Value>(&out).unwrap()
    };
    let one = json(&["--function", "sort<", "--limit", "1", "--sort", "name"]);
    assert_eq!(one["selection"]["weight"], 100);
    assert_eq!(one["functions"]["count"], 2);
    assert_eq!(one["functions"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(
        one["functions"]["matching"],
        serde_json::json!({"name_contains": "sort<", "own": 45})
    );
    assert_eq!(json(&[])["functions"].get("matching"), None);
    assert!(query(&["--function", "nope"]).ends_with("No function in the selection matches.\n"));
}

#[test]
fn a_rust_method_is_found_without_the_bracket_of_its_type() {
    let input =
        b"main;<app::Reader>::next 3\nmain;<app::Reader as Iterator>::next 4\nmain;next 5\n";
    for (text, names) in [
        ("Reader::next", &["<app::Reader>::next"][..]),
        ("<app::Reader>::next", &["<app::Reader>::next"]),
        ("Iterator::next", &["<app::Reader as Iterator>::next"]),
        ("Reader::other", &[]),
    ] {
        let top = run_with(&["top", "-", "--function", text, "--json"], input);
        let top: serde_json::Value = serde_json::from_str(&top.out).unwrap();
        let rows = top["functions"]["rows"].as_array().unwrap();
        let found: Vec<_> = rows
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect();
        assert_eq!(found, names, "{text}");
        // callers starts at the same functions.
        let callers = run_with(&["callers", "-", "--function", text], input);
        for name in names {
            assert!(callers.out.contains(name), "{}", callers.out);
        }
        assert_eq!(callers.out.contains("No function"), names.is_empty());
    }
}

/// Exact stacks of one thread, `a` 0 to 10 ms, `b` to 30 and `a` to 40,
/// and its requests, 0 to 15 ms and 20 to 40. Times are wall time, as a
/// recorder of context switches writes them.
const REQUESTS: &str = r#"{"meta":{"preprocessedProfileVersion":49},"threads":[
  {"name":"serve","processName":"server","pid":7,"tid":9,
   "stringArray":["a","b","request"],
   "funcTable":{"length":2,"name":[0,1]},
   "frameTable":{"length":2,"func":[0,1]},
   "stackTable":{"length":2,"frame":[0,1],"prefix":[null,null]},
   "samples":{"length":3,"stack":[0,1,0],"time":[0,10,30],"weight":[10,20,10],
              "weightType":"tracing-ms"},
   "markers":{"length":2,"name":[2,2],"phase":[1,1],"startTime":[0,20],"endTime":[15,40],
              "data":[{"name":"GET /a"},{"type":"Text","name":"GET /b"}]}}]}"#;

#[test]
fn interval_markers_of_firefox_choose_the_stacks_of_their_thread() {
    let ask = |args: &[&str]| {
        let ran = run_with(args, REQUESTS.as_bytes());
        assert_eq!(ran.status, 0, "{}", ran.err);
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    let listed = ask(&["spans", "-", "--json"]);
    let request = &listed["spans"]["names"][0];
    assert_eq!(request["name"], "request", "{listed}");
    assert_eq!(request["occurrences"], 2);
    assert_eq!(request["longest_ns"], 20_000_000);
    for choice in [
        ["--nth", "2"],
        ["--longer", "16ms"],
        ["--slowest", "1"],
        ["--labelled", "GET /b"],
    ] {
        let args = [&["top", "-", "--during", "request", "--json"], &choice[..]].concat();
        let top = ask(&args);
        let selected = &top["selection"];
        assert_eq!(selected["tracks"], serde_json::json!([1]), "{top}");
        assert_eq!(selected["weight"], 20_000_000);
        let costs: Vec<_> = top["functions"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (row["name"].as_str().unwrap(), row["own"].as_u64().unwrap()))
            .collect();
        assert_eq!(costs.len(), 2);
        assert!(costs.contains(&("a", 10_000_000)) && costs.contains(&("b", 10_000_000)));
    }
    // the thread stays what is shown, and its spans are not added to it.
    for args in [
        &["top", "-", "--json"][..],
        &["top", "-", "--track", "all", "--json"],
    ] {
        let top = ask(args);
        assert_eq!(top["selection"]["tracks"], serde_json::json!([1]));
        assert_eq!(top["selection"]["weight"], 40_000_000);
    }
}

/// A file for the length of a test.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str, text: &str) -> Self {
        let path = std::env::temp_dir().join(format!("ev-{name}-{}.json", std::process::id()));
        std::fs::write(&path, text).unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A Firefox file with the stacks `main` (0) and `main > work` (1), and
/// these members in its threads.
fn firefox(threads: &[&str]) -> String {
    format!(
        r#"{{"meta":{{"preprocessedProfileVersion":58}},"shared":{{
            "stringArray":["pulse","paint","main","work"],
            "funcTable":{{"length":2,"name":[2,3]}},
            "frameTable":{{"length":2,"func":[0,1]}},
            "stackTable":{{"length":2,"frame":[0,1],"prefix":[null,0]}}}},
            "threads":[{{{}}}]}}"#,
        threads.join("},{")
    )
}

/// The functions with cost of their own in an answer of `top --json`.
fn own_costs(args: &[&str], stdin: &str) -> Vec<(String, u64)> {
    let ran = run_with(&[args, &["--json"]].concat(), stdin.as_bytes());
    assert_eq!(ran.status, 0, "{}", ran.err);
    let top: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let rows = top["functions"]["rows"].as_array().unwrap();
    rows.iter()
        .map(|row| {
            (
                row["name"].as_str().unwrap().into(),
                row["own"].as_u64().unwrap(),
            )
        })
        .filter(|&(_, own)| own > 0)
        .collect()
}

#[test]
fn spans_of_a_clock_below_zero_line_up_with_samples_of_another_file() {
    let samples = |first: i64| {
        let times: Vec<_> = (0..10).map(|i| (first + i).to_string()).collect();
        firefox(&[&format!(
            r#""name":"cpu","samples":{{"length":10,"stack":[0,0,0,0,0,1,1,1,1,1],"time":[{}]}}"#,
            times.join(",")
        )])
    };
    let spans = |first: i64, from: i64| {
        firefox(&[&format!(
            r#""name":"log","markers":{{"length":2,"name":[1,0],"phase":[0,1],
               "startTime":[{first},{from}],"endTime":[null,{}]}}"#,
            from + 2
        )])
    };
    // `main` runs for five samples and then `work` does. whichever clock
    // starts below zero, the span is open during the second and third.
    for (name, samples, spans) in [
        ("neither", samples(0), spans(0, 1)),
        ("the spans", samples(0), spans(-5, 1)),
        ("the samples", samples(-3), spans(-2, -2)),
        ("both", samples(-3), spans(-5, -2)),
    ] {
        let cpu = Scratch::new(&format!("clock-{}", name.replace(' ', "-")), &samples);
        let args = [
            "top",
            cpu.path(),
            "--during",
            "pulse",
            "--spans",
            "-",
            "--anchor",
            "0=0",
        ];
        assert_eq!(own_costs(&args, &spans), [("main".into(), 2)], "{name}");
    }
}

#[test]
fn speedscope_spans_below_zero_line_up_with_samples_of_another_file() {
    let file = |profile: &str| {
        format!(
            r#"{{"$schema":"https://www.speedscope.app/file-format-schema.json",
               "shared":{{"frames":[{{"name":"main"}},{{"name":"work"}},{{"name":"pulse"}}]}},
               "profiles":[{{"name":"one","unit":"milliseconds",{profile}}}]}}"#
        )
    };
    // `main` runs for five milliseconds and then `work` does.
    let samples = |first: i64| {
        file(&format!(
            r#""type":"sampled","startValue":{first},"endValue":{},
               "samples":[[0],[0],[0],[0],[0],[1],[1],[1],[1],[1]],
               "weights":[1,1,1,1,1,1,1,1,1,1]"#,
            first + 10
        ))
    };
    let spans = |first: i64, from: i64| {
        file(&format!(
            r#""type":"evented","startValue":{first},"endValue":{to},
               "events":[{{"type":"O","frame":2,"at":{from}}},{{"type":"C","frame":2,"at":{to}}}]"#,
            to = from + 2
        ))
    };
    // whichever clock starts below zero, the span is open during the
    // second and third sample.
    for (name, samples, spans) in [
        ("neither", samples(0), spans(0, 1)),
        ("the spans", samples(0), spans(-5, 1)),
        ("the samples", samples(-3), spans(-2, -2)),
        ("both", samples(-3), spans(-5, -2)),
    ] {
        let cpu = Scratch::new(&format!("scope-{}", name.replace(' ', "-")), &samples);
        let args = [
            "top",
            cpu.path(),
            "--during",
            "pulse",
            "--spans",
            "-",
            "--anchor",
            "0=0",
        ];
        assert_eq!(
            own_costs(&args, &spans),
            [("main".into(), 2_000_000)],
            "{name}"
        );
    }
}

#[test]
fn samples_of_another_thread_than_the_spans_are_told() {
    let cpu = r#""name":"A","tid":"44","samples":{"length":3,"stack":[1,1,1],"time":[0,1,2]}"#;
    let log = r#""name":"B","tid":"45",
        "markers":{"length":1,"name":[0],"phase":[1],"startTime":[1],"endTime":[3]}"#;
    let doc = firefox(&[cpu, log]);
    let said = "No timed stacks here are known to be of a thread with these spans. \
                The default, track 1, is of another thread.";
    for (command, track, tells) in [
        ("top", None, true),
        ("report", None, true),
        ("top", Some("1"), false),
    ] {
        let mut args = vec![command, "-", "--during", "pulse"];
        args.extend(track.iter().flat_map(|&track| ["--track", track]));
        let ran = run_with(&args, doc.as_bytes());
        assert_eq!(ran.status, 0, "{}", ran.err);
        assert_eq!(ran.out.contains(said), tells, "{args:?}: {}", ran.out);
    }
    // a thread id that is no integer is not kept, and the processes differ.
    let one = |thread: &str| firefox(&[thread]);
    let samples = Scratch::new(
        "other-process",
        &one(&cpu.replace(r#""tid""#, r#""pid":"1","tid""#)),
    );
    let spans = one(&log.replace(r#""tid":"45""#, r#""pid":"2","tid":"44.1""#));
    let args = [
        "top",
        samples.path(),
        "--during",
        "pulse",
        "--spans",
        "-",
        "--anchor",
        "0=0",
    ];
    let ran = run_with(&args, spans.as_bytes());
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert!(ran.out.contains(said), "{}", ran.out);
}

#[test]
fn fractions_of_a_nanosecond_can_move_a_sample_out_of_a_span() {
    let file = |body: &str| {
        format!(
            r#"{{"$schema":"https://www.speedscope.app/file-format-schema.json",
               "shared":{{"frames":[{{"name":"a"}},{{"name":"b"}},{{"name":"c"}},{{"name":"pulse"}}]}},
               "profiles":[{{"name":"one","unit":"nanoseconds",{body}}}]}}"#
        )
    };
    let samples = Scratch::new(
        "fractions",
        &file(
            r#""type":"sampled","startValue":-1.6,"endValue":1.4,
               "samples":[[0],[1],[2]],"weights":[1,1,1]"#,
        ),
    );
    let spans = file(
        r#""type":"evented","startValue":-1.1,"endValue":0.4,
           "events":[{"type":"O","frame":3,"at":-0.6},{"type":"C","frame":3,"at":0.4}]"#,
    );
    let args = [
        "top",
        samples.path(),
        "--during",
        "pulse",
        "--spans",
        "-",
        "--anchor",
        "0=0",
    ];
    // a documented limit, not what is wanted. the samples lie at -1.6,
    // -0.6 and 0.4, so the span from -0.6 to 0.4 holds b. each file
    // rounds its start and the distances from it: the samples come to
    // -2, -1 and 0, the span to 0..1, and that holds c.
    assert_eq!(own_costs(&args, &spans), [("c".into(), 1)]);
    let ran = run_with(&[&args[..], &["--json"]].concat(), spans.as_bytes());
    let top: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(top["recording"]["origin_ns"], "-2");
    let windows = &top["selection"]["windows"];
    assert_eq!(windows["ranges_ns"], serde_json::json!([[2, 3]]));
}

/// Spans named `query` beside samples of 1 ms, as a speedscope file. The
/// stacks are given as one letter each: p parse, r run, l lock, i idle.
fn queries(stacks: &str, spans: &[(f64, f64)]) -> String {
    let samples: Vec<_> = stacks
        .bytes()
        .map(|stack| format!("[{}]", b"prli".iter().position(|&b| b == stack).unwrap()))
        .collect();
    let weights = vec!["1"; samples.len()].join(",");
    let events: Vec<_> = spans
        .iter()
        .flat_map(|(from, to)| {
            [("O", from), ("C", to)]
                .map(|(kind, at)| format!(r#"{{"type":"{kind}","frame":4,"at":{at}}}"#))
        })
        .collect();
    format!(
        r#"{{"$schema":"https://www.speedscope.app/file-format-schema.json","shared":{{"frames":[
           {{"name":"parse"}},{{"name":"run"}},{{"name":"lock"}},{{"name":"idle"}},{{"name":"query"}}]}},
           "profiles":[
           {{"type":"sampled","name":"stacks","unit":"milliseconds","startValue":0,"endValue":{},
             "samples":[{}],"weights":[{weights}]}},
           {{"type":"evented","name":"queries","unit":"milliseconds","startValue":0,"endValue":100,
             "events":[{}]}}]}}"#,
        samples.len(),
        samples.join(","),
        events.join(",")
    )
}

/// Three ordinary queries, one of which waits for a lock for 1 ms, and a
/// slow one that waits for 4 ms.
fn one_slow_query() -> String {
    queries(
        "priprlipriprlllli",
        &[(0.0, 2.0), (3.0, 6.0), (7.0, 9.0), (10.0, 16.0)],
    )
}

#[test]
fn a_comparison_can_choose_other_occurrences_before() {
    let file = Scratch::new("before-choice", &one_slow_query());
    let compared = |more: &[&str]| {
        let args = [
            "diff",
            file.path(),
            file.path(),
            "--during",
            "query",
            "--json",
        ];
        let ran = run(&[&args, more].concat());
        assert_eq!(ran.status, 0, "{}", ran.err);
        let diff: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        ["before", "after"].map(|side| {
            let selection = &diff[side]["selection"];
            let during = &selection["during"];
            (
                during["chosen"].as_u64().unwrap(),
                selection["weight"].as_u64().unwrap() / 1_000_000,
            )
        })
    };
    // what is asked of after holds for both, until before has its own.
    assert_eq!(compared(&["--slowest", "1"]), [(1, 6), (1, 6)]);
    for (before, chosen) in [
        (&["--before-longer", "0"][..], (4, 13)),
        (&["--before-nth", "1,3"], (2, 4)),
        (&["--before-longer", "3ms"], (2, 9)),
        (&["--before-slowest", "2"], (2, 9)),
        // they are intersected as the others are.
        (&["--before-nth", "1,2,3", "--before-slowest", "1"], (1, 3)),
    ] {
        for after in [&["--slowest", "1"][..], &["--nth", "4", "--longer", "5ms"]] {
            let got = compared(&[before, after].concat());
            assert_eq!(got, [chosen, (1, 6)], "{before:?} {after:?}");
        }
        assert_eq!(compared(before), [chosen, (4, 13)], "{before:?}");
    }
    let ran = run(&[
        "report",
        file.path(),
        file.path(),
        "--during",
        "query",
        "--slowest",
        "1",
        "--before-longer",
        "0",
    ]);
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert!(ran.out.contains("4 of 4 occurrences"), "{}", ran.out);
    assert!(ran.out.contains("1 of 4 occurrences"), "{}", ran.out);
    // one file is on both sides, so its name does not say which failed.
    for (option, side) in [("--nth", "AFTER: "), ("--before-nth", "BEFORE: ")] {
        let number = |of: &str| if of == option { "9" } else { "1" };
        let choice = ["--nth", "--before-nth"].map(|of| [of, number(of)]);
        let args = ["diff", file.path(), file.path(), "--during", "query"];
        let ran = run(&[&args, &choice.concat()[..]].concat());
        assert_eq!(ran.status, 1, "{}", ran.out);
        assert!(ran.err.contains(side), "{}", ran.err);
        assert!(ran.err.contains("has the number 9"), "{}", ran.err);
    }
}

/// What `command` says of `file` against itself, per occurrence of `query`.
fn each(command: &str, file: &Scratch, more: &[&str]) -> Ran {
    let args = [
        command,
        file.path(),
        file.path(),
        "--during",
        "query",
        "--each",
    ];
    run(&[&args, more].concat())
}

/// Whether the lines stand in the text in this order.
fn assert_lines(text: &str, lines: &[&str]) {
    let mut rest = text.lines();
    for line in lines {
        assert!(rest.any(|l| l.trim_end() == *line), "{line}\n\n{text}");
    }
}

#[test]
fn a_comparison_per_occurrence_leads_with_what_the_slow_one_waits_for() {
    let file = Scratch::new("each", &one_slow_query());
    let choice = ["--slowest", "1", "--before-nth", "1,2,3"];
    // 1 ms of lock in three queries is 333.33 us in each.
    let ran = each("diff", &file, &choice);
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert_lines(
        &ran.out,
        &[
            "Mean weight of one occurrence: 2.33 ms before (of 3), 6.00 ms after (of 1), +3.67 ms.",
            "Change in own cost for one occurrence, by weight (1 of 1 changed; 2 unchanged)",
            "     before    after    change     share  function",
            "  333.33 us  4.00 ms  +3.67 ms  +52.38pp  lock",
        ],
    );
    let ran = each("report", &file, &choice);
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert_lines(
        &ran.out,
        &[
            "The largest change in own cost for one occurrence, by weight, is `lock`: \
             +3.67 ms (+52.38pp).",
            "## Change in own cost for one occurrence, by weight",
            "Mean weight of one occurrence: 2.33 ms before (of 3), 6.00 ms after (of 1), +3.67 ms.",
            "| 1 | `lock` |  | 333.33 us | 4.00 ms | +3.67 ms | +52.38pp |  |",
        ],
    );
    // json keeps the sums, and says what to divide them by.
    let ran = each("diff", &file, &[&choice[..], &["--json"]].concat());
    let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let diff = &json["diff"];
    assert_eq!(diff["sort"], "weight");
    let side = |counted| serde_json::json!({"counted": counted, "left_out": 0, "overlapping": 0});
    assert_eq!(
        diff["each"],
        serde_json::json!({"before": side(3), "after": side(1)})
    );
    let costs = |ms: u64| serde_json::json!({"own": ms * 1_000_000, "total": ms * 1_000_000});
    let row = &diff["rows"][0];
    assert_eq!(
        (&row["name"], &row["before"], &row["after"]),
        (&"lock".into(), &costs(1), &costs(4))
    );
    // without the option nothing is said of it.
    let args = ["diff", file.path(), file.path(), "--json"];
    assert!(!run(&args).out.contains("\"each\""));
    // an order that is asked for is kept.
    let ran = each("diff", &file, &[&choice[..], &["--sort", "share"]].concat());
    assert!(
        ran.out.contains("for one occurrence, by share (3 of 3"),
        "{}",
        ran.out
    );
}

#[test]
fn an_occurrence_without_samples_counts_and_one_outside_them_does_not() {
    // the second lies between two samples. the last is after all of them.
    let spans = [
        (0.0, 2.0),
        (2.2, 2.8),
        (3.0, 6.0),
        (7.0, 9.0),
        (10.0, 16.0),
        (40.0, 41.0),
    ];
    let file = Scratch::new("each-empty", &queries("priprlipriprlllli", &spans));
    let ran = each("diff", &file, &["--nth", "5,6", "--before-nth", "1,2,3,4"]);
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert_lines(
        &ran.out,
        &[
            "Mean weight of one occurrence: 1.75 ms before (of 4), 6.00 ms after (of 1), +4.25 ms.",
            "Not counted, as they lie outside the range or the recorded samples: 0 before, 1 after.",
            "  250.00 us  4.00 ms    +3.75 ms  +52.38pp  lock",
            "  750.00 us  1.00 ms  +250.00 us  -26.19pp  parse",
        ],
    );
    // so does the range, and one that it cuts counts as one.
    let ran = each("diff", &file, &["--range", "4..8", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
    let side = &json["diff"]["each"]["after"];
    assert_eq!(
        (&side["counted"], &side["left_out"]),
        (&2.into(), &4.into())
    );
    // with none left there is nothing to divide by.
    let ran = each("diff", &file, &["--before-nth", "6"]);
    assert_eq!(ran.status, 1, "{}", ran.out);
    assert!(
        ran.err.contains("no chosen occurrence of BEFORE"),
        "{}",
        ran.err
    );
}

#[test]
fn an_anchor_can_lie_below_zero() {
    let file = |body: &str| {
        format!(
            r#"{{"$schema":"https://www.speedscope.app/file-format-schema.json",
               "shared":{{"frames":[{{"name":"main"}},{{"name":"work"}},{{"name":"pulse"}}]}},
               "profiles":[{{"name":"one","unit":"milliseconds",{body}}}]}}"#
        )
    };
    let samples = Scratch::new(
        "anchor",
        &file(
            r#""type":"sampled","startValue":-1,"endValue":5,
               "samples":[[0],[0],[0],[1],[1],[1]],"weights":[1,1,1,1,1,1]"#,
        ),
    );
    // the span is open during the second and third sample.
    let spans = file(
        r#""type":"evented","startValue":-5,"endValue":-2,
           "events":[{"type":"O","frame":2,"at":-4},{"type":"C","frame":2,"at":-2}]"#,
    );
    let asked = ["top", samples.path(), "--during", "pulse", "--spans", "-"];
    for (anchor, there, here) in [
        (&["--anchor=-5=-1"][..], -5_000_000, -1_000_000),
        (&["--anchor", "-5ms=-1000us"][..], -5_000_000, -1_000_000),
        (&["--anchor=-4000000ns=0"][..], -4_000_000, 0),
        (&["--anchor=0=4"][..], 0, 4_000_000),
    ] {
        let args = [&asked, anchor].concat();
        assert_eq!(
            own_costs(&args, &spans),
            [("main".into(), 2_000_000)],
            "{anchor:?}"
        );
        let ran = run_with(&[&args[..], &["--json"]].concat(), spans.as_bytes());
        let top: serde_json::Value = serde_json::from_str(&ran.out).unwrap();
        let during = &top["selection"]["during"];
        assert_eq!(during["anchor_ns"], serde_json::json!([there, here]));
    }
    // times that 64 bits with a sign cannot hold.
    let far = "--anchor=-18446744073709551615ns=-18446744073706551615ns";
    let ran = run_with(&[&asked, &[far, "--json"][..]].concat(), spans.as_bytes());
    assert_eq!(ran.status, 0, "{}", ran.err);
    assert!(ran.out.contains("-18446744073709551615"), "{}", ran.out);
    for bad in ["--5=0", "-=0", "- 5=0", "+5=0", "0=5-"] {
        let ran = run_with(&[&asked, &["--anchor", bad][..]].concat(), spans.as_bytes());
        assert_eq!(ran.status, 2, "{bad}: {}", ran.out);
        assert!(
            ran.err.contains("--anchor takes THERE=HERE"),
            "{bad}: {}",
            ran.err
        );
    }
}

#[test]
fn a_chrome_span_without_a_thread_id_can_be_of_any_thread() {
    let node = r#"{"id":1,"callFrame":{"functionName":"main","scriptId":"1","url":"a.js",
        "lineNumber":0,"columnNumber":0}}"#;
    let trace = |ids: &str| {
        format!(
            r#"{{"traceEvents":[{{"ph":"P","name":"CpuProfile","pid":1,"tid":7,"ts":0,"args":
               {{"data":{{"cpuProfile":{{"nodes":[{node}],"startTime":0,"endTime":50,
               "samples":[1,1,1,1],"timeDeltas":[10,10,10,10]}}}}}}}},
               {{"ph":"X","name":"pulse",{ids}"ts":10,"dur":20}}]}}"#
        )
    };
    for (ids, tells) in [
        (r#""pid":1,"tid":8,"#, true),
        (r#""pid":1,"#, false),
        (r#""tid":7,"#, false),
        ("", false),
    ] {
        let args = ["top", "-", "--during", "pulse"];
        let ran = run_with(&args, trace(ids).as_bytes());
        assert_eq!(ran.status, 0, "{}", ran.err);
        let told = ran.out.contains("is of another thread");
        assert_eq!(told, tells, "{ids}: {}", ran.out);
    }
}

#[test]
fn the_markers_of_a_thread_ask_that_thread_whatever_its_id_is() {
    let busy = r#""samples":{"length":6,"stack":[1,1,1,1,1,1],"time":[0,1,2,3,4,5]}"#;
    let owner = r#""samples":{"length":3,"stack":[0,0,0],"time":[0,1,2]},
        "markers":{"length":1,"name":[0],"phase":[1],"startTime":[1],"endTime":[3]}"#;
    // an id of samply that is no integer, no id at all, an id that
    // another thread has too, and plain ones.
    for (a, b) in [
        (r#""tid":"44","#, r#""tid":"44.1","#),
        (r#""tid":"44","#, ""),
        ("", ""),
        (r#""tid":"44","#, r#""tid":"44","#),
        (r#""tid":"44","#, r#""tid":"45","#),
    ] {
        let doc = firefox(&[
            &format!(r#""name":"A","pid":"1",{a}{busy}"#),
            &format!(r#""name":"B","pid":"1",{b}{owner}"#),
        ]);
        let costs = own_costs(&["top", "-", "--during", "pulse"], &doc);
        assert_eq!(costs, [("main".into(), 2)], "{a} {b}");
    }
    // the spans of two threads with one id are not mixed either.
    let other = r#""samples":{"length":6,"stack":[1,1,1,1,1,1],"time":[0,1,2,3,4,5]},
        "markers":{"length":1,"name":[0],"phase":[1],"startTime":[4],"endTime":[6]}"#;
    let doc = firefox(&[
        &format!(r#""name":"A","tid":"44",{other}"#),
        &format!(r#""name":"B","tid":"44",{owner}"#),
    ]);
    let costs = own_costs(&["top", "-", "--during", "pulse", "--track", "2"], &doc);
    assert_eq!(costs, [("main".into(), 2)]);
}

#[test]
fn a_thread_that_is_in_the_file_twice_asks_its_own_spans() {
    // the spans are with the first of its two, as evp-wall writes them.
    let samples = r#""samples":{"length":6,"stack":[0,0,0,0,1,1],"time":[0,1,2,3,4,5]}"#;
    let pulse = |from: u32, to: u32| {
        format!(
            r#"{samples},"markers":{{"length":1,"name":[0],"phase":[1],
               "startTime":[{from}],"endTime":[{to}]}}"#
        )
    };
    let doc = firefox(&[
        &format!(r#""name":"A wall","pid":"1","tid":7,{}"#, pulse(1, 3)),
        &format!(r#""name":"A causes","pid":"1","tid":7,{samples}"#),
        &format!(r#""name":"B wall","pid":"1","tid":8,{}"#, pulse(3, 6)),
        &format!(r#""name":"B causes","pid":"1","tid":8,{samples}"#),
    ]);
    let ask = |track: &str| own_costs(&["top", "-", "--during", "pulse", "--track", track], &doc);
    assert_eq!(ask("1"), [("main".into(), 2)]);
    assert_eq!(ask("2"), [("main".into(), 2)]);
    assert_eq!(ask("4"), [("work".into(), 2), ("main".into(), 1)]);
    // both of them, where one has spans of its own.
    assert_eq!(ask("1,4"), [("main".into(), 6), ("work".into(), 4)]);
}

/// `outer` with `step` inlined into it, on two lines each, and a script
/// function with a line of its own.
const LINES: &str = r#"{"meta":{"preprocessedProfileVersion":58},"threads":[{"name":"t",
   "stringArray":["outer","step","tick","/src/app.rs","tick.js"],
   "funcTable":{"length":3,"name":[0,1,2],"fileName":[3,3,4],"lineNumber":[null,null,8]},
   "frameTable":{"length":5,"func":[0,1,0,1,2],"line":[30,12,31,13,11],
                 "inlineDepth":[0,1,0,1,0]},
   "stackTable":{"length":5,"frame":[0,1,2,3,4],"prefix":[null,0,null,2,0]},
   "samples":{"length":4,"stack":[1,3,2,4],"time":[0,1,2,3],"weight":[5,4,2,1]}}]}"#;

#[test]
fn firefox_frames_keep_their_lines_in_physical_answers_alone() {
    let ask = |args: &[&str], doc: &str| {
        let ran = run_with(&[args, &["--json"]].concat(), doc.as_bytes());
        assert_eq!((ran.status, ran.err.as_str()), (0, ""));
        serde_json::from_str::<serde_json::Value>(&ran.out).unwrap()
    };
    let top = ask(&["top", "-", "--by", "line"], LINES);
    let lines: Vec<_> = top["groups"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["name"].as_str().unwrap(),
                row["line"].as_u64().unwrap(),
                row["own"].as_u64().unwrap(),
                row["total"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        lines,
        [
            ("/src/app.rs", 12, 5, 5),
            ("/src/app.rs", 13, 4, 4),
            ("/src/app.rs", 31, 2, 6),
            ("tick.js", 11, 1, 1),
            ("/src/app.rs", 30, 0, 6),
        ]
    );
    let inline = ask(&["top", "-", "--by", "inline"], LINES);
    assert_eq!(
        inline["groups"]["inline_evidence"],
        serde_json::json!({
            "leaf_recorded_inline": 9,
            "leaf_unknown": 3,
            "stack_with_recorded_inline": 9,
            "stack_with_unknown": 12,
        })
    );
    let stacks = ask(&["stacks", "-"], LINES);
    let frames = &stacks["stacks"]["rows"][0]["frames"];
    assert_eq!(frames[0]["line"], 12, "{stacks}");
    assert_eq!(frames[0]["source_line_origin"], "observed");
    assert_eq!(frames[0]["recorded_inline"], true);
    assert_eq!(frames[1]["line"], 30);
    assert!(frames[1].get("recorded_inline").is_none());

    // questions about functions have the answer of a file without lines.
    let plain = LINES
        .replace(r#""line":[30,12,31,13,11],"#, "")
        .replace(r#""inlineDepth":[0,1,0,1,0]"#, r#""column":[0,0,0,0,0]"#);
    for (args, member) in [
        (&["top", "-"][..], "functions"),
        (&["top", "-", "--by", "file"], "groups"),
        (&["tree", "-"], "tree"),
        (&["callers", "-", "--function", "step"], "callers"),
    ] {
        let (with, without) = (ask(args, LINES), ask(args, &plain));
        assert!(!with[member].is_null(), "{with}");
        assert_eq!(with[member], without[member], "{args:?}");
    }
}
