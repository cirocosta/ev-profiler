//! Per-window feedback and observed earlier frame-work overlap. Never a
//! causal CPU attribution: a work hull includes unmeasured time between
//! build and render; unselected windows and other work are not represented.
use crate::{Presentation, presentation_rows, presentation_text};
use evp_model::{MultiPresentation, Profile};
use serde::Serialize;
use std::fmt::Write;

#[derive(Debug, Serialize)]
pub struct MultiWindowReport {
    pub origin_ns: u64,
    pub incomplete: bool,
    pub windows: Vec<WindowReport>,
}

#[derive(Debug, Serialize)]
pub struct WindowReport {
    pub window_id: u64,
    pub draws: usize,
    pub overflow: u64,
    pub evicted: u64,
    pub incomplete: bool,
    pub presentation: Option<Presentation>,
    pub observed_overlap: Option<Overlap>,
}

#[derive(Debug, Serialize)]
pub struct Overlap {
    pub draws_with_overlap: u64,
    /// Sum over the receiving draws, not unique time on the UI thread.
    pub sum_ns: u128,
    pub max_ns: u64,
    pub max_frame_seq: Option<u64>,
}

#[derive(Clone, Copy)]
struct Interval {
    start: i64,
    end: i64,
    seq: u64,
    prefix: u64,
}

fn duration(start: i64, end: i64) -> u64 {
    u64::try_from(i128::from(end) - i128::from(start)).expect("ordered i64 times fit u64")
}

/// Validate the global nonreentrant order before attributing any overlap.
/// At most four heads, no sorted duplicate table of all captures.
fn work_index(capture: &MultiPresentation) -> Option<Vec<Vec<Interval>>> {
    if !(2..=4).contains(&capture.windows.len())
        || capture.incomplete
        || capture.windows.iter().any(|w| {
            w.incomplete || w.overflow != 0 || w.evicted != 0 || w.draws.len() != w.work.len()
        })
    {
        return None;
    }
    let mut indexes: Vec<Vec<Interval>> = capture
        .windows
        .iter()
        .map(|w| Vec::with_capacity(w.draws.len()))
        .collect();
    let mut cursors = [0; 4];
    let mut end = i64::MIN;
    while let Some((window, _)) = capture
        .windows
        .iter()
        .enumerate()
        .filter_map(|(i, w)| Some((i, w.work.get(cursors[i])?.sequence)))
        .min_by_key(|&(_, seq)| seq)
    {
        let i = cursors[window];
        cursors[window] += 1;
        let w = &capture.windows[window];
        let draw = w.draws.get(i)?;
        let work = w.work[i];
        let start = work.build_begin?;
        // If a frame dispatches during earlier frame work, the captured
        // thread is nested or the timing is inconsistent. Don't count it.
        if draw.dispatch < end || start < draw.dispatch {
            return None;
        }
        end = draw.render_end?;
        if end < start {
            return None;
        }
        let rows = &mut indexes[window];
        let prefix = rows.last().map_or(0, |r| r.prefix);
        let prefix = prefix.checked_add(duration(start, end))?;
        rows.push(Interval {
            start,
            end,
            seq: work.sequence,
            prefix,
        });
    }
    Some(indexes)
}

/// An interval's intersection with the receiving target→dispatch range.
/// Prefix sums make the interior constant cost; binary searches bound
/// the range to earlier sequence numbers and to the receiving draw.
fn overlap(rows: &[Interval], target: i64, dispatch: i64, seq: u64) -> u64 {
    if target >= dispatch {
        return 0;
    }
    let first = rows.partition_point(|r| r.end <= target);
    let last = rows.partition_point(|r| r.start < dispatch && r.seq < seq);
    if first >= last {
        return 0;
    }
    let a = rows[first];
    let b = rows[last - 1];
    let before = if first == 0 {
        0
    } else {
        rows[first - 1].prefix
    };
    (b.prefix - before)
        - duration(a.start, a.start.max(target))
        - duration(b.end.min(dispatch), b.end)
}

