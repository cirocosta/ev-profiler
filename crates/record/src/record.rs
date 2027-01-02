//! What it is to record a program, for either system recorder: what
//! is asked for, where the capture goes, and what can go wrong.
//!
//! A recording is a new directory that holds the capture as the
//! recorder writes it and the export that `evp-import` reads. The
//! recorder runs on the caller's streams. What it leaves behind is
//! exported whatever its exit status was: a program that fails, or one
//! that is interrupted, was still recorded until then.

use crate::run::RunError;
use crate::xctrace::ExportError;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// How often a recorder is asked whether it has ended, and the
/// caller whether it is to stop.
const EXIT_POLL: Duration = Duration::from_millis(20);

/// How long a recorder that is told to stop may take to end.
#[derive(Clone, Copy, Debug)]
struct Grace {
    /// after an interrupt, for the program that it started to end.
    target: Duration,
    /// after that, when it writes what it has.
    save: Duration,
    /// after it was told to terminate, before it is killed.
    terminate: Duration,
}

const GRACE: Grace = Grace {
    target: Duration::from_secs(30),
    save: Duration::from_secs(90),
    terminate: Duration::from_secs(10),
};

/// What is recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    /// a program that the recorder starts, with its arguments. No
    /// shell reads them.
    Launch {
        program: &'a OsStr,
        args: &'a [OsString],
    },
    /// a process that runs already, by its id.
    Attach(u32),
}

/// One recording to make.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// the directory to make for the recording. It must not exist.
    pub dir: &'a Path,
    pub target: Target<'a>,
    /// when to stop, if the target has not ended by then.
    pub time_limit: Option<Duration>,
    /// set from a signal handler or another thread when the recording
    /// is to end now. The recorder is then interrupted once, as at a
    /// time limit, and what it saved is exported. A recorder that
    /// shares the caller's terminal has the interrupt of Ctrl-C
    /// already; one that was told by a signal to the caller alone has
    /// not.
    pub stop: &'a AtomicBool,
    /// is given a line for the user while the recorder runs, when the
    /// program that is recorded had to be killed.
    pub notice: fn(&str),
}

/// A recording that was made and exported.
#[derive(Debug)]
pub struct Recorded {
    /// the capture as the recorder wrote it.
    pub raw: PathBuf,
    /// how the recorder ended. It ends as its target does, or says
    /// that it was stopped: neither is a failure to record.
    pub status: ExitStatus,
    /// the export, to decode and to keep.
    pub export: Export,
    /// what the export said beside its output, a line each. A quiet
    /// export does not show that every event was captured.
    pub warnings: Vec<String>,
}

/// What a recorder's own tool exported.
#[derive(Debug, PartialEq, Eq)]
pub enum Export {
    /// the bytes of it.
    Bytes(Vec<u8>),
    /// a file in the directory of the recording, under a name that is
    /// not that of an export: the caller gives it one after reading it.
    File(PathBuf),
}

