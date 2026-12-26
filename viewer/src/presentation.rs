//! Observed dispatch rows on an integer clock, not reconstructed refreshes.
//! Dense projections preserve every verdict with a compact range-OR index.
use evp_chart::axis::{edge, unit_of};
use evp_model::{Draw, Kind, Profile, Span, TrackId, Unit};
use evp_query::{Verdict, verdict};
use std::ops::Range;

const BLOCK: usize = 64;
const DIRECT: usize = 8192;
pub const MAX_COLUMNS: u32 = 8192;
pub const ON_TIME: u8 = 1;
pub const LATE: u8 = 2;
pub const DROPPED: u8 = 4;
pub const MISSING: u8 = 8;
pub const UNSUBMITTED: u8 = 16;
pub const NO_INTERVAL: u8 = 32;

pub fn bit(draw: &Draw) -> u8 {
    match verdict(draw) {
        Verdict::OnTime => ON_TIME,
        Verdict::Late(_) => LATE,
        Verdict::Dropped => DROPPED,
        Verdict::Missing => MISSING,
        Verdict::Unsubmitted => UNSUBMITTED,
        Verdict::NoInterval => NO_INTERVAL,
    }
}

pub fn tick(draw: &Draw) -> u64 {
    u64::try_from(draw.dispatch).expect("validated nonnegative dispatch")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bucket {
    pub column: u32,
    pub first: usize,
    pub end: usize,
    pub mask: u8,
}

struct Index {
    // A word per verdict per 64 draws, no duplicate row storage. Partial
    // block queries check all six masks without scanning even a single row.
    blocks: Vec<[u64; 6]>,
    tree: Vec<u8>,
    leaves: usize,
}

fn low_bits(count: usize) -> u64 {
    if count == BLOCK {
        u64::MAX
    } else {
        (1_u64 << count) - 1
    }
}

impl Index {
    fn new(draws: &[Draw]) -> Self {
        let n = draws.len().div_ceil(BLOCK);
        let leaves = n.next_power_of_two();
        let mut blocks = vec![[0; 6]; n];
        let mut tree = vec![0; 2 * leaves];
        for (i, draw) in draws.iter().enumerate() {
            let mask = bit(draw);
            blocks[i / BLOCK][mask.trailing_zeros() as usize] |= 1 << (i % BLOCK);
            tree[leaves + i / BLOCK] |= mask;
        }
        for i in (1..leaves).rev() {
            tree[i] = tree[i * 2] | tree[i * 2 + 1];
        }
        Self {
            blocks,
            tree,
            leaves,
        }
    }

    fn partial(&self, block: usize, start: usize, end: usize) -> u8 {
        let rows = low_bits(end) & !low_bits(start);
        self.blocks[block]
            .iter()
            .enumerate()
            .fold(0, |mask, (i, bits)| {
                mask | if bits & rows == 0 { 0 } else { 1 << i }
            })
    }

    fn complete(&self, mut start: usize, mut end: usize) -> u8 {
        start += self.leaves;
        end += self.leaves;
        let mut mask = 0;
        while start < end {
            if !start.is_multiple_of(2) {
                mask |= self.tree[start];
                start += 1;
            }
            if !end.is_multiple_of(2) {
                end -= 1;
                mask |= self.tree[end];
            }
            start /= 2;
            end /= 2;
        }
        mask
    }

    fn mask(&self, rows: Range<usize>) -> u8 {
        debug_assert!(rows.start < rows.end);
        let first = rows.start / BLOCK;
        let last = (rows.end - 1) / BLOCK;
        let end = (rows.end - 1) % BLOCK + 1;
        if first == last {
            return self.partial(first, rows.start % BLOCK, end);
        }
        self.partial(first, rows.start % BLOCK, BLOCK)
            | self.complete(first + 1, last)
            | self.partial(last, 0, end)
    }
}

pub struct Projection {
    index: Option<Index>,
    rows: usize,
}

impl Projection {
    /// Before the window opens, not on the frame path. No table means
    /// no lane or index. Imported dispatch markers must be chronological.
    pub fn new(draws: &[Draw]) -> Option<Self> {
        if draws.is_empty() || draws[0].dispatch < 0 || !draws.is_sorted_by_key(|d| d.dispatch) {
            return None;
        }
        Some(Self {
            index: (draws.len() > DIRECT).then(|| Index::new(draws)),
            rows: draws.len(),
        })
    }

    pub fn mask(&self, draws: &[Draw], rows: Range<usize>) -> u8 {
        if rows.is_empty() {
            return 0;
        }
        if rows.len() > DIRECT
            && let Some(index) = &self.index
        {
            index.mask(rows)
        } else {
            draws[rows].iter().fold(0, |mask, draw| mask | bit(draw))
        }
    }

    /// O(log n + min(visible,DIRECT)) for sparse rows; dense work is
    /// O(width log n) with compact block summaries. At most width buckets.
    pub fn project(&self, draws: &[Draw], shown: &Range<u64>, width: u32, out: &mut Vec<Bucket>) {
        out.clear();
        debug_assert_eq!(self.rows, draws.len());
        let width = width.min(MAX_COLUMNS);
        if width == 0 || shown.start >= shown.end {
            return;
        }
        let lower = |at| draws.partition_point(|d| tick(d) < at);
        let start = lower(shown.start);
        let end = lower(shown.end);
        if end - start <= DIRECT {
            direct(draws, shown, width, start..end, out);
        } else if let Some(index) = &self.index {
            let mut first = start;
            for column in 0..width {
                // Including the last half-rounded pixel, but not the
                // half-open clock endpoint or rows outside the viewport.
                let last = if column + 1 == width {
                    end
                } else {
                    lower(unit_of(shown, width, column + 1))
                };
                if first < last {
                    out.push(Bucket {
                        column,
                        first,
                        end: last,
                        mask: index.mask(first..last),
                    });
                }
                first = last;
            }
        }
    }
}

/// The clock span of the inclusive pixel columns between two endpoints.
/// A stationary pointer is not a brush. Include the last rounded column's
/// final ticks, and reject columns with no time between them.
pub fn brushed_range(shown: &Range<u64>, width: u32, first: u32, last: u32) -> Option<Range<u64>> {
    let width = width.min(MAX_COLUMNS);
    if width == 0 || shown.is_empty() || first >= width || last >= width || first == last {
        return None;
    }
    let start = unit_of(shown, width, first.min(last));
    let last = first.max(last);
    let end = if last + 1 == width {
        shown.end
    } else {
        unit_of(shown, width, last + 1)
    };
    (start < end).then_some(start..end)
}

/// The same half-open bucket used by projection, computed from current
/// geometry/clock for input rather than trusting stale painted hit rows.
pub fn rows_at(draws: &[Draw], shown: &Range<u64>, width: u32, column: u32) -> Range<usize> {
    let width = width.min(MAX_COLUMNS);
    if width == 0 || column >= width || shown.start >= shown.end {
        return 0..0;
    }
    let lower = |at| draws.partition_point(|d| tick(d) < at);
    let end = if column + 1 == width {
        shown.end
    } else {
        unit_of(shown, width, column + 1)
    };
    lower(unit_of(shown, width, column))..lower(end)
}

/// A thin observed marker remains clickable within a small pixel radius.
/// Exact occupied pixels always win, and collisions still return their
/// entire bucket; ties between nearby columns prefer the earlier row.
pub fn rows_near(
    draws: &[Draw],
    shown: &Range<u64>,
    width: u32,
    column: u32,
    radius: u32,
) -> Range<usize> {
    let exact = rows_at(draws, shown, width, column);
    let width = width.min(MAX_COLUMNS);
    if !exact.is_empty() || width == 0 || column >= width || shown.start >= shown.end {
        return exact;
    }
    let nearest = [exact.start.checked_sub(1), Some(exact.start)]
        .into_iter()
        .flatten()
        .filter_map(|i| draws.get(i))
        .filter(|d| shown.contains(&tick(d)))
        .map(|d| edge(shown, width, tick(d)).min(width - 1))
        .min_by_key(|&p| (p.abs_diff(column), p));
    nearest
        .filter(|p| p.abs_diff(column) <= radius)
        .map_or(exact, |p| rows_at(draws, shown, width, p))
}

fn direct(
    draws: &[Draw],
    shown: &Range<u64>,
    width: u32,
    rows: Range<usize>,
    out: &mut Vec<Bucket>,
) {
    for i in rows {
        let column = edge(shown, width, tick(&draws[i])).min(width - 1);
        let mask = bit(&draws[i]);
        if let Some(last) = out.last_mut().filter(|b| b.column == column) {
            last.end = i + 1;
            last.mask |= mask;
        } else {
            out.push(Bucket {
                column,
                first: i,
                end: i + 1,
                mask,
            });
        }
    }
}

/// Select only the explicit timed UI source for presentation-derived ranges.
pub fn source_track(profile: &Profile, track: TrackId) -> Result<(), &'static str> {
    let (pid, tid) = profile
        .presentation_source()
        .ok_or("explicit source thread unavailable")?;
    let track = profile.track(track);
    let thread = track.thread();
    if thread.pid != Some(pid)
        || thread.tid != Some(tid)
        || track.kind() != Kind::Intervals
        || track.unit() != Unit::Time
    {
        return Err("select a timed interval track of the recorded UI thread");
    }
    Ok(())
}

