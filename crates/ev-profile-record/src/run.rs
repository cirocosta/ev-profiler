//! Run a tool and capture what it prints, within a time and a size.
//! No child outlives the call (BUNDLE-12).

use std::fmt;
use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// How much of a tool's standard error is kept for a message.
const MAX_COMPLAINT: u64 = 64 * 1024;

/// What a run may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// from the start of the process to its exit.
    pub time: Duration,
    /// bytes of standard output.
    pub bytes: u64,
}

#[derive(Debug)]
pub enum RunError {
    /// the process could not be started.
    Start(io::Error),
    /// its output could not be read.
    Read(io::Error),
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
            Self::TooMuch(bytes) => write!(f, "printed more than {bytes} bytes"),
            Self::TooLong(time) => {
                write!(f, "did not finish within {} seconds", time.as_secs())
            }
            Self::Failed { status, complaint } if complaint.is_empty() => {
                write!(f, "failed ({status})")
            }
            Self::Failed { status, complaint } => write!(f, "failed ({status}): {complaint}"),
        }
    }
}

impl std::error::Error for RunError {}

/// Kills and reaps the child unless it was seen to exit.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        // both fail when the child has exited, and that is fine.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Read up to `max` bytes and say whether there were more.
fn read(mut from: impl Read, max: u64) -> io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    from.by_ref().take(max).read_to_end(&mut bytes)?;
    // one more byte tells the end of the output from the bound.
    let more = from.read(&mut [0])? != 0;
    Ok((bytes, more))
}

/// Run `command` with no standard input and give its standard output.
/// The child is killed and reaped on every way out but success.
pub fn capture(command: &mut Command, bounds: Bounds) -> Result<Vec<u8>, RunError> {
    let started = Instant::now();
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RunError::Start)?;
    let mut child = Reaped(child);
    let (stdout, stderr) = (child.0.stdout.take(), child.0.stderr.take());
    let (stdout, stderr) = (stdout.expect("piped"), stderr.expect("piped"));
    // a pipe that nobody reads fills and stops the tool, so both are
    // read while it runs. a reader ends when the tool closes its end,
    // which killing it does.
    let (sent, output) = mpsc::channel();
    thread::spawn(move || {
        let _ = sent.send(read(stdout, bounds.bytes));
    });
    let (said, complaint) = mpsc::channel();
    thread::spawn(move || {
        let mut text = Vec::new();
        let mut stderr = stderr;
        let _ = stderr.by_ref().take(MAX_COMPLAINT).read_to_end(&mut text);
        let _ = said.send(text);
        // what is past the bound is read and dropped.
        let _ = io::copy(&mut stderr, &mut io::sink());
    });
    let left = |started: Instant| bounds.time.saturating_sub(started.elapsed());
    let (bytes, more) = match output.recv_timeout(left(started)) {
        Ok(read) => read.map_err(RunError::Read)?,
        Err(_) => return Err(RunError::TooLong(bounds.time)),
    };
    if more {
        return Err(RunError::TooMuch(bounds.bytes));
    }
    // the output has ended. the exit follows at once, or never.
    let status = loop {
        if let Some(status) = child.0.try_wait().map_err(RunError::Read)? {
            break status;
        }
        if left(started).is_zero() {
            return Err(RunError::TooLong(bounds.time));
        }
        thread::sleep(Duration::from_millis(2));
    };
    if status.success() {
        return Ok(bytes);
    }
    // a tool can leave a child behind that holds the stream open: the
    // message is not worth waiting for it.
    let text = complaint
        .recv_timeout(Duration::from_millis(500))
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let complaint = text.lines().rev().find(|line| !line.trim().is_empty());
    Err(RunError::Failed {
        status,
        complaint: complaint.unwrap_or_default().trim().to_owned(),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str, time: Duration, bytes: u64) -> Result<Vec<u8>, RunError> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        capture(&mut command, Bounds { time, bytes })
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn bundle_7_output_is_captured_and_input_is_closed() {
        assert_eq!(sh("printf abc; echo err >&2", LONG, 64).unwrap(), b"abc");
        // nothing to read on standard input: `cat` ends at once.
        assert_eq!(sh("cat; printf done", LONG, 64).unwrap(), b"done");
        assert_eq!(sh("true", LONG, 0).unwrap(), b"");
        // a megabyte on each stream at once does not block.
        let both = "head -c 1000000 /dev/zero; head -c 1000000 /dev/zero >&2";
        assert_eq!(sh(both, LONG, 1_000_000).unwrap().len(), 1_000_000);
    }

    #[test]
    fn bundle_9_output_past_the_bound_is_refused() {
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
    fn bundle_10_12_a_tool_that_does_not_finish_is_killed() {
        let short = Duration::from_millis(200);
        for script in ["sleep 30", "printf abc; sleep 30", "exec >&-; sleep 30"] {
            let started = Instant::now();
            let error = sh(script, short, 64).unwrap_err();
            assert!(matches!(error, RunError::TooLong(_)), "{script}: {error}");
            assert!(started.elapsed() < Duration::from_secs(10), "{script}");
        }
        assert_eq!(
            sh("sleep 30", short, 64).unwrap_err().to_string(),
            "did not finish within 0 seconds"
        );
    }

    #[test]
    fn bundle_11_a_failure_carries_the_tools_last_words() {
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
    fn bundle_8_a_tool_that_is_not_there_cannot_be_started() {
        let mut command = Command::new("/nonexistent/tool");
        let bounds = Bounds {
            time: LONG,
            bytes: 64,
        };
        let error = capture(&mut command, bounds).unwrap_err();
        assert!(matches!(error, RunError::Start(_)), "{error}");
        assert!(error.to_string().starts_with("cannot be started ("));
    }
}
