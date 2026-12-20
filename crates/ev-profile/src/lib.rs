//! The profile model: what was measured, on which clock, in which unit.
//!
//! A [`Builder`] is the only way in. It checks limits and invariants as
//! data arrives and returns an immutable [`Profile`]. The rules are in
//! `docs/spec/model.md`; tests cite them by id.

mod builder;
mod error;
mod hash;
mod limits;
mod path;
mod profile;
mod symbol;
mod track;

pub use builder::{Builder, TrackSpec};
pub use error::BuildError;
pub use limits::{Limit, Limits};
pub use path::PathId;
pub use profile::Profile;
pub use symbol::{Symbol, SymbolId, SymbolRef};
pub use track::{Kind, Mark, Sample, Thread, ThreadCpu, Track, TrackId, Unit};
