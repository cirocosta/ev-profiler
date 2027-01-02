//! Instruments `.trace` bundles, read through `xctrace export`.
//!
//! A bundle is a directory in a format that only Xcode reads. Nothing
//! in it is opened here: the path goes to `xctrace`, and what comes
//! back is the XML that `evp-import` decodes.

use crate::run::{Bounds, RunError, capture};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// what to tell someone who has to export by hand.
pub const EXPORT: &str = "xcrun xctrace export --input FILE.trace --xpath \
     '/trace-toc/run[@number=\"1\"]/data/table[@schema=\"time-profile\"]' --output profile.xml";

/// where Xcode usually is.
const XCODE: &str = "/Applications/Xcode.app/Contents/Developer";

/// what finding the tool may take. it answers in
/// milliseconds, with one path.
const FIND: Bounds = Bounds {
    timeout: Duration::from_secs(10),
    max_bytes: 4096,
};

/// what `xctrace` says of a query for tables that the run
/// does not have.
const NO_TABLE: &str = "did not match anything";

/// the tool, and what one call of it may take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Xctrace {
    /// the program itself, so that stopping the call stops the tool.
    pub tool: PathBuf,
    /// the developer directory to run it with, when it is not the
    /// active one.
    pub developer_dir: Option<PathBuf>,
    /// how long one export may take and how much it may print.
    pub bounds: Bounds,
}

impl Xctrace {
    /// the bounds of one export unless the caller changes them.
    pub const BOUNDS: Bounds = Bounds {
        timeout: Duration::from_secs(120),
        max_bytes: 256 * 1024 * 1024,
    };

    /// the `xctrace` of the active developer directory, or
    /// of Xcode in its usual place when the environment names none.
    pub fn locate() -> Result<Self, ExportError> {
        let fallback = std::env::var_os("DEVELOPER_DIR")
            .is_none()
            .then(|| Path::new(XCODE));
        Self::locate_with(Path::new("/usr/bin/xcrun"), fallback)
    }

    /// [`Xctrace::locate`], with `xcrun` and the usual place of Xcode
    /// given. `xcrun --find` names the tool, and the tool is then run
    /// itself: `xcrun` would start it and wait, and a call that
    /// stopped `xcrun` at a bound would leave the tool running. When
    /// `xcrun` fails and `fallback` holds an `xctrace`, that one is
    /// the tool, and it runs with `fallback` as its developer
    /// directory.
    pub fn locate_with(xcrun: &Path, fallback: Option<&Path>) -> Result<Self, ExportError> {
        let found = capture(Command::new(xcrun).args(["--find", "xctrace"]), FIND);
        let active = found.and_then(|path| {
            let path = String::from_utf8_lossy(&path).trim().to_owned();
            // a tool that says nothing has not found it.
            if path.is_empty() {
                let error = io::Error::new(io::ErrorKind::NotFound, "xcrun gave no path");
                return Err(RunError::Read(error));
            }
            Ok(PathBuf::from(path))
        });
        let (tool, developer_dir) = match (active, fallback) {
            (Ok(tool), _) => (tool, None),
            (Err(error), None) => return Err(ExportError::Locate(error)),
            (Err(error), Some(xcode)) => {
                let tool = xcode.join("usr/bin/xctrace");
                if !tool.is_file() {
                    return Err(ExportError::Locate(error));
                }
                (tool, Some(xcode.to_owned()))
            }
        };
        Ok(Self {
            tool,
            developer_dir,
            bounds: Self::BOUNDS,
        })
    }

    /// one export of the tables of a schema.
    fn table(&self, bundle: &Path, run: Option<u32>, schema: &str) -> Result<Vec<u8>, RunError> {
        // every run when none is named.
        let run = run.map_or(String::new(), |run| format!("[@number=\"{run}\"]"));
        let query = format!("/trace-toc/run{run}/data/table[@schema=\"{schema}\"]");
        let mut command = Command::new(&self.tool);
        command.args(["export", "--input"]);
        command.arg(bundle).args(["--xpath", &query]);
        if let Some(dir) = &self.developer_dir {
            command.env("DEVELOPER_DIR", dir);
        }
        capture(&mut command, self.bounds)
    }
}

