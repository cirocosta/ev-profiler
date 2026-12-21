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
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How often the exit of a recorder is asked for while a time limit
/// runs.
const EXIT_POLL: Duration = Duration::from_millis(20);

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    /// the directory to make for the recording. It must not exist.
    pub dir: &'a Path,
    pub target: Target<'a>,
    /// when to stop, if the target has not ended by then.
    pub time_limit: Option<Duration>,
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
    pub export: Vec<u8>,
    /// what the export said beside its output, a line each. A quiet
    /// export does not show that every event was captured.
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub enum RecordError {
    /// the directory exists, or cannot be made.
    Directory(io::Error),
    /// the program to launch is not a file, as given or on `PATH`.
    NoProgram,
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
    },
    /// `perf script` failed, took too long or printed too much.
    Script(RunError),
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
            Self::NoProgram => f.write_str("the program to record was not found"),
            Self::Start { tool, error } => write!(f, "cannot start {tool} ({error})"),
            Self::Wait { tool, error } => write!(f, "cannot wait for {tool} ({error})"),
            Self::NoCapture { tool, status } => {
                write!(f, "{tool} left no capture ({status})")
            }
            Self::Script(error) => write!(f, "perf script {error}"),
            Self::Bundle(error) => write!(f, "{error}"),
            Self::Empty => f.write_str("the recorder ran, and its export holds no sample"),
        }
    }
}

impl std::error::Error for RecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Directory(error) | Self::Start { error, .. } | Self::Wait { error, .. } => {
                Some(error)
            }
            Self::Script(error) => Some(error),
            Self::Bundle(error) => Some(error),
            Self::NoProgram | Self::NoCapture { .. } | Self::Empty => None,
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
/// it names a directory, and else the first file of that name in the
/// directories of `path`, as the system looks a command up.
pub(crate) fn find(program: &OsStr, path: Option<&OsStr>) -> Option<PathBuf> {
    let named = Path::new(program);
    if named.components().count() > 1 {
        return named.is_file().then(|| named.to_owned());
    }
    std::env::split_paths(path?)
        .map(|dir| dir.join(named))
        .find(|file| file.is_file())
}

/// Starts a recorder on the caller's streams and waits for it. At the
/// time limit it is interrupted as Ctrl-C would, which is how a
/// recorder is told to stop and to write what it has: killing it
/// would lose the capture. `kill` is run for that, because a signal
/// cannot be sent from here without `unsafe` code.
pub(crate) fn run(
    tool: &'static str,
    command: &mut Command,
    time_limit: Option<Duration>,
) -> Result<ExitStatus, RecordError> {
    let mut child = command
        .spawn()
        .map_err(|error| RecordError::Start { tool, error })?;
    let waited = |error| RecordError::Wait { tool, error };
    if let Some(limit) = time_limit
        && !exits_within(&mut child, limit).map_err(waited)?
    {
        let sent = Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .stdin(Stdio::null())
            .status();
        // a recorder that cannot be told to stop would run on with
        // nobody to stop it.
        if !sent.is_ok_and(|status| status.success()) {
            let _ = child.kill();
        }
    }
    child.wait().map_err(waited)
}

/// Whether `child` exits before `limit` has passed.
fn exits_within(child: &mut Child, limit: Duration) -> io::Result<bool> {
    let deadline = Instant::now() + limit;
    loop {
        if child.try_wait()?.is_some() {
            return Ok(true);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        thread::sleep(EXIT_POLL.min(left));
    }
}

/// The last lines of what a tool wrote to standard error, to show
/// beside a result: at most `MAX_LINES`, each cut to a length that a
/// terminal line can carry.
pub(crate) fn last_lines(text: &[u8]) -> Vec<String> {
    const MAX_LINES: usize = 5;
    const MAX_LINE: usize = 400;
    let text = String::from_utf8_lossy(text);
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(MAX_LINES)
        .map(|line| match line.char_indices().nth(MAX_LINE) {
            Some((cut, _)) => format!("{}...", &line[..cut]),
            None => line.to_owned(),
        })
        .collect();
    lines.reverse();
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn the_last_lines_of_a_tool_are_few_and_short() {
        let text = format!(
            "one\n\n two \nthree\nfour\nfive\nsix\n{}\n\n",
            "x".repeat(500)
        );
        let lines = last_lines(text.as_bytes());
        assert_eq!(lines.len(), 5);
        assert_eq!(&lines[..4], ["three", "four", "five", "six"]);
        assert_eq!(lines[4], format!("{}...", "x".repeat(400)));
        assert_eq!(last_lines(b" \n\n"), [] as [String; 0]);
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
        let status = run("tool", &mut command, Some(Duration::from_millis(300))).unwrap();
        assert_eq!(status.code(), Some(7));
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "kept\n");
        assert!(started.elapsed() < Duration::from_secs(20));
        // one that ends before the limit is not waited for longer.
        let started = Instant::now();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 3"]);
        let status = run("tool", &mut command, Some(Duration::from_secs(60))).unwrap();
        assert_eq!(status.code(), Some(3));
        assert!(started.elapsed() < Duration::from_secs(20));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
