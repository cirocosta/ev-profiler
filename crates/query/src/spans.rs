//! The spans of a recording by name, and the occurrences that a
//! selection was narrowed to.

use super::{Picked, RowLimit};
use evp_analysis::{Held, spans::NameSummary};
use evp_model::Profile;
use serde::Serialize;
use std::cmp::Reverse;

/// one name of a span and its occurrences together.
#[derive(Clone, Debug, Serialize)]
pub struct SpanName<'a> {
    pub name: &'a str,
    pub tracks: Vec<usize>,
    pub occurrences: usize,
    pub time_ns: u64,
    pub shortest_ns: u64,
    pub longest_ns: u64,
}

/// What `spans` answers without `--during`: the names that are shown,
/// and how many there are.
#[derive(Clone, Debug, Serialize)]
pub struct SpanNames<'a> {
    pub names: Vec<SpanName<'a>>,
    pub total: usize,
}

fn span_name<'a>(summary: &NameSummary<'a>) -> SpanName<'a> {
    SpanName {
        name: summary.name,
        tracks: summary.tracks.iter().map(|id| id.number()).collect(),
        occurrences: summary.occurrences,
        time_ns: summary.ticks,
        shortest_ns: summary.shortest,
        longest_ns: summary.longest,
    }
}

/// the names of the spans of the recording, the one with the
/// most time first.
pub fn span_names(profile: &Profile, limit: RowLimit) -> SpanNames<'_> {
    let mut summaries = evp_analysis::spans::names(profile);
    let total = summaries.len();
    let mut names: Vec<_> = if limit.rows() < total {
        // Names are unique here; only the displayed prefix needs
        // converting into rows, then sorting.
        summaries.select_nth_unstable_by(limit.rows(), |a, b| {
            (Reverse(a.ticks), a.name).cmp(&(Reverse(b.ticks), b.name))
        });
        summaries[..limit.rows()].iter().map(span_name).collect()
    } else {
        // Keep the full listing's original row-conversion and sort path.
        summaries
            .into_iter()
            .map(|summary| span_name(&summary))
            .collect()
    };
    names.sort_by(|a, b| (Reverse(a.time_ns), a.name).cmp(&(Reverse(b.time_ns), b.name)));
    SpanNames { names, total }
}

/// one occurrence and what the selected tracks hold of it.
#[derive(Clone, Debug, Serialize)]
pub struct SpanRow {
    pub number: usize,
    pub track: usize,
    pub range_ns: [u64; 2],
    pub label: Option<Box<str>>,
    pub samples: usize,
    pub weight: u64,
}

/// What `spans --during` answers: the occurrences that are shown, in
/// order of start, and how many there are.
#[derive(Clone, Debug, Serialize)]
pub struct SpanRows {
    pub rows: Vec<SpanRow>,
    pub total: usize,
}

/// the occurrences that a selection was narrowed to, with
/// what its tracks hold of each before the filter.
pub fn span_rows(picked: &Picked<'_>, limit: RowLimit) -> SpanRows {
    let selection = &picked.selection;
    let listed = picked
        .during
        .as_ref()
        .map_or(&[][..], |narrowed| &narrowed.on_clock[..]);
    let rows = listed
        .iter()
        .take(limit.rows())
        .map(|occurrence| {
            // the part of it that the range of the selection keeps.
            let bounds = selection.range();
            let range = &occurrence.range;
            let kept = range.start.max(bounds.start)..range.end.min(bounds.end);
            let held = if kept.is_empty() {
                Held::default()
            } else {
                selection.held(&kept)
            };
            SpanRow {
                number: occurrence.number,
                track: occurrence.track,
                range_ns: [range.start, range.end],
                label: occurrence.label.clone(),
                samples: held.samples,
                weight: held.weight,
            }
        })
        .collect();
    SpanRows {
        rows,
        total: listed.len(),
    }
}