/// A filtered aggregate range, never an exclusive draw's CPU costs.
/// Preserve the user's exact track; never join several source lanes.
pub fn interval(profile: &Profile, track: TrackId, row: usize) -> Result<Range<u64>, &'static str> {
    let draw = profile.draws().get(row).ok_or("draw unavailable")?;
    source_track(profile, track)?;
    let end = draw
        .render_end
        .and_then(|n| u64::try_from(n).ok())
        .ok_or("render end unavailable")?;
    let start = tick(draw);
    if end <= start || end > profile.duration() {
        return Err("observed interval unavailable");
    }
    Ok(start..end)
}

pub const PHASES: [&str; 5] = ["build", "layout", "hash", "paint", "render"];
const MAX_MATCH_SPANS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameFocus {
    pub track: TrackId,
    pub row: usize,
    pub index: u32,
    pub frame: Span,
}

#[derive(Debug, PartialEq, Eq)]
pub struct FrameMatch {
    pub focus: FrameFocus,
    pub phases: [Option<u64>; 5],
}

/// A bounded recorded temporal match, not a serial-to-frame association.
/// Legacy writers emit frame and render with the same end, only when
/// measured phases fit the host clock. Do not invent missing phase spans.
pub fn frame_match(
    profile: &Profile,
    track: TrackId,
    row: usize,
) -> Result<FrameMatch, &'static str> {
    source_track(profile, track)?;
    if !profile
        .presentation_source()
        .is_some_and(|(p, t)| p != 0 && t != 0)
    {
        return Err("explicit source thread unavailable");
    }
    let draws = profile.draws();
    let draw = draws.get(row).ok_or("draw unavailable")?;
    let start = u64::try_from(draw.dispatch).map_err(|_| "dispatch unavailable")?;
    let end = draw
        .render_end
        .and_then(|n| u64::try_from(n).ok())
        .filter(|&end| start < end && end <= profile.duration())
        .ok_or("render end unavailable or incompatible")?;
    let next = draws.get(row + 1);
    if row
        .checked_sub(1)
        .and_then(|i| draws.get(i))
        .is_some_and(|d| d.dispatch == draw.dispatch)
        || next.is_some_and(|d| d.dispatch <= draw.dispatch)
    {
        return Err("ambiguous dispatch clock");
    }
    let next_start = next
        .and_then(|d| u64::try_from(d.dispatch).ok())
        .unwrap_or(end)
        .min(end);
    let spans = profile.track(track).spans();
    let first = spans.partition_point(|s| s.start < start);
    let last = spans.partition_point(|s| s.start < end);
    if last - first > MAX_MATCH_SPANS {
        return Err("too many spans in observed work interval");
    }
    let mut focus = None;
    let mut phases = [None; 5];
    let mut seen: [Option<Span>; 5] = [None; 5];
    for (offset, &span) in spans[first..last].iter().enumerate() {
        let name = &*profile.symbol(span.symbol).name;
        if name == "frame" && span.start < next_start && span.end == end {
            if focus.is_some() {
                return Err("ambiguous frame occurrence");
            }
            focus = Some(FrameFocus {
                track,
                row,
                index: u32::try_from(first + offset).map_err(|_| "span index unavailable")?,
                frame: span,
            });
            continue;
        }
        let Some(focus) = focus else { continue };
        if span.start < focus.frame.start || span.end > focus.frame.end {
            continue;
        }
        let Some(i) = PHASES.iter().position(|&phase| phase == name) else {
            continue;
        };
        // Equal-range duplicate events become nested during model import.
        // They are still ambiguous, not a second measured duration.
        let duplicate = seen[i].is_some_and(|prior| prior.range() == span.range());
        if span.depth != focus.frame.depth + 1 && !duplicate {
            continue;
        }
        if i == PHASES.len() - 1 && (seen[i].is_some() || span.end != end) {
            return Err("ambiguous or incompatible render span");
        }
        phases[i] = seen[i].is_none().then_some(span.ticks());
        seen[i].get_or_insert(span);
    }
    let focus = focus.ok_or("no compatible frame occurrence")?;
    if phases[PHASES.len() - 1].is_none() {
        return Err("no compatible direct render span");
    }
    Ok(FrameMatch { focus, phases })
}

