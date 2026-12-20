//! Answers as plain values that can be printed. Every command of the
//! command line is one of these, and its text and its JSON are two
//! renderings of the same value. Rules are in docs/spec/cli.md.
//!
//! The values serialize to the JSON form as they are: field order is
//! the order of the members, numbers are integers, names are raw.

use crate::spans::{Choice, occurrences};
use crate::{
    Callers, Cost, Costs, Kind, Profile, SelectError, Selection, Sort, Symbol, SymbolId, Track,
    TrackId, Unit,
};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::num::NonZeroUsize;
use std::ops::Range;

/// JSON-OUT-2: grows when a member is removed, renamed or changes
/// meaning.
pub const SCHEMA: u32 = 1;

// ---- choosing tracks and range ----

/// Which tracks a question is about, as a user names them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Tracks {
    /// PICK-2
    #[default]
    Default,
    /// PICK-3
    All,
    /// PICK-4: numbers from 1.
    Numbers(Vec<usize>),
}

/// What a user asks to look at.
#[derive(Clone, Debug, Default)]
pub struct Pick<'a> {
    pub tracks: Tracks,
    /// PICK-6: bounds on the recording clock. Either may be open.
    pub range: Option<(Option<u64>, Option<u64>)>,
    pub focus: Option<&'a str>,
    pub ignore: Option<&'a str>,
    /// PICK-10: only while a span of this name was open.
    pub during: Option<&'a str>,
    /// PICK-12: which of its occurrences.
    pub choice: Choice,
    /// PICK-13: the spans are those of another recording.
    pub spans: Option<Elsewhere<'a>>,
}

/// PICK-13: another recording of the same run, and one instant that
/// both recorded.
#[derive(Clone, Copy, Debug)]
pub struct Elsewhere<'a> {
    pub profile: &'a Profile,
    pub path: &'a str,
    /// the instant in nanoseconds as each recording writes its clock:
    /// first on the clock of the spans, then on the clock of the
    /// recording that is asked.
    pub anchor: (u64, u64),
}

/// PICK-9: what of a selection lies on the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockFor {
    Range,
    Span,
}

