//! Retained marks by clock, without computing sample costs.
use super::pick::{named_tracks, numbered_tracks};
use super::{AskedRange, ClockFor, PickError, RowLimit, Tracks};
use evp_analysis::SelectError;
use evp_model::{Kind, Mark, Profile, TrackId};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::collections::binary_heap::PeekMut;
use std::ops::Range;

/// A retained point on a track's recording clock, not a duration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MarkRow<'a> {
    pub at_ns: u64,
    pub track: usize,
    pub name: &'a str,
    pub module: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub go_task_id: Option<GoTaskId<'a>>,
}

/// A raw recorded ID, borrowed from the profile and printed as decimal
/// text so a JSON consumer need not round it through a floating point value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct GoTaskId<'a>(pub &'a u64);

const _: () =
    assert!(std::mem::size_of::<Option<GoTaskId<'static>>>() == std::mem::size_of::<&u64>());

impl std::fmt::Display for GoTaskId<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(out)
    }
}

impl Serialize for GoTaskId<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MarkRows<'a> {
    pub tracks: Vec<usize>,
    pub range_ns: [u64; 2],
    pub rows: Vec<MarkRow<'a>>,
    pub total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub go_task: Option<String>,
}

/// Unlike a cost query, a marks query may combine different kinds of
/// clocked tracks. All of their marks lie on the same recording clock.
pub fn mark_rows<'p>(
    profile: &'p Profile,
    tracks: &Tracks,
    asked: Option<AskedRange>,
    limit: RowLimit,
) -> Result<MarkRows<'p>, PickError> {
    let (ids, range) = scope(profile, tracks, asked)?;
    let (start, end) = (range.start, range.end);
    // Each track is already ordered. Keep one cursor per nonempty range,
    // so a short answer never copies/sorts the full set of marks.
    let mut cursors = Vec::with_capacity(ids.len());
    let mut total = 0;
    for &id in &ids {
        let track = profile.track(id);
        let kept = track.marks_in(&range);
        total += kept.len();
        if !kept.is_empty() {
            cursors.push(Reverse((
                track.marks()[kept.start].at,
                id,
                kept.start,
                kept.end,
            )));
        }
    }
    let mut rows = Vec::with_capacity(limit.rows().min(total));
    if let [Reverse((_, id, first, last))] = cursors.as_slice() {
        // The one-track path is a direct slice walk, especially valuable
        // for unlimited exports. No repeated heap operations are needed.
        rows.extend(
            profile.track(*id).marks()[*first..*last]
                .iter()
                .take(limit.rows())
                .map(|mark| row(profile, *id, mark)),
        );
    } else {
        let mut heap = BinaryHeap::from(cursors);
        while rows.len() < limit.rows() {
            let Some(mut cursor) = heap.peek_mut() else {
                break;
            };
            let Reverse((_, id, index, end)) = *cursor;
            let marks = profile.track(id).marks();
            rows.push(row(profile, id, &marks[index]));
            let next = index + 1;
            if next < end {
                // Replace the root with that track's next point; a
                // single downward repair instead of pop plus push.
                *cursor = Reverse((marks[next].at, id, next, end));
            } else {
                PeekMut::pop(cursor);
            }
        }
    }
    Ok(MarkRows {
        tracks: ids.iter().map(|id| id.number()).collect(),
        range_ns: [start, end],
        rows,
        total,
        go_task: None,
    })
}

