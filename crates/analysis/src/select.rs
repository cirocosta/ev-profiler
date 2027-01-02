//! What a question is asked of: some tracks, a range, optionally
//! windows inside the range, and optionally a filter on the call paths
//! and frames that are left out of them.

use crate::Unfiltered;
use evp_model::{Kind, PathId, Profile, Shortened, Symbol, Track, TrackId, Unit};
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectError {
    /// no track was named.
    NoTracks,
    /// a track index past the end. `count` is how many tracks there are.
    UnknownTrack { index: usize, count: usize },
    /// the same track was named twice.
    Repeated { index: usize },
    /// the tracks do not measure the same thing.
    Incompatible { first: usize, other: usize },
    /// several tracks without a clock take no range.
    RangeOverAggregates,
    /// nothing of the range lies inside the recording.
    Outside { end: u64 },
    /// the tracks' weights together do not fit 64 bits.
    Overflow,
    /// windows are spans of the clock.
    WindowsWithoutClock,
    /// no tick of any window lies inside the selection.
    NoWindow,
}

impl fmt::Display for SelectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTracks => f.write_str("select at least one track"),
            Self::UnknownTrack { index, count } => {
                write!(f, "no track {}: the recording has {count}", index + 1)
            }
            Self::Repeated { index } => write!(f, "track {} is selected twice", index + 1),
            Self::Incompatible { first, other } => write!(
                f,
                "tracks {} and {} differ in kind, unit or event and cannot be added",
                first + 1,
                other + 1
            ),
            Self::RangeOverAggregates => {
                f.write_str("several tracks without a clock cannot share a range")
            }
            Self::Outside { end } => {
                write!(f, "the range is outside the recording, which ends at {end}")
            }
            Self::Overflow => f.write_str("the selected tracks' total weight overflows"),
            Self::WindowsWithoutClock => {
                f.write_str("windows need a clock, and the selected track has none")
            }
            Self::NoWindow => f.write_str("no window lies inside the selection"),
        }
    }
}

impl std::error::Error for SelectError {}

#[derive(Clone)]
pub struct Selection<'p> {
    profile: &'p Profile,
    tracks: Vec<TrackId>,
    range: Range<u64>,
    // in order, apart, none empty, all inside `range`. `None`
    // when the selection is the whole of its range.
    windows: Option<Vec<Range<u64>>>,
    // windows that were asked for and lie outside the range.
    outside: usize,
    // one flag per call path; narrowing the clock shares the mask.
    keep: Option<Arc<Vec<bool>>>,
    // the call paths that costs are counted on, when some frames are
    // left out. `keep` is about the paths of the recording.
    short: Option<Arc<Shortened>>,
}

/// What was selected, and not what it was selected from: a recording
/// is millions of samples, and a filter is one flag for each call path.
impl fmt::Debug for Selection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Selection")
            .field("tracks", &self.tracks)
            .field("range", &self.range)
            .field("windows", &self.windows.as_ref().map(Vec::len))
            .field("outside", &self.outside)
            .field("filtered", &self.keep.is_some())
            .finish_non_exhaustive()
    }
}

/// in order, and merged where they overlap. Windows that only
/// touch stay apart.
fn normal(windows: &[Range<u64>]) -> Vec<Range<u64>> {
    let mut sorted: Vec<_> = windows.iter().filter(|w| !w.is_empty()).cloned().collect();
    // A stable sort exploits the few-run inputs from concatenated tracks.
    // A bounded sample picks the unstable sort only for visibly mixed data.
    let visibly_mixed = sorted.len() >= 32
        && sorted
            .windows(2)
            .step_by((sorted.len() / 32).max(1))
            .filter(|pair| (pair[0].start, pair[0].end) > (pair[1].start, pair[1].end))
            .take(8)
            .count()
            == 8;
    if visibly_mixed {
        sorted.sort_unstable_by_key(|w| (w.start, w.end));
    } else {
        sorted.sort_by_key(|w| (w.start, w.end));
    }
    let mut write = 0;
    for read in 0..sorted.len() {
        let window = sorted[read].clone();
        if write != 0 && window.start < sorted[write - 1].end {
            sorted[write - 1].end = sorted[write - 1].end.max(window.end);
        } else {
            sorted[write] = window;
            write += 1;
        }
    }
    sorted.truncate(write);
    sorted
}

