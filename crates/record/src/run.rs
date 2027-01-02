//! Run a tool and capture what it prints, within a time and a size.
//! The tool does not outlive the call: where the call fails, the tool
//! is killed and reaped. That holds for the process that is started
//! and not for what it starts in turn: there is no way to signal a
//! group of processes without `unsafe` code, so a caller starts the
//! tool itself and not a program that finds it.

use std::fmt;
use std::io::{self, Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// How much of the end of a tool's standard error is kept for a
/// message. A tool gives its reason last, after whatever it logged.
const MAX_COMPLAINT: usize = 64 * 1024;

/// How often the exit of a tool is asked for once its output ended.
const EXIT_POLL: Duration = Duration::from_millis(2);

/// How long the last words of a failed tool are waited for. a process
/// that it left behind can hold the stream open for as long as it
/// likes, and the message is not worth that.
const COMPLAINT_WAIT: Duration = Duration::from_millis(500);

/// What a run may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// from the start of the process to its exit.
    pub timeout: Duration,
    /// bytes of standard output.
    pub max_bytes: u64,
}

#[derive(Debug)]
pub enum RunError {
    /// the process could not be started.
    Start(io::Error),
    /// its output could not be read, or its exit could not be asked for.
    Read(io::Error),
    /// what it printed could not be kept.
    Write(io::Error),
    /// it printed more than the bound, which is given.
    TooMuch(u64),
    /// it did not finish within the bound, which is given.
    TooLong(Duration),
    /// it finished and said that it failed. `complaint` is the last
    /// line it wrote to standard error that is not blank.
    Failed {
        status: ExitStatus,
        complaint: String,
    },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(error) => write!(f, "cannot be started ({error})"),
            Self::Read(error) => write!(f, "cannot be read ({error})"),
            Self::Write(error) => write!(f, "output cannot be written ({error})"),
            Self::TooMuch(bytes) => write!(f, "printed more than {bytes} bytes"),
            // whole seconds read best, and a bound below a second is
            // not "0 seconds".
            Self::TooLong(timeout) if timeout.subsec_nanos() == 0 => {
                write!(f, "did not finish within {} seconds", timeout.as_secs())
            }
            Self::TooLong(timeout) => {
                write!(f, "did not finish within {} ms", timeout.as_millis())
            }
            Self::Failed { status, complaint } if complaint.is_empty() => {
                write!(f, "failed ({status})")
            }
            Self::Failed { status, complaint } => write!(f, "failed ({status}): {complaint}"),
        }
    }
}

impl std::error::Error for RunError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Start(error) | Self::Read(error) | Self::Write(error) => Some(error),
            Self::TooMuch(_) | Self::TooLong(_) | Self::Failed { .. } => None,
        }
    }
}

/// Kills and reaps the child unless it was seen to exit.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        // both fail when the child has exited, and that is fine.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Copies up to `max` bytes, and refuses more.
fn copy(mut from: impl Read, max: u64, to: &mut impl Write) -> Result<(), RunError> {
    // what a pipe holds.
    let mut chunk = vec![0; 64 * 1024];
    let mut left = max;
    loop {
        let read = match from.read(&mut chunk) {
            Ok(0) => return to.flush().map_err(RunError::Write),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(RunError::Read(error)),
        };
        left = left
            .checked_sub(read as u64)
            .ok_or(RunError::TooMuch(max))?;
        to.write_all(&chunk[..read]).map_err(RunError::Write)?;
    }
}

/// The last lines of what a tool wrote to standard error that are not
/// blank: at most `count`, each cut to a length that a message can
/// carry.
pub(crate) fn last_lines(text: &[u8], count: usize) -> Vec<String> {
    const MAX_LINE: usize = 400;
    let text = String::from_utf8_lossy(text);
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(count)
        .map(|line| match line.char_indices().nth(MAX_LINE) {
            Some((cut, _)) => format!("{}...", &line[..cut]),
            None => line.to_owned(),
        })
        .collect();
    lines.reverse();
    lines
}

/// Read `stream` to its end and keep the last [`MAX_COMPLAINT`] bytes
/// or up to twice as many in `text`, which can be looked at meanwhile.
fn tail(mut stream: impl Read, text: &Mutex<Vec<u8>>) {
    let mut chunk = [0; 8192];
    while let Ok(read @ 1..) = stream.read(&mut chunk) {
        let mut text = text.lock().unwrap_or_else(PoisonError::into_inner);
        text.extend_from_slice(&chunk[..read]);
        // twice the bound is held before the older half goes, so that
        // the bytes are moved once for every bound that is read.
        if text.len() >= 2 * MAX_COMPLAINT {
            let old = text.len() - MAX_COMPLAINT;
            text.drain(..old);
        }
    }
}

