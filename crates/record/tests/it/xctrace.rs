//! The export of a bundle, with a script in the place of `xctrace`.
//! The real tool needs Xcode and a recording, which a test run has not.

use crate::executable;
use evp_record::run::{Bounds, RunError};
use evp_record::xctrace::{ExportError, Exported, Signposts, Xctrace, export_run};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

/// A directory of its own with a bundle in it and a script as the tool.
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
        let stage = Self { dir };
        stage.script("xctrace", script);
        stage
    }

    /// An executable shell script in the stage.
    fn script(&self, name: &str, script: &str) -> PathBuf {
        let path = self.dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        executable(&path, script);
        path
    }

    fn xctrace(&self) -> Xctrace {
        Xctrace {
            tool: self.dir.join("xctrace"),
            developer_dir: None,
            bounds: Bounds {
                timeout: Duration::from_secs(30),
                max_bytes: 4096,
            },
        }
    }

    fn export(&self, bundle: &str, run: Option<u32>) -> Result<Exported, ExportError> {
        export_run(&self.dir.join(bundle), run, &self.xctrace())
    }

    fn profile(&self, bundle: &str, run: Option<u32>) -> Result<String, ExportError> {
        self.export(bundle, run)
            .map(|exported| String::from_utf8(exported.xml).unwrap())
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

const NO_SIGNPOSTS: &str = r#"case "$*" in *os-signpost*)
  echo "Export failed: The XPath expression did not match anything in this trace's table of contents." >&2
  exit 10;;
esac"#;

#[test]
fn bundle_the_export_gets_the_resolved_path_and_one_query() {
    let stage = Stage::new("args", r#"printf '%s\n' "$@""#);
    let bundle = stage.dir.join("run.trace").canonicalize().unwrap();
    let bundle = bundle.to_str().unwrap();
    assert_eq!(
        stage.profile("run.trace", None).unwrap(),
        format!(
            "export\n--input\n{bundle}\n--xpath\n\
             /trace-toc/run/data/table[@schema=\"time-profile\"]\n"
        )
    );
    // through a path that is not the resolved one.
    assert_eq!(
        stage.profile("plain/../run.trace", Some(3)).unwrap(),
        format!(
            "export\n--input\n{bundle}\n--xpath\n\
             /trace-toc/run[@number=\"3\"]/data/table[@schema=\"time-profile\"]\n"
        )
    );
}

#[test]
fn bundle_the_signposts_of_the_run_follow_its_time_profile() {
    // each export says which table it was asked for.
    let script = r#"for arg; do query=$arg; done
case "$query" in *os-signpost*) sleep 0.2;; esac
printf '<%s>' "$query""#;
    let stage = Stage::raw("both", script);
    let exported = stage.export("run.trace", Some(2)).unwrap();
    assert!(matches!(exported.signposts, Signposts::Read));
    assert_eq!(
        String::from_utf8(exported.xml).unwrap(),
        "</trace-toc/run[@number=\"2\"]/data/table[@schema=\"time-profile\"]>\n\
         </trace-toc/run[@number=\"2\"]/data/table[@schema=\"os-signpost\"]>"
    );
    // a run without a table of signposts is a run without signposts.
    let stage = Stage::new("absent", "printf profile");
    let exported = stage.export("run.trace", None).unwrap();
    assert!(matches!(exported.signposts, Signposts::Absent));
    assert_eq!(exported.xml, b"profile");
    // any other failure leaves the time profile, and is told.
    let script =
        r#"case "$*" in *os-signpost*) echo 'crashed' >&2; exit 139;; *) printf profile;; esac"#;
    let stage = Stage::raw("crash", script);
    let exported = stage.export("run.trace", None).unwrap();
    assert_eq!(exported.xml, b"profile");
    let Signposts::Failed(error) = exported.signposts else {
        panic!("{:?}", exported.signposts)
    };
    assert_eq!(error.to_string(), "failed (exit status: 139): crashed");
    // signposts that are too many are not passed over.
    let script = r#"case "$*" in *os-signpost*) head -c 5000 /dev/zero;; *) printf ok;; esac"#;
    let stage = Stage::raw("flood", script);
    let error = stage.profile("run.trace", Some(1)).unwrap_err();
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

/// A tool whose run has signposts and no time profile: a recording
/// with the `os_signpost` instrument alone.
const SIGNPOSTS_ALONE: &str = r#"case "$*" in *time-profile*)
  echo "Export failed: The XPath expression did not match anything in this trace's table of contents." >&2
  exit 10;;
esac
printf signposts"#;

#[test]
fn bundle_a_run_of_signposts_alone_is_a_recording_of_spans() {
    let stage = Stage::raw("alone", SIGNPOSTS_ALONE);
    let exported = stage.export("run.trace", None).unwrap();
    assert!(!exported.time_profile);
    assert!(matches!(exported.signposts, Signposts::Read));
    assert_eq!(exported.xml, b"signposts");
    // a run with neither is the failure of the tool, as before.
    let nothing = r#"echo "Export failed: The XPath expression did not match anything in this trace's table of contents." >&2; exit 10"#;
    let stage = Stage::raw("neither", nothing);
    let error = stage.profile("run.trace", Some(4)).unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("xctrace export failed (exit status: 10): Export failed: The XPath"),
        "{error}"
    );
    // no time profile, and the signposts could not be read: that
    // failure is the one to tell.
    let script = r#"case "$*" in *time-profile*)
  echo "The XPath expression did not match anything" >&2; exit 10;;
esac
echo crashed >&2; exit 139"#;
    let stage = Stage::raw("alone-crash", script);
    let error = stage.profile("run.trace", None).unwrap_err();
    assert_eq!(
        error.to_string(),
        "xctrace export failed (exit status: 139): crashed"
    );
}

#[test]
fn bundle_the_runs_of_both_tables_are_the_runs_of_the_bundle() {
    // run 1 has a time profile and signposts, run 2 signposts alone:
    // without a choice the signposts of run 2 would be read on the
    // clock of run 1.
    let one = "<node xpath='//trace-toc[1]/run[1]/data[1]/table[17]'></node>";
    let script = format!(
        r#"case "$*" in *os-signpost*) printf '%s' "{TWO}";; *) printf '%s' "{one}";; esac"#
    );
    let stage = Stage::raw("runs-both", &script);
    let error = stage.profile("run.trace", None).unwrap_err();
    assert!(
        matches!(&error, ExportError::AmbiguousRun(runs) if runs == &[1, 2]),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "the bundle holds 2 runs (1, 2): choose one with --run"
    );
    assert_eq!(
        stage.profile("run.trace", Some(1)).unwrap(),
        format!("{one}\n{TWO}")
    );
}

#[test]
fn bundle_only_a_trace_directory_reaches_the_tool() {
    // the script would fail the test by its output if it ran.
    let stage = Stage::new("kind", "printf ran");
    for path in ["plain", "file.trace"] {
        let error = stage.profile(path, None).unwrap_err();
        assert!(matches!(error, ExportError::NotBundle), "{path}: {error}");
    }
    let error = stage.profile("missing.trace", None).unwrap_err();
    assert!(matches!(error, ExportError::Resolve(_)), "{error}");
    assert!(error.to_string().starts_with("cannot open the bundle ("));
    assert_eq!(stage.profile("run.trace", None).unwrap(), "ran");
    fs::rename(stage.dir.join("run.trace"), stage.dir.join("RUN.TRACE")).unwrap();
    assert_eq!(stage.profile("RUN.TRACE", None).unwrap(), "ran");
}

#[test]
fn bundle_several_runs_need_a_choice() {
    let stage = Stage::new("runs", &format!("printf '%s' \"{TWO}\""));
    let error = stage.profile("run.trace", None).unwrap_err();
    assert!(
        matches!(&error, ExportError::AmbiguousRun(runs) if runs == &[1, 2]),
        "{error}"
    );
    // a run that was asked for is what the tool was asked for.
    assert_eq!(stage.profile("run.trace", Some(2)).unwrap(), TWO);
}

#[test]
fn bundle_the_tool_is_bounded_and_its_failure_is_told() {
    let stage = Stage::new("fail", "echo 'Export failed: no such run' >&2; exit 10");
    let error = stage.profile("run.trace", Some(7)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "xctrace export failed (exit status: 10): Export failed: no such run"
    );
    // with a run, the bound is all there is to say.
    let stage = Stage::new("much", "head -c 5000 /dev/zero");
    let error = stage.profile("run.trace", Some(1)).unwrap_err();
    assert!(
        matches!(error, ExportError::Run(RunError::TooMuch(4096))),
        "{error}"
    );
    // without one, every run was exported, and one of them may fit.
    let error = stage.profile("run.trace", None).unwrap_err();
    assert!(
        matches!(error, ExportError::EveryRun(RunError::TooMuch(4096))),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "xctrace export printed more than 4096 bytes. Every run of the bundle was asked \
         for: --run N asks for one"
    );
    let stage = Stage::new("long", "sleep 30");
    let mut xctrace = stage.xctrace();
    xctrace.bounds.timeout = Duration::from_millis(200);
    let error = export_run(&stage.dir.join("run.trace"), None, &xctrace).unwrap_err();
    assert!(
        matches!(error, ExportError::EveryRun(RunError::TooLong(_))),
        "{error}"
    );
    let mut xctrace = stage.xctrace();
    xctrace.tool = stage.dir.join("no-such-tool");
    let error = export_run(&stage.dir.join("run.trace"), None, &xctrace).unwrap_err();
    assert!(
        error.to_string().starts_with("xctrace cannot be started ("),
        "{error}"
    );
}

#[test]
fn bundle_the_tool_is_found_once_and_run_itself() {
    let stage = Stage::new("find", r#"printf '%s' "${DEVELOPER_DIR:-unset}""#);
    // the active developer directory has it: `xcrun --find` says where.
    let tool = stage.dir.join("xctrace");
    let xcrun = stage.script(
        "xcrun",
        &format!(
            r#"[ "$*" = "--find xctrace" ] && echo '{}'"#,
            tool.display()
        ),
    );
    let elsewhere = stage.dir.join("Xcode");
    stage.script("Xcode/usr/bin/xctrace", r#"printf '%s' "$DEVELOPER_DIR""#);
    let found = Xctrace::locate_with(&xcrun, Some(&elsewhere)).unwrap();
    assert_eq!((&found.tool, &found.developer_dir), (&tool, &None));
    assert_eq!(found.bounds, Xctrace::BOUNDS);
    // it has not: Xcode in its usual place is used, and named to the
    // tool as its developer directory.
    let failing = stage.script("failing", "echo 'unable to find utility' >&2; exit 72");
    for xcrun in [failing.clone(), stage.dir.join("no-xcrun")] {
        let found = Xctrace::locate_with(&xcrun, Some(&elsewhere)).unwrap();
        assert_eq!(found.tool, elsewhere.join("usr/bin/xctrace"));
        assert_eq!(found.developer_dir.as_deref(), Some(elsewhere.as_path()));
        let exported = export_run(&stage.dir.join("run.trace"), None, &found).unwrap();
        // both exports ran with it, and the second is the signposts.
        let both = format!("{0}\n{0}", elsewhere.display());
        assert_eq!(String::from_utf8(exported.xml).unwrap(), both);
    }
    // no usual place to look in, or none that holds the tool: the
    // failure of `xcrun` is the reason given.
    for fallback in [None, Some(stage.dir.join("plain"))] {
        let error = Xctrace::locate_with(&failing, fallback.as_deref()).unwrap_err();
        assert!(matches!(error, ExportError::Locate(_)), "{error}");
        assert!(
            error.to_string().starts_with(
                "xctrace was not found: xcrun --find xctrace failed (exit status: 72): \
                 unable to find utility. Export by hand: xcrun xctrace export"
            ),
            "{error}"
        );
    }
    // a path is what it must say.
    let silent = stage.script("silent", "true");
    let error = Xctrace::locate_with(&silent, None).unwrap_err();
    assert!(matches!(error, ExportError::Locate(_)), "{error}");
}

#[test]
fn offline_hitch_export_asks_only_for_two_tables_of_the_named_run() {
    let stage = Stage::raw(
        "hitch-pair",
        r#"for arg; do query=$arg; done
printf '%s' "$query""#,
    );
    let actual =
        evp_record::xctrace::export_hitches_run(&stage.dir.join("run.trace"), 3, &stage.xctrace())
            .unwrap();
    assert_eq!(
        String::from_utf8(actual).unwrap(),
        "/trace-toc/run[@number=\"3\"]/data/table[@schema=\"hitches\"]\n/trace-toc/run[@number=\"3\"]/data/table[@schema=\"hitches-updates\"]"
    );
}

#[test]
fn offline_hitch_export_refuses_missing_second_table_and_shared_budget_overflow() {
    let missing = Stage::raw(
        "hitch-missing",
        r#"case "$*" in *hitches-updates*) exit 10;; esac
printf hitches"#,
    );
    let error = evp_record::xctrace::export_hitches_run(
        &missing.dir.join("run.trace"),
        1,
        &missing.xctrace(),
    )
    .unwrap_err();
    assert!(matches!(error, ExportError::Run(RunError::Failed { .. })));
    let large = Stage::raw("hitch-bound", "printf 12345");
    let mut tool = large.xctrace();
    tool.bounds.max_bytes = 10;
    let error = evp_record::xctrace::export_hitches_run(&large.dir.join("run.trace"), 1, &tool)
        .unwrap_err();
    assert!(matches!(error, ExportError::Run(RunError::TooMuch(10))));
    tool.bounds.max_bytes = 11;
    assert_eq!(
        evp_record::xctrace::export_hitches_run(&large.dir.join("run.trace"), 1, &tool).unwrap(),
        b"12345\n12345"
    );
}