/// windows are in order and apart, so a sample that reaches
/// into two of them is met twice in a row. `counted` is the end of the
/// samples that earlier windows of one track met; this gives how many
/// at the head of `inside` they met already, and moves `counted` on.
pub(crate) fn seen_before(counted: &mut usize, inside: &Range<usize>) -> usize {
    let again = counted.saturating_sub(inside.start).min(inside.len());
    *counted = (*counted).max(inside.end);
    again
}

/// what the selected tracks hold of one stretch of the clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub samples: usize,
    /// of an interval that reaches past the stretch, the part inside.
    pub weight: u64,
}

/// what the selected tracks hold of the windows of
/// a selection, before its filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// the windows of the selection.
    pub windows: usize,
    /// their lengths together, in ticks.
    pub ticks: u64,
    /// windows that hold at least one sample.
    pub sampled: usize,
    /// windows that hold none, between the first and the last sample
    /// of the selected tracks.
    pub empty: usize,
    /// windows that hold none and lie before the first or after the
    /// last sample of every selected track.
    pub unrecorded: usize,
    /// windows that were asked for and lie outside the range
    /// of the selection. They are not among `windows`.
    pub outside: usize,
    pub samples: usize,
    pub weight: u64,
}

#[inline]
fn validate_tracks(
    profile: &Profile,
    tracks: &[TrackId],
    first: TrackId,
    mut repeated: impl FnMut(usize, TrackId) -> bool,
) -> Result<(), SelectError> {
    let count = profile.tracks().len();
    let mut total = 0u64;
    for (i, &id) in tracks.iter().enumerate() {
        let index = id.index();
        if index >= count {
            return Err(SelectError::UnknownTrack { index, count });
        }
        if repeated(i, id) {
            return Err(SelectError::Repeated { index });
        }
        let track = profile.track(id);
        if !track.compatible(profile.track(first)) {
            return Err(SelectError::Incompatible {
                first: first.index(),
                other: index,
            });
        }
        total = total
            .checked_add(track.total())
            .ok_or(SelectError::Overflow)?;
    }
    Ok(())
}

impl<'p> Selection<'p> {
    /// Select tracks that agree in kind, unit and event. A range is
    /// clipped to the end of the clock and must not be empty then; on
    /// a track without a clock it is in units of weight. Without a
    /// range the selection covers the whole clock, or the whole of
    /// each track that has none.
    pub fn new(
        profile: &'p Profile,
        tracks: &[TrackId],
        range: Option<Range<u64>>,
    ) -> Result<Self, SelectError> {
        let count = profile.tracks().len();
        let Some(&first) = tracks.first() else {
            return Err(SelectError::NoTracks);
        };
        // Keep ordinary and sparse queries on the allocation-free prefix
        // check. For a large dense selection, one word per 64 profile
        // tracks bounds duplicate detection by the input size.
        if tracks.len() >= 256 && count <= tracks.len().saturating_mul(64) {
            let mut seen = None;
            validate_tracks(profile, tracks, first, |i, id| {
                // Don't allocate before validating a small prefix: errors
                // in those entries keep their existing order and cost.
                if i < 128 {
                    return tracks[..i].contains(&id);
                }
                let bits = seen.get_or_insert_with(|| {
                    let mut bits = vec![0u64; count.div_ceil(64)];
                    for &id in &tracks[..i] {
                        let index = id.index();
                        bits[index / 64] |= 1 << (index % 64);
                    }
                    bits
                });
                let index = id.index();
                let word = &mut bits[index / 64];
                let flag = 1 << (index % 64);
                let repeated = *word & flag != 0;
                *word |= flag;
                repeated
            })?;
        } else {
            validate_tracks(profile, tracks, first, |i, id| tracks[..i].contains(&id))?;
        }
        let head = profile.track(first);
        let full = if head.kind() == Kind::Aggregate && tracks.len() > 1 {
            if range.is_some() {
                return Err(SelectError::RangeOverAggregates);
            }
            0..u64::MAX
        } else {
            profile.domain(head)
        };
        let range = match range {
            None => full,
            Some(asked) => {
                let clipped = asked.start..asked.end.min(full.end);
                if clipped.is_empty() {
                    return Err(SelectError::Outside { end: full.end });
                }
                clipped
            }
        };
        Ok(Self {
            profile,
            tracks: tracks.to_vec(),
            range,
            windows: None,
            outside: 0,
            keep: None,
            short: None,
        })
    }