#[cfg(test)]
mod tests {
    use super::*;
    use evp_chart::scene::{Scope, scenes};
    use std::sync::{Arc, mpsc::channel};
    fn base(dispatch: i64) -> Draw {
        Draw {
            dispatch,
            target: dispatch,
            interval: 10,
            serial: Some(1),
            presented: Some(dispatch + 10),
            render_end: Some(dispatch + 2),
            skipped: false,
            repeats: None,
            dropped: false,
            next: None,
        }
    }
    #[test]
    fn frame_match_actual_writer_late_and_dropped_draws() {
        let profile = evp_import::decode_as(
            evp_import::Format::ChromeTrace,
            include_bytes!("../../crates/cli/tests/fixtures/presentation.json"),
            evp_import::Limits::default(),
        )
        .unwrap();
        let track = profile.track_ids().next().unwrap();
        let display = profile.track_ids().nth(1).unwrap();
        let late = frame_match(&profile, track, 3).unwrap();
        assert_eq!(late.focus.frame.range(), 50_010_001..67_666_668);
        assert_eq!(
            late.phases,
            [
                Some(20_000),
                Some(10_000),
                Some(5_000),
                Some(30_000),
                Some(17_566_667)
            ]
        );
        assert_eq!(
            profile.track(track).spans()[late.focus.index as usize],
            late.focus.frame
        );
        let draw = profile.draws()[3];
        assert_eq!(draw.render_end.unwrap() - draw.target, 1_000_000);
        assert_eq!(draw.presented.unwrap() - draw.target, 33_333_334);
        assert!(profile.draws()[4].dispatch < late.focus.frame.end as i64);
        let on_time = frame_match(&profile, track, 0).unwrap();
        assert_eq!(on_time.focus.frame.range(), 10_000..300_000);
        assert_eq!(on_time.phases[4], Some(200_000));
        let dropped = frame_match(&profile, track, 4).unwrap();
        assert_eq!(dropped.focus.frame.range(), 66_676_668..66_966_668);
        assert!(profile.draws()[4].dropped && profile.draws()[4].presented.is_none());
        assert!(frame_match(&profile, display, 3).is_err());
        let no_interval = profile
            .draws()
            .iter()
            .position(|d| d.interval == 0)
            .unwrap();
        assert!(frame_match(&profile, track, no_interval).is_ok());
    }