/// One run of a bundle, as `xctrace export` writes it.
#[derive(Debug)]
pub struct Exported {
    /// the time profile, and after it the signposts, each when it was
    /// read: one document after the other.
    pub xml: Vec<u8>,
    /// whether the run has a time profile.
    pub time_profile: bool,
    pub signposts: Signposts,
}

/// what became of the signposts of the run.
#[derive(Debug)]
pub enum Signposts {
    /// they follow the time profile.
    Read,
    /// the run has no table of them.
    Absent,
    /// the tool failed for another reason, and the time profile stands
    /// alone. a question about spans will find none, and this is why.
    Failed(RunError),
}

#[derive(Debug)]
pub enum ExportError {
    /// not on macOS, where alone a bundle can be read. Nothing was
    /// looked at and no process was started.
    NotMac,
    /// the path could not be made absolute with its links resolved.
    Resolve(io::Error),
    /// the path is not a directory whose extension is `trace`. No
    /// process was started.
    NotBundle,
    /// the tool was not found: what `xcrun --find xctrace` failed with.
    Locate(RunError),
    /// an export could not be started, took too long, printed too much
    /// or failed.
    Run(RunError),
    /// an export of every run of the bundle took too long or printed
    /// too much. One run may fit.
    EveryRun(RunError),
    /// the bundle holds these runs, and none was chosen.
    AmbiguousRun(Vec<u32>),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotMac => write!(
                f,
                "an Instruments .trace bundle is read with Xcode, on macOS. Export it there: {EXPORT}"
            ),
            Self::Resolve(error) => write!(f, "cannot open the bundle ({error})"),
            Self::NotBundle => {
                f.write_str("a directory is read only when it is an Instruments .trace bundle")
            }
            Self::Locate(error) => write!(
                f,
                "xctrace was not found: xcrun --find xctrace {error}. Export by hand: {EXPORT}"
            ),
            Self::Run(error @ RunError::Start(_)) => {
                write!(f, "xctrace {error}. Export by hand: {EXPORT}")
            }
            Self::Run(error) => write!(f, "xctrace export {error}"),
            Self::EveryRun(error) => write!(
                f,
                "xctrace export {error}. Every run of the bundle was asked for: \
                 --run N asks for one"
            ),
            Self::AmbiguousRun(runs) => {
                let list: Vec<_> = runs.iter().map(ToString::to_string).collect();
                write!(
                    f,
                    "the bundle holds {} runs ({}): choose one with --run",
                    runs.len(),
                    list.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for ExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Resolve(error) => Some(error),
            Self::Locate(error) | Self::Run(error) | Self::EveryRun(error) => Some(error),
            Self::NotMac | Self::NotBundle | Self::AmbiguousRun(_) => None,
        }
    }
}

/// the runs whose tables an export holds, from the `xpath`
/// that `xctrace` writes on each `node`: `//trace-toc[1]/run[2]/...`.
/// A `<` in the text of a document is always written `&lt;`, so the
/// search finds elements only.
fn runs(xml: &[u8]) -> Vec<u32> {
    let text = String::from_utf8_lossy(xml);
    let mut runs: Vec<u32> = text
        .match_indices("<node ")
        .filter_map(|(at, _)| {
            let tag = text[at..].split('>').next()?;
            let (_, run) = tag.split_once("/run[")?;
            run.split(']').next()?.parse().ok()
        })
        .collect();
    runs.dedup();
    runs
}

/// the bundle as the path that the tool gets.
fn resolve(bundle: &Path) -> Result<PathBuf, ExportError> {
    let bundle = bundle.canonicalize().map_err(ExportError::Resolve)?;
    let named = bundle
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("trace"));
    if named && bundle.is_dir() {
        Ok(bundle)
    } else {
        Err(ExportError::NotBundle)
    }
}

/// whether a failure of the tool says that the
/// run has no such table.
fn no_table(error: &RunError) -> bool {
    matches!(error, RunError::Failed { complaint, .. } if complaint.contains(NO_TABLE))
}

