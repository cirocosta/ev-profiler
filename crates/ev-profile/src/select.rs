//! What a question is asked of: some tracks, a range, and optionally a
//! filter on the call paths.

use crate::{Kind, PathId, Profile, Symbol, Track, TrackId, Unit};
use std::fmt;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectError {
    /// no track was named.
    NoTracks,
    /// a track index past the end. `count` is how many tracks there are.
    UnknownTrack { index: usize, count: usize },
    /// the same track was named twice.
    Repeated { index: usize },
    /// SEL-1: the tracks do not measure the same thing.
    Incompatible { first: usize, other: usize },
    /// SEL-4: several tracks without a clock take no range.
    RangeOverAggregates,
    /// SEL-3: nothing of the range lies inside the recording.
    Outside { end: u64 },
    /// the tracks' weights together do not fit 64 bits.
    Overflow,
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
        }
    }
}

impl std::error::Error for SelectError {}

#[derive(Clone, Debug)]
pub struct Selection<'p> {
    profile: &'p Profile,
    tracks: Vec<TrackId>,
    range: Range<u64>,
    // one flag per call path. a sample counts only if its path's is set.
    keep: Option<Vec<bool>>,
}

impl<'p> Selection<'p> {
    /// SEL-1 to SEL-4. Without a range the selection covers the whole
    /// clock, or the whole of each track that has none.
    pub fn new(
        profile: &'p Profile,
        tracks: &[TrackId],
        range: Option<Range<u64>>,
    ) -> Result<Self, SelectError> {
        let count = profile.tracks().len();
        let Some(&first) = tracks.first() else {
            return Err(SelectError::NoTracks);
        };
        let mut total = 0u64;
        for (i, &id) in tracks.iter().enumerate() {
            let index = id.index();
            if index >= count {
                return Err(SelectError::UnknownTrack { index, count });
            }
            if tracks[..i].contains(&id) {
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
            keep: None,
        })
    }

    /// The whole of one track.
    pub fn track(profile: &'p Profile, track: TrackId) -> Self {
        Self::new(profile, &[track], None).expect("one whole track is a valid selection")
    }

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
    pub fn range(&self) -> &Range<u64> {
        &self.range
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

    /// FILT-1: keep only samples whose path has a frame that matches.
    #[must_use]
    pub fn focus(self, matches: impl Fn(&Symbol) -> bool) -> Self {
        self.filter(matches, true)
    }

    /// FILT-1: drop samples whose path has a frame that matches.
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
        let keep = self.keep.get_or_insert_with(|| vec![true; hit.len()]);
        for (keep, hit) in keep.iter_mut().zip(hit) {
            *keep &= hit == wanted;
        }
        self
    }

    pub(crate) fn keeps(&self, path: PathId) -> bool {
        self.keep.as_ref().is_none_or(|keep| keep[path.index()])
    }
}