    #[test]
    fn frame_match_fails_closed_for_ambiguous_or_unbounded_input() {
        use evp_model::{Builder, SymbolRef, TrackSpec};
        let make = |source, draws: Vec<Draw>, events: &[(&str, Range<u64>)]| {
            let mut b = Builder::new("temporal match");
            b.clock(0);
            let track = b
                .track(TrackSpec::new("UI", Kind::Intervals, Unit::Time).thread(Some(1), Some(1)))
                .unwrap();
            b.clock(1 << 55);
            for (name, span) in events {
                let symbol = b.symbol(SymbolRef::new(name)).unwrap();
                b.span(track, span.clone(), symbol, None).unwrap();
            }
            b.presentation(draws, source).unwrap();
            (b.finish().unwrap(), track)
        };
        let start = 1_u64 << 54;
        let dispatch = start as i64;
        let draw = Draw {
            render_end: Some(dispatch + 100),
            ..base(dispatch)
        };
        let valid = [
            ("frame", start + 1..start + 100),
            ("build", start + 1..start + 5),
            ("render", start + 10..start + 100),
        ];
        let (p, t) = make(Some((1, 1)), vec![draw], &valid);
        let found = frame_match(&p, t, 0).unwrap();
        assert_eq!(found.focus.frame.range(), start + 1..start + 100);
        assert_eq!(found.phases, [Some(4), None, None, None, Some(90)]);
        for source in [None, Some((0, 1)), Some((1, 0)), Some((2, 1))] {
            let (p, t) = make(source, vec![draw], &valid);
            assert!(frame_match(&p, t, 0).is_err());
        }
        for end in [None, Some(-1), Some(dispatch), Some(i64::MAX)] {
            let (p, t) = make(
                Some((1, 1)),
                vec![Draw {
                    render_end: end,
                    ..draw
                }],
                &valid,
            );
            assert!(frame_match(&p, t, 0).is_err());
        }
        let (p, t) = make(Some((1, 1)), vec![draw, draw], &valid);
        assert!(frame_match(&p, t, 0).is_err());
        assert!(frame_match(&p, t, 1).is_err());
        let mut ambiguous = valid.to_vec();
        ambiguous.push(valid[0].clone()); // equal range is nested by importer
        let (p, t) = make(Some((1, 1)), vec![draw], &ambiguous);
        assert!(frame_match(&p, t, 0).is_err());
        ambiguous.pop();
        ambiguous.push(valid[2].clone());
        let (p, t) = make(Some((1, 1)), vec![draw], &ambiguous);
        assert!(frame_match(&p, t, 0).is_err());
        ambiguous.pop();
        ambiguous.push(valid[1].clone());
        let (p, t) = make(Some((1, 1)), vec![draw], &ambiguous);
        assert_eq!(frame_match(&p, t, 0).unwrap().phases[0], None);
        let (p, t) = make(Some((1, 1)), vec![draw], &valid[1..]);
        assert!(frame_match(&p, t, 0).is_err());
        let (p, t) = make(Some((1, 1)), vec![draw], &valid[..2]);
        assert!(frame_match(&p, t, 0).is_err());
        let count = MAX_MATCH_SPANS as u64 + 1;
        let dense: Vec<_> = (0..count)
            .map(|i| ("work", start + i..start + i + 1))
            .collect();
        let (p, t) = make(
            Some((1, 1)),
            vec![Draw {
                render_end: Some(dispatch + count as i64),
                ..draw
            }],
            &dense,
        );
        assert_eq!(
            frame_match(&p, t, 0),
            Err("too many spans in observed work interval")
        );
    }