impl ClockFor {
    /// A range is what was asked for when both were.
    fn of(pick: &Pick<'_>) -> Self {
        if pick.range.is_some() {
            Self::Range
        } else {
            Self::Span
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Range => "range",
            Self::Span => "span",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickError {
    /// PICK-10: no span of this name is open anywhere.
    NoSpan {
        name: String,
    },
    /// PICK-12: the choice keeps none of this many occurrences.
    NoOccurrence {
        name: String,
        found: usize,
    },
    /// PICK-12: a number was asked for that no occurrence has.
    NoSuchOccurrence {
        name: String,
        number: usize,
        found: usize,
    },
    /// PICK-1
    Track {
        number: usize,
        count: usize,
    },
    /// PICK-8, PICK-9: a range or a span was asked of weights without
    /// timestamps. `track` is the track's number, when one was chosen.
    NoClock {
        needs: ClockFor,
        track: Option<usize>,
    },
    /// PICK-7
    Outside {
        duration: u64,
    },
    Select(SelectError),
}

impl PickError {
    /// PICK-13: whether the error is about the spans, which may be of
    /// another recording than the one that is asked.
    pub fn about_spans(&self) -> bool {
        matches!(
            self,
            Self::NoSpan { .. } | Self::NoOccurrence { .. } | Self::NoSuchOccurrence { .. }
        )
    }
}

impl fmt::Display for PickError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Track { number, count } => write!(f, "track {number} is not in 1..={count}"),
            Self::NoSpan { name } => write!(
                f,
                "no span is named {name:?}. The spans command lists the names"
            ),
            Self::NoOccurrence { name, found } => write!(
                f,
                "none of the {found} occurrences of {name:?} is chosen. The spans command lists them"
            ),
            Self::NoSuchOccurrence {
                name,
                number,
                found,
            } => write!(
                f,
                "no occurrence of {name:?} has the number {number}: there are {found}. \
                 The spans command lists them"
            ),
            Self::NoClock {
                needs,
                track: Some(track),
            } => write!(
                f,
                "a {} needs a clock. Track {track} holds weights without timestamps",
                needs.noun()
            ),
            Self::NoClock { needs, track: None } => write!(
                f,
                "a {} needs a clock. No track of this recording has timestamps",
                needs.noun()
            ),
            Self::Outside { duration } => {
                write!(f, "the range is outside the recording (0..{duration} ns)")
            }
            Self::Select(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PickError {}

/// A selection and how it came about.
#[derive(Clone, Debug)]
pub struct Picked<'p> {
    pub selection: Selection<'p>,
    /// PICK-5: tracks that were not selected and measure the same.
    pub compatible: Vec<TrackId>,
    /// the selection is PICK-2's own choice.
    pub default: bool,
    /// PICK-10: the occurrences that the selection was narrowed to.
    pub during: Option<Narrowed>,
}

/// PICK-10 to PICK-13: where the windows of a selection came from.
#[derive(Clone, Debug)]
pub struct Narrowed {
    /// the numbers of the tracks whose occurrences were used, in the
    /// recording that has the spans.
    pub tracks: Vec<usize>,
    /// how many occurrences those tracks hold.
    pub found: usize,
    /// how many of them the choice kept.
    pub chosen: usize,
    /// how many of the chosen do not reach into the selection: they
    /// lie outside its range (PICK-10), or end before its clock begins
    /// (PICK-13).
    pub outside: usize,
    /// the chosen that are on the clock of the selection, in order of
    /// start. one that ends before the clock begins is not among them.
    pub on_clock: Vec<PlacedOccurrence>,
}

/// One occurrence on the clock of the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedOccurrence {
    pub number: usize,
    /// the number of its track, in the recording that has the spans.
    pub track: usize,
    pub range: Range<u64>,
    pub label: Option<Box<str>>,
}

/// Whether two tracks state the same thread.
fn same_thread(a: &Track, b: &Track) -> bool {
    let (a, b) = (a.thread(), b.thread());
    a.tid.is_some() && a.tid == b.tid && a.pid == b.pid
}

/// PICK-2, PICK-9: the track to look at when none is named.
pub fn default_track(profile: &Profile, clocked: bool) -> Option<TrackId> {
    let usable = |id: &TrackId| !clocked || profile.track(*id).kind() != Kind::Aggregate;
    profile.preferred().filter(usable).or_else(|| {
        profile
            .track_ids()
            .filter(usable)
            .max_by_key(|&id| busiest(profile, id))
    })
}

/// PICK-2: the order in which a track is chosen when none is named:
/// the most samples, then the most marks, then the lowest number.
fn busiest(profile: &Profile, id: TrackId) -> (usize, usize, Reverse<TrackId>) {
    let track = profile.track(id);
    (track.samples().len(), track.marks().len(), Reverse(id))
}

/// PICK-10: the tracks that have a span of this name, in the order of
/// the recording.
fn span_tracks(profile: &Profile, name: &str) -> Result<Vec<TrackId>, PickError> {
    let named = |span: &crate::Span| *profile.symbol(span.symbol).name == *name;
    let tracks: Vec<TrackId> = profile
        .track_ids()
        .filter(|&id| profile.track(id).spans().iter().any(named))
        .collect();
    if tracks.is_empty() {
        return Err(PickError::NoSpan { name: name.into() });
    }
    Ok(tracks)
}

/// PICK-11 to PICK-13: narrow a selection to the chosen occurrences of
/// the span `name`, which the tracks `span_tracks` have in the recording
/// of the spans (`pick.spans`, or the selection's own).
fn narrow<'p>(
    selection: Selection<'p>,
    pick: &Pick<'_>,
    name: &str,
    span_tracks: Vec<TrackId>,
) -> Result<(Selection<'p>, Narrowed), PickError> {
    let profile = selection.profile();
    let source = pick.spans.map_or(profile, |elsewhere| elsewhere.profile);
    // PICK-11: when a selected track is on a thread that has the span,
    // only that thread's occurrences count.
    let near: Vec<TrackId> = span_tracks
        .iter()
        .copied()
        .filter(|&span_track| {
            let span_track = source.track(span_track);
            selection
                .tracks()
                .any(|track| same_thread(track, span_track))
        })
        .collect();
    let used = if near.is_empty() { span_tracks } else { near };
    let found = occurrences(source, &used, name);
    let found_count = found.len();
    // PICK-12: a number that nothing has is a mistake, not a choice
    // that keeps less.
    let numbers = pick.choice.numbers.iter().flatten();
    if let Some(&number) = numbers.clone().find(|&&number| number > found_count) {
        return Err(PickError::NoSuchOccurrence {
            name: name.into(),
            number,
            found: found_count,
        });
    }
    let chosen = pick.choice.of(source, found);
    if chosen.is_empty() {
        return Err(PickError::NoOccurrence {
            name: name.into(),
            found: found_count,
        });
    }
    // PICK-13: a tick of the spans, plus this, is a tick of the
    // selection. both clocks count from their first tick.
    let shift = pick.spans.map_or(0, |elsewhere| {
        let (there, here) = elsewhere.anchor;
        (source.origin() - i128::from(there)) + (i128::from(here) - profile.origin())
    });
    let moved = |tick: u64| u64::try_from((i128::from(tick) + shift).max(0)).unwrap_or(u64::MAX);
    let on_clock: Vec<PlacedOccurrence> = chosen
        .iter()
        .map(|occurrence| PlacedOccurrence {
            number: occurrence.number,
            track: occurrence.track.index() + 1,
            range: moved(occurrence.range.start)..moved(occurrence.range.end),
            label: occurrence.label.map(|label| source.label(label).into()),
        })
        .filter(|placed| !placed.range.is_empty())
        .collect();
    // PICK-10: occurrences are counted one by one, also where two of
    // them would be one window.
    let reaches = |placed: &&PlacedOccurrence| {
        let windows = selection.windows();
        let next = windows.partition_point(|window| window.end <= placed.range.start);
        windows
            .get(next)
            .is_some_and(|window| window.start < placed.range.end)
    };
    let inside = on_clock.iter().filter(reaches).count();
    let windows: Vec<_> = on_clock.iter().map(|placed| placed.range.clone()).collect();
    let selection = selection.within(&windows).map_err(PickError::Select)?;
    let narrowed = Narrowed {
        tracks: used.iter().map(|id| id.index() + 1).collect(),
        found: found_count,
        chosen: chosen.len(),
        outside: chosen.len() - inside,
        on_clock,
    };
    Ok((selection, narrowed))
}

/// PICK-1 to PICK-13
pub fn pick<'p>(profile: &'p Profile, pick: &Pick<'_>) -> Result<Picked<'p>, PickError> {
    let count = profile.tracks().len();
    let clocked = pick.range.is_some() || pick.during.is_some();
    let all: Vec<TrackId> = profile.track_ids().collect();
    // PICK-13: the recording that has the spans.
    let source = pick.spans.map_or(profile, |elsewhere| elsewhere.profile);
    let span_tracks = match pick.during {
        Some(name) => span_tracks(source, name)?,
        None => Vec::new(),
    };
    let mut tracks = Vec::new();
    match &pick.tracks {
        Tracks::Numbers(numbers) => {
            for &number in numbers {
                if !(1..=count).contains(&number) {
                    return Err(PickError::Track { number, count });
                }
                if !tracks.contains(&all[number - 1]) {
                    tracks.push(all[number - 1]);
                }
            }
        }
        Tracks::Default | Tracks::All => {
            // PICK-11: the samples of the thread that the spans are on.
            let sampled = |id: &TrackId| {
                let track = profile.track(*id);
                track.kind() == Kind::Points
                    && span_tracks
                        .iter()
                        .any(|&span_track| same_thread(track, source.track(span_track)))
            };
            let near = profile.preferred().filter(sampled).or_else(|| {
                profile
                    .track_ids()
                    .filter(sampled)
                    .max_by_key(|&id| busiest(profile, id))
            });
            let head =
                near.or_else(|| default_track(profile, clocked))
                    .ok_or(PickError::NoClock {
                        needs: ClockFor::of(pick),
                        track: None,
                    })?;
            tracks.push(head);
        }
    }
    let Some(&head) = tracks.first() else {
        return Err(PickError::Select(SelectError::NoTracks));
    };
    let same = |id: &TrackId| profile.track(*id).compatible(profile.track(head));
    if pick.tracks == Tracks::All {
        tracks = all.iter().copied().filter(same).collect();
    }
    if clocked && profile.track(head).kind() == Kind::Aggregate {
        return Err(PickError::NoClock {
            needs: ClockFor::of(pick),
            track: Some(head.index() + 1),
        });
    }
    let range = match pick.range {
        None => None,
        Some((start, end)) => {
            let (start, end) = (start.unwrap_or(0), end.unwrap_or(u64::MAX));
            if start >= end {
                return Err(PickError::Outside {
                    duration: profile.duration(),
                });
            }
            Some(start..end)
        }
    };
    let mut selection = Selection::new(profile, &tracks, range).map_err(|error| match error {
        SelectError::Outside { end } => PickError::Outside { duration: end },
        other => PickError::Select(other),
    })?;
    let mut during = None;
    if let Some(name) = pick.during {
        let (windowed, narrowed) = narrow(selection, pick, name, span_tracks)?;
        selection = windowed;
        during = Some(narrowed);
    }
    if let Some(text) = pick.focus {
        selection = selection.focus(|symbol| symbol.name.contains(text));
    }
    if let Some(text) = pick.ignore {
        selection = selection.ignore(|symbol| symbol.name.contains(text));
    }
    let compatible = all
        .iter()
        .copied()
        .filter(|id| same(id) && !tracks.contains(id))
        .collect();
    Ok(Picked {
        selection,
        compatible,
        default: pick.tracks == Tracks::Default,
        during,
    })
}

// ---- the recording ----

/// JSON-OUT-3
#[derive(Clone, Debug, Serialize)]
pub struct Recording<'a> {
    pub path: &'a str,
    pub format: &'a str,
    pub origin_ns: String,
    pub duration_ns: u64,
    pub functions: usize,
    pub tracks: Vec<TrackRow<'a>>,
    pub preferred: Option<usize>,
    pub notes: &'a [String],
}

