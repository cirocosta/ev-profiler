//! Why a file could not be read as a profile.

use evp_model::BuildError;
use std::borrow::Cow;
use std::fmt;

/// how to turn a raw perf capture into text that can be read.
pub const PERF_EXPORT: &str =
    "perf script --ns -i perf.data -F comm,pid,tid,time,event,ip,sym,dso > perf.txt";

/// what can be read, for the message that says nothing matched.
pub(crate) const FORMATS: &str = "pprof, folded stacks, macOS sample, perf script, \
     Chrome trace events, V8 .cpuprofile, Firefox Profiler and Samply profiles, speedscope, \
     Instruments XML, maps that bpftrace printed";

#[derive(Debug)]
pub enum ImportError {
    /// the file could not be read at all.
    Io(std::io::Error),
    /// the file is larger than the input limit.
    TooLarge { limit: u64 },
    /// what the file expands to is larger than the input limit.
    ExpandsTooLarge { limit: u64 },
    /// the gzip stream is damaged or cut short.
    Gzip(std::io::Error),
    /// a compression that is recognized but not read.
    Compressed(&'static str),
    /// a raw perf capture, which has to be exported first.
    RawPerf,
    /// nothing but whitespace.
    Empty,
    /// the bytes are not UTF-8, and `format` is text. Without a format
    /// they were not pprof or gzip either, so nothing that is read fits.
    NotText { format: Option<&'static str> },
    /// no decoder claims the content.
    Unrecognized,
    /// a decoder claimed the content and then could not follow it.
    Malformed {
        format: &'static str,
        what: Cow<'static, str>,
    },
    /// the content was read but does not make a valid profile. `line` is
    /// where a text format was when the model refused, counted from 1.
    Build {
        format: &'static str,
        line: Option<usize>,
        error: BuildError,
    },
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot read the recording ({error})"),
            Self::TooLarge { limit } => write!(f, "the recording is larger than {limit} bytes"),
            Self::ExpandsTooLarge { limit } => {
                write!(f, "the recording expands to more than {limit} bytes")
            }
            Self::Gzip(error) => write!(f, "cannot read the gzip recording ({error})"),
            Self::Compressed(codec) => write!(
                f,
                "the recording is compressed with {codec}. Decompress it first; one layer of gzip is read"
            ),
            Self::RawPerf => write!(
                f,
                "this is a raw perf capture. Export it as text with: {PERF_EXPORT}"
            ),
            Self::Empty => f.write_str("the recording is empty"),
            Self::NotText { format: None } => f.write_str(
                "the recording is not text in UTF-8, and it is not a pprof profile or a \
                 gzip: no format that is read fits",
            ),
            Self::NotText {
                format: Some(format),
            } => write!(
                f,
                "{format} is a text format, and the recording is not text in UTF-8"
            ),
            Self::Unrecognized => write!(
                f,
                "the recording's format was not recognized. Formats that can be read: \
                 {FORMATS}. If it is one of these, name the format. For Linux perf, \
                 export with: {PERF_EXPORT}"
            ),
            Self::Malformed { format, what } => write!(f, "{format}: {what}"),
            Self::Build {
                format,
                line: None,
                error,
            } => write!(f, "{format}: {error}"),
            Self::Build {
                format,
                line: Some(line),
                error,
            } => write!(f, "{format}: {error}, at line {line}"),
        }
    }
}

impl std::error::Error for ImportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) | Self::Gzip(error) => Some(error),
            Self::Build { error, .. } => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ImportError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// What goes wrong inside one decoder, before it is tagged with the
/// decoder's format name.
#[derive(Debug)]
pub(crate) enum Flaw {
    Malformed(Cow<'static, str>),
    Build(BuildError, Option<usize>),
}

impl Flaw {
    pub fn in_format(self, format: &'static str) -> ImportError {
        match self {
            Self::Malformed(what) => ImportError::Malformed { format, what },
            Self::Build(error, line) => ImportError::Build {
                format,
                line,
                error,
            },
        }
    }
}

impl From<BuildError> for Flaw {
    fn from(error: BuildError) -> Self {
        Self::Build(error, None)
    }
}

/// Say on which line of a text format the model refused.
pub(crate) trait AtLine<T> {
    fn at(self, line: usize) -> Result<T, Flaw>;
}

impl<T> AtLine<T> for Result<T, BuildError> {
    fn at(self, line: usize) -> Result<T, Flaw> {
        self.map_err(|error| Flaw::Build(error, Some(line)))
    }
}

impl From<&'static str> for Flaw {
    fn from(what: &'static str) -> Self {
        Self::Malformed(what.into())
    }
}

impl From<String> for Flaw {
    fn from(what: String) -> Self {
        Self::Malformed(what.into())
    }
}
