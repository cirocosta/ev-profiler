//! The system recorders as subprocesses: `xctrace` on macOS, and later
//! `perf` on Linux. This crate starts them, bounds their time and their
//! output, and hands back bytes. It decodes nothing: the bytes go to
//! `evp-import`.

pub mod run;
pub mod xctrace;
