//! Record through Linux `perf` and export the capture as the text
//! that `evp-import` reads.
//!
//! Only the export is bounded in time and size. The recorder runs on
//! the caller's streams for as long as its target does, or until the
//! time limit of the request.

use crate::record::{self, RecordError, Recorded, Request, Target};
use crate::run::{Bounds, last_lines, run};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// the capture as `perf record` writes it.
pub const RAW: &str = crate::PERF_RAW;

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
        max_bytes: 256 * 1024 * 1024,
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
                let _ = std::fs::remove_file(&raw);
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
        let output = run(&mut script, self.bounds, true).map_err(RecordError::Script)?;
        let blank = |line: &[u8]| {
            let line = line.trim_ascii_start();
            line.is_empty() || line.starts_with(b"#")
        };
        if output.stdout.split(|&byte| byte == b'\n').all(blank) {
            return Err(RecordError::Empty);
        }
        let warnings = match output.stderr {
            Some(said) => last_lines(&said, 5),
            None => vec!["what perf script said beside its output was not read".to_owned()],
        };
        Ok(Recorded {
            raw,
            status,
            export: output.stdout,
            warnings,
        })
    }
}
