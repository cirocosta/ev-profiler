//! Toolkit presentation feedback, separate from CPU samples and spans.

/// One dispatch marker, in file order. Times are in nanoseconds on the
/// recording clock (they may precede its origin). Feedback is not a CPU
/// cost, and it is not inferred from render completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Draw {
    pub dispatch: i64,
    pub target: i64,
    /// Zero for a frame without a refresh interval.
    pub interval: u64,
    pub serial: Option<u64>,
    pub presented: Option<i64>,
    pub render_end: Option<i64>,
    pub skipped: bool,
    /// Driver reuse eligibility, not skipped presentation. Unknown in old traces.
    pub repeats: Option<bool>,
    pub dropped: bool,
    /// The draw asked for another frame. Unknown in old traces.
    pub next: Option<bool>,
}

impl Draw {
    pub(crate) fn shifted(&mut self, origin: u64) -> Result<(), crate::BuildError> {
        let shift = |tick: i64| {
            i64::try_from(i128::from(tick) - i128::from(origin))
                .map_err(|_| crate::BuildError::ClockOverflow)
        };
        self.dispatch = shift(self.dispatch)?;
        self.target = shift(self.target)?;
        self.presented = self.presented.map(shift).transpose()?;
        self.render_end = self.render_end.map(shift).transpose()?;
        Ok(())
    }
}
