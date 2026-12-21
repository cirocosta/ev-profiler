//! What a viewer draws from: the flame graph of a selection as rows
//! of bars and as lists of what to draw at a width, the axis that
//! maps a clock to pixels, and the worker that computes the scene of
//! the newest selection while frames draw the one they have.
//!
//! No toolkit type appears here, so every frame's worth of work can
//! be tested and measured without a window.

pub mod axis;
pub mod flame;
pub mod latest;
pub mod scene;
