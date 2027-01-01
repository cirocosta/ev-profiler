//! Answers as plain values that can be printed. Every command of the
//! command line is one of these, and its text and its JSON are two
//! renderings of the same value.
//!
//! The values serialize to the JSON form as they are: field order is
//! the order of the members, numbers are integers, names are raw.

mod diff;
mod functions;
mod inert;
mod marks;
mod multi_presentation;
mod pick;
mod presentation;
mod recorded_identity;
mod recording;
mod selection;
mod ser;
mod spans;
mod stacks;
mod tree;

pub use diff::*;
pub use functions::*;
pub use inert::{REPLACEMENT, unsafe_to_print};
pub use marks::*;
pub use multi_presentation::*;
pub use pick::*;
pub use presentation::*;
pub use recorded_identity::{RecordedIdentityContext, RecordedIdentitySource, SharedBasenames};
pub use recording::*;
pub use selection::*;
pub use spans::*;
pub use stacks::*;
pub use tree::*;

use std::num::NonZeroUsize;

/// grows when a member is removed, renamed or changes
/// meaning.
pub const SCHEMA: u32 = 2;

/// how many rows an answer may list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowLimit(Option<NonZeroUsize>);

impl RowLimit {
    pub const NONE: Self = Self(None);

    /// At most `rows` rows. 0 is no limit, as `--limit 0` says it.
    pub fn new(rows: usize) -> Self {
        Self(NonZeroUsize::new(rows))
    }

    /// The number of rows to keep of any number there are.
    pub fn rows(self) -> usize {
        self.0.map_or(usize::MAX, NonZeroUsize::get)
    }

    fn reached(self, rows: usize) -> bool {
        rows >= self.rows()
    }
}
