//! Launch through Linux perf and export a bounded text recording.
//! Only the export is subject to a timeout. The command runs on the
//! caller's streams for as long as it needs.

use crate::run::{Bounds, Captured, RunError, run as capture_output};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::{Command, ExitStatus};

#[derive(Debug)]
pub enum RecordError {
    Directory(io::Error),
    Start(io::Error),
    Record(ExitStatus),
    Export(RunError),
    Empty,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Directory(e) => write!(f, "cannot create a new recording directory ({e})"),
            Self::Start(e) => write!(f, "cannot start perf record ({e})"),
            Self::Record(status) => write!(f, "perf record or its command failed ({status})"),
            Self::Export(e) => write!(f, "perf script {e}"),
            Self::Empty => {
                f.write_str("perf record and perf script succeeded but exported no samples")
            }
        }
    }
}

impl std::error::Error for RecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Directory(e) | Self::Start(e) => Some(e),
            Self::Export(e) => Some(e),
            Self::Record(_) | Self::Empty => None,
        }
    }
}

/// Record one command into a new private directory. Keep any `perf.data`
/// that perf creates, including on export failure. The returned stdout bytes
/// still need to be decoded as perf-script.
pub fn record(
    dir: &Path,
    program: &OsStr,
    args: &[OsString],
    bounds: Bounds,
) -> Result<Captured, RecordError> {
    run(OsStr::new("perf"), dir, program, args, bounds)
}

fn run(
    tool: &OsStr,
    dir: &Path,
    program: &OsStr,
    args: &[OsString],
    bounds: Bounds,
) -> Result<Captured, RecordError> {
    // perf can rename an existing capture to perf.data.old. Never
    // give it an existing destination. Keep the command's cwd intact.
    let dir = std::path::absolute(dir).map_err(RecordError::Directory)?;
    DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(RecordError::Directory)?;
    let raw = dir.join("perf.data");
    // A release Rust application can omit frame pointers and a short
    // DWARF stack can lose the caller of a hot function.
    let status = Command::new(tool)
        .args(["record", "--sample-cpu", "-e", "cpu-clock:u", "-F", "199"])
        .args(["--call-graph", "dwarf,32768", "-o"])
        .arg(&raw)
        .arg("--")
        .arg(program)
        .args(args)
        .status()
        .map_err(RecordError::Start)?;
    if !status.success() {
        return Err(RecordError::Record(status));
    }

    // Leave Rust demangling to the importer. Inlining can require
    // looking up source locations for every instruction.
    let mut script = Command::new(tool);
    script
        .args(["script", "--ns", "--no-inline", "--no-demangle", "-F"])
        .args(["comm,pid,tid,cpu,time,event,ip,sym,dso", "-i"])
        .arg(&raw);
    let output = capture_output(&mut script, bounds, true).map_err(RecordError::Export)?;
    if output.stdout.split(|b| *b == b'\n').all(|line| {
        let line = line.trim_ascii_start();
        line.is_empty() || line.starts_with(b"#")
    }) {
        return Err(RecordError::Empty);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    #[test]
    fn a_failed_export_leaves_the_raw_capture_intact() {
        let root = std::env::temp_dir().join(format!("ev-perf-{}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        let tool = root.join("perf");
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
            let stub = format!(
                r#"#!/bin/sh
set -eu
if [ "$1" = record ]; then
    while [ "$1" != -o ]; do shift; done
    printf raw > "$2"
    exit
fi
{export}
"#
            );
            fs::write(&tool, stub).unwrap();
            fs::set_permissions(&tool, Permissions::from_mode(0o700)).unwrap();
            let dir = root.join(name);
            let err = run(tool.as_os_str(), &dir, OsStr::new("test"), &[], bounds).unwrap_err();
            assert!(
                matches!(
                    (name, &err),
                    ("timeout", RecordError::Export(RunError::TooLong(_)))
                        | ("oversize", RecordError::Export(RunError::TooMuch(24)))
                        | ("empty", RecordError::Empty)
                        | ("failure", RecordError::Export(RunError::Failed { .. }))
                ),
                "{name}: {err}"
            );
            assert_eq!(fs::read(dir.join("perf.data")).unwrap(), b"raw");
        }
        fs::remove_dir_all(root).unwrap();
    }
}
