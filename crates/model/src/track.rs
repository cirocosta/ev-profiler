//! One series of measurements and the rules for cutting a range out of it.

use crate::{PathId, SymbolId};
use std::fmt;
use std::num::NonZeroU32;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub struct TrackId(pub(crate) u32);

impl TrackId {
    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// The track as people count it: the first is 1.
    #[inline]
    pub fn number(self) -> usize {
        self.index() + 1
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Kind {
    /// The leaf of the path ran exclusively for the span.
    Intervals,
    /// The path was observed at an instant.
    Points,
    /// No clock. Position is the sum of earlier weights.
    Aggregate,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Intervals => "intervals",
            Self::Points => "points",
            Self::Aggregate => "aggregate",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Unit {
    /// Nanoseconds.
    Time,
    Samples,
    Bytes,
    Count,
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Time => "time",
            Self::Samples => "samples",
            Self::Bytes => "bytes",
            Self::Count => "count",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub at: u64,
    pub weight: u64,
    pub path: PathId,
}

/// the text that a recording gives one span.
#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub struct LabelId(pub(crate) NonZeroU32);

impl LabelId {
    pub(crate) fn new(index: usize) -> Option<Self> {
        let number = u32::try_from(index).ok()?.checked_add(1)?;
        NonZeroU32::new(number).map(Self)
    }

    #[inline]
    pub fn index(self) -> usize {
        self.0.get() as usize - 1
    }
}

/// one time a named thing was open on an intervals track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
    pub symbol: SymbolId,
    pub label: Option<LabelId>,
    /// the symbols of the spans around it, and its own.
    pub path: PathId,
    /// how many spans are open around it.
    pub depth: u32,
}

impl Span {
    #[inline]
    pub fn range(&self) -> Range<u64> {
        self.start..self.end
    }

    #[inline]
    pub fn ticks(&self) -> u64 {
        self.end - self.start
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub at: u64,
    pub label: SymbolId,
    pub(crate) go_task: Option<NonZeroU32>,
}

impl Mark {
    /// A mark without optional recorded task provenance.
    pub fn new(at: u64, label: SymbolId) -> Self {
        Self {
            at,
            label,
            go_task: None,
        }
    }
}

// The optional index occupies existing padding on our native platforms.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Mark>() == 16);

/// Which thread a track measured, as far as the recording says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Thread {
    pub pid: Option<u64>,
    pub tid: Option<u64>,
    pub process: Box<str>,
    /// which thread of the recording this is, for a reader that knows it
    /// without the ids: they can be missing, be no integers or be shared.
    /// Tracks with one number are of one thread. The number means nothing
    /// in another recording.
    pub number: Option<u32>,
}

/// CPU time a thread used between samples. It is a second measurement
/// beside the sample weights, not a replacement for them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadCpu {
    /// one per sample. `Some(0)` was measured as zero. `None` is missing,
    /// or the first sample, which has nothing before it.
    pub deltas_ns: Vec<Option<u64>>,
    /// everything the recording reported, also for rows that were dropped.
    pub raw_ns: u64,
    /// how many values the recording left out.
    pub missing: usize,
}

impl ThreadCpu {
    /// The part that belongs to kept samples.
    pub fn attributed_ns(&self) -> u64 {
        self.deltas_ns.iter().flatten().sum()
    }
}

#[derive(Debug)]
pub struct Track {
    pub(crate) name: Box<str>,
    pub(crate) kind: Kind,
    pub(crate) unit: Unit,
    pub(crate) event: Option<Box<str>>,
    pub(crate) thread: Thread,
    pub(crate) total: u64,
    pub(crate) samples: Vec<Sample>,
    pub(crate) spans: Vec<Span>,
    pub(crate) marks: Vec<Mark>,
    pub(crate) cpu: Option<ThreadCpu>,
}

impl Track {
    pub fn name(&self) -> &str {
        &self.name
    }

    #[inline]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    #[inline]
    pub fn unit(&self) -> Unit {
        self.unit
    }

    /// What a counter counted, with its modifiers.
    pub fn event(&self) -> Option<&str> {
        self.event.as_deref()
    }

    pub fn thread(&self) -> &Thread {
        &self.thread
    }

    /// The sum of all sample weights.
    #[inline]
    pub fn total(&self) -> u64 {
        self.total
    }

