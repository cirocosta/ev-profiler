//! Record through Linux `perf` and export the capture as the text
//! that `evp-import` reads.
//!
//! Only the export is bounded in time and size. The recorder runs on
//! the caller's streams for as long as its target does, or until the
//! time limit of the request.

use crate::record::{self, Export, RecordError, Recorded, Request, Target};
use crate::run::{Bounds, last_lines, run};
use std::fs::{File, remove_file};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// the capture as `perf record` writes it.
pub const RAW: &str = crate::PERF_RAW;

/// the export until it was read. It is not the name of an export: one
/// that was cut short would be read as a shorter recording.
const PARTIAL: &str = "samples.perf.partial";

/// the tool, and what one export may take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Perf {
    /// `perf`, as a name to look up or as a path.
    pub tool: PathBuf,
    /// how long `perf script` may take and how much it may print.
    pub bounds: Bounds,
}

impl Default for Perf {
    fn default() -> Self {
        Self {
            tool: "perf".into(),
            bounds: Self::BOUNDS,
        }
    }
}

impl Perf {
    /// the bounds of the export unless the caller changes them.
    pub const BOUNDS: Bounds = Bounds {
        timeout: Duration::from_secs(120),
        max_bytes: 4 * 1024 * 1024 * 1024,
    };

    /// Record the target of `request` into a new directory and export
    /// the capture. `perf.data` stays in the directory whatever
    /// happens after it was written.
    pub fn record(&self, request: &Request<'_>) -> Result<Recorded, RecordError> {
        if let Target::Launch { program, .. } = request.target
            && record::find(program, std::env::var_os("PATH").as_deref()).is_none()
        {
            return Err(RecordError::NoProgram);
        }
        // perf renames a capture that exists to perf.data.old, so it
        // never gets a directory that holds one.
        let dir = record::directory(request.dir)?;
        let raw = dir.join(RAW);
        let mut command = Command::new(&self.tool);
        // user time on the CPU clock, which needs no hardware counter
        // and so also works in a virtual machine. a release build can
        // omit frame pointers, and a short copy of the stack loses the
        // callers of a hot function.
        command
            .args(["record", "--sample-cpu", "-e", "cpu-clock:u", "-F", "199"])
            .args(["--call-graph", "dwarf,32768", "-o"])
            .arg(&raw);
        match request.target {
            Target::Launch { program, args } => command.arg("--").arg(program).args(args),
            Target::Attach(pid) => command.args(["-p", &pid.to_string()]),
        };
        let status = record::run(
            "perf record",
            &mut command,
            request.time_limit,
            request.stop,
        )
        .inspect_err(|_| record::abandon(&dir))?;
        // perf ends as its command does, and with a status of its own
        // when it is interrupted: what it wrote is the recording.
        if !raw.metadata().is_ok_and(|file| file.len() > 0) {
            // perf makes the file before it knows whether it may
            // sample. one that holds nothing is not a capture, and
            // would keep the directory from being given again.
            if raw.metadata().is_ok_and(|file| file.is_file()) {
                let _ = remove_file(&raw);
            }
            record::abandon(&dir);
            return Err(RecordError::NoCapture {
                tool: "perf record",
                status,
            });
        }
        // demangling is the reader's, and looking up the source of
        // every instruction for inlined frames can take minutes.
        let mut script = Command::new(&self.tool);
        script
            .args(["script", "--ns", "--no-inline", "--no-demangle", "-F"])
            .args(["comm,pid,tid,cpu,time,event,ip,sym,dso", "-i"])
            .arg(&raw);
        let partial = dir.join(PARTIAL);
        let warnings = self
            .export(&mut script, &partial)
            .inspect_err(|_| drop(remove_file(&partial)))?;
        Ok(Recorded {
            raw,
            status,
            export: Export::File(partial),
            warnings,
        })
    }

    /// Runs `script` with its output in the new file `partial`, and
    /// gives its warnings.
    fn export(&self, script: &mut Command, partial: &Path) -> Result<Vec<String>, RecordError> {
        let file = File::create_new(partial).map_err(RecordError::Export)?;
        let output = run(script, self.bounds, true, file).map_err(RecordError::Script)?;
        output.stdout.sync_all().map_err(RecordError::Export)?;
        if !holds_a_line(partial).map_err(RecordError::Export)? {
            return Err(RecordError::Empty);
        }
        Ok(match output.stderr {
            Some(said) => last_lines(&said, 5),
            None => vec!["what perf script said beside its output was not read".to_owned()],
        })
    }
}

/// Whether a line of the file is neither blank nor a comment.
fn holds_a_line(path: &Path) -> io::Result<bool> {
    let mut lines = BufReader::new(File::open(path)?);
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line)? > 0 {
        let text = line.trim_ascii_start();
        if !text.is_empty() && !text.starts_with(b"#") {
            return Ok(true);
        }
        line.clear();
    }
    Ok(false)
}