    #[test]
    fn brush_columns_match_half_open_bucket_oracle() {
        for shown in [0..100, 10..13, (1_u64 << 53)..((1_u64 << 53) + 100), 0..1] {
            for width in [1, 3, 7, 16] {
                for a in 0..width {
                    for b in 0..width {
                        let expected = (a != b)
                            .then(|| {
                                let pixels = a.min(b)..=a.max(b);
                                let selected: Vec<_> = shown
                                    .clone()
                                    .filter(|&at| {
                                        pixels.contains(&edge(&shown, width, at).min(width - 1))
                                    })
                                    .collect();
                                selected
                                    .first()
                                    .zip(selected.last())
                                    .map(|(&start, &end)| start..end + 1)
                            })
                            .flatten();
                        assert_eq!(
                            brushed_range(&shown, width, a, b),
                            expected,
                            "{shown:?}, {width}, {a}..{b}"
                        );
                    }
                }
            }
        }
        assert!(brushed_range(&(0..100), 0, 0, 1).is_none());
        assert!(brushed_range(&(10..10), 10, 0, 1).is_none());
        assert!(brushed_range(&(0..100), 10, 0, 10).is_none());
    }

    #[test]
    fn dense_and_sparse_projection_match_direct_oracle() {
        let draws: Vec<_> = (0..100_000)
            .map(|i| match i % 6 {
                0 => base(i / 3),
                1 => Draw {
                    presented: Some(i / 3 + 16),
                    ..base(i / 3)
                },
                2 => Draw {
                    presented: None,
                    dropped: true,
                    ..base(i / 3)
                },
                3 => Draw {
                    presented: None,
                    ..base(i / 3)
                },
                4 => Draw {
                    serial: None,
                    presented: None,
                    skipped: true,
                    ..base(i / 3)
                },
                _ => Draw {
                    interval: 0,
                    ..base(i / 3)
                },
            })
            .collect();
        let p = Projection::new(&draws).unwrap();
        for shown in [
            0..33334,
            1..33333,
            333..444,
            0..1,
            33333..33334,
            33334..33335,
        ] {
            for width in [1, 2, 17, 1536, 3840] {
                let mut actual = Vec::new();
                let mut expected = Vec::new();
                p.project(&draws, &shown, width, &mut actual);
                for (i, d) in draws
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| shown.contains(&tick(d)))
                {
                    let column = edge(&shown, width, tick(d)).min(width - 1);
                    if let Some(b) = expected
                        .last_mut()
                        .filter(|b: &&mut Bucket| b.column == column)
                    {
                        b.end = i + 1;
                        b.mask |= bit(d);
                    } else {
                        expected.push(Bucket {
                            column,
                            first: i,
                            end: i + 1,
                            mask: bit(d),
                        });
                    }
                }
                assert_eq!(actual, expected, "{shown:?} {width}");
            }
        }
    }
    #[test]
    fn actual_writer_rows_select_an_explicit_ui_track_and_exact_worker_range() {
        let bytes = include_bytes!("../../crates/cli/tests/fixtures/presentation.json");
        let load = |bytes: &[u8]| {
            evp_import::decode_as(
                evp_import::Format::ChromeTrace,
                bytes,
                evp_import::Limits::default(),
            )
            .unwrap()
        };
        let profile = Arc::new(load(bytes));
        assert_eq!(profile.presentation_source(), Some((1, 1)));
        assert_eq!(profile.draws().len(), 13);
        let source = profile
            .track_ids()
            .find(|&id| {
                let t = profile.track(id);
                t.thread().tid == Some(1) && t.kind() == Kind::Intervals
            })
            .unwrap();
        let display = profile
            .track_ids()
            .find(|&id| profile.track(id).thread().tid == Some(2))
            .unwrap();
        let overlapping = interval(&profile, source, 3).unwrap();
        assert_eq!(overlapping, 50_000_001..67_666_668);
        assert!(overlapping.end > tick(&profile.draws()[4])); // not exclusive frame cost
        assert!(interval(&profile, display, 3).is_err());
        let p = Projection::new(profile.draws()).unwrap();
        let mut buckets = Vec::new();
        let shown = 0..profile.duration();
        p.project(profile.draws(), &shown, 1, &mut buckets);
        assert_eq!(buckets[0].first, 0);
        assert_eq!(buckets[0].end, 13);
        assert_eq!(buckets[0].mask, 63);
        assert_eq!(rows_at(profile.draws(), &shown, 1, 0), 0..13);
        let at = edge(&shown, 1000, tick(&profile.draws()[3]));
        assert_eq!(rows_near(profile.draws(), &shown, 1000, at + 2, 3), 3..4);
        assert!(rows_near(profile.draws(), &shown, 1000, at + 8, 3).is_empty());
        let (wake, ready) = channel();
        let mut worker = scenes(
            profile.clone(),
            Arc::new(move || {
                let _ = wake.send(());
            }),
        )
        .unwrap();
        let request = |row| Scope {
            range: Some(interval(&profile, source, row).unwrap()),
            ..Scope::of([source])
        };
        worker.replace(request(0));
        let latest = request(3);
        worker.replace(latest.clone());
        while worker.busy() {
            ready
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            worker.update();
        }
        assert_eq!(worker.current().scope.as_ref(), Some(&latest));
        assert_eq!(worker.current().range, overlapping);
        // Zero's default is not an explicit source identifier: on an
        // otherwise equivalent trace without pid/tid, retain rows, not inference.
        let unknown = std::str::from_utf8(bytes)
            .unwrap()
            .replace("\"pid\":1,", "")
            .replace("\"tid\":1,", "")
            .replace("\"tid\":2,", "");
        let unknown = load(unknown.as_bytes());
        assert_eq!(unknown.draws().len(), 13);
        assert_eq!(unknown.presentation_source(), None);
        assert!(interval(&unknown, unknown.track_ids().next().unwrap(), 0).is_err());
    }
    #[test]
    fn explicit_zero_ids_cannot_prove_source_when_missing_ids_share_track() {
        let text = r#"{"traceEvents":[
          {"name":"Clock dispatch","ph":"i","pid":0,"tid":0,"ts":0,"args":{"target_ns":1000,"interval_ns":1000,"serial":1,"presented_ns":3000,"skipped":false,"dropped":false}},
          {"name":"render","ph":"X","pid":0,"tid":0,"ts":1,"dur":2},
          {"name":"unrelated missing IDs","ph":"X","ts":1.5,"dur":0.5}
        ]}"#;
        let profile = evp_import::decode_as(
            evp_import::Format::ChromeTrace,
            text.as_bytes(),
            evp_import::Limits::default(),
        )
        .unwrap();
        assert_eq!(profile.draws().len(), 1);
        assert_eq!(verdict(&profile.draws()[0]), Verdict::Late(1));
        let track = profile.track_ids().next().unwrap();
        assert!(
            profile
                .track(track)
                .spans()
                .iter()
                .any(|s| profile.symbol(s.symbol).name.as_ref() == "unrelated missing IDs")
        );
        assert_eq!(profile.presentation_source(), None);
        assert_eq!(
            interval(&profile, track, 0),
            Err("explicit source thread unavailable")
        );
        // Either ID alone being zero is also ambiguous because missing IDs
        // on the general timeline normalize to zero independently.
        for other in [
            text.replace(r#""pid":0"#, r#""pid":1"#),
            text.replace(r#""tid":0"#, r#""tid":1"#),
        ] {
            let profile = evp_import::decode_as(
                evp_import::Format::ChromeTrace,
                other.as_bytes(),
                evp_import::Limits::default(),
            )
            .unwrap();
            assert_eq!(profile.draws().len(), 1);
            assert_eq!(profile.presentation_source(), None);
        }
    }
}
