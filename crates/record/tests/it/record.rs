//! Recording, with a script in the place of `perf` and of `xctrace`.
//! The real tools need a kernel that allows sampling, or Xcode, which
//! a test run has not. What a script cannot show is how the real tools
//! behave: only what they are asked and what is made of their answers.

use crate::executable;
use evp_record::perf::Perf;
use evp_record::record::{Export, RecordError, Recorded, Request, Target};
use evp_record::run::{Bounds, RunError};
use evp_record::xctrace::Xctrace;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

/// Nobody asks these recordings to stop.
static NEVER: AtomicBool = AtomicBool::new(false);

const SAMPLE: &str = "app 1 1.000000000: cpu-clock:u:\n\t1 main (/bin/app)\n";

/// A directory of its own, with a script as the tool.
struct Stage {
    dir: PathBuf,
}

impl Stage {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ev-rec-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    /// An executable shell script in the stage. `$stage` is the stage.
    fn tool(&self, script: &str) -> PathBuf {
        let path = self.dir.join("tool");
        let stage = self.dir.display();
        executable(&path, &format!("stage='{stage}'\n{script}"));
        path
    }

    fn perf(&self, script: &str) -> Perf {
        Perf {
            tool: self.tool(script),
            bounds: BOUNDS,
        }
    }

    fn xctrace(&self, script: &str) -> Xctrace {
        Xctrace {
            tool: self.tool(script),
            developer_dir: None,
            bounds: BOUNDS,
        }
    }

    fn out(&self) -> PathBuf {
        self.dir.join("out")
    }

    /// what the tool was asked, an argument on each line.
    fn asked(&self, call: &str) -> Vec<String> {
        let text = fs::read_to_string(self.dir.join(call)).unwrap();
        text.lines().map(str::to_owned).collect()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const BOUNDS: Bounds = Bounds {
    timeout: Duration::from_secs(30),
    max_bytes: 4096,
};

/// `perf record` that writes a capture and then runs its command, and
/// `perf script` that prints one sample.
const PERF: &str = r#"
printf '%s\n' "$@" > "$stage/$1"
if [ "$1" = record ]; then
    while [ "$1" != -o ]; do shift; done
    printf raw > "$2"
    shift 2
    [ "$1" = -- ] || exit 0
    shift
    "$@"
    exit
fi
printf 'app 1 1.000000000: cpu-clock:u:\n\t1 main (/bin/app)\n'
echo 'Warning: 3 events were lost' >&2
"#;

fn launch<'a>(dir: &'a Path, program: &'a str, args: &'a [OsString]) -> Request<'a> {
    Request {
        dir,
        target: Target::Launch {
            program: OsStr::new(program),
            args,
        },
        time_limit: None,
        stop: &NEVER,
        notice: |_| {},
    }
}

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

fn exported(recorded: &Recorded) -> Vec<u8> {
    match &recorded.export {
        Export::Bytes(bytes) => bytes.clone(),
        Export::File(path) => fs::read(path).unwrap(),
    }
}

fn sample(recorded: &Recorded) -> String {
    String::from_utf8(exported(recorded)).unwrap()
}

