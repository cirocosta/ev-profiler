//! Which tracks and which stretch of the clock a question is asked of.

use evp_analysis::{SelectError, Selection};
use evp_analysis::{spans::Choice, spans::occurrences};
use evp_model::{Kind, Profile, Symbol, Track, TrackId};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashSet;
use std::fmt;
use std::ops::Range;

/// Which tracks a question is about, as a user names them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Tracks {
    /// the track the format prefers, or else the one with the most
    /// samples.
    #[default]
    Default,
    /// every track that measures the same as that one: same kind,
    /// unit and event.
    All,
    /// numbers from 1.
    Numbers(Vec<usize>),
    /// every track whose name begins with this nonempty literal prefix.
    Prefix(String),
}

/// Frames that a user leaves out of every stack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Skip {
    /// those of a module whose name contains this text.
    Module(String),
    /// those of a function whose name contains this text.
    Function(String),
}

impl Skip {
    fn matches(&self, symbol: &Symbol) -> bool {
        match self {
            Self::Module(text) => symbol.module.contains(text),
            Self::Function(text) => symbol.name.contains(text),
        }
    }
}

/// What a user asks to look at.
#[derive(Clone, Debug, Default)]
pub struct Pick<'a> {
    pub tracks: Tracks,
    /// bounds on the recording clock. Either may be open.
    pub range: Option<AskedRange>,
    pub focus: Option<&'a str>,
    pub ignore: Option<&'a str>,
    /// the frames that match any of these are left out of the stacks,
    /// and what called them is charged.
    pub skip: &'a [Skip],
    /// only while a span of this name was open.
    pub during: Option<&'a str>,
    /// which of its occurrences.
    pub choice: Choice,
    /// the spans are those of another recording.
    pub spans: Option<SpanSource<'a>>,
}

/// a stretch of the clock as it was asked for, in ticks. A
/// bound that was not given is that end of the recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AskedRange {
    pub start: Option<u64>,
    pub end: Option<u64>,
}

/// one instant that two recordings of a run both recorded, in
/// nanoseconds as each writes its clock. Either can lie below zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    /// on the clock of the recording that has the spans.
    pub there_ns: i128,
    /// on the clock of the recording that is asked.
    pub here_ns: i128,
}

/// another recording of the same run, which has the spans.
#[derive(Clone, Copy, Debug)]
pub struct SpanSource<'a> {
    pub profile: &'a Profile,
    pub path: &'a str,
    pub anchor: Anchor,
}

/// what of a selection lies on the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockFor {
    Range,
    Span,
    Mark,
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
            Self::Mark => "mark query",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickError {
    /// no span of this name is open anywhere.
    NoSpan {
        name: String,
    },
    /// the choice keeps none of this many occurrences.
    NoOccurrence {
        name: String,
        found: usize,
    },
    /// a number was asked for that no occurrence has.
    NoSuchOccurrence {
        name: String,
        number: usize,
        found: usize,
    },
    /// a track number that is not in `1..=count`.
    Track {
        number: usize,
        count: usize,
    },
    /// an empty prefix or one that matched no track.
    TrackPrefix {
        prefix: String,
    },
    /// a range or a span was asked of weights without
    /// timestamps. `track` is the track's number, when one was chosen.
    NoClock {
        needs: ClockFor,
        track: Option<usize>,
    },
    /// the range is empty once its end is clipped to the recording,
    /// or its start is not below its end.
    Outside {
        duration: u64,
    },
    Select(SelectError),
}

impl PickError {
    /// whether the error is about the spans, which may be of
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
            Self::Track { number, count: 1 } => {
                write!(f, "there is no track {number}: the recording has one track")
            }
            Self::Track { number, count } => write!(
                f,
                "there is no track {number}: the recording has tracks 1 to {count}"
            ),
            Self::TrackPrefix { prefix } if prefix.is_empty() => {
                write!(f, "a track-name prefix must not be empty")
            }
            Self::TrackPrefix { prefix } => write!(
                f,
                "no track name starts with {prefix:?}. The summary command lists the track names"
            ),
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
                write!(
                    f,
                    "the range is outside the recording, which is {duration} ns long"
                )
            }
            Self::Select(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PickError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Select(error) => Some(error),
            _ => None,
        }
    }
}

impl From<SelectError> for PickError {
    fn from(error: SelectError) -> Self {
        Self::Select(error)
    }
}

