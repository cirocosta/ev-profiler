//! Instruments `.trace` bundles, read through `xctrace export`.
//! Rules are BUNDLE-n in docs/spec/import-instruments.md.
//!
//! A bundle is a directory in a format that only Xcode reads. Nothing
//! in it is opened here: the path goes to `xctrace`, and what comes
//! back is the XML that `ev-profile-import` decodes.

use crate::run::{Bounds, RunError, capture};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// BUNDLE-17: what to tell someone who has to export by hand.
pub const EXPORT: &str = "xcrun xctrace export --input FILE.trace --xpath \
     '/trace-toc/run[@number=\"1\"]/data/table[@schema=\"time-profile\"]' --output profile.xml";

/// BUNDLE-6: where Xcode usually is.
const XCODE: &str = "/Applications/Xcode.app/Contents/Developer";

/// How the export is run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    /// BUNDLE-5: the program that finds and runs `xctrace`.
    pub xcrun: PathBuf,
    /// BUNDLE-16: a developer directory to try when the export fails
    /// with the active one.
    pub xcode: Option<PathBuf>,
    /// BUNDLE-9, BUNDLE-10
    pub bounds: Bounds,
}

impl Default for Export {
    /// BUNDLE-6, BUNDLE-16: the usual place of Xcode is a second try
    /// only when it holds `xctrace` and the environment names no
    /// developer directory of its own.
    fn default() -> Self {
        let xcode = Path::new(XCODE);
        let usable =
            std::env::var_os("DEVELOPER_DIR").is_none() && xcode.join("usr/bin/xctrace").is_file();
        Self {
            xcrun: "/usr/bin/xcrun".into(),
            xcode: usable.then(|| xcode.to_owned()),
            bounds: Bounds {
                time: Duration::from_secs(120),
                bytes: 256 * 1024 * 1024,
            },
        }
    }
}

#[derive(Debug)]
pub enum ExportError {
    /// BUNDLE-2
    NotMac,
    /// BUNDLE-3
    Open(io::Error),
    /// BUNDLE-4
    NotBundle,
    /// BUNDLE-8 to BUNDLE-11
    Run(RunError),
    /// BUNDLE-15: the bundle holds these runs, and none was chosen.
    Runs(Vec<u32>),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotMac => write!(
                f,
                "an Instruments .trace bundle is read with Xcode, on macOS. Export it there: {EXPORT}"
            ),
            Self::Open(error) => write!(f, "cannot open the bundle ({error})"),
            Self::NotBundle => {
                f.write_str("a directory is read only when it is an Instruments .trace bundle")
            }
            Self::Run(error @ RunError::Start(_)) => {
                write!(f, "xcrun {error}. Export by hand: {EXPORT}")
            }
            Self::Run(error) => write!(f, "xctrace export {error}"),
            Self::Runs(runs) => {
                let list: Vec<_> = runs.iter().map(ToString::to_string).collect();
                write!(
                    f,
                    "the bundle holds {} runs with a time profile ({}): choose one with --run",
                    runs.len(),
                    list.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for ExportError {}

/// BUNDLE-15: the runs whose tables an export holds, from the `xpath`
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

/// BUNDLE-5, BUNDLE-16: one export of the tables of a schema.
fn table(
    bundle: &Path,
    run: Option<u32>,
    schema: &str,
    export: &Export,
) -> Result<Vec<u8>, RunError> {
    // BUNDLE-15: every run when none is named.
    let run = run.map_or(String::new(), |run| format!("[@number=\"{run}\"]"));
    let query = format!("/trace-toc/run{run}/data/table[@schema=\"{schema}\"]");
    let command = || {
        let mut command = Command::new(&export.xcrun);
        command.args(["xctrace", "export", "--input"]);
        command.arg(bundle).args(["--xpath", &query]);
        command
    };
    // BUNDLE-16: the active developer directory comes first.
    let first = capture(&mut command(), export.bounds);
    match (first, &export.xcode) {
        (Err(RunError::Failed { .. }), Some(xcode)) => {
            capture(command().env("DEVELOPER_DIR", xcode), export.bounds)
        }
        (first, _) => first,
    }
}

/// One run of a bundle as the XML that `xctrace export` writes: the
/// time profile, and after it the signposts when the run has any
/// (BUNDLE-18). Without `run`, the bundle must hold one run with a
/// time profile.
pub fn time_profile(
    bundle: &Path,
    run: Option<u32>,
    export: &Export,
) -> Result<Vec<u8>, ExportError> {
    if !cfg!(target_os = "macos") {
        return Err(ExportError::NotMac);
    }
    let bundle = bundle.canonicalize().map_err(ExportError::Open)?;
    let named = bundle
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("trace"));
    if !named || !bundle.is_dir() {
        return Err(ExportError::NotBundle);
    }
    // BUNDLE-18: each export takes seconds, so the two run together.
    let (profile, signposts) = std::thread::scope(|scope| {
        let signposts = scope.spawn(|| table(&bundle, run, "os-signpost", export));
        let profile = table(&bundle, run, "time-profile", export);
        (profile, signposts.join())
    });
    let mut xml = profile.map_err(ExportError::Run)?;
    let found = runs(&xml);
    if run.is_none() && found.len() > 1 {
        return Err(ExportError::Runs(found));
    }
    match signposts {
        Ok(Ok(signposts)) => {
            xml.push(b'\n');
            xml.extend_from_slice(&signposts);
        }
        // BUNDLE-18: a run without a table of signposts is a run
        // without signposts. a table that is too large or too slow is
        // an error, because a question about spans would miss them.
        Ok(Err(RunError::Failed { .. } | RunError::Start(_))) | Err(_) => {}
        Ok(Err(error)) => return Err(ExportError::Run(error)),
    }
    Ok(xml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_15_the_runs_of_an_export_are_read_from_its_nodes() {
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
    fn bundle_2_17_messages_say_what_to_do() {
        assert!(ExportError::NotMac.to_string().ends_with(EXPORT));
        assert_eq!(
            ExportError::Runs(vec![1, 2, 5]).to_string(),
            "the bundle holds 3 runs with a time profile (1, 2, 5): choose one with --run"
        );
        let start = RunError::Start(io::Error::from(io::ErrorKind::NotFound));
        let message = ExportError::Run(start).to_string();
        assert!(
            message.starts_with("xcrun cannot be started ("),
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