    /// in order of start, the outer of two that start together
    /// first. Empty for a track that was given samples.
    #[inline]
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// In position order. Equal positions are in input order.
    #[inline]
    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    #[inline]
    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    pub fn cpu(&self) -> Option<&ThreadCpu> {
        self.cpu.as_ref()
    }

    /// only tracks that measure the same thing can be added up.
    pub fn compatible(&self, other: &Self) -> bool {
        self.kind == other.kind && self.unit == other.unit && self.event == other.event
    }

    /// where this track's own content lies.
    pub fn extent(&self) -> Range<u64> {
        let first = self
            .samples
            .first()
            .map_or(u64::MAX, |s| s.at)
            .min(self.marks.first().map_or(u64::MAX, |m| m.at));
        let last = self
            .samples
            .last()
            .map_or(0, |s| self.end(*s))
            .max(self.marks.last().map_or(0, |m| m.at + 1));
        first.min(last)..last
    }

    /// from the first sample to the end of the last. Marks
    /// are not part of it: an application can leave one long after
    /// the recorder of the samples stopped.
    pub fn sampled(&self) -> Option<Range<u64>> {
        let (first, last) = (self.samples.first()?, self.samples.last()?);
        Some(first.at..self.end(*last))
    }

    fn end(&self, sample: Sample) -> u64 {
        match self.kind {
            Kind::Points => sample.at + 1,
            Kind::Intervals | Kind::Aggregate => sample.at + sample.weight,
        }
    }

    /// The samples that touch a half-open range. At a shared boundary
    /// a sample belongs only to the range on its right.
    #[inline]
    pub fn samples_in(&self, range: &Range<u64>) -> Range<usize> {
        let end = self.samples.partition_point(|s| s.at < range.end);
        // a sample that spans a range without length does not touch it.
        if range.is_empty() {
            return end..end;
        }
        let start = self.samples[..end].partition_point(|s| self.end(*s) <= range.start);
        start..end
    }

    #[inline]
    pub fn marks_in(&self, range: &Range<u64>) -> Range<usize> {
        let start = self.marks.partition_point(|m| m.at < range.start);
        start..self.marks.partition_point(|m| m.at < range.end)
    }

    /// [`Track::samples_in`] for one range after another. `from` is
    /// where the answer for an earlier range started, or 0, and the
    /// range starts at or after that one. The search goes forward from
    /// `from`, so a thousand windows cost what lies between them and
    /// not a thousand searches of the whole track.
    #[inline]
    pub fn samples_from(&self, from: usize, range: &Range<u64>) -> Range<usize> {
        let from = from.min(self.samples.len());
        let start = from + ahead(&self.samples[from..], |s| self.end(*s) <= range.start);
        if range.is_empty() {
            return start..start;
        }
        start..start + ahead(&self.samples[start..], |s| s.at < range.end)
    }

    /// [`Track::marks_in`], forward from `from` as
    /// [`Track::samples_from`] goes.
    #[inline]
    pub fn marks_from(&self, from: usize, range: &Range<u64>) -> Range<usize> {
        let from = from.min(self.marks.len());
        let start = from + ahead(&self.marks[from..], |m| m.at < range.start);
        start..start + ahead(&self.marks[start..], |m| m.at < range.end)
    }

    /// how much of a sample's weight lies inside a range.
    #[inline]
    pub fn weight_in(&self, sample: Sample, range: &Range<u64>) -> u64 {
        match self.kind {
            Kind::Points => {
                if range.contains(&sample.at) {
                    sample.weight
                } else {
                    0
                }
            }
            Kind::Intervals | Kind::Aggregate => (sample.at + sample.weight)
                .min(range.end)
                .saturating_sub(sample.at.max(range.start)),
        }
    }
}

/// How many of `items` at its front `before` holds for, where it holds
/// for a prefix and for nothing after it. The step doubles from the
/// front and then the last step is bisected: the work follows how far
/// the answer is, and what is read lies side by side in memory.
#[inline]
fn ahead<T>(items: &[T], before: impl Fn(&T) -> bool) -> usize {
    let mut far = 1;
    while far <= items.len() && before(&items[far - 1]) {
        far *= 2;
    }
    // `before` holds for the first `far / 2` and not at `far - 1`.
    let near = far / 2;
    near + items[near..(far - 1).min(items.len())].partition_point(before)
}