/// A selection and how it came about.
#[derive(Clone, Debug)]
pub struct Picked<'p> {
    pub selection: Selection<'p>,
    /// tracks that were not selected and measure the same.
    pub compatible: Vec<TrackId>,
    /// no track was named: the selection is of the default track.
    pub default: bool,
    /// the occurrences that the selection was narrowed to.
    pub during: Option<Narrowed<'p>>,
}

/// where the windows of a selection came from.
#[derive(Clone, Debug)]
pub struct Narrowed<'p> {
    /// the numbers of the tracks whose occurrences were used, in the
    /// recording that has the spans.
    pub tracks: Vec<usize>,
    /// how many occurrences those tracks hold.
    pub found: usize,
    /// how many of them the choice kept.
    pub chosen: usize,
    /// how many of the chosen do not reach into the selection: they
    /// lie outside its range or, when the spans are of another
    /// recording, end before its clock begins.
    pub outside: usize,
    /// no track was named and the default one is not of a thread of the
    /// spans, because none of those is known to have stacks on the clock.
    /// false when they may be one thread, as far as is known.
    pub other_thread: bool,
    /// the chosen that are on the clock of the selection, in order of
    /// start. one that ends before the clock begins is not among them.
    pub on_clock: Vec<PlacedOccurrence<'p>>,
}

/// One occurrence on the clock of the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedOccurrence<'p> {
    pub number: usize,
    /// the number of its track, in the recording that has the spans.
    pub track: usize,
    pub range: Range<u64>,
    /// interned text from the recording that has the spans.
    pub label: Option<&'p str>,
}

/// what tells the threads of two tracks apart.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ThreadKey {
    Number(u32),
    Ids(Option<u64>, u64),
}

const INDEX_THRESHOLD: usize = 512;

// Build only on the smaller (or equal) side. Early matches make a
// scan of even a large list cheap when there are few lookups.
fn index_worthwhile(members: usize, queries: usize) -> bool {
    members >= INDEX_THRESHOLD && members <= queries
}

/// the thread of a track, as far as it is known. Its number comes before
/// its ids, and only among tracks of `one` recording.
fn thread_key(track: &Track, one: bool) -> Option<ThreadKey> {
    let thread = track.thread();
    let number = thread.number.filter(|_| one).map(ThreadKey::Number);
    number.or_else(|| thread.tid.map(|tid| ThreadKey::Ids(thread.pid, tid)))
}

/// Whether two tracks, of `one` recording or of two, state the same thread.
fn same_thread(a: &Track, b: &Track, one: bool) -> bool {
    let key = thread_key(a, one);
    key.is_some() && key == thread_key(b, one)
}

/// Whether two tracks surely are of different threads: both are numbered
/// in `one` recording and do not state the same ids, or both state an id
/// and it differs, of the process or of the thread. An id of 0 proves
/// nothing: the events of a chrome trace have it when they state none.
fn other_threads(a: &Track, b: &Track, one: bool) -> bool {
    let (a, b) = (a.thread(), b.thread());
    if let Some((x, y)) = a.number.zip(b.number).filter(|_| one) {
        return x != y && (a.tid.is_none() || (a.pid, a.tid) != (b.pid, b.tid));
    }
    let differ =
        |a: Option<u64>, b: Option<u64>| a.zip(b).is_some_and(|(a, b)| a != b && a != 0 && b != 0);
    differ(a.pid, b.pid) || differ(a.tid, b.tid)
}

fn thread_keys(profile: &Profile, tracks: &[TrackId], one: bool) -> HashSet<ThreadKey> {
    tracks
        .iter()
        .filter_map(|&id| thread_key(profile.track(id), one))
        .collect()
}

// A large join can still be cheap if each lookup matches early. Pay for
// the index only after the actual linear comparisons justify it.
struct ThreadProbe<'a> {
    profile: &'a Profile,
    /// the tracks that are looked up are of this recording too.
    one: bool,
    tracks: &'a [TrackId],
    budget: usize,
    keys: Option<HashSet<ThreadKey>>,
    last: Option<(ThreadKey, bool)>,
}

impl<'a> ThreadProbe<'a> {
    fn new(profile: &'a Profile, tracks: &'a [TrackId], one: bool) -> Self {
        Self {
            profile,
            one,
            tracks,
            budget: tracks.len().saturating_mul(32),
            keys: None,
            last: None,
        }
    }