#[derive(Clone, Debug, Serialize)]
pub struct TrackRow<'a> {
    pub number: usize,
    pub name: &'a str,
    pub kind: Kind,
    pub unit: Unit,
    pub event: Option<&'a str>,
    pub process: Option<&'a str>,
    pub pid: Option<u64>,
    pub tid: Option<u64>,
    pub samples: usize,
    pub marks: usize,
    pub weight: u64,
    pub extent_ns: Option<[u64; 2]>,
    pub cpu: Option<CpuRow>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct CpuRow {
    pub attributed_ns: u64,
    pub raw_ns: u64,
    pub missing: usize,
}

impl<'a> Recording<'a> {
    pub fn of(profile: &'a Profile, path: &'a str) -> Self {
        let clocked = |track: &Track| track.kind() != Kind::Aggregate;
        Self {
            path,
            format: profile.format(),
            origin_ns: profile.origin().to_string(),
            duration_ns: if profile.tracks().iter().any(clocked) {
                profile.duration()
            } else {
                0
            },
            functions: profile.symbols().len(),
            tracks: profile
                .tracks()
                .iter()
                .enumerate()
                .map(|(i, track)| {
                    let thread = track.thread();
                    let extent = track.extent();
                    TrackRow {
                        number: i + 1,
                        name: track.name(),
                        kind: track.kind(),
                        unit: track.unit(),
                        event: track.event(),
                        process: Some(&*thread.process).filter(|name| !name.is_empty()),
                        pid: thread.pid,
                        tid: thread.tid,
                        samples: track.samples().len(),
                        marks: track.marks().len(),
                        weight: track.total(),
                        extent_ns: clocked(track).then_some([extent.start, extent.end]),
                        cpu: track.cpu().map(|cpu| CpuRow {
                            attributed_ns: cpu.attributed_ns(),
                            raw_ns: cpu.raw_ns,
                            missing: cpu.missing,
                        }),
                    }
                })
                .collect(),
            preferred: profile.preferred().map(|id| id.index() + 1),
            notes: profile.notes(),
        }
    }
}

