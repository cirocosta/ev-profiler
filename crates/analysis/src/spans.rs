//! Occurrences: the times a named span was open on an intervals track.
//! They are what a selection is narrowed to when the question is "what
//! ran during X".

use evp_model::{LabelId, Profile, TrackId};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::ops::Range;

/// one time the span was open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Occurrence {
    /// from 1, in order of start.
    pub number: usize,
    pub track: TrackId,
    pub range: Range<u64>,
    /// what the recording says of this one.
    pub label: Option<LabelId>,
}

impl Occurrence {
    pub fn ticks(&self) -> u64 {
        self.range.end - self.range.start
    }
}

/// the occurrences of the spans named `name` on
/// `tracks`, in order of start.
pub fn occurrences(profile: &Profile, tracks: &[TrackId], name: &str) -> Vec<Occurrence> {
    if tracks.is_empty() {
        return Vec::new();
    }
    let named: Vec<bool> = profile
        .symbols()
        .iter()
        .map(|symbol| *symbol.name == *name)
        .collect();
    let mut found = Vec::new();
    let mut needs_sort = false;
    for &id in tracks {
        let before = found.len();
        // spans are in order of start, the outer first, so a
        // span inside a named one starts before that one ends.
        let mut inside_until = 0;
        for span in profile.track(id).spans() {
            if !named[span.symbol.index()] || span.start < inside_until {
                continue;
            }
            inside_until = span.end;
            found.push(Occurrence {
                number: found.len() + 1,
                track: id,
                range: span.range(),
                label: span.label,
            });
        }
        // The builder stores spans in start order and only nonempty spans.
        // Accepted starts therefore increase within a track; only a join can invert.
        if before > 0
            && before < found.len()
            && found[before - 1].range.start > found[before].range.start
        {
            needs_sort = true;
        }
    }
    // tracks were walked in the order given, and the sort
    // keeps that order among equal starts.
    if needs_sort {
        found.sort_by_key(|occurrence| occurrence.range.start);
        for (i, occurrence) in found.iter_mut().enumerate() {
            occurrence.number = i + 1;
        }
    }
    found
}

/// The occurrences of one name, added up over a recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameSummary<'p> {
    pub name: &'p str,
    /// the tracks that have an occurrence, in the order of the recording.
    pub tracks: Vec<TrackId>,
    pub occurrences: usize,
    /// the ticks of all occurrences together.
    pub ticks: u64,
    pub shortest: u64,
    pub longest: u64,
    /// the end of the occurrence that the walk is inside of, on the
    /// track it is at (the last of `tracks`).
    inside_until: u64,
}

/// every name that has an occurrence in the
/// recording, in the order the names are first met.
pub fn names(profile: &Profile) -> Vec<NameSummary<'_>> {
    let mut names: Vec<NameSummary<'_>> = Vec::new();
    // symbols of one name are one name.
    let mut by_name: HashMap<&str, usize> = HashMap::new();
    // The dense cache uses one-based indices so an empty slot is one word.
    let mut of_symbol: Option<Vec<Option<NonZeroUsize>>> = None;
    for id in profile.track_ids() {
        let spans = profile.track(id).spans();
        if spans.is_empty() {
            continue;
        }
        let index = of_symbol.get_or_insert_with(|| vec![None; profile.symbols().len()]);
        for span in spans {
            let at = index[span.symbol.index()]
                .get_or_insert_with(|| {
                    let name = &*profile.symbol(span.symbol).name;
                    let at = *by_name.entry(name).or_insert_with(|| {
                        names.push(NameSummary {
                            name,
                            tracks: Vec::new(),
                            occurrences: 0,
                            ticks: 0,
                            shortest: u64::MAX,
                            longest: 0,
                            inside_until: 0,
                        });
                        names.len() - 1
                    });
                    NonZeroUsize::new(at + 1).expect("one-based name index")
                })
                .get()
                - 1;
            let summary = &mut names[at];
            if summary.tracks.last() != Some(&id) {
                summary.tracks.push(id);
                summary.inside_until = 0;
            }
            // as in `occurrences`.
            if span.start < summary.inside_until {
                continue;
            }
            summary.inside_until = span.end;
            summary.occurrences += 1;
            // the builder bounds one clock, not the sum over the tracks.
            summary.ticks = summary.ticks.saturating_add(span.ticks());
            summary.shortest = summary.shortest.min(span.ticks());
            summary.longest = summary.longest.max(span.ticks());
        }
    }
    names
}

/// which occurrences to keep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    /// only these numbers.
    pub numbers: Option<Vec<usize>>,
    /// only those at least this long, in ticks.
    pub longer: Option<u64>,
    /// only those whose label is this text.
    pub label: Option<String>,
    /// of what the others leave, only this many of the longest.
    pub slowest: Option<usize>,
}

impl Choice {
    pub fn is_all(&self) -> bool {
        *self == Self::default()
    }

    /// the occurrences that the choice keeps. `all` is in order of
    /// number, as [`occurrences`] returns it, and so is the answer.
    pub fn of(&self, profile: &Profile, mut all: Vec<Occurrence>) -> Vec<Occurrence> {
        // small choices need no setup. For large ones, search a sorted
        // view without changing the request's order or duplicates.
        const LINEAR_LIMIT: usize = 16;
        let numbers = self.numbers.as_deref().map(|numbers| {
            if numbers.len() <= LINEAR_LIMIT || numbers.is_sorted() {
                Cow::Borrowed(numbers)
            } else {
                let mut sorted = numbers.to_vec();
                sorted.sort_unstable();
                Cow::Owned(sorted)
            }
        });
        let matches_rest = |occurrence: &Occurrence| {
            let long = self.longer.is_none_or(|ticks| occurrence.ticks() >= ticks);
            let labelled = self.label.as_ref().is_none_or(|text| {
                occurrence
                    .label
                    .is_some_and(|label| profile.label(label) == text)
            });
            long && labelled
        };
        // Both sequences are ordered in normal queries. A bounded merge
        // avoids a binary search for every occurrence. Check the public
        // input as well, and keep the stock search for tiny or skewed sets.
        if let Some(numbers) = numbers.as_ref()
            && all.len() >= 256
            && numbers.len() >= 128
            && numbers.len() <= all.len().saturating_mul(4)
            && all.is_sorted_by_key(|o| o.number)
        {
            let mut at = 0;
            all.retain(|occurrence| {
                let number = occurrence.number;
                while numbers.get(at).is_some_and(|&n| n < number) {
                    at += 1;
                }
                numbers.get(at) == Some(&number) && matches_rest(occurrence)
            });
        } else {
            all.retain(|occurrence| {
                let numbered = numbers.as_ref().is_none_or(|numbers| {
                    if numbers.len() <= LINEAR_LIMIT {
                        numbers.contains(&occurrence.number)
                    } else {
                        numbers.binary_search(&occurrence.number).is_ok()
                    }
                });
                numbered && matches_rest(occurrence)
            });
        }
        if let Some(count) = self.slowest
            && count < all.len()
        {
            // the longest, and the earlier of two equals. the rest needs no
            // order, so this does not sort all of them.
            all.select_nth_unstable_by_key(count, |occurrence| {
                (Reverse(occurrence.ticks()), occurrence.number)
            });
            all.truncate(count);
            all.sort_unstable_by_key(|occurrence| occurrence.number);
        }
        all
    }
}
