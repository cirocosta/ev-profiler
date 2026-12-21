//! Run the system recorders and hand bounded exports to `evp-import`.
//! Decoding and validating the result belong to the caller.

/// The export of a recording made through `perf`, in its directory.
pub const PERF_EXPORT: &str = "samples.perf";
/// The export of a recording made through `xctrace`, in its directory.
pub const XCTRACE_EXPORT: &str = "samples.xml";
/// The capture of a recording made through `perf`, in its directory.
pub const PERF_RAW: &str = "perf.data";

#[cfg(unix)]
pub mod perf;
#[cfg(unix)]
pub mod record;
pub mod run;
pub mod xctrace;