#[test]
fn perf_is_asked_to_record_the_command_and_to_export_the_capture() {
    let stage = Stage::new("perf-asked");
    let out = stage.out();
    let perf = stage.perf(PERF);
    let given = args(&["-c", "exit 0", "a b"]);
    let recorded = perf.record(&launch(&out, "/bin/sh", &given)).unwrap();
    assert_eq!(recorded.raw, out.join("perf.data"));
    assert_eq!(fs::read(&recorded.raw).unwrap(), b"raw");
    assert_eq!(sample(&recorded), SAMPLE);
    // it is not named as an export before the caller has read it.
    assert_eq!(
        recorded.export,
        Export::File(out.join("samples.perf.partial"))
    );
    assert_eq!(recorded.status.code(), Some(0));
    assert_eq!(recorded.warnings, ["Warning: 3 events were lost"]);
    let raw = out.join("perf.data").display().to_string();
    // the arguments reach the command as they were given, with no
    // shell between.
    assert_eq!(
        stage.asked("record"),
        [
            "record",
            "--sample-cpu",
            "-e",
            "cpu-clock:u",
            "-F",
            "199",
            "--call-graph",
            "dwarf,32768",
            "-o",
            &raw,
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
            "a b"
        ]
    );
    assert_eq!(
        stage.asked("script"),
        [
            "script",
            "--ns",
            "--no-inline",
            "--no-demangle",
            "-F",
            "comm,pid,tid,cpu,time,event,ip,sym,dso",
            "-i",
            &raw
        ]
    );
    // the directory is the owner's alone.
    let mode = fs::metadata(&out).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn perf_is_asked_to_attach_to_a_process() {
    let stage = Stage::new("perf-attach");
    let out = stage.out();
    let request = Request {
        dir: &out,
        target: Target::Attach(4215),
        time_limit: None,
        stop: &NEVER,
        notice: |_| {},
    };
    stage.perf(PERF).record(&request).unwrap();
    let asked = stage.asked("record");
    assert_eq!(asked[asked.len() - 2..], ["-p", "4215"]);
    assert!(!asked.contains(&"--".to_owned()));
}

#[test]
fn a_command_that_fails_is_still_recorded() {
    let stage = Stage::new("perf-fails");
    let out = stage.out();
    let given = args(&["-c", "exit 3"]);
    let recorded = stage
        .perf(PERF)
        .record(&launch(&out, "/bin/sh", &given))
        .unwrap();
    assert_eq!(recorded.status.code(), Some(3));
    assert_eq!(sample(&recorded), SAMPLE);
}

#[test]
fn a_recorder_that_is_stopped_at_the_time_limit_is_still_recorded() {
    let stage = Stage::new("perf-limit");
    let out = stage.out();
    // a recorder that writes its capture when it is interrupted, and
    // not before.
    let perf = stage.perf(
        r#"
if [ "$1" = record ]; then
    while [ "$1" != -o ]; do shift; done
    trap "printf raw > '$2'; exit 130" INT
    while :; do sleep 0.05; done
fi
printf 'app 1 1.000000000: cpu-clock:u:\n\t1 main (/bin/app)\n'
"#,
    );
    let started = Instant::now();
    let request = Request {
        time_limit: Some(Duration::from_millis(300)),
        ..launch(&out, "/bin/sh", &[])
    };
    let recorded = perf.record(&request).unwrap();
    assert_eq!(recorded.status.code(), Some(130));
    assert_eq!(sample(&recorded), SAMPLE);
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_start_that_fails_leaves_no_directory_behind() {
    let stage = Stage::new("perf-start");
    let out = stage.out();
    // the program is not there: nothing is started or made.
    let perf = stage.perf(PERF);
    for program in ["/nonexistent/program", "no-such-program-anywhere"] {
        let error = perf.record(&launch(&out, program, &[])).unwrap_err();
        assert!(matches!(error, RecordError::NoProgram), "{error}");
        assert_eq!(
            error.to_string(),
            "the program to record was not found as a file that can be run. \
             One in the working directory is given as ./NAME"
        );
        assert!(!out.exists());
        assert!(!stage.dir.join("record").exists());
    }
    // the tool is not there.
    let missing = Perf {
        tool: stage.dir.join("no-perf"),
        bounds: BOUNDS,
    };
    let error = missing.record(&launch(&out, "/bin/sh", &[])).unwrap_err();
    assert!(
        matches!(
            error,
            RecordError::Start {
                tool: "perf record",
                ..
            }
        ),
        "{error}"
    );
    assert!(error.to_string().starts_with("cannot start perf record ("));
    assert!(!out.exists());
    // the tool fails before it writes anything, or after it made a
    // file that holds nothing, as it does where sampling is not
    // allowed.
    for script in [
        "echo 'no permission' >&2; exit 255",
        r#"while [ "$1" != -o ]; do shift; done; : > "$2"; exit 255"#,
    ] {
        let refused = stage.perf(script);
        let error = refused.record(&launch(&out, "/bin/sh", &[])).unwrap_err();
        assert!(
            matches!(error, RecordError::NoCapture { status, .. } if status.code() == Some(255)),
            "{error}"
        );
        // where the system forbids sampling, that follows.
        assert!(
            error
                .to_string()
                .starts_with("perf record left no capture (exit status: 255)"),
            "{error}"
        );
        assert!(!out.exists(), "{script}");
    }
    // another status is another failure, such as a process that is not
    // there, whatever the system says of sampling.
    let error = stage
        .perf("exit 244")
        .record(&launch(&out, "/bin/sh", &[]))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "perf record left no capture (exit status: 244)"
    );
    // a file that cannot be run is no program, wherever it is found.
    let text = stage.dir.join("notes.txt");
    fs::write(&text, "not a program").unwrap();
    let error = stage
        .perf(PERF)
        .record(&launch(&out, text.to_str().unwrap(), &[]))
        .unwrap_err();
    assert!(matches!(error, RecordError::NoProgram), "{error}");
    assert!(!out.exists());
    // so the same command can be given again.
    stage
        .perf(PERF)
        .record(&launch(&out, "/bin/sh", &args(&["-c", "true"])))
        .unwrap();
}

/// A recorder that runs until it is interrupted, counts every
/// interrupt, and takes a moment to save, as the real ones do. `$save`
/// is how it writes its capture to `$raw`.
const UNTIL_INTERRUPTED: &str = r#"
if [ "$1" = record ]; then
    while [ "$1" != -o ] && [ "$1" != --output ]; do shift; done
    raw=$2
    trap 'echo INT >> "$stage/signals"; stop=1' INT
    : > "$stage/started"
    while [ -z "$stop" ]; do sleep 0.05; done
    sleep 0.3
    eval "$save"
    exit 130
fi
"#;

/// What `record` returns, with `stop` set once the recorder above has
/// started. A recording that ends without starting it ends the wait.
fn stop_when_started<T>(stage: &Stage, stop: &AtomicBool, record: impl FnOnce() -> T) -> T {
    let started = stage.dir.join("started");
    let (recording, ended) = channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while ended.recv_timeout(Duration::from_millis(5)) == Err(RecvTimeoutError::Timeout) {
                if started.exists() {
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
            }
        });
        // dropped when `record` returns, and when it panics.
        let _recording = recording;
        record()
    })
}