    fn contains(&mut self, track: &Track) -> bool {
        let Some(key) = thread_key(track, self.one) else {
            return false;
        };
        if let Some((last, matched)) = self.last
            && last == key
        {
            return matched;
        }
        if self.budget == 0 && self.keys.is_none() {
            self.keys = Some(thread_keys(self.profile, self.tracks, self.one));
        }
        let matched = if let Some(keys) = &self.keys {
            keys.contains(&key)
        } else {
            let found = self
                .tracks
                .iter()
                .position(|&id| same_thread(track, self.profile.track(id), self.one));
            self.budget = self
                .budget
                .saturating_sub(found.map_or(self.tracks.len(), |at| at + 1));
            found.is_some()
        };
        self.last = Some((key, matched));
        matched
    }
}

/// the samples of the thread that the spans are on.
fn nearest_sampled_track(
    profile: &Profile,
    span_profile: &Profile,
    span_tracks: &[TrackId],
) -> Option<TrackId> {
    let points = |track: &Track| track.kind() == Kind::Points;
    let one = std::ptr::eq(profile, span_profile);
    // stacks that were recorded as intervals. the samples of a track of
    // spans are not stacks: asked what ran during a span, they name it.
    let stacks = |track: &Track| {
        track.kind() == Kind::Intervals && track.spans().is_empty() && !track.samples().is_empty()
    };
    // a file that has both can say which of them it is about.
    let preferred = profile.preferred().filter(|&id| {
        let track = profile.track(id);
        let same = |&span_track| same_thread(track, span_profile.track(span_track), one);
        (points(track) || stacks(track)) && span_tracks.iter().any(same)
    });
    preferred
        .or_else(|| nearest_track(profile, span_profile, span_tracks, points))
        .or_else(|| nearest_track(profile, span_profile, span_tracks, stacks))
}

/// the track to ask among those of the threads of the spans that
/// `wanted` holds for.
fn nearest_track(
    profile: &Profile,
    span_profile: &Profile,
    span_tracks: &[TrackId],
    wanted: impl Fn(&Track) -> bool,
) -> Option<TrackId> {
    let one = std::ptr::eq(profile, span_profile);
    let near = |id: &TrackId| {
        let track = profile.track(*id);
        wanted(track)
            && span_tracks
                .iter()
                .any(|&span_track| same_thread(track, span_profile.track(span_track), one))
    };
    if index_worthwhile(span_tracks.len(), profile.tracks().len())
        && profile
            .tracks()
            .iter()
            .filter(|track| wanted(track))
            .take(span_tracks.len())
            .count()
            == span_tracks.len()
    {
        let mut probe = ThreadProbe::new(span_profile, span_tracks, one);
        profile
            .track_ids()
            .filter(|&id| {
                let track = profile.track(id);
                wanted(track) && probe.contains(track)
            })
            .max_by_key(|&id| busiest(profile, id))
    } else {
        profile
            .track_ids()
            .filter(near)
            .max_by_key(|&id| busiest(profile, id))
    }
}

/// the track to look at when none is named.
pub fn default_track(profile: &Profile, clocked: bool) -> Option<TrackId> {
    let usable = |id: &TrackId| !clocked || profile.track(*id).kind() != Kind::Aggregate;
    profile.preferred().filter(usable).or_else(|| {
        profile
            .track_ids()
            .filter(usable)
            .max_by_key(|&id| busiest(profile, id))
    })
}

/// the order in which a track is chosen when none is named:
/// the most samples, then the most marks, then the lowest number.
fn busiest(profile: &Profile, id: TrackId) -> (usize, usize, Reverse<TrackId>) {
    let track = profile.track(id);
    (track.samples().len(), track.marks().len(), Reverse(id))
}

/// the tracks that have a span of this name, in the order of
/// the recording.
fn span_tracks(profile: &Profile, name: &str) -> Result<Vec<TrackId>, PickError> {
    let named = |span: &evp_model::Span| *profile.symbol(span.symbol).name == *name;
    let tracks: Vec<TrackId> = profile
        .track_ids()
        .filter(|&id| profile.track(id).spans().iter().any(named))
        .collect();
    if tracks.is_empty() {
        return Err(PickError::NoSpan { name: name.into() });
    }
    Ok(tracks)
}