// ---- the selection ----

/// JSON-OUT-4
#[derive(Clone, Debug, Serialize)]
pub struct Selected<'a> {
    pub tracks: Vec<usize>,
    pub compatible: Vec<usize>,
    pub kind: Kind,
    pub unit: Unit,
    pub event: Option<&'a str>,
    pub range: [u64; 2],
    pub explicit: bool,
    pub samples: usize,
    pub marks: usize,
    pub weight: u64,
    pub filter: Option<Filter<'a>>,
    /// JSON-OUT-13
    pub during: Option<During<'a>>,
    /// JSON-OUT-13
    pub windows: Option<Windows>,
    /// PICK-5: whether the tracks were chosen for the user.
    #[serde(skip)]
    pub default: bool,
}

/// JSON-OUT-13: the span that narrowed the selection and the choice
/// among its occurrences.
#[derive(Clone, Debug, Serialize)]
pub struct During<'a> {
    pub name: &'a str,
    /// PICK-13: the recording that has the spans, when it is another,
    /// and the instant that lines the two up.
    pub file: Option<&'a str>,
    pub anchor_ns: Option<[u64; 2]>,
    pub tracks: Vec<usize>,
    pub occurrences: usize,
    pub chosen: usize,
    pub numbers: Option<Vec<usize>>,
    pub longer_ns: Option<u64>,
    pub label: Option<String>,
    pub slowest: Option<usize>,
}

/// JSON-OUT-13, COVER-1 to COVER-4: the windows of a narrowed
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

