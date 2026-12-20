//! The profile model: what was measured, on which clock, in which unit.
//!
//! A [`Builder`] is the only way in. It checks limits and invariants as
//! data arrives and returns an immutable [`Profile`]. Every question is
//! asked of a [`Selection`]: some tracks and a range. [`Costs`] answers
//! it. The rules are in `docs/spec/model.md`; tests cite them by id.

pub mod axis;
mod builder;
mod callers;
mod cost;
mod error;
pub mod flame;
mod hash;
mod limits;
mod path;
mod profile;
pub mod query;
mod select;
pub mod spans;
mod symbol;
mod track;

pub use builder::{Builder, TrackSpec};
pub use callers::{Caller, Callers};
pub use cost::{Cost, Costs, Sort, Unfiltered};
pub use error::BuildError;
pub use limits::{Limit, Limits};
pub use path::{Frame, PathId};
pub use profile::Profile;
pub use select::{Coverage, Held, SelectError, Selection};
pub use symbol::{Symbol, SymbolId, SymbolRef};
pub use track::{Kind, LabelId, Mark, Sample, Span, Thread, ThreadCpu, Track, TrackId, Unit};
