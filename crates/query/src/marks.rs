//! Recorded instant marks by clock, without computing sample costs.
use super::pick::{named_tracks, numbered_tracks};
use super::{AskedRange, ClockFor, PickError, RowLimit, Tracks};
use evp_model::{Kind, Profile, TrackId};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// An observed point on a track's recording clock, not a duration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MarkRow<'a> {
    pub at_ns: u64,
    pub track: usize,
    pub name: &'a str,
    pub module: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MarkRows<'a> {
    pub tracks: Vec<usize>,
    pub range_ns: [u64; 2],
    pub rows: Vec<MarkRow<'a>>,
    pub total: usize,
}

/// Unlike a cost query, a marks query may combine different kinds of
/// clocked tracks. All of their marks lie on the same recording clock.
pub fn mark_rows<'p>(
    profile: &'p Profile,
    tracks: &Tracks,
    asked: Option<AskedRange>,
    limit: RowLimit,
) -> Result<MarkRows<'p>, PickError> {
    let clocked = |id: &TrackId| profile.track(*id).kind() != Kind::Aggregate;
    let mut ids: Vec<_> = match tracks {
        Tracks::Default | Tracks::All => profile.track_ids().filter(clocked).collect(),
        Tracks::Numbers(numbers) => {
            numbered_tracks(&profile.track_ids().collect::<Vec<_>>(), numbers)?
        }
        Tracks::Prefix(prefix) => named_tracks(profile, prefix)?,
    };
    if ids.is_empty() {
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
    let range = start..end;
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
    let mut heap = BinaryHeap::from(cursors);
    let mut rows = Vec::with_capacity(limit.rows().min(total));
    while rows.len() < limit.rows() {
        let Some(Reverse((at, id, index, end))) = heap.pop() else {
            break;
        };
        let marks = profile.track(id).marks();
        let label = profile.symbol(marks[index].label);
        rows.push(MarkRow {
            at_ns: at,
            track: id.number(),
            name: &label.name,
            module: &label.module,
        });
        let next = index + 1;
        if next < end {
            heap.push(Reverse((marks[next].at, id, next, end)));
        }
    }
    Ok(MarkRows {
        tracks: ids.iter().map(|id| id.number()).collect(),
        range_ns: [start, end],
        rows,
        total,
    })
}
