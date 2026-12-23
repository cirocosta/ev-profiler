//! Read a recording in any supported format into a profile.
//!
//! [`open`] reads a path and [`decode`] reads bytes. Both remove one
//! layer of gzip, find the format and run its decoder. A caller that
//! knows the format can name it in [`Options`].

mod budget;
mod chrome;
mod cpuprofile;
mod demangle;
mod detect;
mod error;
mod firefox;
mod folded;
mod index;
mod instruments;
mod json;
mod perf;
mod position;
mod pprof;
mod proto;
mod sample;
mod source;
mod speedscope;
mod text;

pub use error::{ImportError, PERF_EXPORT};
pub use evp_model::Limits;
pub use source::MAX_BYTES;

use evp_model::Profile;
use json::Json;
use std::path::Path;

/// The formats that can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// The profile message of Go's `runtime/pprof` and of the pprof tool.
    Pprof,
    /// One call path and a weight per line.
    Folded,
    /// The call graph of a macOS `sample` report.
    Sample,
    /// The text that Linux `perf script` prints.
    PerfScript,
    /// Trace Event JSON, as an array of events or an object that holds
    /// one under `traceEvents`.
    ChromeTrace,
    /// A V8 `.cpuprofile`.
    CpuProfile,
    /// A processed profile of the Firefox Profiler, which Samply also
    /// writes.
    Firefox,
    /// A speedscope file.
    Speedscope,
    /// The XML that `xctrace export` writes for a Time Profiler table.
    Instruments,
}

impl Format {
    pub const ALL: [Self; 9] = [
        Self::Pprof,
        Self::Folded,
        Self::Sample,
        Self::PerfScript,
        Self::ChromeTrace,
        Self::CpuProfile,
        Self::Firefox,
        Self::Speedscope,
        Self::Instruments,
    ];

    /// The name a profile reports as its format, and the name a caller
    /// uses to ask for it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pprof => pprof::FORMAT,
            Self::Folded => folded::FORMAT,
            Self::Sample => sample::FORMAT,
            Self::PerfScript => perf::FORMAT,
            Self::ChromeTrace => chrome::FORMAT,
            Self::CpuProfile => cpuprofile::FORMAT,
            Self::Firefox => firefox::FORMAT,
            Self::Speedscope => speedscope::FORMAT,
            Self::Instruments => instruments::FORMAT,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|format| format.name() == name)
    }
}

/// How to read a recording.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// What the profile may hold.
    pub limits: Limits,
    /// the bound on input bytes, before and after
    /// decompression.
    pub max_bytes: u64,
    /// read the input as this format, whatever it looks like.
    pub format: Option<Format>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            max_bytes: MAX_BYTES,
            format: None,
        }
    }
}

/// Read the recording at `path`.
pub fn open(path: &Path, options: &Options) -> Result<Profile, ImportError> {
    let bytes = source::read_path(path, options.max_bytes)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    payload(&name, &bytes, options)
}

/// Read a recording that is already in memory. `name` is the file name
/// it came from, or an empty string; only its extension is used.
pub fn decode(name: &str, bytes: &[u8], options: &Options) -> Result<Profile, ImportError> {
    let bytes = source::from_slice(bytes, options.max_bytes)?;
    payload(name, &bytes, options)
}

fn payload(name: &str, bytes: &[u8], options: &Options) -> Result<Profile, ImportError> {
    // one layer of gzip was removed. a second is not text and is no
    // profile message, and "not text" would not say what to do.
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Err(ImportError::Compressed("gzip twice"));
    }
    let bytes = detect::strip_bom(bytes);
    let (format, checked) = match options.format {
        Some(format) => (format, false),
        None => (detect::detect(name, bytes)?, detect::checked(bytes)),
    };
    read(format, bytes, checked, options.limits)
}

/// Read bytes that are known to be in `format`. The bytes are the
/// content itself: not compressed, and without a byte order mark.
pub fn decode_as(format: Format, bytes: &[u8], limits: Limits) -> Result<Profile, ImportError> {
    read(format, bytes, false, limits)
}

/// `checked` says that JSON was read to its end before and is JSON.
fn read(
    format: Format,
    bytes: &[u8],
    checked: bool,
    limits: Limits,
) -> Result<Profile, ImportError> {
    // every format but pprof is text.
    let text = || {
        std::str::from_utf8(bytes).map_err(|_| ImportError::NotText {
            format: Some(format.name()),
        })
    };
    let json = || {
        let json = Json::new(text()?);
        Ok::<_, ImportError>(if checked { json.known() } else { json })
    };
    match format {
        Format::Pprof => pprof::read(bytes, limits),
        Format::Folded => folded::read(text()?, limits),
        Format::Sample => sample::read(text()?, limits),
        Format::PerfScript => perf::read(text()?, limits),
        Format::ChromeTrace => chrome::read(json()?, limits),
        Format::CpuProfile => cpuprofile::read(json()?, limits),
        Format::Firefox => firefox::read(json()?, limits),
        Format::Speedscope => speedscope::read(json()?, limits),
        Format::Instruments => instruments::read(text()?, limits),
    }
    .map_err(|flaw| flaw.in_format(format.name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formats, written once more. The `match` does not compile
    /// when a format is missing here, and then the comparison below
    /// fails until `Format::ALL` has it too.
    macro_rules! every_format {
        ($($variant:ident),* $(,)?) => {{
            let _ = |format: Format| match format {
                $(Format::$variant => ()),*
            };
            [$(Format::$variant),*]
        }};
    }

    #[test]
    fn all_holds_every_format_once_and_each_is_found_by_its_name() {
        let every = every_format!(
            Pprof,
            Folded,
            Sample,
            PerfScript,
            ChromeTrace,
            CpuProfile,
            Firefox,
            Speedscope,
            Instruments,
        );
        assert_eq!(Format::ALL, every);
        // a name that two formats share would hide the second one.
        for format in Format::ALL {
            assert_eq!(Format::from_name(format.name()), Some(format));
        }
    }

    #[test]
    fn a_gzip_of_a_gzip_is_named_as_that() {
        use std::io::Write;
        let gzip = |content: &[u8]| {
            let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            writer.write_all(content).unwrap();
            writer.finish().unwrap()
        };
        let once = gzip(b"main;work 3\n");
        assert!(decode("", &once, &Options::default()).is_ok());
        let twice = gzip(&once);
        // with a format and without: no decoder reads a gzip.
        for format in [None, Some(Format::Folded), Some(Format::Pprof)] {
            let options = Options {
                format,
                ..Options::default()
            };
            let error = decode("", &twice, &options).unwrap_err();
            assert_eq!(
                error.to_string(),
                "the recording is compressed with gzip twice. Decompress it first; one layer \
                 of gzip is read"
            );
        }
    }
}