/// those of `span_tracks` that are on a thread of `tracks`.
fn of_threads(
    profile: &Profile,
    tracks: &[TrackId],
    span_profile: &Profile,
    span_tracks: &[TrackId],
    one: bool,
) -> Vec<TrackId> {
    let of = span_tracks.iter().copied();
    if index_worthwhile(tracks.len(), span_tracks.len()) {
        let mut probe = ThreadProbe::new(profile, tracks, one);
        of.filter(|&id| probe.contains(span_profile.track(id)))
            .collect()
    } else {
        of.filter(|&span_track| {
            let span_track = span_profile.track(span_track);
            tracks
                .iter()
                .any(|&id| same_thread(profile.track(id), span_track, one))
        })
        .collect()
    }
}

/// narrow a selection to the chosen occurrences of
/// the span `name`, which the tracks `span_tracks` have in the recording
/// of the spans (`pick.spans`, or the selection's own).
fn narrow<'p>(
    selection: Selection<'p>,
    pick: &Pick<'p>,
    name: &str,
    span_tracks: Vec<TrackId>,
) -> Result<(Selection<'p>, Narrowed<'p>), PickError> {
    let profile = selection.profile();
    let span_profile = pick.spans.map_or(profile, |source| source.profile);
    let one = std::ptr::eq(profile, span_profile);
    // when a selected track is on a thread that has the span,
    // only that thread's occurrences count.
    let mut near = of_threads(
        profile,
        selection.track_ids(),
        span_profile,
        &span_tracks,
        one,
    );
    if one {
        // a recording can have one thread several times, as evp-wall does
        // for what it measured of it, and the spans with one of them. the
        // ids tell then, for the tracks that have no spans otherwise.
        let own = thread_keys(span_profile, &near, one);
        let rest: Vec<TrackId> = selection
            .track_ids()
            .iter()
            .copied()
            .filter(|&id| {
                let track = profile.track(id);
                track.thread().number.is_some()
                    && !thread_key(track, one).is_some_and(|key| own.contains(&key))
            })
            .collect();
        if !rest.is_empty() {
            near.extend(of_threads(
                profile,
                &rest,
                span_profile,
                &span_tracks,
                false,
            ));
            near.sort_unstable();
            near.dedup();
        }
    }
    let other_thread = pick.tracks == Tracks::Default
        && selection.tracks().all(|track| {
            let apart = |&id| other_threads(track, span_profile.track(id), one);
            span_tracks.iter().all(apart)
        });
    let used = if near.is_empty() { span_tracks } else { near };
    let found = occurrences(span_profile, &used, name);
    let found_count = found.len();
    // a number that nothing has is a mistake, not a choice
    // that keeps less.
    let numbers = pick.choice.numbers.iter().flatten();
    if let Some(&number) = numbers.clone().find(|&&number| number > found_count) {
        return Err(PickError::NoSuchOccurrence {
            name: name.into(),
            number,
            found: found_count,
        });
    }
    let chosen = pick.choice.of(span_profile, found);
    if chosen.is_empty() {
        return Err(PickError::NoOccurrence {
            name: name.into(),
            found: found_count,
        });
    }
    // a tick of the spans, plus this, is a tick of the
    // selection. both clocks count from their first tick.
    let shift = pick.spans.map_or(0, |source| {
        let Anchor { there_ns, here_ns } = source.anchor;
        (span_profile.origin() - there_ns) + (here_ns - profile.origin())
    });
    let moved = |tick: u64| u64::try_from((i128::from(tick) + shift).max(0)).unwrap_or(u64::MAX);
    let on_clock: Vec<PlacedOccurrence<'p>> = chosen
        .iter()
        .map(|occurrence| PlacedOccurrence {
            number: occurrence.number,
            track: occurrence.track.number(),
            range: moved(occurrence.range.start)..moved(occurrence.range.end),
            label: occurrence.label.map(|label| span_profile.label(label)),
        })
        .filter(|placed| !placed.range.is_empty())
        .collect();
    // occurrences are counted one by one, also where two of
    // them would be one window.
    let reaches = |placed: &&PlacedOccurrence<'_>| {
        let windows = selection.windows();
        let next = windows.partition_point(|window| window.end <= placed.range.start);
        windows
            .get(next)
            .is_some_and(|window| window.start < placed.range.end)
    };
    let inside = on_clock.iter().filter(reaches).count();
    let windows: Vec<_> = on_clock.iter().map(|placed| placed.range.clone()).collect();
    let selection = selection.within(&windows)?;
    let narrowed = Narrowed {
        tracks: used.iter().map(|id| id.number()).collect(),
        found: found_count,
        chosen: chosen.len(),
        outside: chosen.len() - inside,
        other_thread,
        on_clock,
    };
    Ok((selection, narrowed))
}

