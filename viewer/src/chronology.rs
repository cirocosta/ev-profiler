//! A bounded chronological projection of one true recorded span track.
//! The index and scratch live only on the worker. A cell never invents a
//! duration or merges distinct occurrences into a guessed identity.
use evp_chart::latest::{Job, Latest};
use evp_model::{Kind, Profile, TrackId, Unit};
use std::{convert::Infallible, ops::Range, sync::Arc};

const MAX_CELLS: usize = 16_384;
const MAX_COLUMNS: usize = 8192;

#[derive(Clone, Copy, Default)]
struct Entry {
    span: u32,
    gaps: u32,
}
#[derive(Clone, Copy, Default)]
struct Cursor {
    next: u32,
    gaps: u32,
    end: u64,
}

struct Index {
    profile: Arc<Profile>,
    track: TrackId,
    offsets: Vec<u32>,
    entries: Vec<Entry>,
}

impl Index {
    fn build(profile: Arc<Profile>, track: TrackId, stopped: &dyn Fn() -> bool) -> Option<Self> {
        if !eligible(&profile, track) {
            return None;
        }
        let spans = profile.track(track).spans();
        let mut offsets = vec![0_u32];
        for (i, span) in spans.iter().enumerate() {
            if i % 4096 == 0 && stopped() {
                return None;
            }
            let depth = span.depth as usize + 1;
            if depth >= offsets.len() {
                offsets.resize(depth + 1, 0);
            }
            offsets[depth] += 1;
        }
        for i in 1..offsets.len() {
            offsets[i] = offsets[i].checked_add(offsets[i - 1])?;
        }
        let mut cursors: Vec<_> = offsets[..offsets.len() - 1]
            .iter()
            .map(|&next| Cursor {
                next,
                ..Cursor::default()
            })
            .collect();
        let mut entries = vec![Entry::default(); spans.len()];
        for (i, span) in spans.iter().enumerate() {
            if i % 4096 == 0 && stopped() {
                return None;
            }
            let depth = span.depth as usize;
            let cursor = &mut cursors[depth];
            if cursor.next != offsets[depth] && cursor.end < span.start {
                cursor.gaps += 1;
            }
            entries[cursor.next as usize] = Entry {
                span: u32::try_from(i).ok()?,
                gaps: cursor.gaps,
            };
            cursor.next += 1;
            cursor.end = span.end;
        }
        (!stopped()).then_some(Self {
            profile,
            track,
            offsets,
            entries,
        })
    }
    fn rows(&self) -> usize {
        self.offsets.len() - 1
    }
    fn row(&self, depth: usize) -> &[Entry] {
        &self.entries[self.offsets[depth] as usize..self.offsets[depth + 1] as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Gap,
    One { index: u32, partial: bool },
    Mixed { partial: bool },
}
#[derive(Clone, Copy)]
struct Boundary {
    floor: u64,
    ceil: u64,
}

#[derive(Default)]
struct Scratch {
    edges: Vec<Boundary>,
}
#[derive(Default)]
pub struct Grid {
    pub rows: Range<usize>,
    pub width: usize,
    pub cells: Vec<Cell>,
}
/// Count a monotone prefix with work proportional to the distance advanced,
/// not to the whole row's remaining suffix.
fn ahead<T>(items: &[T], before: impl Fn(&T) -> bool) -> usize {
    let mut far = 1;
    while far <= items.len() && before(&items[far - 1]) {
        far *= 2;
    }
    let near = far / 2;
    near + items[near..(far - 1).min(items.len())].partition_point(before)
}

// Grow reusable storage geometrically, but never request a capacity larger
// than its policy bound. Without this, Vec::reserve can double past the cap
// as a narrow view is resized into a large one.
fn reserve_bounded<T>(items: &mut Vec<T>, needed: usize, max: usize) {
    debug_assert!(items.is_empty() && needed <= max);
    if items.capacity() < needed {
        items.reserve_exact(needed.next_power_of_two().min(max));
    }
}

fn project(
    index: &Index,
    viewport: &Viewport,
    scratch: &mut Scratch,
    grid: &mut Grid,
    stopped: &dyn Fn() -> bool,
) -> bool {
    debug_assert_eq!(index.track, viewport.track);
    let spans = index.profile.track(index.track).spans();
    let shown = &viewport.clock;
    let rows = viewport.rows.start.min(index.rows())..viewport.rows.end.min(index.rows());
    let width = viewport.columns;
    grid.cells.clear();
    grid.rows = rows.clone();
    grid.width = if rows.is_empty() || shown.is_empty() {
        0
    } else {
        width.min(MAX_COLUMNS).min(MAX_CELLS / rows.len())
    };
    let width = grid.width;
    if width == 0 {
        return !stopped();
    }
    reserve_bounded(&mut grid.cells, width * rows.len(), MAX_CELLS);
    scratch.edges.clear();
    reserve_bounded(&mut scratch.edges, width + 1, MAX_COLUMNS + 1);
    let span = u128::from(shown.end - shown.start);
    let div = width as u128;
    for x in 0..=width {
        let numerator = x as u128 * span;
        scratch.edges.push(Boundary {
            floor: shown.start + (numerator / div) as u64,
            ceil: shown.start + numerator.div_ceil(div) as u64,
        });
    }
    let item = |e: Entry| &spans[e.span as usize];
    for row in rows {
        let entries = index.row(row);
        let mut first = entries.partition_point(|&entry| item(entry).end <= shown.start);
        for (x, edges) in scratch.edges.windows(2).enumerate() {
            if x % 256 == 0 && stopped() {
                return false;
            }
            let left = edges[0].floor;
            let right = edges[1].ceil;
            // A native clock tick is integral, but the boundaries of a pixel are rational.
            // Intersect iff end > floor(left) and start < ceil(right).
            if first < entries.len() && item(entries[first]).end <= left {
                // The previous pixel left `first` on its last overlap, or
                // the next future interval if empty. At most this one ends
                // by the shared boundary; a second would also have overlapped.
                first += 1;
            }
            let cell = if first == entries.len() || item(entries[first]).start >= right {
                Cell::Gap
            } else {
                let entry = entries[first];
                let start = item(entry).start;
                if first + 1 == entries.len() || item(entries[first + 1]).start >= right {
                    Cell::One {
                        index: entry.span,
                        partial: start > left || item(entry).end < right,
                    }
                } else {
                    // Save the last overlap for the next pixel. Exponential
                    // search keeps dense buckets local and sparse ones cheap.
                    first += ahead(&entries[first + 1..], |&e| item(e).start < right);
                    let end = entries[first];
                    Cell::Mixed {
                        partial: start > left || item(end).end < right || entry.gaps != end.gaps,
                    }
                }
            };
            grid.cells.push(cell);
        }
    }
    !stopped()
}

/// A source span has both ends in the recording. Exclusive interval
/// samples, sampled stacks and aggregate weights cannot establish an
/// ancestor's actual open duration.
pub fn eligible(profile: &Profile, track: TrackId) -> bool {
    let track = profile.track(track);
    track.kind() == Kind::Intervals && track.unit() == Unit::Time && !track.spans().is_empty()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Viewport {
    pub track: TrackId,
    pub clock: Range<u64>,
    pub rows: Range<usize>,
    pub columns: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub revision: u64,
    pub viewport: Viewport,
}

pub enum Request {
    Inactive,
    View(Key),
}
#[derive(Default)]
pub struct Scene {
    pub key: Option<Key>,
    pub depths: usize,
    pub grid: Grid,
}

pub struct Chronologies {
    profile: Arc<Profile>,
    index: Option<Index>,
    scratch: Scratch,
}

impl Job for Chronologies {
    type Request = Request;
    type Output = Scene;
    type Error = Infallible;
    fn run(
        &mut self,
        request: &Request,
        scene: &mut Scene,
        stopped: &dyn Fn() -> bool,
    ) -> Result<bool, Infallible> {
        scene.key = None;
        let Request::View(key) = request else {
            // Release cold index memory on this worker, never by joining or
            // dropping it on the UI thread when modes change.
            self.index = None;
            scene.grid.cells.clear();
            scene.grid.width = 0;
            scene.depths = 0;
            return Ok(!stopped());
        };
        let track = key.viewport.track;
        if self.index.as_ref().is_none_or(|index| index.track != track) {
            // Do not coexist with a second large track index.
            self.index = None;
            self.index = Index::build(self.profile.clone(), track, stopped);
        }
        let Some(index) = &self.index else {
            return Ok(false);
        };
        if !project(
            index,
            &key.viewport,
            &mut self.scratch,
            &mut scene.grid,
            stopped,
        ) || stopped()
        {
            return Ok(false);
        }
        scene.depths = index.rows();
        scene.key = Some(key.clone());
        Ok(true)
    }
}

pub fn start(
    profile: Arc<Profile>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<Latest<Chronologies>> {
    Latest::start(
        Chronologies {
            profile,
            index: None,
            scratch: Scratch::default(),
        },
        wake,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use evp_model::{Builder, PathId, Span, SymbolRef, TrackSpec};
    use std::cell::Cell as Count;

    // Independent rational intersection and covered-length oracle, not the
    // projection's floor/ceil, gap prefix or cursor assumptions.
    fn oracle(spans: &[Span], clock: &Range<u64>, depth: usize, width: usize, col: usize) -> Cell {
        let scale = width as u128;
        let step = u128::from(clock.end - clock.start);
        let left = u128::from(clock.start) * scale + col as u128 * step;
        let right = left + step;
        let (mut count, mut covered, mut index) = (0, 0, 0);
        for (id, span) in spans
            .iter()
            .enumerate()
            .filter(|(_, span)| span.depth as usize == depth)
        {
            let start = (u128::from(span.start) * scale).max(left);
            let end = (u128::from(span.end) * scale).min(right);
            if start < end {
                count += 1;
                covered += end - start;
                index = id as u32;
            }
        }
        match count {
            0 => Cell::Gap,
            1 => Cell::One {
                index,
                partial: covered != step,
            },
            _ => Cell::Mixed {
                partial: covered != step,
            },
        }
    }
    fn check(
        profile: &Arc<Profile>,
        track: TrackId,
        clock: Range<u64>,
        rows: Range<usize>,
        columns: usize,
    ) {
        let index = Index::build(profile.clone(), track, &|| false).unwrap();
        let viewport = Viewport {
            track,
            clock,
            rows,
            columns,
        };
        let mut grid = Grid::default();
        let mut scratch = Scratch::default();
        assert!(project(&index, &viewport, &mut scratch, &mut grid, &|| {
            false
        }));
        assert!(grid.cells.capacity() <= MAX_CELLS);
        for (r, row) in grid.rows.clone().enumerate() {
            for x in 0..grid.width {
                assert_eq!(
                    grid.cells[r * grid.width + x],
                    oracle(
                        profile.track(track).spans(),
                        &viewport.clock,
                        row,
                        grid.width,
                        x
                    )
                );
            }
        }
    }
    #[test]
    fn actual_writer_matches_rational_coverage_and_source_identity() {
        let p = Arc::new(
            evp_import::decode_as(
                evp_import::Format::ChromeTrace,
                include_bytes!("../../crates/cli/tests/fixtures/presentation.json"),
                evp_import::Limits::default(),
            )
            .unwrap(),
        );
        let t = p.track_ids().next().unwrap();
        for w in [1, 17, 97] {
            check(&p, t, 0..p.duration(), 0..4, w);
            check(&p, t, 50_000_001..50_100_001, 0..4, w);
        }
    }
    fn explicit_fixture() -> (Arc<Profile>, TrackId, TrackId, TrackId) {
        let mut b = Builder::new("test");
        b.clock(0);
        let t = b
            .track(TrackSpec::new("first", Kind::Intervals, Unit::Time))
            .unwrap();
        let second = b
            .track(TrackSpec::new("second", Kind::Intervals, Unit::Time))
            .unwrap();
        let unsupported = b
            .track(TrackSpec::new("exclusive", Kind::Intervals, Unit::Time))
            .unwrap();
        let s = b.symbol(SymbolRef::new("same")).unwrap();
        let k = (1_u64 << 54) + 173;
        for (a, z, label) in [
            (0, 500, "outer"),
            (0, 500, "equal nested"),
            (0, 20, "first"),
            (20, 30, "touching"),
            (36, 50, "gap"),
            (100, 150, "repeat"),
            (200, 350, "repeat"),
            (530, 600, "other root"),
        ] {
            b.span(t, k + a..k + z, s, Some(label)).unwrap();
        }
        b.span(second, k + 20..k + 30, s, None).unwrap();
        let path = b.push(PathId::ROOT, s).unwrap();
        b.interval(unsupported, k..k + 600, path).unwrap();
        (Arc::new(b.finish().unwrap()), t, second, unsupported)
    }
    #[test]
    fn nested_equal_ranges_gaps_touching_high_clock_and_unsupported() {
        let (p, t, _, unsupported) = explicit_fixture();
        let k = (1_u64 << 54) + 173;
        assert!(!eligible(&p, unsupported));
        assert!(Index::build(p.clone(), unsupported, &|| false).is_none());
        for range in [
            k..k + 650,
            k + 15..k + 30,
            k + 15..k + 45,
            k + 21..k + 22,
            k + 505..k + 530,
            0..u64::MAX,
        ] {
            for width in [1, 2, 3, 17, 83] {
                check(&p, t, range.clone(), 0..5, width);
            }
        }
        let i = Index::build(p.clone(), t, &|| false).unwrap();
        let mut grid = Grid::default();
        let mut scratch = Scratch::default();
        let v = Viewport {
            track: t,
            clock: k + 15..k + 45,
            rows: 0..3,
            columns: 1,
        };
        assert!(project(&i, &v, &mut scratch, &mut grid, &|| false));
        assert_eq!(
            grid.cells,
            [
                Cell::One {
                    index: 0,
                    partial: false
                },
                Cell::One {
                    index: 1,
                    partial: false
                },
                Cell::Mixed { partial: true }
            ]
        );
    }
    #[test]
    fn job_key_track_replacement_inactive_and_final_cancellation() {
        let (p, t, second, _) = explicit_fixture();
        let k = (1_u64 << 54) + 173;
        let mut job = Chronologies {
            profile: p.clone(),
            index: None,
            scratch: Scratch::default(),
        };
        let mut scene = Scene::default();
        let request = |revision, track| {
            Request::View(Key {
                revision,
                viewport: Viewport {
                    track,
                    clock: k..k + 600,
                    rows: 0..4,
                    columns: 17,
                },
            })
        };
        assert!(job.run(&request(1, t), &mut scene, &|| false).unwrap());
        assert_eq!(scene.key.as_ref().unwrap().revision, 1);
        assert_eq!(job.index.as_ref().unwrap().track, t);
        let calls = Count::new(0);
        assert!(
            !job.run(&request(2, second), &mut scene, &|| {
                calls.set(calls.get() + 1);
                calls.get() >= 3
            })
            .unwrap()
        );
        assert!(scene.key.is_none());
        assert!(
            job.index.is_none(),
            "final index check must honor cancellation"
        );
        assert!(job.run(&request(3, second), &mut scene, &|| false).unwrap());
        assert_eq!(scene.key.as_ref().unwrap().viewport.track, second);
        let calls = Count::new(0);
        assert!(
            !job.run(&request(4, second), &mut scene, &|| {
                calls.set(calls.get() + 1);
                calls.get() >= 2
            })
            .unwrap()
        );
        assert!(
            scene.key.is_none(),
            "final projection check must honor cancellation"
        );
        assert!(job.run(&Request::Inactive, &mut scene, &|| false).unwrap());
        assert!(job.index.is_none());
        assert!(scene.key.is_none());
    }
    #[test]
    fn adaptive_budget_preserves_depth_and_reuses_bounded_storage() {
        let mut b = Builder::new("deep");
        let t = b
            .track(TrackSpec::new("traces", Kind::Intervals, Unit::Time))
            .unwrap();
        let s = b.symbol(SymbolRef::new("frame")).unwrap();
        for _ in 0..1024 {
            b.span(t, 0..1000, s, None).unwrap();
        }
        let p = Arc::new(b.finish().unwrap());
        let i = Index::build(p.clone(), t, &|| false).unwrap();
        assert_eq!(i.rows(), 1024);
        let mut grid = Grid::default();
        let mut scratch = Scratch::default();
        for (columns, rows) in [(1536, 1), (3840, 30), (8192, 1024), (8192, 1)] {
            let viewport = Viewport {
                track: t,
                clock: 100..800,
                rows: 0..rows,
                columns,
            };
            assert!(project(&i, &viewport, &mut scratch, &mut grid, &|| false));
            assert_eq!(grid.width, columns.min(MAX_CELLS / rows));
            assert!(grid.cells.capacity() <= MAX_CELLS);
            assert!(scratch.edges.capacity() <= MAX_COLUMNS + 1);
            assert!(
                grid.cells
                    .iter()
                    .all(|c| matches!(c, Cell::One { partial: false, .. })),
                "left-crossing ancestors remain"
            );
        }
    }
}
