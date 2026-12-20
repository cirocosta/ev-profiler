//! What the decoders share: the error a decoder gives ([`Flaw`]), a
//! bound on how much it may keep ([`Budget`]), a row that may be none
//! ([`Index`]), a place in a document ([`Position`]), demangling, and
//! the helpers of the line formats ([`text`]).
//!
//! A decoder depends on this crate and on the model. It does not know
//! another decoder, how its format is detected, or what is asked of
//! the profile it makes.

mod budget;
mod demangle;
mod flaw;
mod index;
mod position;
pub mod text;

pub use budget::Budget;
pub use demangle::demangle;
pub use flaw::{AtLine, Flaw};
pub use index::Index;
pub use position::Position;
