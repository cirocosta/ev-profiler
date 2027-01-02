//! Every decoder through the front door: `decode` and `decode_as`,
//! with detection and the errors as a user reads them.
//!
//! One test binary for the crate, a module for each subject: a binary
//! is linked once however many subjects there are, and linking is most
//! of what a rebuild costs. Run one subject with
//! `cargo test -p evp-import --test it chrome::`.

mod bpftrace;
mod chrome;
mod cpuprofile;
mod firefox;
mod instruments;
mod pprof;
mod pprof_fixtures;
mod real_chrome;
mod real_recordings;
mod robust;
mod sample_fixtures;
mod speedscope;
mod stacks;