#[test]
fn a_recording_that_is_told_to_stop_interrupts_its_recorder_once() {
    let stage = Stage::new("stop");
    let perf = stage.perf(&format!(
        "save='printf raw > \"$raw\"'{UNTIL_INTERRUPTED}printf '{}'",
        SAMPLE.replace('\n', "\\n").replace('\t', "\\t")
    ));
    let out = stage.out();
    let stop = AtomicBool::new(false);
    let request = Request {
        stop: &stop,
        ..launch(&out, "/bin/sh", &[])
    };
    let started = Instant::now();
    let recorded = stop_when_started(&stage, &stop, || perf.record(&request)).unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(recorded.status.code(), Some(130));
    assert_eq!(sample(&recorded), SAMPLE);
    assert_eq!(
        fs::read_to_string(stage.dir.join("signals")).unwrap(),
        "INT\n"
    );

    // the same for the other recorder, which has no time limit of
    // ours to wait for.
    let stage = Stage::new("stop-xctrace");
    let xctrace = stage.xctrace(&format!(
        "save='mkdir \"$raw\"'{UNTIL_INTERRUPTED}{}",
        XCTRACE.replace(r#"if [ "$1" = record ]; then"#, "if false; then")
    ));
    let out = stage.out();
    let stop = AtomicBool::new(false);
    let request = Request {
        stop: &stop,
        ..launch(&out, "/bin/sh", &[])
    };
    let recorded = stop_when_started(&stage, &stop, || xctrace.record(&request)).unwrap();
    assert_eq!(recorded.status.code(), Some(130));
    assert!(out.join("recording.trace").is_dir());
    assert_eq!(
        fs::read_to_string(stage.dir.join("signals")).unwrap(),
        "INT\n"
    );
}

#[test]
fn a_recording_that_is_stopped_before_it_starts_starts_nothing() {
    let stop = AtomicBool::new(true);
    let stage = Stage::new("stop-early");
    let out = stage.out();
    let request = Request {
        stop: &stop,
        ..launch(&out, "/bin/sh", &[])
    };
    let error = stage.perf(PERF).record(&request).unwrap_err();
    assert!(matches!(error, RecordError::Stopped), "{error}");
    assert_eq!(
        error.to_string(),
        "the recording was stopped before it began"
    );
    let error = stage.xctrace(XCTRACE).record(&request).unwrap_err();
    assert!(matches!(error, RecordError::Stopped), "{error}");
    // nothing was run and nothing was made.
    assert!(!out.exists());
    assert!(!stage.dir.join("record").exists());
}

#[test]
fn a_directory_that_exists_is_not_recorded_into() {
    let stage = Stage::new("perf-exists");
    let out = stage.out();
    fs::create_dir(&out).unwrap();
    fs::write(out.join("perf.data"), "earlier").unwrap();
    let error = stage
        .perf(PERF)
        .record(&launch(&out, "/bin/sh", &[]))
        .unwrap_err();
    assert!(matches!(error, RecordError::Directory(_)), "{error}");
    assert!(
        error
            .to_string()
            .starts_with("cannot make a new directory for the recording ("),
        "{error}"
    );
    assert_eq!(fs::read(out.join("perf.data")).unwrap(), b"earlier");
    assert!(!stage.dir.join("record").exists());
}

#[test]
fn an_export_that_fails_leaves_the_capture() {
    let stage = Stage::new("perf-export");
    let bounds = Bounds {
        timeout: Duration::from_millis(500),
        max_bytes: 24,
    };
    for (name, export) in [
        ("timeout", "exec sleep 30"),
        ("oversize", "printf '%25s' x"),
        ("empty", "printf '  # no events\\n\\t'"),
        ("failure", "echo bad >&2; exit 4"),
    ] {
        let script = format!(
            r#"
if [ "$1" = record ]; then
    while [ "$1" != -o ]; do shift; done
    printf raw > "$2"
    exit
fi
{export}
"#
        );
        let perf = Perf {
            tool: stage.tool(&script),
            bounds,
        };
        let out = stage.dir.join(name);
        let error = perf.record(&launch(&out, "/bin/sh", &[])).unwrap_err();
        assert!(
            matches!(
                (name, &error),
                ("timeout", RecordError::Script(RunError::TooLong(_)))
                    | ("oversize", RecordError::Script(RunError::TooMuch(24)))
                    | ("empty", RecordError::Empty)
                    | ("failure", RecordError::Script(RunError::Failed { .. }))
            ),
            "{name}: {error}"
        );
        assert_eq!(fs::read(out.join("perf.data")).unwrap(), b"raw");
        // nothing that could be taken for a shorter recording.
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1, "{name}");
    }
    assert_eq!(
        RecordError::Empty.to_string(),
        "the recorder ran, and its export holds no sample"
    );
}

