//! The line formats: folded stacks, the report of macOS `sample`, and
//! the text of Linux `perf script`. Rules are in
//! `docs/spec/import-stacks.md`.
//!
//! Each module has the name of its format, a guess at whether a text
//! is in it, and a decoder.

pub mod folded;
pub mod perf;
pub mod sample;

pub use perf::PERF_EXPORT;