impl<'a> Selected<'a> {
    pub fn of(picked: &Picked<'a>, pick: &Pick<'a>, costs: &Costs) -> Self {
        let selection = &picked.selection;
        let numbers = |ids: &[TrackId]| ids.iter().map(|id| id.index() + 1).collect();
        let range = selection.range();
        // several tracks without a clock have no common range.
        let end = if range.end == u64::MAX {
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
            during: picked.during.as_ref().map(|narrowed| During {
                name: pick.during.unwrap_or_default(),
                file: pick.spans.map(|elsewhere| elsewhere.path),
                anchor_ns: pick
                    .spans
                    .map(|elsewhere| [elsewhere.anchor.0, elsewhere.anchor.1]),
                tracks: narrowed.tracks.clone(),
                occurrences: narrowed.found,
                chosen: narrowed.chosen,
                numbers: pick.choice.numbers.clone(),
                longer_ns: pick.choice.longer,
                label: pick.choice.label.clone(),
                slowest: pick.choice.slowest,
            }),
            windows: selection.narrowed().then(|| {
                let coverage = selection.coverage();
                // PICK-10: occurrences, where the windows came from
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

/// CMD-9: how many rows an answer may list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowLimit(Option<NonZeroUsize>);

impl RowLimit {
    pub const NONE: Self = Self(None);

    /// At most `rows` rows. 0 is no limit, as `--limit 0` says it.
    pub fn new(rows: usize) -> Self {
        Self(NonZeroUsize::new(rows))
    }

    /// The number of rows to keep of any number there are.
    pub fn rows(self) -> usize {
        self.0.map_or(usize::MAX, NonZeroUsize::get)
    }

    fn reached(self, rows: usize) -> bool {
        rows >= self.rows()
    }
}

// ---- spans ----

/// TEXT-17: one name of a span and its occurrences together.
#[derive(Clone, Debug, Serialize)]
pub struct SpanName<'a> {
    pub name: &'a str,
    pub tracks: Vec<usize>,
    pub occurrences: usize,
    pub time_ns: u64,
    pub shortest_ns: u64,
    pub longest_ns: u64,
}

/// TEXT-17
#[derive(Clone, Debug, Serialize)]
pub struct SpanNames<'a> {
    pub names: Vec<SpanName<'a>>,
    pub total: usize,
}

/// TEXT-17: the names of the spans of the recording, the one with the
/// most time first.
pub fn span_names(profile: &Profile, limit: RowLimit) -> SpanNames<'_> {
    let mut names: Vec<SpanName<'_>> = crate::spans::names(profile)
        .into_iter()
        .map(|summary| SpanName {
            name: summary.name,
            tracks: summary.tracks.iter().map(|id| id.index() + 1).collect(),
            occurrences: summary.occurrences,
            time_ns: summary.ticks,
            shortest_ns: summary.shortest,
            longest_ns: summary.longest,
        })
        .collect();
    names.sort_by(|a, b| (Reverse(a.time_ns), a.name).cmp(&(Reverse(b.time_ns), b.name)));
    let total = names.len();
    names.truncate(limit.rows());
    SpanNames { names, total }
}

/// TEXT-18: one occurrence and what the selected tracks hold of it.
#[derive(Clone, Debug, Serialize)]
pub struct SpanRow {
    pub number: usize,
    pub track: usize,
    pub range_ns: [u64; 2],
    pub label: Option<Box<str>>,
    pub samples: usize,
    pub weight: u64,
}

/// TEXT-18
#[derive(Clone, Debug, Serialize)]
pub struct SpanRows {
    pub rows: Vec<SpanRow>,
    pub total: usize,
}

/// TEXT-18: the occurrences that a selection was narrowed to, with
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
            let (samples, weight) = if kept.is_empty() {
                (0, 0)
            } else {
                selection.held(&kept)
            };
            SpanRow {
                number: occurrence.number,
                track: occurrence.track,
                range_ns: [range.start, range.end],
                label: occurrence.label.clone(),
                samples,
                weight,
            }
        })
        .collect();
    SpanRows {
        rows,
        total: listed.len(),
    }
}

// ---- functions ----

/// JSON-OUT-5
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Function<'a> {
    pub name: &'a str,
    pub module: &'a str,
    pub file: &'a str,
    pub line: u32,
}

impl<'a> From<&'a Symbol> for Function<'a> {
    fn from(symbol: &'a Symbol) -> Self {
        Self {
            name: &symbol.name,
            module: &symbol.module,
            file: &symbol.file,
            line: symbol.line,
        }
    }
}

/// JSON-OUT-6
#[derive(Clone, Debug, Serialize)]
pub struct Functions<'a> {
    pub sort: Sort,
    /// how many functions qualify, shown or not.
    pub count: usize,
    pub rows: Vec<FunctionRow<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FunctionRow<'a> {
    #[serde(flatten)]
    pub function: Function<'a>,
    pub own: u64,
    pub total: u64,
}

/// TEXT-10: the functions of a selection in some order. `own_only`
/// leaves out functions that only call others.
pub fn functions<'a>(
    profile: &'a Profile,
    costs: &Costs,
    sort: Sort,
    own_only: bool,
    limit: RowLimit,
) -> Functions<'a> {
    let sorted;
    let ids: &[SymbolId] = match (sort, own_only) {
        (Sort::Own, true) => costs.hot(),
        (Sort::Own, false) => costs.functions(),
        (_, _) => {
            sorted = costs.functions_by(profile, sort);
            &sorted
        }
    };
    let qualifies = |id: &&SymbolId| !own_only || costs.function(**id).own != 0;
    Functions {
        sort,
        count: ids.iter().filter(qualifies).count(),
        rows: ids
            .iter()
            .filter(qualifies)
            .take(limit.rows())
            .map(|&id| {
                let cost = costs.function(id);
                FunctionRow {
                    function: profile.symbol(id).into(),
                    own: cost.own,
                    total: cost.total,
                }
            })
            .collect(),
    }
}

// ---- trees ----

/// How far a tree is printed (CMD-9).
#[derive(Clone, Copy, Debug)]
pub struct Cut {
    /// rows below this weight are left out.
    pub min_weight: u64,
    /// levels, counted from 1.
    pub depth: usize,
    /// rows in all.
    pub limit: RowLimit,
}

impl Cut {
    fn full(&self, rows: usize) -> bool {
        self.limit.reached(rows)
    }
}