#[test]
fn a_file_with_the_name_of_the_partial_export_is_left_alone() {
    let stage = Stage::new("perf-partial");
    let out = stage.out();
    // the program that is recorded can write where it likes.
    let given = args(&["-c", "echo mine > out/samples.perf.partial"]);
    let script = format!("cd \"$stage\"\n{PERF}");
    let error = stage
        .perf(&script)
        .record(&launch(&out, "/bin/sh", &given))
        .unwrap_err();
    assert!(matches!(error, RecordError::Export(_)), "{error}");
    assert_eq!(
        fs::read(out.join("samples.perf.partial")).unwrap(),
        b"mine\n"
    );
    assert_eq!(fs::read(out.join("perf.data")).unwrap(), b"raw");
}

/// `xctrace record` that makes a bundle and ends as `$status` says,
/// and `xctrace export` that has a time profile and no signposts.
const XCTRACE: &str = r#"
if [ "$1" = record ]; then
    printf '%s\n' "$@" > "$stage/record"
    while [ "$1" != --output ]; do shift; done
    mkdir "$2"
    exit "${status:-0}"
fi
case "$*" in
    *os-signpost*) echo 'error: the query did not match anything' >&2; exit 10 ;;
esac
printf '<trace-query-result><node xpath="//trace-toc[1]/run[1]/data[1]/table[1]"></node></trace-query-result>'
"#;

