//! What a viewer draws from: the flame graph of a selection as rows
//! of bars and as lists of what to draw at a width, and the axis that
//! maps a clock to pixels. The rules are in
//! `docs/spec/flame-timeline.md`; tests cite them by id.
//!
//! No toolkit type appears here, so every frame's worth of work can
//! be tested and measured without a window.

pub mod axis;
pub mod flame;