    /// narrow the selection to windows of the clock.
    /// What is already selected bounds them: a window is cut to the
    /// range, and to the windows of an earlier call.
    pub fn within(mut self, windows: &[Range<u64>]) -> Result<Self, SelectError> {
        if self.kind() == Kind::Aggregate {
            return Err(SelectError::WindowsWithoutClock);
        }
        let mut asked = normal(windows);
        let (kept, outside) = if self.windows.is_none() {
            let before = asked.len();
            asked.retain_mut(|window| {
                window.start = window.start.max(self.range.start);
                window.end = window.end.min(self.range.end);
                !window.is_empty()
            });
            let outside = before - asked.len();
            // Don't retain a large buffer after merging or clipping most of it.
            if asked.capacity() > 64 && asked.capacity() / 2 >= asked.len() {
                asked.shrink_to_fit();
            }
            (asked, outside)
        } else {
            let mut kept = Vec::with_capacity(asked.len());
            let mut outside = 0;
            // Both lists are in order and apart, so one pass cuts each
            // window by what it meets.
            let mut from = 0;
            for window in &asked {
                let bounds = self.windows();
                while from < bounds.len() && bounds[from].end <= window.start {
                    from += 1;
                }
                let before = kept.len();
                for bound in &bounds[from..] {
                    if bound.start >= window.end {
                        break;
                    }
                    kept.push(window.start.max(bound.start)..window.end.min(bound.end));
                }
                outside += usize::from(kept.len() == before);
            }
            (kept, outside)
        };
        if kept.is_empty() {
            return Err(SelectError::NoWindow);
        }
        self.windows = Some(kept);
        self.outside += outside;
        Ok(self)
    }

    /// The whole of one track.
    pub fn track(profile: &'p Profile, track: TrackId) -> Self {
        Self::new(profile, &[track], None).expect("one whole track is a valid selection")
    }

