//! The system recorders as subprocesses: `xctrace` on macOS, and later
//! `perf` on Linux. This crate starts them, bounds their time and their
//! output, and hands back bytes. It decodes nothing: the bytes go to
//! `evp-import`.
//!
//! Rules are BUNDLE-n in docs/spec/import-instruments.md.

pub mod run;
pub mod xctrace;