pub(super) fn named_tracks(profile: &Profile, prefix: &str) -> Result<Vec<TrackId>, PickError> {
    let tracks: Vec<_> = if prefix.is_empty() {
        Vec::new()
    } else {
        profile
            .track_ids()
            .filter(|&id| profile.track(id).name().starts_with(prefix))
            .collect()
    };
    if tracks.is_empty() {
        return Err(PickError::TrackPrefix {
            prefix: prefix.into(),
        });
    }
    Ok(tracks)
}

// Resolve explicit numbers once, keeping the first occurrence in caller order.
// all is the dense, zero-based profile.track_ids() list; TrackId equality
// is index equality.
#[inline]
pub(super) fn numbered_tracks(
    all: &[TrackId],
    numbers: &[usize],
) -> Result<Vec<TrackId>, PickError> {
    let count = all.len();
    // Don't allocate for small requests, sparse sets or long lists that
    // repeat only a few members. The bitset must fit the unique prefix.
    let threshold = 128.max(count.div_ceil(64));
    let mut tracks = Vec::new();
    let mut remaining = numbers.iter().copied();
    for number in remaining.by_ref() {
        if !(1..=count).contains(&number) {
            return Err(PickError::Track { number, count });
        }
        let id = all[number - 1];
        if !tracks.contains(&id) {
            tracks.push(id);
            if tracks.len() == threshold {
                break;
            }
        }
    }
    if remaining.len() == 0 {
        return Ok(tracks);
    }
    let mut bits = vec![0u64; count.div_ceil(64)];
    for &id in &tracks {
        let index = id.index();
        debug_assert!(index < count);
        bits[index / 64] |= 1 << (index % 64);
    }
    for number in remaining {
        if !(1..=count).contains(&number) {
            return Err(PickError::Track { number, count });
        }
        let id = all[number - 1];
        let index = id.index();
        debug_assert!(index < count);
        let word = &mut bits[index / 64];
        let flag = 1 << (index % 64);
        if *word & flag == 0 {
            *word |= flag;
            tracks.push(id);
        }
    }
    Ok(tracks)
}

// `all` is profile.track_ids() in ascending order; Selection::new has
// already validated that tracks are unique, in range and compatible.
fn compatible_tracks(
    all: &[TrackId],
    tracks: &[TrackId],
    same: impl Fn(&TrackId) -> bool,
    all_requested: bool,
) -> Vec<TrackId> {
    debug_assert!(all.is_sorted());
    // All already selected every compatible track. Large explicit or
    // prefix selections can use one ordered walk instead of a prefix
    // scan for each of the remaining tracks.
    if all_requested || tracks.len() == all.len() {
        Vec::new()
    } else if tracks.len() >= 128 {
        let mut sorted = Vec::new();
        let members = if tracks.is_sorted() {
            tracks
        } else {
            sorted.extend_from_slice(tracks);
            sorted.sort_unstable();
            sorted.as_slice()
        };
        let mut members = members.iter().copied().peekable();
        all.iter()
            .copied()
            .filter(|id| {
                if members.peek() == Some(id) {
                    members.next();
                    false
                } else {
                    same(id)
                }
            })
            .collect()
    } else {
        all.iter()
            .copied()
            .filter(|id| same(id) && !tracks.contains(id))
            .collect()
    }
}

