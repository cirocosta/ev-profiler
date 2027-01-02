//! A recording in memory: what was measured, on which clock, in which
//! unit.
//!
//! A [`Builder`] is the only way in. It checks limits and invariants as
//! data arrives and returns an immutable [`Profile`]: tracks of
//! samples, spans and marks over call paths that are stored once.
//!
//! This crate depends on nothing. What is asked of a profile is in
//! `evp-analysis`.

mod builder;
mod error;
mod hash;
mod limits;
mod path;
mod presentation;
mod profile;
mod site;
mod skip;
mod symbol;
mod track;

pub use builder::{Builder, TrackSpec};
pub use error::BuildError;
pub use limits::{Limit, Limits};
pub use path::{Frame, LogicalPathId, PathId};
pub use presentation::{Draw, FrameWork, MultiPresentation, WindowPresentation};
pub use profile::{
    ImageCatalog, PprofLabelFilter, PprofMapping, PprofMappingCatalog, PprofMetadata, Profile,
    RecordedImage,
};
pub use site::{FrameId, FrameSite, SourceFileId};
pub use skip::{SKIPPED, Shortened};
pub use symbol::{Symbol, SymbolId, SymbolOrigin, SymbolRef};
pub use track::{Kind, LabelId, Mark, Sample, Span, Thread, ThreadCpu, Track, TrackId, Unit};
