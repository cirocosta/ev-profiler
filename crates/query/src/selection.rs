//! What a selection is, as an answer says it: the tracks, the range,
//! the windows, the filter and the frames that are left out.

use super::{Pick, Picked, Skip};
use evp_analysis::Costs;
use evp_model::{Kind, TrackId, Unit};
use serde::Serialize;

/// A selection as every answer describes it. `range` is in nanoseconds
/// on the clock, or in weight on a track without one. `samples`,
/// `marks` and `weight` are what the selection holds after the filter.
#[derive(Clone, Debug, Serialize)]
pub struct SelectionSummary<'a> {
    pub tracks: Vec<usize>,
    pub compatible: Vec<usize>,
    #[serde(serialize_with = "super::ser::kind")]
    pub kind: Kind,
    #[serde(serialize_with = "super::ser::unit")]
    pub unit: Unit,
    pub event: Option<&'a str>,
    pub range: [u64; 2],
    pub explicit: bool,
    pub samples: usize,
    pub marks: usize,
    pub weight: u64,
    pub filter: Option<Filter<'a>>,
    /// the frames that were left out of the stacks, if any were to be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip: Option<Skipped<'a>>,
    /// the span that the selection was narrowed to, if any.
    pub during: Option<During<'a>>,
    /// the windows, when the selection was narrowed to some.
    pub windows: Option<Windows>,
    /// whether the tracks were chosen for the user.
    #[serde(skip)]
    pub default: bool,
}

/// the span that narrowed the selection and the choice
/// among its occurrences.
#[derive(Clone, Debug, Serialize)]
pub struct During<'a> {
    pub name: &'a str,
    /// the recording that has the spans, when it is another,
    /// and the instant that lines the two up.
    pub file: Option<&'a str>,
    pub anchor_ns: Option<[i128; 2]>,
    pub tracks: Vec<usize>,
    pub occurrences: usize,
    pub chosen: usize,
    pub numbers: Option<Vec<usize>>,
    pub longer_ns: Option<u64>,
    pub label: Option<String>,
    pub slowest: Option<usize>,
    /// the tracks were chosen for the user and are of another thread than
    /// the spans, because no thread of the spans is known to have stacks
    /// on the clock.
    pub other_thread: bool,
}

/// the windows of a narrowed
/// selection and what the selected tracks hold of them.
#[derive(Clone, Debug, Serialize)]
pub struct Windows {
    pub count: usize,
    pub time_ns: u64,
    pub sampled: usize,
    pub empty: usize,
    pub unrecorded: usize,
    pub outside: usize,
    pub samples: usize,
    pub weight: u64,
    pub ranges_ns: Vec<[u64; 2]>,
}

/// What a filter was given and what the selection held before it.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Filter<'a> {
    pub focus: Option<&'a str>,
    pub ignore: Option<&'a str>,
    pub samples: usize,
    pub weight: u64,
}

/// Which frames were left out of the stacks, and what that moved.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Skipped<'a> {
    pub frames: &'a [Skip],
    /// how many functions of the recording match. None is most often a
    /// slip in the text.
    pub functions: usize,
    /// the weight whose innermost frame was left out. It is part of the
    /// weight of the selection.
    pub weight: u64,
}

impl<'a> SelectionSummary<'a> {
    /// `costs` must have been computed from `picked.selection`.
    pub fn of(picked: &Picked<'a>, pick: &Pick<'a>, costs: &Costs) -> Self {
        let selection = &picked.selection;
        let numbers = |ids: &[TrackId]| ids.iter().map(|id| id.number()).collect();
        let range = selection.range();
        // several tracks without a clock have no common range.
        let unclocked = selection.kind() == Kind::Aggregate && selection.track_ids().len() > 1;
        let end = if unclocked {
            costs.unfiltered().weight
        } else {
            range.end
        };
        Self {
            tracks: numbers(selection.track_ids()),
            compatible: numbers(&picked.compatible),
            kind: selection.kind(),
            unit: selection.unit(),
            event: selection.event(),
            range: [range.start, end],
            explicit: pick.range.is_some(),
            samples: costs.samples(),
            marks: costs.marks(),
            weight: costs.total(),
            filter: selection.filtered().then(|| Filter {
                focus: pick.focus,
                ignore: pick.ignore,
                samples: costs.unfiltered().samples,
                weight: costs.unfiltered().weight,
            }),
            skip: (!pick.skip.is_empty()).then(|| Skipped {
                frames: pick.skip,
                functions: selection.skipped_functions(),
                weight: costs.skipped(),
            }),
            during: picked.during.as_ref().map(|narrowed| During {
                name: pick.during.unwrap_or_default(),
                file: pick.spans.map(|source| source.path),
                anchor_ns: pick
                    .spans
                    .map(|source| [source.anchor.there_ns, source.anchor.here_ns]),
                tracks: narrowed.tracks.clone(),
                occurrences: narrowed.found,
                chosen: narrowed.chosen,
                numbers: pick.choice.numbers.clone(),
                longer_ns: pick.choice.longer,
                label: pick.choice.label.clone(),
                slowest: pick.choice.slowest,
                other_thread: narrowed.other_thread,
            }),
            windows: selection.narrowed().then(|| {
                let coverage = selection.coverage_with_totals(Some(costs.unfiltered()));
                // occurrences, where the windows came from
                // them; else the windows that the range left out.
                let outside = picked
                    .during
                    .as_ref()
                    .map_or(coverage.outside, |narrowed| narrowed.outside);
                Windows {
                    count: coverage.windows,
                    time_ns: coverage.ticks,
                    sampled: coverage.sampled,
                    empty: coverage.empty,
                    unrecorded: coverage.unrecorded,
                    outside,
                    samples: coverage.samples,
                    weight: coverage.weight,
                    ranges_ns: selection
                        .windows()
                        .iter()
                        .map(|w| [w.start, w.end])
                        .collect(),
                }
            }),
            default: picked.default,
        }
    }
}