/// Children of a row that are not listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Omitted {
    pub count: usize,
    pub weight: u64,
}

impl Omitted {
    fn add(&mut self, weight: u64) {
        self.count += 1;
        self.weight += weight;
    }
}

/// JSON-OUT-7
#[derive(Clone, Debug, Serialize)]
pub struct Tree<'a> {
    pub min_weight: u64,
    pub depth: usize,
    /// how many paths have a cost.
    pub count: usize,
    /// root frames that are not listed.
    pub omitted: Omitted,
    pub rows: Vec<TreeRow<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TreeRow<'a> {
    #[serde(flatten)]
    pub function: Function<'a>,
    pub depth: usize,
    pub own: u64,
    pub total: u64,
    pub omitted: Omitted,
}

/// TEXT-12: the call tree in depth-first order, heaviest child first.
pub fn tree<'a>(profile: &'a Profile, costs: &Costs, cut: Cut) -> Tree<'a> {
    let mut tree = Tree {
        min_weight: cut.min_weight,
        depth: cut.depth,
        count: costs.path_count(),
        omitted: Omitted::default(),
        rows: Vec::new(),
    };
    // each entry: a listed path, its row, and its next child to visit.
    let mut walk = vec![(crate::PathId::ROOT, None::<usize>, 0)];
    while let Some(&mut (path, row, ref mut next)) = walk.last_mut() {
        let Some(&child) = costs.children(path).get(*next) else {
            walk.pop();
            continue;
        };
        *next += 1;
        let cost = costs.path(child);
        let depth = walk.len() - 1;
        if cost.total < cut.min_weight || depth >= cut.depth || cut.full(tree.rows.len()) {
            match row {
                Some(row) => tree.rows[row].omitted.add(cost.total),
                None => tree.omitted.add(cost.total),
            }
            continue;
        }
        let symbol = profile.leaf(child).expect("not the root");
        walk.push((child, Some(tree.rows.len()), 0));
        tree.rows.push(TreeRow {
            function: profile.symbol(symbol).into(),
            depth,
            own: cost.own,
            total: cost.total,
            omitted: Omitted::default(),
        });
    }
    tree
}

/// JSON-OUT-8
#[derive(Clone, Debug, Serialize)]
pub struct CallerRows<'a> {
    pub min_weight: u64,
    pub depth: usize,
    /// starting functions that are not listed.
    pub omitted: Omitted,
    pub rows: Vec<CallerRow<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CallerRow<'a> {
    #[serde(flatten)]
    pub function: Function<'a>,
    pub depth: usize,
    pub weight: u64,
    pub omitted: Omitted,
}

/// TEXT-13: functions with a cost of their own and, under each, the
/// chains of callers. `starts` says which functions may start a chain
/// (CMD-10).
pub fn callers<'a>(
    profile: &'a Profile,
    costs: &Costs,
    starts: impl Fn(&Symbol) -> bool,
    cut: Cut,
) -> CallerRows<'a> {
    let mut out = CallerRows {
        min_weight: cut.min_weight,
        depth: cut.depth,
        omitted: Omitted::default(),
        rows: Vec::new(),
    };
    let (mut callers, mut roots) = Callers::new(profile, costs);
    roots.retain(|row| starts(profile.symbol(row.symbol)));
    // each entry: sibling rows, the row they sit under, the next one.
    let mut walk = vec![(roots, None::<usize>, 0)];
    while let Some(&mut (ref siblings, parent, ref mut next)) = walk.last_mut() {
        let Some(row) = siblings.get(*next).cloned() else {
            walk.pop();
            continue;
        };
        *next += 1;
        if row.weight < cut.min_weight || row.depth >= cut.depth || cut.full(out.rows.len()) {
            match parent {
                Some(parent) => out.rows[parent].omitted.add(row.weight),
                None => out.omitted.add(row.weight),
            }
            continue;
        }
        let index = out.rows.len();
        out.rows.push(CallerRow {
            function: profile.symbol(row.symbol).into(),
            depth: row.depth,
            weight: row.weight,
            omitted: Omitted::default(),
        });
        if row.expandable {
            let further = callers.expand(profile, costs, &row);
            walk.push((further, Some(index), 0));
        }
    }
    out
}

/// What `top --by` adds functions up by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    Module,
    File,
}

/// JSON-OUT-12
#[derive(Clone, Debug, Serialize)]
pub struct Groups<'a> {
    pub by: GroupBy,
    pub sort: Sort,
    /// how many groups have a cost, shown or not.
    pub count: usize,
    pub rows: Vec<GroupRow<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct GroupRow<'a> {
    /// empty for functions whose module or file is not known.
    pub name: &'a str,
    /// how many of its functions have a cost.
    pub functions: usize,
    pub own: u64,
    pub total: u64,
}

