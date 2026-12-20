//! Occurrences: the stretches of the clock during which a named span
//! was open on an intervals track. They are what a selection is
//! narrowed to when the question is "what ran during X". Rules are
//! OCCUR-n in docs/spec/model.md.

use crate::{Kind, Profile, Symbol, SymbolId, TrackId};
use std::cmp::Reverse;
use std::ops::Range;

/// OCCUR-1: one stretch during which the span was open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Occurrence {
    /// OCCUR-3: from 1, in order of start.
    pub number: usize,
    pub track: TrackId,
    pub range: Range<u64>,
    /// OCCUR-4: the mark at the first tick, when there is one.
    pub label: Option<SymbolId>,
}

impl Occurrence {
    pub fn ticks(&self) -> u64 {
        self.range.end - self.range.start
    }
}

/// OCCUR-1 to OCCUR-4: the occurrences on `tracks` of the spans that
/// `matches`, in order of start. Tracks that are not `intervals` hold
/// none.
pub fn occurrences(
    profile: &Profile,
    tracks: &[TrackId],
    matches: impl Fn(&Symbol) -> bool,
) -> Vec<Occurrence> {
    let symbols: Vec<bool> = profile.symbols().iter().map(matches).collect();
    // a path has the span open if its parent has, or its leaf is one.
    let mut open = vec![false; profile.path_count()];
    for path in profile.path_ids() {
        let leaf = profile.leaf(path).expect("not the root");
        open[path.index()] = open[profile.parent(path).index()] || symbols[leaf.index()];
    }
    let mut found = Vec::new();
    for &id in tracks {
        let track = profile.track(id);
        if track.kind() != Kind::Intervals {
            continue;
        }
        let mut run: Option<Range<u64>> = None;
        let mut end = |run: &mut Option<Range<u64>>| {
            if let Some(range) = run.take() {
                let marks = track.marks_in(&(range.start..range.start + 1));
                found.push(Occurrence {
                    number: 0,
                    track: id,
                    label: track.marks()[marks].first().map(|mark| mark.label),
                    range,
                });
            }
        };
        for sample in track.samples() {
            let (start, stop) = (sample.at, sample.at + sample.weight);
            if !open[sample.path.index()] {
                end(&mut run);
                continue;
            }
            match &mut run {
                // OCCUR-2: the next sample starts where this one ends.
                Some(range) if range.end == start => range.end = stop,
                _ => {
                    end(&mut run);
                    run = Some(start..stop);
                }
            }
        }
        end(&mut run);
    }
    // OCCUR-3: tracks were walked in the order given, and the sort
    // keeps that order among equal starts.
    found.sort_by_key(|occurrence| occurrence.range.start);
    for (i, occurrence) in found.iter_mut().enumerate() {
        occurrence.number = i + 1;
    }
    found
}

/// OCCUR-5: which occurrences to keep.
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

    /// OCCUR-5: the occurrences that the choice keeps, in order of
    /// start.
    pub fn of(&self, profile: &Profile, mut all: Vec<Occurrence>) -> Vec<Occurrence> {
        all.retain(|occurrence| {
            let numbered = self
                .numbers
                .as_ref()
                .is_none_or(|numbers| numbers.contains(&occurrence.number));
            let long = self.longer.is_none_or(|ticks| occurrence.ticks() >= ticks);
            let labelled = self.label.as_ref().is_none_or(|text| {
                occurrence
                    .label
                    .is_some_and(|label| *profile.symbol(label).name == **text)
            });
            numbered && long && labelled
        });
        if let Some(count) = self.slowest {
            // the longest first, and the earlier of two equals.
            all.sort_by_key(|occurrence| (Reverse(occurrence.ticks()), occurrence.number));
            all.truncate(count);
            all.sort_by_key(|occurrence| occurrence.number);
        }
        all
    }
}