#[test]
fn xctrace_is_asked_to_launch_the_program_on_the_callers_streams() {
    let stage = Stage::new("xctrace-asked");
    let out = stage.out();
    let given = args(&["one", "two words"]);
    let request = Request {
        time_limit: Some(Duration::from_millis(2500)),
        ..launch(&out, "sh", &given)
    };
    let recorded = stage.xctrace(XCTRACE).record(&request).unwrap();
    assert_eq!(recorded.raw, out.join("recording.trace"));
    assert!(recorded.raw.is_dir());
    assert!(exported(&recorded).starts_with(b"<trace-query-result>"));
    assert_eq!(recorded.warnings, [] as [String; 0]);
    let raw = recorded.raw.display().to_string();
    let asked = stage.asked("record");
    // the program is a path, because the tool takes a name for that
    // of an application. which directory has it is up to the system.
    let shell = &asked[asked.len() - 3];
    assert!(shell.starts_with('/') && shell.ends_with("/sh"), "{shell}");
    assert_eq!(
        asked,
        [
            "record",
            "--quiet",
            "--template",
            "Time Profiler",
            "--output",
            &raw,
            "--time-limit",
            "2500ms",
            "--target-stdin",
            "-",
            "--target-stdout",
            "-",
            "--launch",
            "--",
            shell,
            "one",
            "two words"
        ]
    );
}

#[test]
fn xctrace_is_asked_to_attach_to_a_process() {
    let stage = Stage::new("xctrace-attach");
    let out = stage.out();
    let request = Request {
        dir: &out,
        target: Target::Attach(4215),
        time_limit: None,
        stop: &NEVER,
        notice: |_| {},
    };
    stage.xctrace(XCTRACE).record(&request).unwrap();
    let asked = stage.asked("record");
    assert_eq!(asked[asked.len() - 2..], ["--attach", "4215"]);
    assert!(!asked.iter().any(|arg| arg.starts_with("--target-")));
    assert!(!asked.contains(&"--time-limit".to_owned()));
    assert!(!asked.contains(&"--device".to_owned()));
}

#[test]
fn xctrace_rejects_bad_devices_before_starting_a_recording() {
    let stage = Stage::new("xctrace-device");
    let out = stage.out();
    let tool = stage.xctrace(XCTRACE);
    let attach = Request {
        dir: &out,
        target: Target::Attach(42),
        time_limit: None,
        stop: &NEVER,
        notice: |_| {},
    };
    for (request, device) in [
        (attach, ""),
        (attach, "  "),
        (attach, "--all-processes"),
        (launch(&out, "missing-program", &[]), "iPhone Simulator"),
    ] {
        assert!(matches!(
            tool.record_with_device(&request, None, None, Some(OsStr::new(device))),
            Err(RecordError::InvalidDevice)
        ));
        assert!(!out.exists());
        assert!(!stage.dir.join("record").exists());
    }
}

#[test]
fn xctrace_explicit_template_is_one_literal_argument() {
    use std::os::unix::ffi::OsStrExt;
    let stage = Stage::new("xctrace-template");
    for (i, template) in ["A Custom Template", "./-path with spaces.tracetemplate"]
        .into_iter()
        .enumerate()
    {
        let out = stage.dir.join(format!("explicit-{i}"));
        let request = Request {
            dir: &out,
            target: Target::Attach(42),
            time_limit: Some(Duration::from_millis(750)),
            stop: &NEVER,
            notice: |_| {},
        };
        let recorded = stage
            .xctrace(XCTRACE)
            .record_with_options(&request, Some(OsStr::new(template)), None)
            .unwrap();
        assert!(recorded.raw.is_dir());
        let raw = recorded.raw.display().to_string();
        assert_eq!(
            stage.asked("record"),
            [
                "record",
                "--quiet",
                "--template",
                template,
                "--output",
                &raw,
                "--time-limit",
                "750ms",
                "--attach",
                "42",
            ]
        );
    }
    let out = stage.dir.join("launch-explicit");
    let given = args(&["--template", "target argument"]);
    let recorded = stage
        .xctrace(XCTRACE)
        .record_with_options(
            &launch(&out, "/bin/sh", &given),
            Some(OsStr::new("Named Template")),
            None,
        )
        .unwrap();
    let asked = stage.asked("record");
    assert_eq!(
        &asked[..4],
        ["record", "--quiet", "--template", "Named Template"]
    );
    assert_eq!(&asked[asked.len() - 2..], ["--template", "target argument"]);
    assert!(recorded.raw.is_dir());
    let out = stage.dir.join("non-utf8");
    let template = OsStr::from_bytes(b"./template-\xff");
    stage
        .xctrace(XCTRACE)
        .record_with_options(&launch(&out, "/bin/sh", &[]), Some(template), None)
        .unwrap();
    let argv = fs::read(stage.dir.join("record")).unwrap();
    assert_eq!(
        argv.split(|&b| b == b'\n').nth(3),
        Some(template.as_bytes())
    );
    for template in ["", "   ", "--all-processes", "-other"] {
        let out = stage.dir.join("rejected");
        assert!(matches!(
            stage.xctrace(XCTRACE).record_with_options(
                &launch(&out, "/bin/sh", &[]),
                Some(OsStr::new(template)),
                None
            ),
            Err(RecordError::InvalidTemplate)
        ));
        assert!(!out.exists());
    }
}