/// One run of a bundle as the XML that `xctrace export` writes: the
/// time profile, and after it the signposts, each when the run has it.
/// Without `run`, the bundle must hold one run.
pub fn export_run(
    bundle: &Path,
    run: Option<u32>,
    xctrace: &Xctrace,
) -> Result<Exported, ExportError> {
    let bundle = resolve(bundle)?;
    // each export takes seconds, so the two run together.
    let (profile, signposts) = std::thread::scope(|scope| {
        let signposts = scope.spawn(|| xctrace.table(&bundle, run, "os-signpost"));
        let profile = xctrace.table(&bundle, run, "time-profile");
        // a panic of the other thread is this thread's too.
        let signposts = signposts
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (profile, signposts)
    });
    // a table that is too large or too slow is an error, because the
    // bounds are the caller's to raise. without a run every run was
    // exported, and the runs cannot be listed: say what would help.
    let beyond = |error: &RunError| matches!(error, RunError::TooMuch(_) | RunError::TooLong(_));
    let refused = |error| match run {
        None => ExportError::EveryRun(error),
        Some(_) => ExportError::Run(error),
    };
    let signposts = match signposts {
        Err(error) if beyond(&error) => return Err(refused(error)),
        other => other,
    };
    let profile = match profile {
        Err(error) if beyond(&error) => return Err(refused(error)),
        other => other,
    };
    let (mut xml, time_profile) = match (profile, &signposts) {
        (Ok(xml), _) => (xml, true),
        // signposts alone are a recording of spans.
        (Err(error), Ok(_)) if no_table(&error) => (Vec::new(), false),
        // neither table was read. a run without a time profile is no
        // failure by itself, so what the signposts failed with is.
        (Err(error), Err(other)) if no_table(&error) && !no_table(other) => {
            return Err(ExportError::Run(signposts.unwrap_err()));
        }
        (Err(error), _) => return Err(ExportError::Run(error)),
    };
    // the runs of the bundle are those of either table.
    let mut found = runs(&xml);
    if let Ok(signposts) = &signposts {
        found.extend(runs(signposts));
        found.sort_unstable();
        found.dedup();
    }
    if run.is_none() && found.len() > 1 {
        return Err(ExportError::AmbiguousRun(found));
    }
    let signposts = match signposts {
        Ok(signposts) => {
            if time_profile {
                xml.push(b'\n');
            }
            xml.extend_from_slice(&signposts);
            Signposts::Read
        }
        Err(error) if no_table(&error) => Signposts::Absent,
        Err(error) => Signposts::Failed(error),
    };
    Ok(Exported {
        xml,
        time_profile,
        signposts,
    })
}

/// Read only the two hitch tables of an explicitly selected, existing run.
pub fn export_hitches_run(
    bundle: &Path,
    run: u32,
    xctrace: &Xctrace,
) -> Result<Vec<u8>, ExportError> {
    let bundle = resolve(bundle)?;
    export_hitches_resolved(&bundle, run, xctrace)
}

fn export_hitches_resolved(
    bundle: &Path,
    run: u32,
    xctrace: &Xctrace,
) -> Result<Vec<u8>, ExportError> {
    // These are offline queries; the combined output has one budget.
    // Buffer growth may transiently hold the old and new allocations.
    let mut hitches = xctrace
        .table(bundle, Some(run), "hitches")
        .map_err(ExportError::Run)?;
    // The pair shares one output budget, including the separator.
    let remaining = xctrace
        .bounds
        .max_bytes
        .checked_sub(hitches.len() as u64 + 1)
        .ok_or(ExportError::Run(RunError::TooMuch(
            xctrace.bounds.max_bytes,
        )))?;
    let mut second = xctrace.clone();
    second.bounds.max_bytes = remaining;
    let updates =
        second
            .table(bundle, Some(run), "hitches-updates")
            .map_err(|error| match error {
                RunError::TooMuch(_) => {
                    ExportError::Run(RunError::TooMuch(xctrace.bounds.max_bytes))
                }
                other => ExportError::Run(other),
            })?;
    hitches.reserve_exact(1 + updates.len());
    hitches.push(b'\n');
    hitches.extend_from_slice(&updates);
    Ok(hitches)
}