#[derive(Debug)]
pub enum RecordError {
    /// the directory exists, or cannot be made.
    Directory(io::Error),
    /// the program to launch is not a file that can be run, as given
    /// or on `PATH`.
    NoProgram,
    /// an empty or option-like xctrace template name/path.
    InvalidTemplate,
    /// an empty or option-like additional instrument name.
    InvalidInstrument,
    /// a missing device name or a device requested for a launch.
    InvalidDevice,
    /// the caller asked to stop before the recorder was started.
    Stopped,
    /// the recorder could not be started.
    Start {
        tool: &'static str,
        error: io::Error,
    },
    /// the recorder could not be waited for.
    Wait {
        tool: &'static str,
        error: io::Error,
    },
    /// the recorder ended and left no capture.
    NoCapture {
        tool: &'static str,
        status: ExitStatus,
        /// the value of `kernel.perf_event_paranoid`, where that may be
        /// why.
        paranoid: Option<i32>,
    },
    /// the recorder did not end when it was interrupted, at a time limit
    /// or for its caller.
    Stuck { tool: &'static str },
    /// `perf script` failed, took too long or printed too much.
    Script(RunError),
    /// the export of `perf script` could not be made or read back.
    Export(io::Error),
    /// the bundle that `xctrace` wrote could not be exported.
    Bundle(ExportError),
    /// the export holds no sample.
    Empty,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Directory(error) => {
                write!(f, "cannot make a new directory for the recording ({error})")
            }
            Self::NoProgram => f.write_str(
                "the program to record was not found as a file that can be run. \
                 One in the working directory is given as ./NAME",
            ),
            Self::InvalidTemplate => f.write_str("expected an xctrace template name or path"),
            Self::InvalidInstrument => f.write_str("expected an xctrace instrument name"),
            Self::InvalidDevice => {
                f.write_str("expected an xctrace device name or UDID with --attach")
            }
            Self::Stopped => f.write_str("the recording was stopped before it began"),
            Self::Start { tool, error } => write!(f, "cannot start {tool} ({error})"),
            Self::Wait { tool, error } => write!(f, "cannot wait for {tool} ({error})"),
            Self::NoCapture {
                tool,
                status,
                paranoid,
            } => {
                write!(f, "{tool} left no capture ({status})")?;
                match paranoid {
                    Some(level) => write!(
                        f,
                        ". That may be because kernel.perf_event_paranoid is {level}: \
                         above 2, the kernels of some distributions let only root or a \
                         program with CAP_PERFMON sample. If so, record as root, or have \
                         it set to 2"
                    ),
                    None => Ok(()),
                }
            }
            Self::Stuck { tool } => write!(
                f,
                "{tool} did not end when it was told to stop, and was terminated. \
                 Record again when no other recording or export is running"
            ),
            Self::Script(error) => write!(f, "perf script {error}"),
            Self::Export(error) => write!(f, "cannot write the export ({error})"),
            Self::Bundle(error) => write!(f, "{error}"),
            Self::Empty => f.write_str("the recorder ran, and its export holds no sample"),
        }
    }
}

impl std::error::Error for RecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Directory(error)
            | Self::Start { error, .. }
            | Self::Wait { error, .. }
            | Self::Export(error) => Some(error),
            Self::Script(error) => Some(error),
            Self::Bundle(error) => Some(error),
            Self::NoProgram
            | Self::InvalidTemplate
            | Self::InvalidInstrument
            | Self::InvalidDevice
            | Self::Stopped
            | Self::NoCapture { .. }
            | Self::Stuck { .. }
            | Self::Empty => None,
        }
    }
}

/// Makes the directory of a recording, for its owner alone: a capture
/// can hold stack memory, paths and arguments. Gives its absolute
/// path, so that the working directory of the target stays the
/// caller's.
pub(crate) fn directory(dir: &Path) -> Result<PathBuf, RecordError> {
    let dir = std::path::absolute(dir).map_err(RecordError::Directory)?;
    DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(RecordError::Directory)?;
    Ok(dir)
}

/// Removes the directory of a recording that holds nothing, so that
/// the same command can be given again. A directory that holds
/// something stays: removing an empty one is all that is tried.
pub(crate) fn abandon(dir: &Path) {
    let _ = std::fs::remove_dir(dir);
}

/// The file that starting `program` would run: the path itself when
/// it has a directory part, and else the first file of that name that
/// can be run in the directories of `path`, as the system looks a
/// command up.
pub(crate) fn find(program: &OsStr, path: Option<&OsStr>) -> Option<PathBuf> {
    // a file that nobody may execute is passed over on a search path
    // and refused when it is named. whether this user may is for the
    // system to say when it starts it.
    let runs = |file: &Path| {
        file.metadata()
            .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
    };
    let named = Path::new(program);
    if named.components().count() > 1 {
        return runs(named).then(|| named.to_owned());
    }
    std::env::split_paths(path?)
        .map(|dir| dir.join(named))
        .find(|file| runs(file))
}

/// Starts a recorder on the caller's streams and waits for it. At the
/// time limit, or when `stop` is set, it is interrupted as Ctrl-C
/// would, once: that is how a recorder is told to stop and to write
/// what it has, and killing it would lose the capture. `kill` is run
/// for that, because a signal cannot be sent from here without
/// `unsafe` code.
///
/// An interrupt can do nothing: a shell starts its background jobs with
/// it ignored, and what they start inherits that. That a signal was sent
/// does not say that it was heeded either, so each request has its own
/// time, and a recorder that outlives them all is killed.
pub(crate) fn run(
    tool: &'static str,
    command: &mut Command,
    time_limit: Option<Duration>,
    stop: &AtomicBool,
    notice: fn(&str),
) -> Result<ExitStatus, RecordError> {
    run_within(tool, command, time_limit, stop, notice, GRACE)
}