/// TEXT-16: the functions of a selection added up by module or by
/// file. A group's total counts a stack once, however many of the
/// group's functions are on it (COST-10).
pub fn groups<'a>(
    profile: &'a Profile,
    costs: &Costs,
    by: GroupBy,
    sort: Sort,
    limit: RowLimit,
) -> Groups<'a> {
    let key = |symbol: &'a Symbol| -> &'a str {
        match by {
            GroupBy::Module => &symbol.module,
            GroupBy::File => &symbol.file,
        }
    };
    let mut names: Vec<&str> = Vec::new();
    let mut numbers: HashMap<&str, u32> = HashMap::new();
    let group_of: Vec<u32> = profile
        .symbols()
        .iter()
        .map(|symbol| {
            *numbers.entry(key(symbol)).or_insert_with(|| {
                names.push(key(symbol));
                u32::try_from(names.len() - 1).expect("the symbol limit fits u32")
            })
        })
        .collect();
    let grouped = costs.by_group(profile, &group_of, names.len());
    let mut functions = vec![0usize; names.len()];
    for function in costs.functions() {
        functions[group_of[function.index()] as usize] += 1;
    }
    let mut rows: Vec<_> = (0..names.len())
        .filter(|&group| grouped[group].total != 0)
        .map(|group| GroupRow {
            name: names[group],
            functions: functions[group],
            own: grouped[group].own,
            total: grouped[group].total,
        })
        .collect();
    match sort {
        Sort::Own => rows.sort_unstable_by_key(|r| (Reverse(r.own), Reverse(r.total), r.name)),
        Sort::Total => rows.sort_unstable_by_key(|r| (Reverse(r.total), Reverse(r.own), r.name)),
        Sort::Name => rows.sort_unstable_by_key(|r| r.name),
    }
    let count = rows.len();
    rows.truncate(limit.rows());
    Groups {
        by,
        sort,
        count,
        rows,
    }
}

/// JSON-OUT-11
#[derive(Clone, Debug, Serialize)]
pub struct Stacks<'a> {
    /// how many call paths have a cost of their own.
    pub count: usize,
    pub rows: Vec<StackRow<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StackRow<'a> {
    pub own: u64,
    /// from the leaf outward.
    pub frames: Vec<Function<'a>>,
    /// frames further out that are not listed.
    pub omitted: usize,
}

/// TEXT-15: the call paths with the largest own cost, heaviest first,
/// each as at most `depth` frames from the leaf outward. A `limit` of
/// 0 is none.
pub fn stacks<'a>(
    profile: &'a Profile,
    costs: &Costs,
    limit: RowLimit,
    depth: usize,
) -> Stacks<'a> {
    let mut leaves: Vec<_> = costs.leaves().collect();
    let order = |path: &crate::PathId| (Reverse(costs.path(*path).own), *path);
    let count = leaves.len();
    if limit.rows() < count {
        // only the rows that are shown need to be in order.
        leaves.select_nth_unstable_by_key(limit.rows(), order);
        leaves.truncate(limit.rows());
    }
    leaves.sort_unstable_by_key(order);
    Stacks {
        count,
        rows: leaves
            .into_iter()
            .map(|path| StackRow {
                own: costs.path(path).own,
                frames: profile
                    .callers(path)
                    .take(depth)
                    .map(|symbol| profile.symbol(symbol).into())
                    .collect(),
                omitted: usize::from(profile.depth(path)).saturating_sub(depth),
            })
            .collect(),
    }
}

/// TEXT-14: the selection as folded stacks, one line per call path
/// with an own cost, in path order.
pub fn folded(profile: &Profile, costs: &Costs, out: &mut impl io::Write) -> io::Result<()> {
    let mut frames = Vec::new();
    let mut line = String::new();
    for path in profile.path_ids() {
        let own = costs.path(path).own;
        if own == 0 {
            continue;
        }
        frames.clear();
        frames.extend(profile.callers(path));
        line.clear();
        for (i, &symbol) in frames.iter().rev().enumerate() {
            if i != 0 {
                line.push(';');
            }
            // a frame must not split the line where the format does.
            let mut words = profile.symbol(symbol).name.split_whitespace();
            line.extend(words.next().map(|word| word.replace(';', ":")));
            for word in words {
                line.push(' ');
                line.push_str(&word.replace(';', ":"));
            }
        }
        writeln!(out, "{line} {own}")?;
    }
    Ok(())
}

// ---- comparison ----

/// DIFF-6: what orders the rows of a comparison.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffSort {
    /// by the change in share of the selection.
    #[default]
    Share,
    /// by the change in weight.
    Weight,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffError {
    /// DIFF-2
    Units { before: Unit, after: Unit },
    /// DIFF-2
    Events { before: String, after: String },
    /// DIFF-4: no function of the first selection is in this module.
    NoModule(String),
    /// DIFF-7
    Empty,
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Units { before, after } => write!(
                f,
                "the selections measure different things: {before} before, {after} after"
            ),
            Self::Events { before, after } => write!(
                f,
                "the selections count different events: {before} before, {after} after"
            ),
            Self::NoModule(module) => write!(f, "no function is in module {module}"),
            Self::Empty => f.write_str("one selection holds no samples"),
        }
    }
}

