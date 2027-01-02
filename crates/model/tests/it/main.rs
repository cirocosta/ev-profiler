//! The builder and what a profile gives back.
//!
//! One test binary for the crate, a module for each subject: a binary
//! is linked once however many subjects there are, and linking is most
//! of what a rebuild costs. Run one subject with
//! `cargo test -p evp-model --test it build::`.

mod build;
mod skip;
mod spans;
