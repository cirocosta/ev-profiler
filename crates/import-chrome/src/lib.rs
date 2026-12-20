//! Chrome traces, and the V8 CPU profiles that a trace can hold and
//! that `.cpuprofile` files are. Rules are in
//! `docs/spec/import-chrome.md`. They are one crate because a trace
//! embeds profiles in the form of the other.

pub mod cpuprofile;
pub mod trace;