#[test]
fn xctrace_additional_instrument_is_one_literal_argument() {
    use std::os::unix::ffi::OsStrExt;
    let stage = Stage::new("xctrace-instrument");
    for (label, template, expected) in [
        ("blank", Some(OsStr::new("Blank")), "Blank"),
        ("default", None, "Time Profiler"),
    ] {
        let out = stage.dir.join(label);
        let request = Request {
            dir: &out,
            target: Target::Attach(42),
            time_limit: Some(Duration::from_millis(750)),
            stop: &NEVER,
            notice: |_| {},
        };
        let recorded = stage
            .xctrace(XCTRACE)
            .record_with_options(&request, template, Some(OsStr::new("Time Profiler")))
            .unwrap();
        let raw = recorded.raw.display().to_string();
        assert_eq!(
            stage.asked("record"),
            [
                "record",
                "--quiet",
                "--template",
                expected,
                "--instrument",
                "Time Profiler",
                "--output",
                &raw,
                "--time-limit",
                "750ms",
                "--attach",
                "42",
            ]
        );
    }
    let out = stage.dir.join("launch");
    let given = args(&["--instrument", "target argument"]);
    let raw = stage
        .xctrace(XCTRACE)
        .record_with_options(
            &launch(&out, "/bin/sh", &given),
            Some(OsStr::new("Named Template")),
            Some(OsStr::from_bytes(b"name with spaces \xff")),
        )
        .unwrap()
        .raw;
    let argv = fs::read(stage.dir.join("record")).unwrap();
    let words: Vec<_> = argv.split(|&b| b == b'\n').collect();
    assert_eq!(
        &words[..7],
        &[
            b"record".as_slice(),
            b"--quiet",
            b"--template",
            b"Named Template",
            b"--instrument",
            b"name with spaces \xff",
            b"--output"
        ]
    );
    assert_eq!(
        &words[words.len() - 3..words.len() - 1],
        &[b"--instrument".as_slice(), b"target argument"]
    );
    assert!(raw.is_dir());
    for invalid in ["", "   ", "--all-processes", "-other"] {
        let out = stage.dir.join("rejected");
        let error = stage
            .xctrace(XCTRACE)
            .record_with_options(
                &launch(&out, "/bin/sh", &[]),
                None,
                Some(OsStr::new(invalid)),
            )
            .unwrap_err();
        assert!(matches!(error, RecordError::InvalidInstrument));
        assert!(!out.exists());
    }
}

#[test]
fn incompatible_template_retains_raw_bundle_without_cpu_export() {
    let stage = Stage::new("xctrace-template-no-profile");
    let script = r#"
if [ "$1" = record ]; then
    while [ "$1" != --output ]; do shift; done
    mkdir "$2"
    exit
fi
case "$*" in
    *time-profile*) echo 'error: the query did not match anything' >&2; exit 10 ;;
esac
printf '<trace-query-result><node xpath="//trace-toc[1]/run[1]/data[1]/table[1]"></node></trace-query-result>'
"#;
    for (label, template, instrument) in [
        ("template", Some(OsStr::new("Signposts only")), None),
        ("instrument", None, Some(OsStr::new("Signposts only"))),
    ] {
        let out = stage.dir.join(label);
        let error = stage
            .xctrace(script)
            .record_with_options(&launch(&out, "/bin/sh", &[]), template, instrument)
            .unwrap_err();
        assert!(matches!(error, RecordError::Empty));
        assert!(out.join("recording.trace").is_dir());
        assert!(!out.join("samples.xml").exists());
    }
}