impl std::error::Error for DiffError {}

/// DIFF-9
#[derive(Clone, Debug, Serialize)]
pub struct Diff<'a> {
    pub sort: DiffSort,
    pub aliases: &'a [(String, String)],
    /// functions that changed in the measure of `sort`, shown or not.
    pub changed: usize,
    pub unchanged: usize,
    pub rows: Vec<DiffRow<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Changed,
    /// no cost at all before.
    New,
    /// no cost at all after.
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DiffRow<'a> {
    pub name: &'a str,
    pub module: &'a str,
    pub before: Cost,
    pub after: Cost,
    pub status: Status,
}

/// One side of a comparison.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub profile: &'a Profile,
    pub selection: &'a Selection<'a>,
    pub costs: &'a Costs,
}

/// DIFF-5: how much the share of `a` in `whole_a` differs from that of
/// `b` in `whole_b`, as a numerator over `whole_a * whole_b`, and
/// whether it grew.
pub fn share_change(b: u64, whole_b: u64, a: u64, whole_a: u64) -> (bool, u128) {
    let left = u128::from(b) * u128::from(whole_a);
    let right = u128::from(a) * u128::from(whole_b);
    (right > left, left.abs_diff(right))
}

/// DIFF-1 to DIFF-7.
pub fn diff<'a>(
    before: Side<'a>,
    after: Side<'a>,
    aliases: &'a [(String, String)],
    sort: DiffSort,
    limit: RowLimit,
) -> Result<Diff<'a>, DiffError> {
    let (units, events) = (
        (before.selection.unit(), after.selection.unit()),
        (before.selection.event(), after.selection.event()),
    );
    if units.0 != units.1 {
        return Err(DiffError::Units {
            before: units.0,
            after: units.1,
        });
    }
    if let (Some(b), Some(a)) = events
        && b != a
    {
        return Err(DiffError::Events {
            before: b.to_owned(),
            after: a.to_owned(),
        });
    }
    let (whole_b, whole_a) = (before.costs.total(), after.costs.total());
    if sort == DiffSort::Share && (whole_b == 0 || whole_a == 0) {
        return Err(DiffError::Empty);
    }
    // DIFF-3: a function is a name and a module.
    let mut keys = HashMap::<(&str, &str), u32>::new();
    let mut names = Vec::<(&str, &str)>::new();
    let mut group = |side: Side<'a>, rename: &dyn Fn(&'a str) -> &'a str| {
        let mut group_of = vec![u32::MAX; side.profile.symbols().len()];
        for &id in side.costs.functions() {
            let symbol = side.profile.symbol(id);
            let key = (&*symbol.name, rename(&symbol.module));
            group_of[id.index()] = *keys.entry(key).or_insert_with(|| {
                names.push(key);
                u32::try_from(names.len() - 1).expect("fewer functions than the symbol limit")
            });
        }
        group_of
    };
    // DIFF-4
    let mut used = vec![false; aliases.len()];
    let groups_b = {
        let used = std::cell::RefCell::new(&mut used);
        group(
            before,
            &|module| match aliases.iter().position(|(old, _)| old == module) {
                Some(i) => {
                    used.borrow_mut()[i] = true;
                    &aliases[i].1
                }
                None => module,
            },
        )
    };
    if let Some(i) = used.iter().position(|used| !used) {
        return Err(DiffError::NoModule(aliases[i].0.clone()));
    }
    let groups_a = group(after, &|module| module);
    let costs_b = before
        .costs
        .by_group(before.profile, &groups_b, names.len());
    let costs_a = after.costs.by_group(after.profile, &groups_a, names.len());
    // DIFF-5, DIFF-6
    let mut rows: Vec<(u128, DiffRow<'a>)> = Vec::new();
    for (i, &(name, module)) in names.iter().enumerate() {
        let (b, a) = (costs_b[i], costs_a[i]);
        let size = match sort {
            DiffSort::Share => share_change(b.own, whole_b, a.own, whole_a).1,
            DiffSort::Weight => u128::from(b.own.abs_diff(a.own)),
        };
        if size == 0 {
            continue;
        }
        let status = if b.total == 0 {
            Status::New
        } else if a.total == 0 {
            Status::Gone
        } else {
            Status::Changed
        };
        rows.push((
            size,
            DiffRow {
                name,
                module,
                before: b,
                after: a,
                status,
            },
        ));
    }
    rows.sort_unstable_by_key(|&(size, row)| (Reverse(size), row.name, row.module));
    let changed = rows.len();
    Ok(Diff {
        sort,
        aliases,
        changed,
        unchanged: names.len() - changed,
        rows: rows
            .into_iter()
            .take(limit.rows())
            .map(|(_, row)| row)
            .collect(),
    })
}
