//! Run the system recorders and hand bounded exports to `evp-import`.
//! Decoding and validating the result belong to the caller.

#[cfg(target_os = "linux")]
pub mod perf;
pub mod run;
pub mod xctrace;