    #[inline]
    pub fn profile(&self) -> &'p Profile {
        self.profile
    }

    pub fn track_ids(&self) -> &[TrackId] {
        &self.tracks
    }

    pub fn tracks(&self) -> impl Iterator<Item = &'p Track> + '_ {
        self.tracks.iter().map(|&id| self.profile.track(id))
    }

    /// Ticks for timed tracks, weight for a track without a clock.
    #[inline]
    pub fn range(&self) -> &Range<u64> {
        &self.range
    }

    /// from the first to the last sample of any selected track, whatever
    /// the range is. Empty without a sample.
    pub fn recorded(&self) -> Range<u64> {
        self.tracks()
            .filter_map(Track::sampled)
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
            .unwrap_or(0..0)
    }

    /// where the selection lies inside its range: the windows
    /// it was narrowed to, or the range itself.
    #[inline]
    pub fn windows(&self) -> &[Range<u64>] {
        self.windows
            .as_deref()
            .unwrap_or(std::slice::from_ref(&self.range))
    }

    /// Whether [`Selection::within`] narrowed the selection.
    pub fn narrowed(&self) -> bool {
        self.windows.is_some()
    }

    /// what the selected tracks hold of one stretch of the
    /// clock, before the filter.
    pub fn held(&self, window: &Range<u64>) -> Held {
        let mut held = Held::default();
        for track in self.tracks() {
            let inside = track.samples_in(window);
            held.samples += inside.len();
            for &sample in &track.samples()[inside] {
                held.weight += track.weight_in(sample, window);
            }
        }
        held
    }

    /// What the selected tracks recorded of the windows, counted
    /// before the filter: a filter says which stacks are asked about,
    /// not what was recorded.
    pub fn coverage(&self) -> Coverage {
        self.coverage_with_totals(None)
    }

    /// [`Selection::coverage`], with the samples and the weight of the
    /// windows taken from costs of this same selection
    /// ([`Costs::unfiltered`]), which counted them before the filter,
    /// in place of counting them again.
    ///
    /// [`Costs::unfiltered`]: crate::Costs::unfiltered
    pub fn coverage_with_totals(&self, totals: Option<Unfiltered>) -> Coverage {
        let windows = self.windows();
        let Unfiltered { samples, weight } = totals.unwrap_or_default();
        let mut coverage = Coverage {
            windows: windows.len(),
            outside: self.outside,
            samples,
            weight,
            ..Coverage::default()
        };
        // whether any track holds a sample in each window.
        let mut holds = vec![false; windows.len()];
        for track in self.tracks() {
            let Some(sampled) = track.sampled() else {
                continue;
            };
            // Only windows touching this track's sampled clock can
            // hold samples. Keep the original window bounds and the
            // corresponding slice of holds; marks do not count here.
            let (windows, holds) = if windows.len() > 1 {
                let first = windows.partition_point(|window| window.end <= sampled.start);
                let count = windows[first..].partition_point(|window| window.start < sampled.end);
                let inside = first..first + count;
                (&windows[inside.clone()], &mut holds[inside])
            } else {
                (windows, holds.as_mut_slice())
            };
            let mut counted = 0;
            // forward from window to window, as the costs go.
            let mut from = 0;
            for (window, holds) in windows.iter().zip(holds) {
                if totals.is_some() && *holds {
                    continue;
                }
                let inside = track.samples_from(from, window);
                from = inside.start;
                *holds |= !inside.is_empty();
                if totals.is_none() {
                    // a sample that reaches into two windows is
                    // one sample.
                    coverage.samples += inside.len() - seen_before(&mut counted, &inside);
                    for &sample in &track.samples()[inside] {
                        coverage.weight += track.weight_in(sample, window);
                    }
                }
            }
        }
        let recorded = self.recorded();
        for (window, holds) in windows.iter().zip(holds) {
            coverage.ticks += window.end - window.start;
            if holds {
                coverage.sampled += 1;
            } else if window.start < recorded.end && recorded.start < window.end {
                coverage.empty += 1;
            } else {
                coverage.unrecorded += 1;
            }
        }
        coverage
    }

    pub fn kind(&self) -> Kind {
        self.profile.track(self.tracks[0]).kind()
    }

    pub fn unit(&self) -> Unit {
        self.profile.track(self.tracks[0]).unit()
    }

    pub fn event(&self) -> Option<&'p str> {
        self.profile.track(self.tracks[0]).event()
    }

    pub fn filtered(&self) -> bool {
        self.keep.is_some()
    }

    /// keep only samples whose path has a frame that matches.
    #[must_use]
    pub fn focus(self, matches: impl Fn(&Symbol) -> bool) -> Self {
        self.filter(matches, true)
    }

    /// drop samples whose path has a frame that matches.
    #[must_use]
    pub fn ignore(self, matches: impl Fn(&Symbol) -> bool) -> Self {
        self.filter(matches, false)
    }

    // a path has a matching frame if its parent has one or its leaf
    // matches. parents come first, so one pass settles every path.
    fn filter(mut self, matches: impl Fn(&Symbol) -> bool, wanted: bool) -> Self {
        let profile = self.profile;
        let symbols: Vec<bool> = profile.symbols().iter().map(matches).collect();
        let mut hit = vec![false; profile.path_count()];
        for path in profile.path_ids() {
            let leaf = profile.leaf(path).expect("not the root");
            hit[path.index()] = hit[profile.parent(path).index()] || symbols[leaf.index()];
        }
        if let Some(keep) = &mut self.keep {
            for (keep, hit) in Arc::make_mut(keep).iter_mut().zip(hit) {
                *keep &= hit == wanted;
            }
        } else {
            if !wanted {
                for matched in &mut hit {
                    *matched = !*matched;
                }
            }
            self.keep = Some(Arc::new(hit));
        }
        self
    }

    /// Leave every frame of the functions that match out of the stacks.
    /// What they cost is then the cost of what called them, so the
    /// weight of the selection stays as it is. Filters see the stacks
    /// of the recording, whether they come before or after this. To
    /// skip again replaces what was skipped.
    #[must_use]
    pub fn skip(mut self, matches: impl Fn(&Symbol) -> bool) -> Self {
        self.short = self.profile.without_frames(matches).map(Arc::new);
        self
    }

    /// The functions and call paths that [`Costs`] of this selection are
    /// about: those of the recording, unless frames were left out. Ask
    /// [`Selection::profile`] for anything else.
    ///
    /// [`Costs`]: crate::Costs
    #[inline]
    pub fn table(&self) -> &Profile {
        self.short.as_deref().map_or(self.profile, Shortened::table)
    }

    /// How many functions of the recording [`Selection::skip`] left out.
    pub fn skipped_functions(&self) -> usize {
        self.short.as_deref().map_or(0, Shortened::functions)
    }

    pub(crate) fn short(&self) -> Option<&Shortened> {
        self.short.as_deref()
    }

    pub(crate) fn keeps(&self, path: PathId) -> bool {
        self.keep.as_ref().is_none_or(|keep| keep[path.index()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evp_model::{Builder, SymbolRef, TrackSpec};

    #[test]
    fn brushing_shares_filter_and_refining_does_not_change_the_original() {
        let mut builder = Builder::new("filter");
        let outer = builder.symbol(SymbolRef::new("outer")).unwrap();
        let inner = builder.symbol(SymbolRef::new("inner")).unwrap();
        let through_inner = builder.path(&[outer, inner]).unwrap();
        let outer_only = builder.path(&[outer]).unwrap();
        let track = builder
            .track(TrackSpec::new("track", Kind::Points, Unit::Samples))
            .unwrap();
        builder.point(track, 0, 1, through_inner).unwrap();
        builder.point(track, 1, 1, outer_only).unwrap();
        let profile = builder.finish().unwrap();
        let original = Selection::track(&profile, track).focus(|symbol| &*symbol.name == "outer");
        let brushed = original.clone().within(&[0..1, 1..2]).unwrap();
        assert_eq!(
            original.keep.as_ref().unwrap().as_ptr(),
            brushed.keep.as_ref().unwrap().as_ptr()
        );

        let refined = brushed.ignore(|symbol| &*symbol.name == "inner");
        assert!(!refined.keeps(through_inner));
        assert!(refined.keeps(outer_only));
        assert!(original.keeps(through_inner));
        assert!(original.keeps(outer_only));
    }

    /// Deliberately walk each sample against all normalized windows, rather
    /// than using the track's search helpers or sample de-duplication cursor.
    fn brute_coverage(selection: &Selection<'_>) -> Coverage {
        let windows = selection.windows();
        let mut result = Coverage {
            windows: windows.len(),
            ticks: windows.iter().map(|window| window.end - window.start).sum(),
            outside: selection.outside,
            ..Coverage::default()
        };
        let mut holds = vec![false; windows.len()];
        let mut recorded = None::<Range<u64>>;
        for track in selection.tracks() {
            for sample in track.samples() {
                let end = sample.at
                    + if track.kind() == Kind::Points {
                        1
                    } else {
                        sample.weight
                    };
                recorded = Some(recorded.map_or(sample.at..end, |old| {
                    old.start.min(sample.at)..old.end.max(end)
                }));
                let mut met = false;
                for (window, held) in windows.iter().zip(&mut holds) {
                    if window.is_empty() || sample.at >= window.end || end <= window.start {
                        continue;
                    }
                    met = true;
                    *held = true;
                    result.weight += if track.kind() == Kind::Points {
                        sample.weight
                    } else {
                        end.min(window.end) - sample.at.max(window.start)
                    };
                }
                result.samples += usize::from(met);
            }
        }
        for (window, held) in windows.iter().zip(holds) {
            if held {
                result.sampled += 1;
            } else if recorded
                .as_ref()
                .is_some_and(|range| window.start < range.end && range.start < window.end)
            {
                result.empty += 1;
            } else {
                result.unrecorded += 1;
            }
        }
        result
    }

    fn assert_coverage(selection: &Selection<'_>) {
        let expected = brute_coverage(selection);
        for selected in [
            selection.clone(),
            selection.clone().focus(|_| false),
            selection.clone().ignore(|_| false),
        ] {
            assert_eq!(selected.coverage(), expected, "{selected:?}");
            assert_eq!(
                selected.coverage_with_totals(Some(crate::Costs::of(&selected).unfiltered())),
                expected,
                "{selected:?}",
            );
        }
    }

    #[test]
    fn coverage_agrees_with_sample_oracle_at_track_and_window_boundaries() {
        let mut builder = Builder::new("coverage");
        let symbol = builder.symbol(SymbolRef::new("work")).unwrap();
        let path = builder.path(&[symbol]).unwrap();
        for kind in [Kind::Points, Kind::Intervals] {
            let first = builder
                .track(TrackSpec::new("first", kind, Unit::Time))
                .unwrap();
            let second = builder
                .track(TrackSpec::new("second", kind, Unit::Time))
                .unwrap();
            let marks = builder
                .track(TrackSpec::new("marks", kind, Unit::Time))
                .unwrap();
            builder.mark(marks, 0, symbol).unwrap();
            builder.mark(marks, 199, symbol).unwrap();
            if kind == Kind::Points {
                for tick in [20, 20, 25, 40, 70] {
                    builder.point(first, tick, 3, path).unwrap();
                }
                for tick in [95, 100, 101, 140] {
                    builder.point(second, tick, 7, path).unwrap();
                }
            } else {
                for interval in [20..40, 40..50, 65..75] {
                    builder.interval(first, interval, path).unwrap();
                }
                for interval in [95..110, 120..140] {
                    builder.interval(second, interval, path).unwrap();
                }
            }
        }
        let aggregate = builder
            .track(TrackSpec::new("heap", Kind::Aggregate, Unit::Bytes))
            .unwrap();
        let other = builder
            .track(TrackSpec::new("other heap", Kind::Aggregate, Unit::Bytes))
            .unwrap();
        for weight in [10, 20, 30] {
            builder.add(aggregate, weight, path).unwrap();
        }
        builder.add(other, 5, path).unwrap();
        let profile = builder.finish().unwrap();
        let ids: Vec<_> = profile.track_ids().collect();
        for tracks in [&ids[..3], &ids[3..6]] {
            for chosen in [tracks, &tracks[..1], &tracks[1..2], &tracks[2..]] {
                for range in [None, Some(15..131), Some(35..100), Some(160..175)] {
                    let selection = Selection::new(&profile, chosen, range).unwrap();
                    assert_coverage(&selection);
                    // All adjacent one-tick windows exercise exact endpoints; larger
                    // windows overlap samples across gaps or partially clip them.
                    for width in [1, 3, 11, 47] {
                        for step in [width, width + 5] {
                            let windows: Vec<_> = (0..200u64)
                                .step_by(step)
                                .map(|start| start..start + u64::try_from(width).unwrap())
                                .collect();
                            assert_coverage(&selection.clone().within(&windows).unwrap());
                        }
                    }
                    let sparse = [
                        0..10,
                        19..21,
                        24..26,
                        38..40,
                        40..41,
                        73..95,
                        95..100,
                        139..141,
                        175..200,
                    ];
                    if let Ok(narrowed) = selection.within(&sparse) {
                        assert_coverage(&narrowed);
                    }
                }
            }
        }
        // Unclocked whole selections and partial weight ranges, have
        // no normalized multi-window path.
        for track in [aggregate, other] {
            assert_coverage(&Selection::track(&profile, track));
        }
        assert_coverage(&Selection::new(&profile, &[aggregate, other], None).unwrap());
        assert_coverage(&Selection::new(&profile, &[aggregate], Some(5..17)).unwrap());
    }
}