#[test]
fn explicit_template_with_malformed_or_empty_time_table_keeps_raw() {
    let stage = Stage::new("xctrace-template-malformed-table");
    for (name, xml) in [
        ("malformed", "<broken>"),
        (
            "empty",
            "<trace-query-result><node xpath='//trace-toc[1]/run[1]/data[1]/table[1]'><schema name='time-profile'/></node></trace-query-result>",
        ),
    ] {
        let script = format!(
            r#"
if [ "$1" = record ]; then
    while [ "$1" != --output ]; do shift; done
    mkdir "$2"
    exit
fi
case "$*" in
    *os-signpost*) echo 'error: the query did not match anything' >&2; exit 10 ;;
esac
cat <<'EOF'
{xml}
EOF
"#
        );
        for (label, template, instrument) in [
            ("template", Some(OsStr::new("A template")), None),
            ("instrument", None, Some(OsStr::new("An instrument"))),
        ] {
            let out = stage.dir.join(format!("{name}-{label}"));
            let recorded = stage
                .xctrace(&script)
                .record_with_options(&launch(&out, "/bin/sh", &[]), template, instrument)
                .unwrap();
            assert_eq!(exported(&recorded), format!("{xml}\n").as_bytes());
            assert!(out.join("recording.trace").is_dir());
            assert!(!out.join("samples.xml").exists());
        }
    }
}

#[test]
fn xctrace_a_bundle_is_the_recording_whatever_the_status_was() {
    let stage = Stage::new("xctrace-status");
    // the status of a target that failed, of an interrupt and of a
    // time limit.
    let out = stage.out();
    let script = format!("status=54\n{XCTRACE}");
    let recorded = stage
        .xctrace(&script)
        .record(&launch(&out, "/bin/sh", &[]))
        .unwrap();
    assert_eq!(recorded.status.code(), Some(54));
    // without a bundle there is nothing, and no directory stays.
    let out = stage.dir.join("none");
    let error = stage
        .xctrace("exit 21")
        .record(&launch(&out, "/bin/sh", &[]))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "xctrace record left no capture (exit status: 21)"
    );
    assert!(!out.exists());
    // a program that is not there is not given to the tool.
    let error = stage
        .xctrace(XCTRACE)
        .record(&launch(&out, "/nonexistent/program", &[]))
        .unwrap_err();
    assert!(matches!(error, RecordError::NoProgram), "{error}");
    assert!(!out.exists());
}

#[test]
fn xctrace_an_export_that_fails_leaves_the_bundle() {
    let stage = Stage::new("xctrace-export");
    let record = r#"
if [ "$1" = record ]; then
    while [ "$1" != --output ]; do shift; done
    mkdir "$2"
    exit 0
fi
"#;
    // a run without a time profile holds no sample.
    let out = stage.dir.join("empty");
    let script = format!("{record}echo 'error: the query did not match anything' >&2; exit 10");
    let error = stage
        .xctrace(&script)
        .record(&launch(&out, "/bin/sh", &[]))
        .unwrap_err();
    assert!(matches!(error, RecordError::Bundle(_)), "{error}");
    assert!(out.join("recording.trace").is_dir());
    // the tool fails.
    let out = stage.dir.join("failure");
    let script = format!("{record}echo 'the document is damaged' >&2; exit 3");
    let error = stage
        .xctrace(&script)
        .record(&launch(&out, "/bin/sh", &[]))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "xctrace export failed (exit status: 3): the document is damaged"
    );
    assert!(out.join("recording.trace").is_dir());
    // the signposts alone fail: the time profile stands, with a word.
    let out = stage.dir.join("signposts");
    let script = format!(
        "{record}case \"$*\" in *os-signpost*) echo 'no access' >&2; exit 5 ;; esac\n\
         printf '<trace-query-result></trace-query-result>'"
    );
    let recorded = stage
        .xctrace(&script)
        .record(&launch(&out, "/bin/sh", &[]))
        .unwrap();
    assert_eq!(
        recorded.warnings,
        [
            "the signposts of the run were not read: xctrace export failed (exit status: 5): no access"
        ]
    );
}
