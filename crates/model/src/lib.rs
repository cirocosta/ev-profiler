//! A recording in memory: what was measured, on which clock, in which
//! unit.
//!
//! A [`Builder`] is the only way in. It checks limits and invariants as
//! data arrives and returns an immutable [`Profile`]: tracks of
//! samples, spans and marks over call paths that are stored once. The
//! rules are in `docs/spec/model.md`; tests cite them by id.
//!
//! This crate depends on nothing. What is asked of a profile is in
//! `evp-analysis`.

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
pub use path::{Frame, PathId};
pub use profile::Profile;
pub use symbol::{Symbol, SymbolId, SymbolRef};
pub use track::{Kind, LabelId, Mark, Sample, Span, Thread, ThreadCpu, Track, TrackId, Unit};
