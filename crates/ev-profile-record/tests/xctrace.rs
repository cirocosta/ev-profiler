//! The export of a bundle, with a script in the place of `xcrun`. The
//! real tool needs Xcode and a recording, which a test run has not.
#![cfg(target_os = "macos")]

use ev_profile_record::run::{Bounds, RunError};
use ev_profile_record::xctrace::{Export, ExportError, time_profile};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

/// A directory of its own with a bundle in it and a script as `xcrun`.
struct Stage {
    dir: PathBuf,
}

impl Stage {
    /// A tool that has a time profile and, as `xctrace` does for a run
    /// without them, fails when asked for signposts.
    fn new(name: &str, script: &str) -> Self {
        Self::raw(name, &format!("{NO_SIGNPOSTS}\n{script}"))
    }

    /// A tool that answers every query with `script`.
    fn raw(name: &str, script: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ev-record-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("run.trace")).unwrap();
        fs::create_dir_all(dir.join("plain")).unwrap();
        fs::write(dir.join("file.trace"), "").unwrap();
        let tool = dir.join("xcrun");
        fs::write(&tool, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }

    fn export(&self) -> Export {
        Export {
            xcrun: self.dir.join("xcrun"),
            xcode: None,
            bounds: Bounds {
                time: Duration::from_secs(30),
                bytes: 4096,
            },
        }
    }