/// Read hitch tables from an explicit run of an existing local bundle.
pub fn export_hitches(bundle: &Path, run: u32) -> Result<Vec<u8>, ExportError> {
    if !cfg!(target_os = "macos") {
        return Err(ExportError::NotMac);
    }
    let bundle = resolve(bundle)?;
    export_hitches_resolved(&bundle, run, &Xctrace::locate()?)
}

/// What the tool may take, beyond twice the time limit, to start a
/// recording and to save it.
#[cfg(unix)]
const STARTING: Duration = Duration::from_secs(60);

/// the bundle that a recording is written to.
pub const RAW: &str = "recording.trace";

#[cfg(unix)]
impl Xctrace {
    /// Record the target of `request` with the Time Profiler into a
    /// new directory and export the run. The bundle stays in the
    /// directory whatever happens after it was written.
    ///
    /// A launched program has the caller's working directory and
    /// environment, and reads the caller's standard input, whose end
    /// the tool does not pass on. Both of its output streams arrive
    /// on the caller's standard output: that is how the tool passes
    /// them on. It runs in a process group of its own, and the tool
    /// kills it when the recording is stopped.
    pub fn record(
        &self,
        request: &crate::record::Request<'_>,
    ) -> Result<crate::record::Recorded, crate::record::RecordError> {
        self.record_with_options(request, None, None)
    }

    /// Record with an optional explicit template and one optional additional
    /// instrument. Without a template, keep Time Profiler; without an
    /// instrument, do not add one. The same export pipeline requires a
    /// readable time-profile table.
    pub fn record_with_options(
        &self,
        request: &crate::record::Request<'_>,
        template: Option<&std::ffi::OsStr>,
        instrument: Option<&std::ffi::OsStr>,
    ) -> Result<crate::record::Recorded, crate::record::RecordError> {
        self.record_with_device(request, template, instrument, None)
    }

    /// As [`Self::record_with_options`], optionally attaching on a device
    /// selected by xctrace name or UDID. Omit the device to use the host.
    pub fn record_with_device(
        &self,
        request: &crate::record::Request<'_>,
        template: Option<&std::ffi::OsStr>,
        instrument: Option<&std::ffi::OsStr>,
        device: Option<&std::ffi::OsStr>,
    ) -> Result<crate::record::Recorded, crate::record::RecordError> {
        use crate::record::{self, Export, RecordError, Recorded, Target};
        let invalid = |value: &std::ffi::OsStr| {
            value.is_empty()
                || value.as_encoded_bytes().starts_with(b"-")
                || value.to_str().is_some_and(|s| s.trim().is_empty())
        };
        if template.is_some_and(invalid) {
            return Err(RecordError::InvalidTemplate);
        }
        if instrument.is_some_and(invalid) {
            return Err(RecordError::InvalidInstrument);
        }
        if device.is_some_and(|id| invalid(id) || !matches!(request.target, Target::Attach(_))) {
            return Err(RecordError::InvalidDevice);
        }
        // the tool takes a program that is not there for the name of
        // an application, fails, and leaves a bundle that holds nothing.
        let target = match request.target {
            Target::Launch { program, args } => {
                let program = record::find(program, std::env::var_os("PATH").as_deref())
                    .and_then(|program| std::path::absolute(program).ok())
                    .ok_or(RecordError::NoProgram)?;
                Ok((program, args))
            }
            Target::Attach(pid) => Err(pid),
        };
        let dir = record::directory(request.dir)?;
        let raw = dir.join(RAW);
        let mut command = Command::new(&self.tool);
        // without `--quiet` the tool writes lines of its own between
        // those of the program.
        command
            .args(["record", "--quiet", "--template"])
            .arg(template.unwrap_or(std::ffi::OsStr::new("Time Profiler")));
        if let Some(instrument) = instrument {
            command.arg("--instrument").arg(instrument);
        }
        if let Some(device) = device {
            command.arg("--device").arg(device);
        }
        command.arg("--output").arg(&raw);
        // the tool stops itself at a limit and saves what it has.
        if let Some(limit) = request.time_limit {
            let limit = format!("{}ms", limit.as_millis().max(1));
            command.args(["--time-limit", &limit]);
        }
        match target {
            Ok((program, args)) => command
                .args(["--target-stdin", "-", "--target-stdout", "-"])
                .args(["--launch", "--"])
                .arg(program)
                .args(args),
            Err(pid) => command.args(["--attach", &pid.to_string()]),
        };
        // the developer directory is not given here, as it is to an
        // export: the program would inherit it, and a build tool that
        // is recorded would then pick another toolchain than it does
        // when it is not. the tool, run by its path, records without.
        //
        // its time limit starts when the recording does, and that can
        // fail to happen: then it waits for ever. what it takes to
        // start and to save is not known, so this limit is a wide one.
        let limit = request
            .time_limit
            .map(|limit| limit.saturating_mul(2).saturating_add(STARTING));
        let status = record::run(
            "xctrace record",
            &mut command,
            limit,
            request.stop,
            request.notice,
        )
        .inspect_err(|_| record::abandon(&dir))?;
        // the tool ends with a status of its own when its target fails,
        // when it is interrupted and at a time limit: the bundle that
        // it saved is the recording.
        if !raw.is_dir() {
            record::abandon(&dir);
            return Err(RecordError::NoCapture {
                tool: "xctrace record",
                status,
                paranoid: None,
            });
        }
        let exported = export_run(&raw, None, self).map_err(RecordError::Bundle)?;
        if !exported.time_profile {
            return Err(RecordError::Empty);
        }
        let warnings = match &exported.signposts {
            Signposts::Failed(error) => {
                vec![format!(
                    "the signposts of the run were not read: xctrace export {error}"
                )]
            }
            Signposts::Read | Signposts::Absent => Vec::new(),
        };
        Ok(Recorded {
            raw,
            status,
            export: Export::Bytes(exported.xml),
            warnings,
        })
    }
}