fn run_within(
    tool: &'static str,
    command: &mut Command,
    time_limit: Option<Duration>,
    stop: &AtomicBool,
    notice: fn(&str),
    grace: Grace,
) -> Result<ExitStatus, RecordError> {
    // an interrupt that came while the recorder was looked for.
    if stop.load(Ordering::Relaxed) {
        return Err(RecordError::Stopped);
    }
    let mut child = command
        .spawn()
        .map_err(|error| RecordError::Start { tool, error })?;
    let waited = |error| RecordError::Wait { tool, error };
    let deadline = time_limit.map(|limit| Instant::now() + limit);
    loop {
        if let Some(status) = child.try_wait().map_err(waited)? {
            return Ok(status);
        }
        let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if left.is_some_and(|left| left.is_zero()) || stop.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(left.map_or(EXIT_POLL, |left| left.min(EXIT_POLL)));
    }
    signal(&mut child, "-INT");
    if let Some(status) = ended_within(&mut child, grace.target).map_err(waited)? {
        return Ok(status);
    }
    if kill_started_by(child.id()) {
        notice(&format!(
            "the program did not end within {} s of being told to, and was killed \
             so that its recording can be saved",
            grace.target.as_secs()
        ));
    }
    if let Some(status) = ended_within(&mut child, grace.save).map_err(waited)? {
        return Ok(status);
    }
    // it was asked to save and did not: whatever it ends with now, the
    // capture is not one that it finished.
    signal(&mut child, "-TERM");
    if ended_within(&mut child, grace.terminate)
        .map_err(waited)?
        .is_none()
    {
        // fails only when it has just ended, and the wait reaps it.
        let _ = child.kill();
        child.wait().map_err(waited)?;
    }
    Err(RecordError::Stuck { tool })
}

/// The status of `child` if it ends in this time.
fn ended_within(child: &mut Child, time: Duration) -> io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + time;
    loop {
        let status = child.try_wait()?;
        if status.is_some() || Instant::now() >= deadline {
            return Ok(status);
        }
        thread::sleep(EXIT_POLL);
    }
}

/// Sends a signal to a recorder. One that cannot be told to stop would
/// run on with nobody to stop it, so it is killed.
fn signal(child: &mut Child, signal: &str) {
    let sent = Command::new("kill")
        .args([signal, &child.id().to_string()])
        .stdin(Stdio::null())
        .status();
    if !sent.is_ok_and(|status| status.success()) {
        let _ = child.kill();
    }
}