    fn profile(&self, bundle: &str, run: Option<u32>) -> Result<String, ExportError> {
        time_profile(&self.dir.join(bundle), run, &self.export())
            .map(|bytes| String::from_utf8(bytes).unwrap())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const TWO: &str = "<trace-query-result>\
    <node xpath='//trace-toc[1]/run[1]/data[1]/table[17]'></node>\
    <node xpath='//trace-toc[1]/run[2]/data[1]/table[17]'></node>\
    </trace-query-result>";

const NO_SIGNPOSTS: &str = r#"case "$*" in *os-signpost*) exit 10;; esac"#;

#[test]
fn bundle_5_14_the_export_gets_the_resolved_path_and_one_query() {
    let stage = Stage::new("args", r#"printf '%s\n' "$@""#);
    let bundle = stage.dir.join("run.trace").canonicalize().unwrap();
    let bundle = bundle.to_str().unwrap();
    assert_eq!(
        stage.profile("run.trace", None).unwrap(),
        format!(
            "xctrace\nexport\n--input\n{bundle}\n--xpath\n\
             /trace-toc/run/data/table[@schema=\"time-profile\"]\n"
        )
    );
    // BUNDLE-3: through a path that is not the resolved one.
    assert_eq!(
        stage.profile("plain/../run.trace", Some(3)).unwrap(),
        format!(
            "xctrace\nexport\n--input\n{bundle}\n--xpath\n\
             /trace-toc/run[@number=\"3\"]/data/table[@schema=\"time-profile\"]\n"
        )
    );
}

#[test]
fn bundle_18_the_signposts_of_the_run_follow_its_time_profile() {
    // each export says which table it was asked for.
    let script = r#"for arg; do query=$arg; done
case "$query" in *os-signpost*) sleep 0.2;; esac
printf '<%s>' "$query""#;
    let stage = Stage::raw("both", script);
    assert_eq!(
        stage.profile("run.trace", Some(2)).unwrap(),
        "</trace-toc/run[@number=\"2\"]/data/table[@schema=\"time-profile\"]>\n\
         </trace-toc/run[@number=\"2\"]/data/table[@schema=\"os-signpost\"]>"
    );
    // signposts that are too many are not passed over.
    let script = r#"case "$*" in *os-signpost*) head -c 5000 /dev/zero;; *) printf ok;; esac"#;
    let stage = Stage::raw("flood", script);
    let error = stage.profile("run.trace", None).unwrap_err();
    assert!(
        matches!(error, ExportError::Run(RunError::TooMuch(4096))),
        "{error}"
    );
    // and a time profile that fails is the failure, whatever the
    // signposts did.
    let script =
        r#"case "$*" in *os-signpost*) printf ok;; *) echo 'no table' >&2; exit 10;; esac"#;
    let stage = Stage::raw("none", script);
    let error = stage.profile("run.trace", None).unwrap_err();
    assert_eq!(
        error.to_string(),
        "xctrace export failed (exit status: 10): no table"
    );
}

#[test]
fn bundle_3_4_only_a_trace_directory_reaches_the_tool() {
    // the script would fail the test by its output if it ran.
    let stage = Stage::new("kind", "printf ran");
    for path in ["plain", "file.trace"] {
        let error = stage.profile(path, None).unwrap_err();
        assert!(matches!(error, ExportError::NotBundle), "{path}: {error}");
    }
    let error = stage.profile("missing.trace", None).unwrap_err();
    assert!(matches!(error, ExportError::Open(_)), "{error}");
    assert!(error.to_string().starts_with("cannot open the bundle ("));
    assert_eq!(stage.profile("run.trace", None).unwrap(), "ran");
    fs::rename(stage.dir.join("run.trace"), stage.dir.join("RUN.TRACE")).unwrap();
    assert_eq!(stage.profile("RUN.TRACE", None).unwrap(), "ran");
}

#[test]
fn bundle_15_several_runs_need_a_choice() {
    let stage = Stage::new("runs", &format!("printf '%s' \"{TWO}\""));
    let error = stage.profile("run.trace", None).unwrap_err();
    assert!(
        matches!(&error, ExportError::Runs(runs) if runs == &[1, 2]),
        "{error}"
    );
    // a run that was asked for is what the tool was asked for.
    assert_eq!(stage.profile("run.trace", Some(2)).unwrap(), TWO);
}

#[test]
fn bundle_9_10_11_the_tool_is_bounded_and_its_failure_is_told() {
    let stage = Stage::new("fail", "echo 'Export failed: no such run' >&2; exit 10");
    let error = stage.profile("run.trace", Some(7)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "xctrace export failed (exit status: 10): Export failed: no such run"
    );
    let stage = Stage::new("much", "head -c 5000 /dev/zero");
    let error = stage.profile("run.trace", None).unwrap_err();
    assert!(
        matches!(error, ExportError::Run(RunError::TooMuch(4096))),
        "{error}"
    );
    let stage = Stage::new("long", "sleep 30");
    let mut export = stage.export();
    export.bounds.time = Duration::from_millis(200);
    let error = time_profile(&stage.dir.join("run.trace"), None, &export).unwrap_err();
    assert!(
        matches!(error, ExportError::Run(RunError::TooLong(_))),
        "{error}"
    );
    let mut export = stage.export();
    export.xcrun = stage.dir.join("no-such-tool");
    let error = time_profile(&stage.dir.join("run.trace"), None, &export).unwrap_err();
    assert!(
        error.to_string().starts_with("xcrun cannot be started ("),
        "{error}"
    );
}

#[test]
fn bundle_16_xcode_in_its_usual_place_is_the_second_try() {
    let script = r#"if [ -z "$DEVELOPER_DIR" ]; then echo 'requires Xcode' >&2; exit 1; fi
printf '%s' "$DEVELOPER_DIR""#;
    let stage = Stage::new("xcode", script);
    let mut export = stage.export();
    // whoever runs the tests may have named a developer directory.
    if std::env::var_os("DEVELOPER_DIR").is_none() {
        let error = time_profile(&stage.dir.join("run.trace"), None, &export).unwrap_err();
        assert_eq!(
            error.to_string(),
            "xctrace export failed (exit status: 1): requires Xcode"
        );
    }
    export.xcode = Some("/somewhere/Xcode".into());
    let found = time_profile(&stage.dir.join("run.trace"), None, &export).unwrap();
    let expected = std::env::var("DEVELOPER_DIR").unwrap_or("/somewhere/Xcode".into());
    assert_eq!(String::from_utf8(found).unwrap(), expected);
}
