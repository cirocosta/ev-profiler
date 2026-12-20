//! Why a recording could not become a profile.

use crate::{Kind, Limit};
use std::fmt;

/// The start of a track name, for a message. The name is text of the
/// recording and may be as long as a label may be; a message is a line.
struct Start<'a>(&'a str);

impl fmt::Display for Start<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const SHOWN: usize = 80;
        match self.0.char_indices().nth(SHOWN) {
            Some((end, _)) => write!(f, "{}...", &self.0[..end]),
            None => f.write_str(self.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// the recording holds more than the limit allows.
    Limit { limit: Limit, max: u64 },
    /// a symbol or track name was empty.
    EmptyName,
    /// an id that this builder did not hand out.
    Unknown(&'static str),
    /// an intervals track measures time and nothing else.
    IntervalsNeedTime,
    /// a sample of one kind was added to a track of another.
    WrongKind { track: Kind, sample: Kind },
    /// a sample without a call path.
    NoPath,
    /// a sample with no weight, or an interval with no length.
    NoWeight,
    /// an interval that ends before it starts.
    Reversed,
    /// a track's weights do not fit 64 bits.
    TotalOverflow,
    /// positions too far apart for one clock.
    ClockOverflow,
    /// two intervals on one track cover the same tick.
    Overlap { track: String, at: u64 },
    /// a span that starts inside another and ends after it.
    /// `at` is where it starts, on the clock of the recording.
    Crossing { track: String, at: u64 },
    /// a track was given spans and samples.
    SpansAndSamples { track: String },
    /// a mark on a track that has no clock.
    MarkWithoutClock,
    /// thread CPU deltas that do not fit their track.
    ThreadCpu(&'static str),
    /// nothing in the recording could be used.
    Empty,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Limit { limit, max } => write!(f, "the recording exceeds {max} {limit}"),
            Self::EmptyName => f.write_str("a symbol or track has no name"),
            Self::Unknown(what) => write!(f, "unknown {what}"),
            Self::IntervalsNeedTime => f.write_str("intervals need a time unit"),
            Self::WrongKind { track, sample } => {
                write!(f, "a track of {track} cannot hold {sample}")
            }
            Self::NoPath => f.write_str("a sample has no call path"),
            Self::NoWeight => f.write_str("a sample has no weight"),
            Self::Reversed => f.write_str("an interval ends before it starts"),
            Self::TotalOverflow => f.write_str("a track's total weight overflows"),
            Self::ClockOverflow => f.write_str("the clock range overflows"),
            Self::Overlap { track, at } => write!(
                f,
                "intervals overlap on track \"{}\" at {at} ns from its start",
                Start(track)
            ),
            Self::Crossing { track, at } => write!(
                f,
                "a span that starts at {at} ns crosses the one around it on track \"{}\"",
                Start(track)
            ),
            Self::SpansAndSamples { track } => {
                write!(f, "track \"{}\" was given spans and samples", Start(track))
            }
            Self::MarkWithoutClock => f.write_str("a track without a clock cannot hold marks"),
            Self::ThreadCpu(why) => write!(f, "thread CPU deltas {why}"),
            Self::Empty => f.write_str("no samples, intervals or marks that can be used"),
        }
    }
}

impl std::error::Error for BuildError {}