/// Kills what a recorder started and still waits for. perf tells its
/// target to terminate and finishes the capture only once it has ended,
/// so a target that ignores that would cost the whole recording. An
/// attached process is not a child of the recorder. Does nothing where
/// the system does not list the children of a process, as on macOS, whose
/// recorder kills its target itself. Says whether something was killed.
fn kill_started_by(recorder: u32) -> bool {
    let mut killed = false;
    let list = format!("/proc/{recorder}/task/{recorder}/children");
    for child in std::fs::read_to_string(list)
        .unwrap_or_default()
        .split_whitespace()
    {
        // this fails for one that has just ended, which is what is wanted.
        killed |= Command::new("kill")
            .args(["-KILL", child])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
    }
    killed
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Grace = Grace {
        target: Duration::from_millis(200),
        save: Duration::from_millis(300),
        terminate: Duration::from_millis(300),
    };

    /// a shell that stands in for a recorder can be killed a `sleep`.
    fn quiet(_: &str) {}

    #[test]
    fn a_program_is_found_as_the_system_would() {
        let path = OsStr::new("/nonexistent:/bin:/usr/bin");
        assert_eq!(
            find(OsStr::new("sh"), Some(path)),
            Some(PathBuf::from("/bin/sh"))
        );
        assert_eq!(
            find(OsStr::new("/bin/sh"), None),
            Some(PathBuf::from("/bin/sh"))
        );
        // a name with a directory is not looked up, and a directory
        // is not a program.
        assert_eq!(find(OsStr::new("bin/sh"), Some(path)), None);
        assert_eq!(find(OsStr::new("/bin"), Some(path)), None);
        assert_eq!(find(OsStr::new("sh"), None), None);
        assert_eq!(find(OsStr::new("no-such-program"), Some(path)), None);
        // a file that cannot be run is passed over for one that can,
        // and is not a program when it is named.
        let dir = std::env::temp_dir().join(format!("ev-find-{}", std::process::id()));
        let (first, second) = (dir.join("first"), dir.join("second"));
        for (dir, mode) in [(&first, 0o644), (&second, 0o755)] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("tool"), "#!/bin/sh\n").unwrap();
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(dir.join("tool"), mode).unwrap();
        }
        let path = std::env::join_paths([&first, &second]).unwrap();
        assert_eq!(
            find(OsStr::new("tool"), Some(&path)),
            Some(second.join("tool"))
        );
        assert_eq!(find(first.join("tool").as_os_str(), None), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_recorder_past_its_time_limit_is_interrupted_and_not_killed() {
        // a tool that writes what it has when it is interrupted, as a
        // recorder does.
        let dir = std::env::temp_dir().join(format!("ev-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let saved = dir.join("saved");
        let script = format!(
            "trap 'echo kept > {}; exit 7' INT; while :; do sleep 0.05; done",
            saved.display()
        );
        let started = Instant::now();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &script]);
        let never = AtomicBool::new(false);
        let limit = Some(Duration::from_millis(300));
        let status = run("tool", &mut command, limit, &never, quiet).unwrap();
        assert_eq!(status.code(), Some(7));
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "kept\n");
        assert!(started.elapsed() < Duration::from_secs(20));
        // one that ends before the limit is not waited for longer.
        let started = Instant::now();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 3"]);
        let status = run(
            "tool",
            &mut command,
            Some(Duration::from_secs(60)),
            &never,
            quiet,
        )
        .unwrap();
        assert_eq!(status.code(), Some(3));
        assert!(started.elapsed() < Duration::from_secs(20));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_recorder_that_ignores_the_interrupt_is_terminated() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "trap '' INT; while :; do sleep 0.05; done"]);
        let never = AtomicBool::new(false);
        let limit = Some(Duration::from_millis(200));
        let started = Instant::now();
        let error = run_within("tool", &mut command, limit, &never, quiet, SHORT).unwrap_err();
        assert!(matches!(error, RecordError::Stuck { tool: "tool" }));
        assert!(started.elapsed() >= Duration::from_millis(500));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_target_that_ignores_the_stop_does_not_cost_the_capture() {
        static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        let said: fn(&str) = |line| SAID.lock().unwrap().push(line.to_owned());
        // as perf does, the tool saves once the program it started ended.
        let dir = std::env::temp_dir().join(format!("ev-target-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let saved = dir.join("saved");
        let script = format!(
            "(trap '' INT TERM; exec sleep 20) & \
             trap 'kill $!; wait $!; echo kept > {}; exit 7' INT; wait $!",
            saved.display()
        );
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &script]);
        let never = AtomicBool::new(false);
        let limit = Some(Duration::from_millis(300));
        let grace = Grace {
            save: Duration::from_secs(5),
            ..SHORT
        };
        let started = Instant::now();
        let status = run_within("tool", &mut command, limit, &never, said, grace).unwrap();
        assert_eq!(status.code(), Some(7));
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "kept\n");
        assert!(started.elapsed() < Duration::from_secs(5));
        // the status alone reads like a system that is out of memory.
        let said = SAID.lock().unwrap();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("was killed"), "{said:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_recorder_that_ignores_every_request_to_end_is_killed() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "trap '' INT TERM; exec sleep 5"]);
        let never = AtomicBool::new(false);
        let limit = Some(Duration::from_millis(200));
        let started = Instant::now();
        let error = run_within("tool", &mut command, limit, &never, quiet, SHORT).unwrap_err();
        assert!(matches!(error, RecordError::Stuck { tool: "tool" }));
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn a_recorder_that_ignores_the_stop_of_its_caller_is_ended() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "trap '' INT; exec sleep 5"]);
        let stop = AtomicBool::new(false);
        let started = Instant::now();
        let error = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(200));
                stop.store(true, Ordering::Relaxed);
            });
            run_within("tool", &mut command, None, &stop, quiet, SHORT).unwrap_err()
        });
        assert!(matches!(error, RecordError::Stuck { tool: "tool" }));
        assert!(started.elapsed() < Duration::from_secs(4));
    }
}