fn scope(
    profile: &Profile,
    tracks: &Tracks,
    asked: Option<AskedRange>,
) -> Result<(Vec<TrackId>, Range<u64>), PickError> {
    let clocked = |id: &TrackId| profile.track(*id).kind() != Kind::Aggregate;
    let mut ids: Vec<_> = match tracks {
        Tracks::Default | Tracks::All => profile.track_ids().filter(clocked).collect(),
        Tracks::Numbers(numbers) => {
            numbered_tracks(&profile.track_ids().collect::<Vec<_>>(), numbers)?
        }
        Tracks::Prefix(prefix) => named_tracks(profile, prefix)?,
    };
    if ids.is_empty() {
        if matches!(tracks, Tracks::Numbers(_)) {
            return Err(SelectError::NoTracks.into());
        }
        return Err(PickError::NoClock {
            needs: ClockFor::Mark,
            track: None,
        });
    }
    if let Some(id) = ids.iter().find(|id| !clocked(id)) {
        return Err(PickError::NoClock {
            needs: ClockFor::Mark,
            track: Some(id.number()),
        });
    }
    // Output and tie-breaking are independent of caller track order.
    ids.sort_unstable();
    let duration = profile.duration();
    let asked = asked.unwrap_or_default();
    let start = asked.start.unwrap_or(0);
    let end = asked.end.unwrap_or(duration).min(duration);
    if start >= end {
        return Err(PickError::Outside { duration });
    }
    Ok((ids, start..end))
}

/// Select the exact recorded raw task ID. This is a filter over marks,
/// not an inference about a request or a reconstruction of elapsed work.
pub fn mark_rows_for_task<'p>(
    profile: &'p Profile,
    tracks: &Tracks,
    asked: Option<AskedRange>,
    limit: RowLimit,
    task: u64,
) -> Result<MarkRows<'p>, PickError> {
    let (ids, range) = scope(profile, tracks, asked)?;
    // On a whole-recording search, a contiguous context-table scan
    // can prove absence without walking any mark lists. Do not pay for
    // that global scan when a narrow track/range would be cheaper.
    if matches!(tracks, Tracks::Default | Tracks::All)
        && range.start == 0
        && range.end == profile.duration()
        && !profile.contains_go_task_context(task)
    {
        return Ok(MarkRows {
            tracks: ids.iter().map(|id| id.number()).collect(),
            range_ns: [range.start, range.end],
            rows: Vec::new(),
            total: 0,
            go_task: Some(task.to_string()),
        });
    }
    let matches = |mark: &Mark| profile.go_mark_task_id(mark) == Some(&task);
    // Count exactly, including matches beyond the limit. Keep only the
    // first matching cursor per track, not a vector of every matching point.
    let mut total = 0;
    let mut cursors = Vec::with_capacity(ids.len());
    for &id in &ids {
        let track = profile.track(id);
        let kept = track.marks_in(&range);
        let marks = track.marks();
        let mut first = None;
        for (offset, mark) in marks[kept.clone()].iter().enumerate() {
            if matches(mark) {
                total += 1;
                if first.is_none() {
                    first = Some(kept.start + offset);
                }
            }
        }
        if let Some(index) = first {
            cursors.push(Reverse((marks[index].at, id, index, kept.end)));
        }
    }
    let mut rows = Vec::with_capacity(limit.rows().min(total));
    if let [Reverse((_, id, first, end))] = cursors.as_slice() {
        rows.extend(
            profile.track(*id).marks()[*first..*end]
                .iter()
                .filter(|mark| matches(mark))
                .take(limit.rows())
                .map(|mark| row(profile, *id, mark)),
        );
    } else {
        let mut heap = BinaryHeap::from(cursors);
        while rows.len() < limit.rows() {
            let Some(mut cursor) = heap.peek_mut() else {
                break;
            };
            let Reverse((_, id, index, end)) = *cursor;
            let marks = profile.track(id).marks();
            rows.push(row(profile, id, &marks[index]));
            if rows.len() == limit.rows() {
                break;
            }
            let from = index + 1;
            if let Some(offset) = marks[from..end].iter().position(matches) {
                let next = from + offset;
                *cursor = Reverse((marks[next].at, id, next, end));
            } else {
                PeekMut::pop(cursor);
            }
        }
    }
    Ok(MarkRows {
        tracks: ids.iter().map(|id| id.number()).collect(),
        range_ns: [range.start, range.end],
        rows,
        total,
        go_task: Some(task.to_string()),
    })
}

fn row<'p>(profile: &'p Profile, id: TrackId, mark: &Mark) -> MarkRow<'p> {
    let label = profile.symbol(mark.label);
    MarkRow {
        at_ns: mark.at,
        track: id.number(),
        name: &label.name,
        module: &label.module,
        go_task_id: profile.go_mark_task_id(mark).map(GoTaskId),
    }
}
