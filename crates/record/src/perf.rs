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
            request.notice,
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
                // perf ends with this when it cannot open the event, and
                // also when it cannot make its file. a process that is
                // not there is another status.
                paranoid: (status.code() == Some(255))
                    .then(|| {
                        let read = |path| std::fs::read_to_string(path).unwrap_or_default();
                        paranoid(
                            &read("/proc/sys/kernel/perf_event_paranoid"),
                            &read("/proc/self/status"),
                        )
                    })
                    .flatten(),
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
        // a file that is there already is not this recording's to remove.
        let file = File::create_new(&partial).map_err(RecordError::Export)?;
        let warnings = self
            .export(&mut script, file, &partial)
            .inspect_err(|_| drop(remove_file(&partial)))?;
        Ok(Recorded {
            raw,
            status,
            export: Export::File(partial),
            warnings,
        })
    }

    /// Runs `script` with its output in `file`, which is at `path`, and
    /// gives its warnings.
    fn export(
        &self,
        script: &mut Command,
        file: File,
        path: &Path,
    ) -> Result<Vec<String>, RecordError> {
        let output = run(script, self.bounds, true, file).map_err(RecordError::Script)?;
        output.stdout.sync_all().map_err(RecordError::Export)?;
        let text = File::open(path).map_err(RecordError::Export)?;
        if !holds_a_line(BufReader::new(text)).map_err(RecordError::Export)? {
            return Err(RecordError::Empty);
        }
        Ok(match output.stderr {
            Some(said) => last_lines(&said, 5),
            None => vec!["what perf script said beside its output was not read".to_owned()],
        })
    }
}

/// The level in `setting`, the text of `perf_event_paranoid`, when it may
/// keep a program that the process of `status` starts from sampling its
/// own user time. The kernel itself allows that at any level: it treats
/// what is above 2 as 2. Some distributions change theirs to refuse it.
/// A `perf` whose file carries the capability may sample all the same.
fn paranoid(setting: &str, status: &str) -> Option<i32> {
    const CAP_SYS_ADMIN: u64 = 1 << 21;
    const CAP_PERFMON: u64 = 1 << 38;
    let level = setting.trim().parse().ok().filter(|&level| level > 2)?;
    let field = |name: &str| status.lines().find_map(|line| line.strip_prefix(name));
    // a program that root starts holds what root does. for another user
    // only the ambient capabilities are handed on, and not what the file
    // of this program carries.
    let root = field("Uid:")?.split_whitespace().nth(1) == Some("0");
    let held = field(if root { "CapEff:" } else { "CapAmb:" })
        .and_then(|set| u64::from_str_radix(set.trim(), 16).ok())?;
    (held & (CAP_SYS_ADMIN | CAP_PERFMON) == 0).then_some(level)
}

/// Whether a line is neither blank nor a comment. No line is held, since
/// one can be as long as the export.
fn holds_a_line(mut text: impl BufRead) -> io::Result<bool> {
    let mut comment = false;
    loop {
        let bytes = text.fill_buf()?;
        if bytes.is_empty() {
            return Ok(false);
        }
        for &byte in bytes {
            match byte {
                b'\n' => comment = false,
                b'#' => comment = true,
                _ if comment || byte.is_ascii_whitespace() => {}
                _ => return Ok(true),
            }
        }
        let read = bytes.len();
        text.consume(read);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_above_two_may_forbid_what_perf_is_started_without() {
        let status = |uid: u32, effective: &str, ambient: &str| {
            format!("Uid:\t1000\t{uid}\t0\t0\nCapEff:\t{effective}\nCapAmb:\t{ambient}\n")
        };
        let (none, perfmon, admin) = ("0000000000000000", "0000004000000000", "0000000000200000");
        let user = status(1000, none, none);
        assert_eq!(paranoid("4\n", &user), Some(4));
        assert_eq!(paranoid("3\n", &user), Some(3));
        for allowed in ["2\n", "-1\n", "", "x"] {
            assert_eq!(paranoid(allowed, &user), None, "{allowed}");
        }
        for held in ["000001ffffffffff", perfmon, admin] {
            assert_eq!(paranoid("4\n", &status(0, held, none)), None, "{held}");
            assert_eq!(paranoid("4\n", &status(1000, held, held)), None, "{held}");
            // what the file of this program carries is not perf's.
            let own = status(1000, held, none);
            assert_eq!(paranoid("4\n", &own), Some(4), "{held}");
        }
        // root in a container can be without it.
        assert_eq!(paranoid("4\n", &status(0, none, none)), Some(4));
        // what is held is not known, so nothing is claimed.
        assert_eq!(paranoid("4\n", ""), None);
    }

    #[test]
    fn an_export_holds_a_line_that_is_no_comment() {
        for (text, holds) in [
            ("", false),
            (" \n\t\r\n", false),
            ("# a comment", false),
            ("  # no events\n\t", false),
            ("# a\n\n # b\n", false),
            ("a", true),
            ("# a\n  b # c\n", true),
            ("\n\nb", true),
        ] {
            // however the text is cut into reads.
            for size in [1, 3, 64] {
                let read = BufReader::with_capacity(size, text.as_bytes());
                assert_eq!(holds_a_line(read).unwrap(), holds, "{text:?} {size}");
            }
        }
    }
}
