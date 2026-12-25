//! How much a recording may hold. A decoder reads untrusted files, so
//! every table has a ceiling that is checked before it grows.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Samples, marks and optional presentation rows, across all tracks.
    pub records: usize,
    /// spans, across all tracks.
    pub spans: usize,
    pub symbols: usize,
    pub paths: usize,
    pub depth: u16,
    pub tracks: usize,
    /// bytes in one symbol, one track name or one label.
    pub label_bytes: usize,
    /// bytes of all names together.
    pub text_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            records: 4_000_000,
            // a span gives at most two samples.
            spans: 2_000_000,
            symbols: 500_000,
            paths: 2_000_000,
            depth: 1024,
            tracks: 8192,
            label_bytes: 64 * 1024,
            text_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Records,
    Spans,
    Symbols,
    Paths,
    Depth,
    Tracks,
    LabelBytes,
    TextBytes,
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Records => "samples and marks",
            Self::Spans => "spans",
            Self::Symbols => "symbols",
            Self::Paths => "call paths",
            Self::Depth => "frames in one call path",
            Self::Tracks => "tracks",
            Self::LabelBytes => "bytes in one name",
            Self::TextBytes => "bytes of names",
        })
    }
}

pub(crate) const MAX_NOTES: usize = 32;
pub(crate) const MAX_NOTE_BYTES: usize = 4096;
