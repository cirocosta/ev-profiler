//! The answers of the commands.
//!
//! One test binary for the crate, a module for each subject: a binary
//! is linked once however many subjects there are, and linking is most
//! of what a rebuild costs. Run one subject with
//! `cargo test -p evp-query --test it during::`.

mod during;
mod query;

mod marks;