pub fn multi_window_presentation(profile: &Profile) -> Option<MultiWindowReport> {
    let capture = profile.multi_presentation()?;
    let indexes = work_index(capture);
    let windows = capture
        .windows
        .iter()
        .enumerate()
        .map(|(i, window)| {
            let complete = !window.incomplete
                && window.overflow == 0
                && window.evicted == 0
                && window.draws.is_sorted_by_key(|d| d.dispatch);
            let presentation = complete.then(|| presentation_rows(&window.draws)).flatten();
            let observed_overlap =
                indexes
                    .as_ref()
                    .filter(|_| !window.draws.is_empty())
                    .map(|indexes| {
                        let mut out = Overlap {
                            draws_with_overlap: 0,
                            sum_ns: 0,
                            max_ns: 0,
                            max_frame_seq: None,
                        };
                        for (d, work) in window.draws.iter().zip(&window.work) {
                            let ns: u64 = indexes
                                .iter()
                                .enumerate()
                                .filter(|(j, _)| *j != i)
                                .map(|(_, rows)| overlap(rows, d.target, d.dispatch, work.sequence))
                                .sum();
                            out.sum_ns += u128::from(ns);
                            if ns != 0 {
                                out.draws_with_overlap += 1;
                            }
                            if ns > out.max_ns {
                                out.max_ns = ns;
                                out.max_frame_seq = Some(work.sequence);
                            }
                        }
                        out
                    });
            WindowReport {
                window_id: window.window_id,
                draws: window.draws.len(),
                overflow: window.overflow,
                evicted: window.evicted,
                incomplete: window.incomplete,
                presentation,
                observed_overlap,
            }
        })
        .collect();
    Some(MultiWindowReport {
        origin_ns: capture.origin_ns,
        incomplete: capture.incomplete,
        windows,
    })
}

pub fn multi_window_presentation_text(report: &MultiWindowReport) -> String {
    let mut out = format!(
        "Multi-window presentation | shared monotonic origin {} ns, {} windows\n",
        report.origin_ns,
        report.windows.len()
    );
    if report.incomplete {
        out.push_str("Capture incomplete; observed overlap unknown.\n");
    }
    for window in &report.windows {
        writeln!(
            out,
            "\nWindow {} | {} captured draws, {} overflow, {} evicted{}",
            window.window_id,
            window.draws,
            window.overflow,
            window.evicted,
            if window.incomplete {
                ", incomplete"
            } else {
                ""
            }
        )
        .unwrap();
        if let Some(p) = &window.presentation {
            out.push_str(&presentation_text(p));
        } else {
            out.push_str("Presentation unknown (no draws or incomplete capture).\n");
        }
        if let Some(o) = &window.observed_overlap {
            writeln!(
                out,
                "Observed earlier other-window work overlap: {} {}, {} ns sum over draws, {} ns max",
                o.draws_with_overlap,
                if o.draws_with_overlap == 1 { "draw" } else { "draws" },
                o.sum_ns,
                o.max_ns
            ).unwrap();
        } else {
            out.push_str("Observed earlier other-window work overlap: unknown.\n");
        }
    }
    out.push_str("Overlap is an observed upper bound on selected earlier frame-work hulls, not CPU time, causal delay, or physical FPS.\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_overlap_matches_brute_force_on_boundaries_and_sequence_cuts() {
        let mut prefix = 0;
        let rows: Vec<_> = [(0, 0), (0, 5), (8, 12), (12, 14), (19, 20)]
            .into_iter()
            .enumerate()
            .map(|(i, (start, end))| {
                prefix += duration(start, end);
                Interval {
                    start,
                    end,
                    seq: i as u64 + 1,
                    prefix,
                }
            })
            .collect();
        for target in -3..=23 {
            for dispatch in -3..=23 {
                for seq in 0..=7 {
                    let expected = rows
                        .iter()
                        .filter(|r| r.seq < seq)
                        .map(|r| {
                            let start = target.max(r.start);
                            let end = dispatch.min(r.end);
                            if end > start { duration(start, end) } else { 0 }
                        })
                        .sum::<u64>();
                    assert_eq!(
                        overlap(&rows, target, dispatch, seq),
                        expected,
                        "target {target}, dispatch {dispatch}, seq {seq}"
                    );
                }
            }
        }
    }
}