/// The selection that a user asks for. A track that is not named is
/// the default one, chosen among the samples of a thread that has the
/// span when one is asked for. Then come the range, the occurrences
/// of the span, the filter, and the frames that are left out of what
/// the filter kept.
pub fn pick<'p>(profile: &'p Profile, pick: &Pick<'p>) -> Result<Picked<'p>, PickError> {
    let count = profile.tracks().len();
    let clocked = pick.range.is_some() || pick.during.is_some();
    let all: Vec<TrackId> = profile.track_ids().collect();
    // the recording that has the spans.
    let span_profile = pick.spans.map_or(profile, |source| source.profile);
    let span_tracks = match pick.during {
        Some(name) => span_tracks(span_profile, name)?,
        None => Vec::new(),
    };
    let mut tracks = Vec::new();
    match &pick.tracks {
        Tracks::Numbers(numbers) if numbers.len() >= 256 && count >= 128 => {
            tracks = numbered_tracks(&all, numbers)?;
        }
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
        Tracks::Prefix(prefix) => tracks = named_tracks(profile, prefix)?,
        Tracks::Default | Tracks::All => {
            let near = nearest_sampled_track(profile, span_profile, &span_tracks);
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
        return Err(SelectError::NoTracks.into());
    };
    let same = |id: &TrackId| profile.track(*id).compatible(profile.track(head));
    if pick.tracks == Tracks::All {
        tracks = all.iter().copied().filter(same).collect();
    }
    if clocked && profile.track(head).kind() == Kind::Aggregate {
        return Err(PickError::NoClock {
            needs: ClockFor::of(pick),
            track: Some(head.number()),
        });
    }
    let range = match pick.range {
        None => None,
        Some(AskedRange { start, end }) => {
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
    if !pick.skip.is_empty() {
        selection = selection.skip(|symbol| pick.skip.iter().any(|skip| skip.matches(symbol)));
    }
    let compatible = compatible_tracks(&all, &tracks, same, pick.tracks == Tracks::All);
    Ok(Picked {
        selection,
        compatible,
        default: pick.tracks == Tracks::Default,
        during,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use evp_model::{Builder, SymbolRef, TrackSpec, Unit};

    #[test]
    fn thread_index_requires_large_smaller_side() {
        assert!(!index_worthwhile(511, 8192));
        assert!(!index_worthwhile(1024, 512));
        assert!(index_worthwhile(512, 512));
        assert!(index_worthwhile(512, 1024));
    }

    #[test]
    fn probe_matches_stock_before_and_after_build_for_mixed_identities() {
        let mut b = Builder::new("test");
        let symbol = b.symbol(SymbolRef::new("work")).unwrap();
        let path = b.path(&[symbol]).unwrap();
        for (i, (pid, tid)) in [
            (None, Some(4)),
            (Some(7), Some(9)),
            (Some(7), Some(9)),
            (Some(8), Some(9)),
            (None, None),
            (None, Some(9)),
        ]
        .into_iter()
        .enumerate()
        {
            let id = b
                .track(TrackSpec::new(&i.to_string(), Kind::Points, Unit::Time).thread(pid, tid))
                .unwrap();
            b.point(id, 0, 1, path).unwrap();
        }
        let p = b.finish().unwrap();
        let ids: Vec<_> = p.track_ids().collect();
        let members = &ids[..3];
        let mut probe = ThreadProbe::new(&p, members, true);
        let queries = [ids[0], ids[0], ids[3], ids[3], ids[4], ids[5], ids[1]];
        for _ in 0..64 {
            for query in queries {
                let expected = members
                    .iter()
                    .any(|&member| same_thread(p.track(query), p.track(member), true));
                assert_eq!(probe.contains(p.track(query)), expected);
            }
        }
        assert_eq!(probe.keys.as_ref().map(HashSet::len), Some(2));
    }

    #[test]
    fn thread_probe_builds_only_after_observed_linear_work() {
        let mut b = Builder::new("test");
        let symbol = b.symbol(SymbolRef::new("work")).unwrap();
        let path = b.path(&[symbol]).unwrap();
        for i in 0_u64..515 {
            let tid = (i != 514).then_some(i + 1);
            let id = b
                .track(
                    TrackSpec::new(&i.to_string(), Kind::Points, Unit::Time).thread(Some(7), tid),
                )
                .unwrap();
            b.point(id, 0, 1, path).unwrap();
        }
        let p = b.finish().unwrap();
        let ids: Vec<_> = p.track_ids().collect();
        let mut early = ThreadProbe::new(&p, &ids[..512], true);
        assert!(early.contains(p.track(ids[0])));
        let remaining = early.budget;
        for _ in 0..512 {
            assert!(early.contains(p.track(ids[0])));
        }
        assert!(early.keys.is_none());
        assert_eq!(early.budget, remaining);
        assert!(!early.contains(p.track(ids[514])));
        assert_eq!(early.budget, remaining);

        let mut late = ThreadProbe::new(&p, &ids[..512], true);
        for i in 0..32 {
            assert!(!late.contains(p.track(ids[512 + i % 2])));
        }
        assert_eq!(late.budget, 0);
        assert!(late.keys.is_none());
        assert!(!late.contains(p.track(ids[513])));
        assert!(late.keys.is_none());
        assert!(!late.contains(p.track(ids[512])));
        assert_eq!(late.keys.as_ref().map(HashSet::len), Some(512));
        assert!(late.contains(p.track(ids[511])));
        assert!(!late.contains(p.track(ids[514])));
    }
}
