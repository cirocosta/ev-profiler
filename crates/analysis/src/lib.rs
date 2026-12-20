//! Questions of a recording. Every one is asked of a [`Selection`]:
//! some tracks, the windows of the clock that count, and a filter on
//! stacks. [`Costs`] adds up what the selection holds per call path
//! and per function, [`Callers`] turns that around, and [`spans`]
//! finds when a named thing ran.
//!
//! The rules are in `docs/spec/model.md`; tests cite them by id.
//! Nothing here reads a file, formats a number or serializes.

mod callers;
mod cost;
mod select;
pub mod spans;

pub use callers::{Caller, Callers};
pub use cost::{Cost, Costs, Sort, Unfiltered};
pub use select::{Coverage, Held, SelectError, Selection};