/// Run `command` with no standard input and give its standard output.
/// The child is killed and reaped on every way out but success.
pub fn capture(command: &mut Command, bounds: Bounds) -> Result<Vec<u8>, RunError> {
    run(command, bounds, false, Vec::new()).map(|output| output.stdout)
}

/// Where standard output went, and the optional tail of standard error.
#[derive(Debug)]
pub(crate) struct Captured<W> {
    pub stdout: W,
    /// absent when the diagnostic stream did not close in time or
    /// when the caller requested only standard output.
    pub stderr: Option<Vec<u8>>,
}

/// Runs `command` as [`capture`] does, with its standard output written
/// to `to`. After an error, `to` may have a part of it.
pub(crate) fn run<W: Write + Send + 'static>(
    command: &mut Command,
    bounds: Bounds,
    diagnostics_requested: bool,
    mut to: W,
) -> Result<Captured<W>, RunError> {
    let deadline = Instant::now() + bounds.timeout;
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RunError::Start)?;
    let mut child = KillOnDrop(child);
    let (stdout, stderr) = (child.0.stdout.take(), child.0.stderr.take());
    let (stdout, stderr) = (stdout.expect("piped"), stderr.expect("piped"));
    // a pipe that nobody reads fills and stops the tool, so both are
    // read while it runs. a reader ends when the tool closes its end,
    // which killing it does.
    let (sent, output) = mpsc::channel();
    thread::spawn(move || {
        let _ = sent.send(copy(stdout, bounds.max_bytes, &mut to).map(|()| to));
    });
    let said = Arc::new(Mutex::new(Vec::new()));
    let (ended, end) = mpsc::channel();
    thread::spawn({
        let said = Arc::clone(&said);
        move || {
            tail(stderr, &said);
            let _ = ended.send(());
        }
    });
    let left = || deadline.saturating_duration_since(Instant::now());
    let Ok(output) = output.recv_timeout(left()) else {
        return Err(RunError::TooLong(bounds.timeout));
    };
    let stdout = output?;
    // the output has ended. the exit follows at once, or never.
    let status = loop {
        if let Some(status) = child.0.try_wait().map_err(RunError::Read)? {
            break status;
        }
        if left().is_zero() {
            return Err(RunError::TooLong(bounds.timeout));
        }
        thread::sleep(EXIT_POLL);
    };
    if status.success() && !diagnostics_requested {
        return Ok(Captured {
            stdout,
            stderr: None,
        });
    }
    // a descendant may still own stderr. diagnostics share the same
    // deadline as stdout and the process itself.
    let ended = end.recv_timeout(COMPLAINT_WAIT.min(left())).is_ok();
    let text = std::mem::take(&mut *said.lock().unwrap_or_else(PoisonError::into_inner));
    let text = &text[text.len().saturating_sub(MAX_COMPLAINT)..];
    if status.success() {
        return Ok(Captured {
            stdout,
            stderr: ended.then(|| text.to_vec()),
        });
    }
    // what it wrote before it failed is its reason, also where another
    // process could still write more.
    Err(RunError::Failed {
        status,
        complaint: last_lines(text, 1).concat(),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str, timeout: Duration, max_bytes: u64) -> Result<Vec<u8>, RunError> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        capture(&mut command, Bounds { timeout, max_bytes })
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn the_last_lines_of_a_tool_are_few_and_short() {
        let text = format!(
            "one\n\n two \nthree\nfour\nfive\nsix\n{}\n\n",
            "x".repeat(500)
        );
        let lines = last_lines(text.as_bytes(), 5);
        assert_eq!(lines.len(), 5);
        assert_eq!(&lines[..4], ["three", "four", "five", "six"]);
        assert_eq!(lines[4], format!("{}...", "x".repeat(400)));
        assert_eq!(last_lines(b" \n\n", 5), [] as [String; 0]);
    }

    #[test]
    fn bundle_output_is_captured_and_input_is_closed() {
        assert_eq!(sh("printf abc; echo err >&2", LONG, 64).unwrap(), b"abc");
        // nothing to read on standard input: `cat` ends at once.
        assert_eq!(sh("cat; printf done", LONG, 64).unwrap(), b"done");
        assert_eq!(sh("true", LONG, 0).unwrap(), b"");
        // a megabyte on each stream at once does not block.
        let both = "head -c 1000000 /dev/zero; head -c 1000000 /dev/zero >&2";
        assert_eq!(sh(both, LONG, 1_000_000).unwrap().len(), 1_000_000);
    }

    #[test]
    fn bundle_output_past_the_bound_is_refused() {
        assert_eq!(sh("printf abcd", LONG, 4).unwrap(), b"abcd");
        let error = sh("printf abcde", LONG, 4).unwrap_err();
        assert!(matches!(error, RunError::TooMuch(4)), "{error}");
        // a tool that never stops printing is stopped.
        let started = Instant::now();
        let error = sh("yes", LONG, 1000).unwrap_err();
        assert!(matches!(error, RunError::TooMuch(1000)), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn bundle_a_tool_that_does_not_finish_is_killed() {
        let short = Duration::from_millis(200);
        for script in ["sleep 30", "printf abc; sleep 30", "exec >&-; sleep 30"] {
            let started = Instant::now();
            let error = sh(script, short, 64).unwrap_err();
            assert!(matches!(error, RunError::TooLong(_)), "{script}: {error}");
            assert!(started.elapsed() < Duration::from_secs(10), "{script}");
        }
        assert_eq!(
            sh("sleep 30", short, 64).unwrap_err().to_string(),
            "did not finish within 200 ms"
        );
        assert_eq!(
            RunError::TooLong(Duration::from_secs(120)).to_string(),
            "did not finish within 120 seconds"
        );
    }

    #[test]
    fn the_last_words_are_not_lost_to_a_process_that_was_left_behind() {
        // it holds standard error open and outlives the wait for its end.
        let script = "sleep 2 >/dev/null & echo 'the reason' >&2; exit 3";
        assert_eq!(
            sh(script, LONG, 64).unwrap_err().to_string(),
            "failed (exit status: 3): the reason"
        );
    }

    #[test]
    fn bundle_a_failure_carries_the_tools_last_words() {
        let error = sh(
            "printf out; echo first >&2; echo ' last ' >&2; echo >&2; exit 3",
            LONG,
            64,
        );
        let error = error.unwrap_err();
        let RunError::Failed { status, complaint } = &error else {
            panic!("{error}")
        };
        assert_eq!((status.code(), complaint.as_str()), (Some(3), "last"));
        assert_eq!(error.to_string(), "failed (exit status: 3): last");
        assert_eq!(
            sh("exit 1", LONG, 64).unwrap_err().to_string(),
            "failed (exit status: 1)"
        );
        // a tool that says much before it fails: the reason comes last.
        let noisy =
            "head -c 300000 /dev/zero | tr '\\0' x >&2; echo >&2; echo 'the reason' >&2; exit 4";
        assert_eq!(
            sh(noisy, LONG, 64).unwrap_err().to_string(),
            "failed (exit status: 4): the reason"
        );
        // and a reason without an end is cut.
        let endless = "head -c 300000 /dev/zero | tr '\\0' x >&2; exit 4";
        assert_eq!(
            sh(endless, LONG, 64).unwrap_err().to_string(),
            format!("failed (exit status: 4): {}...", "x".repeat(400))
        );
        // a child left behind with standard error open delays nothing.
        let started = Instant::now();
        let error = sh("sleep 30 >/dev/null & echo gone >&2; exit 2", LONG, 64).unwrap_err();
        assert!(
            error.to_string().starts_with("failed (exit status: 2)"),
            "{error}"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        let error = sh("kill -9 $$", LONG, 64).unwrap_err();
        assert!(
            error.to_string().starts_with("failed (signal: 9"),
            "{error}"
        );
    }

    #[test]
    fn diagnostics_are_bounded_even_on_success() {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "head -c 300000 /dev/zero >&2; printf lost >&2; printf ok",
        ]);
        let bounds = Bounds {
            timeout: LONG,
            max_bytes: 2,
        };
        let output = run(&mut command, bounds, true, Vec::new()).unwrap();
        assert_eq!(output.stdout, b"ok");
        let tail = output.stderr.unwrap();
        assert_eq!(tail.len(), MAX_COMPLAINT);
        assert!(tail.ends_with(b"lost"));
    }

    #[test]
    fn bundle_a_tool_that_is_not_there_cannot_be_started() {
        let mut command = Command::new("/nonexistent/tool");
        let bounds = Bounds {
            timeout: LONG,
            max_bytes: 64,
        };
        let error = capture(&mut command, bounds).unwrap_err();
        assert!(matches!(error, RunError::Start(_)), "{error}");
        assert!(error.to_string().starts_with("cannot be started ("));
    }
}