/// [`export_run`] with the tool that [`Xctrace::locate`] finds.
pub fn export(bundle: &Path, run: Option<u32>) -> Result<Exported, ExportError> {
    // before anything is looked for.
    if !cfg!(target_os = "macos") {
        return Err(ExportError::NotMac);
    }
    // a path that is no bundle is told as that, with or without Xcode.
    let bundle = resolve(bundle)?;
    export_run(&bundle, run, &Xctrace::locate()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_the_runs_of_an_export_are_read_from_its_nodes() {
        let one = b"<?xml version=\"1.0\"?>\n<trace-query-result>\n\
            <node xpath='//trace-toc[1]/run[1]/data[1]/table[17]'><schema name=\"time-profile\"/>\
            <row><weight fmt=\"a &lt;node xpath='/run[9]'\">1</weight></row></node>\
            </trace-query-result>";
        assert_eq!(runs(one), [1]);
        let two = b"<trace-query-result>\
            <node xpath='//trace-toc[1]/run[1]/data[1]/table[17]'></node>\
            <node xpath='//trace-toc[1]/run[3]/data[1]/table[4]'></node>\
            </trace-query-result>";
        assert_eq!(runs(two), [1, 3]);
        assert_eq!(
            runs(b"<trace-query-result>\n</trace-query-result>"),
            [] as [u32; 0]
        );
        assert_eq!(
            runs(b"<node xpath='//elsewhere'/>\xff<node "),
            [] as [u32; 0]
        );
    }

    #[test]
    fn bundle_messages_say_what_to_do() {
        assert!(ExportError::NotMac.to_string().ends_with(EXPORT));
        assert_eq!(
            ExportError::AmbiguousRun(vec![1, 2, 5]).to_string(),
            "the bundle holds 3 runs (1, 2, 5): choose one with --run"
        );
        let start = || RunError::Start(io::Error::from(io::ErrorKind::NotFound));
        let message = ExportError::Run(start()).to_string();
        assert!(
            message.starts_with("xctrace cannot be started ("),
            "{message}"
        );
        assert!(message.ends_with(EXPORT));
        let message = ExportError::Locate(start()).to_string();
        assert!(
            message.starts_with("xctrace was not found: xcrun --find xctrace cannot be started ("),
            "{message}"
        );
        assert!(message.ends_with(EXPORT));
        let long = RunError::TooLong(Duration::from_secs(120));
        assert_eq!(
            ExportError::Run(long).to_string(),
            "xctrace export did not finish within 120 seconds"
        );
    }
}
