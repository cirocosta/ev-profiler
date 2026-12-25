//! Whole-recording toolkit presentation diagnostics. The rows describe
//! the display feedback, not CPU sample cost or render completion.

use evp_model::{Draw, Profile};
use serde::Serialize;
use std::cmp::{Ordering, Reverse};
use std::fmt::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    OnTime,
    Late(u64),
    Dropped,
    Missing,
    Unsubmitted,
    NoInterval,
}

/// A healthy draw is shown within 1.5 refreshes after its target, as
/// in EV UI's host feedback rule. Zero-interval draws cannot be judged.
pub fn verdict(draw: &Draw) -> Verdict {
    if draw.serial.is_none() || draw.skipped {
        return Verdict::Unsubmitted;
    }
    if draw.dropped {
        return Verdict::Dropped;
    }
    let Some(presented) = draw.presented else {
        return Verdict::Missing;
    };
    if draw.interval == 0 {
        return Verdict::NoInterval;
    }
    let lag = i128::from(presented) - i128::from(draw.target);
    let interval = i128::from(draw.interval);
    let slack = interval + interval / 2;
    match u128::try_from(lag - slack) {
        Ok(over) if over > 0 => {
            Verdict::Late(u64::try_from(over.div_ceil(interval.unsigned_abs())).unwrap_or(u64::MAX))
        }
        _ => Verdict::OnTime,
    }
}

/// A refresh count as the exact signed nanoseconds divided by a
/// positive interval. The lag is the difference of two i64 ticks, so
/// its unsigned magnitude fits u64 and cross-products fit u128.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RefreshRatio {
    pub lag_ns: i128,
    pub interval_ns: u64,
}

impl RefreshRatio {
    fn compare(a: &Self, b: &Self) -> Ordering {
        let by_sign = a.lag_ns.signum().cmp(&b.lag_ns.signum());
        if by_sign != Ordering::Equal {
            return by_sign;
        }
        let left = a.lag_ns.unsigned_abs() * u128::from(b.interval_ns);
        let right = b.lag_ns.unsigned_abs() * u128::from(a.interval_ns);
        let magnitude = left.cmp(&right);
        let order = if a.lag_ns < 0 {
            magnitude.reverse()
        } else {
            magnitude
        };
        // Equal ratios still pick a deterministic integer representation.
        order
            .then_with(|| a.lag_ns.cmp(&b.lag_ns))
            .then_with(|| a.interval_ns.cmp(&b.interval_ns))
    }

    #[allow(clippy::cast_precision_loss)] // only the human-readable rendering rounds
    fn refreshes(self) -> f64 {
        self.lag_ns as f64 / self.interval_ns as f64
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Distribution {
    pub p50: RefreshRatio,
    pub p95: RefreshRatio,
    pub max: RefreshRatio,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct PresentationGap {
    pub start_ns: i64,
    pub end_ns: i64,
    pub span_ns: u64,
    pub interval_ns: u64,
    pub serial: Option<u64>,
    pub verdict: Verdict,
    pub render_from_target_ns: Option<i128>,
    pub between: usize,
}

#[derive(Debug, Serialize)]
pub struct Presentation {
    pub draws: usize,
    pub on_time: u64,
    pub late: u64,
    pub dropped: u64,
    pub missing: u64,
    pub unsubmitted: u64,
    pub repeated: Option<u64>,
    pub no_interval: u64,
    pub longest_late_run: u64,
    pub worst_late_refreshes: u64,
    pub not_dispatched: Option<u64>,
    pub displayed: usize,
    pub long_gap_count: usize,
    pub behind_target: Option<Distribution>,
    pub age_at_display: Option<Distribution>,
    /// At most ten, longest by time then earliest.
    pub long_gaps: Vec<PresentationGap>,
}

struct Shown {
    at: i64,
    interval: u64,
    first: usize,
    last: usize,
}

const GAPS: usize = 10;

fn gaps(draws: &[Draw]) -> (usize, usize, Vec<PresentationGap>) {
    let mut rows: Vec<_> = draws
        .iter()
        .enumerate()
        .filter_map(|(i, d)| Some((d.presented?, d.interval, i)))
        .collect();
    rows.sort_unstable();
    // Repeated display times count once. Keep the slower adjacent refresh
    // and first/last file-order row, even when feedback arrives out of order.
    let shown = rows.chunk_by(|a, b| a.0 == b.0).map(|group| Shown {
        at: group[0].0,
        interval: group.iter().map(|r| r.1).max().unwrap_or_default(),
        first: group.iter().map(|r| r.2).min().unwrap_or_default(),
        last: group.iter().map(|r| r.2).max().unwrap_or_default(),
    });
    let mut seen = 0;
    let mut count = 0;
    let mut previous: Option<Shown> = None;
    let mut longest: Vec<PresentationGap> = Vec::with_capacity(GAPS);
    for b in shown {
        seen += 1;
        if let Some(a) = previous {
            let interval = a.interval.max(b.interval);
            let span = u64::try_from(i128::from(b.at) - i128::from(a.at))
                .expect("distinct sorted display times fit u64");
            if interval > 0 && 2 * u128::from(span) >= 3 * u128::from(interval) {
                count += 1;
                let draw = &draws[b.first];
                let row = PresentationGap {
                    start_ns: a.at,
                    end_ns: b.at,
                    span_ns: span,
                    interval_ns: interval,
                    serial: draw.serial,
                    verdict: verdict(draw),
                    render_from_target_ns: draw
                        .render_end
                        .filter(|_| draw.interval > 0)
                        .map(|end| i128::from(end) - i128::from(draw.target)),
                    between: b.first.saturating_sub(a.last + 1),
                };
                let key = |g: &PresentationGap| (Reverse(g.span_ns), g.start_ns);
                let at = longest.partition_point(|g| key(g) <= key(&row));
                if at < GAPS {
                    if longest.len() == GAPS {
                        longest.pop();
                    }
                    longest.insert(at, row);
                }
            }
        }
        previous = Some(b);
    }
    (seen, count, longest)
}

// Targets at least one interval after a requested draw ended are the
// refreshes that could have dispatched the next frame. A render running
// past a target is its own delay, not a host wake failure. Older or mixed
// writers cannot say whether every draw asked for the next frame.
fn undispatched(draws: &[Draw]) -> Option<u64> {
    if draws.first()?.next.is_none() || draws.windows(2).any(|pair| pair[0].next.is_none()) {
        return None;
    }
    let mut count = 0_u64;
    for pair in draws.windows(2) {
        let [a, b] = pair else { unreachable!() };
        if a.next != Some(true) || a.interval == 0 {
            continue;
        }
        let interval = i128::from(a.interval);
        let target = i128::from(a.target);
        let steps = (i128::from(b.target) - target + interval / 2).div_euclid(interval);
        let idle = i128::from(a.render_end?) + interval - target;
        let first = (idle + interval - 1).div_euclid(interval).max(1);
        if let Ok(skipped) = u64::try_from(steps - first) {
            count = count.checked_add(skipped)?;
        }
    }
    Some(count)
}

fn distribution(draws: &[Draw], from: impl Fn(&Draw) -> i64) -> Option<Distribution> {
    let mut values: Vec<_> = draws
        .iter()
        .filter(|d| d.interval > 0)
        .filter_map(|d| {
            Some(RefreshRatio {
                lag_ns: i128::from(d.presented?) - i128::from(from(d)),
                interval_ns: d.interval,
            })
        })
        .collect();
    values.sort_unstable_by(RefreshRatio::compare);
    let max = *values.last()?;
    let rank = |p: usize| values[(values.len() * p).div_ceil(100) - 1];
    Some(Distribution {
        p50: rank(50),
        p95: rank(95),
        max,
    })
}

/// The complete toolkit presentation table, never filtered by CPU track
/// selection or a sample range (those do not delimit host feedback).
pub fn presentation(profile: &Profile) -> Option<Presentation> {
    presentation_rows(profile.draws())
}

pub(crate) fn presentation_rows(draws: &[Draw]) -> Option<Presentation> {
    if draws.is_empty() {
        return None;
    }
    let mut count = [0_u64; 6];
    let (mut run, mut longest, mut worst) = (0, 0, 0);
    for draw in draws {
        let judgment = verdict(draw);
        let slot = match judgment {
            Verdict::OnTime => 0,
            Verdict::Late(_) => 1,
            Verdict::Dropped => 2,
            Verdict::Missing => 3,
            Verdict::Unsubmitted => 4,
            Verdict::NoInterval => 5,
        };
        count[slot] += 1;
        match judgment {
            Verdict::Late(n) => {
                run += 1;
                longest = longest.max(run);
                worst = worst.max(n);
            }
            Verdict::OnTime => run = 0,
            _ => {}
        }
    }
    let (displayed, long_gap_count, long_gaps) = gaps(draws);
    Some(Presentation {
        draws: draws.len(),
        on_time: count[0],
        late: count[1],
        dropped: count[2],
        missing: count[3],
        unsubmitted: count[4],
        no_interval: count[5],
        longest_late_run: longest,
        worst_late_refreshes: worst,
        repeated: draws
            .iter()
            .try_fold(0, |n, draw| Some(n + u64::from(draw.repeats?))),
        not_dispatched: undispatched(draws),
        displayed,
        long_gap_count,
        behind_target: distribution(draws, |d| d.target),
        age_at_display: distribution(draws, |d| d.dispatch),
        long_gaps,
    })
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The text rendering retains the previous EV UI presentation report's
/// terminology, thresholds, ordering and units.
pub fn presentation_text(p: &Presentation) -> String {
    let mut out = String::new();
    writeln!(
        out,
        "Presentation  |  {}, whole recording",
        plural(p.draws as u64, "draw", "draws")
    )
    .unwrap();
    let row = |out: &mut String, label: &str, n: u64, note: &str| {
        writeln!(out, "{label:<14}{n:>7}   {note}").unwrap();
    };
    row(
        &mut out,
        "On time",
        p.on_time,
        "shown at most 1.5 refreshes after target_ns",
    );
    let mut late = String::from("shown more than 1.5 refreshes after target_ns");
    if p.late > 0 {
        write!(
            late,
            ", longest run {} (ended only by an on-time draw), worst {} late",
            p.longest_late_run,
            plural(p.worst_late_refreshes, "refresh", "refreshes")
        )
        .unwrap();
    }
    row(&mut out, "Late", p.late, &late);
    row(&mut out, "Dropped", p.dropped, "dropped: true");
    row(
        &mut out,
        "Missing",
        p.missing,
        "serial set, presented_ns null",
    );
    row(
        &mut out,
        "Unsubmitted",
        p.unsubmitted,
        "serial null or skipped: true",
    );
    if let Some(n) = p.repeated {
        row(
            &mut out,
            "Repeated",
            n,
            "driver reuse eligible; measured draw still attempted",
        );
    }
    if p.no_interval > 0 {
        row(
            &mut out,
            "No interval",
            p.no_interval,
            "shown, interval_ns 0: no refresh to judge by",
        );
    }
    if let Some(n) = p.not_dispatched {
        row(
            &mut out,
            "Not dispatched",
            n,
            "no dispatch for target_ns at least one interval after the render end of a draw that asked",
        );
    }
    row(
        &mut out,
        "Displayed",
        p.displayed as u64,
        &format!(
            "distinct presented_ns, long gaps {} (next presented_ns at least 1.5 * interval_ns later, the largest nonzero interval_ns shown at either time)",
            p.long_gap_count
        ),
    );
    if p.displayed == 0 {
        writeln!(out, "No draw reached the display.").unwrap();
    }
    distribution_text(&mut out, p);
    gap_text(&mut out, &p.long_gaps);
    out
}

fn distribution_text(out: &mut String, p: &Presentation) {
    for (d, label, formula) in [
        (
            p.behind_target,
            "Behind target",
            "(presented_ns - target_ns) / interval_ns",
        ),
        (
            p.age_at_display,
            "Age at display",
            "(presented_ns - 1000 * ts) / interval_ns",
        ),
    ] {
        if let Some(d) = d {
            writeln!(
                out,
                "{label:<17}p50 {:.3}   p95 {:.3}   max {:.3} refreshes   {formula}",
                d.p50.refreshes(),
                d.p95.refreshes(),
                d.max.refreshes()
            )
            .unwrap();
        }
    }
}

#[allow(clippy::cast_precision_loss)] // text only
fn gap_text(out: &mut String, gaps: &[PresentationGap]) {
    if gaps.is_empty() {
        return;
    }
    writeln!(out, "\nLong gaps  |  next presented_ns at least 1.5 * interval_ns later, longest first, at most {GAPS}").unwrap();
    writeln!(
        out,
        "{:>12}  {:>12}  {:>10}   Ended by",
        "Start ms", "End ms", "Refreshes"
    )
    .unwrap();
    for gap in gaps {
        let mut text = gap
            .serial
            .map_or_else(|| "no serial".into(), |serial| format!("serial {serial}"));
        text.push_str(
            match gap.verdict {
                Verdict::OnTime => ", on time".into(),
                Verdict::Late(n) => format!(", {} late", plural(n, "refresh", "refreshes")),
                Verdict::Dropped => ", dropped".into(),
                Verdict::Missing => ", missing".into(),
                Verdict::Unsubmitted => ", unsubmitted".into(),
                Verdict::NoInterval => ", no interval".into(),
            }
            .as_str(),
        );
        if let Some(end) = gap.render_from_target_ns {
            write!(
                text,
                ", render ended {:.3} ms {} its target",
                end.unsigned_abs() as f64 / 1e6,
                if end > 0 { "after" } else { "before" }
            )
            .unwrap();
        }
        write!(
            text,
            ", {} dispatched in between",
            plural(gap.between as u64, "draw", "draws")
        )
        .unwrap();
        writeln!(
            out,
            "{:>12.3}  {:>12.3}  {:>10.2}   {text}",
            gap.start_ns as f64 / 1e6,
            gap.end_ns as f64 / 1e6,
            gap.span_ns as f64 / gap.interval_ns as f64
        )
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(target: i64, interval: u64, presented: Option<i64>) -> Draw {
        Draw {
            dispatch: target.saturating_sub(interval.cast_signed()),
            target,
            interval,
            serial: Some(1),
            presented,
            render_end: None,
            skipped: false,
            repeats: None,
            dropped: false,
            next: None,
        }
    }

    #[test]
    fn on_time_gap_and_unavailable_feedback_boundaries() {
        for (lag, expected) in [
            (1500, Verdict::OnTime),
            (1501, Verdict::Late(1)),
            (2500, Verdict::Late(1)),
            (2501, Verdict::Late(2)),
            (-10, Verdict::OnTime),
        ] {
            assert_eq!(verdict(&draw(10_000, 1000, Some(10_000 + lag))), expected);
        }
        assert_eq!(verdict(&draw(0, 0, Some(0))), Verdict::NoInterval);
        assert_eq!(verdict(&draw(0, 100, None)), Verdict::Missing);
        let dropped = Draw {
            dropped: true,
            ..draw(0, 100, None)
        };
        assert_eq!(verdict(&dropped), Verdict::Dropped);
        let skipped = Draw {
            skipped: true,
            ..dropped
        };
        assert_eq!(verdict(&skipped), Verdict::Unsubmitted);
        let at = |times: &[(i64, u64)]| {
            let rows: Vec<_> = times.iter().map(|&(t, i)| draw(0, i, Some(t))).collect();
            gaps(&rows)
        };
        assert_eq!(at(&[(0, 1000), (1499, 1000)]).1, 0);
        assert_eq!(at(&[(0, 1000), (1500, 1000)]).1, 1);
        let (shown, long, rows) = at(&[(0, 1000), (3000, 1000), (3000, 1000)]);
        assert_eq!((shown, long, rows.len(), rows[0].between), (2, 1, 1, 0));
        assert_eq!(at(&[(0, 1000), (2000, 1400)]).1, 0);
        assert_eq!(at(&[(0, 0), (5000, 0)]).1, 0);
        let (_, _, rows) = at(&[(i64::MIN, 1), (i64::MAX, 1)]);
        assert_eq!(rows[0].span_ns, u64::MAX);
    }

    #[test]
    fn refresh_ratios_keep_the_exact_order_at_extreme_clock_values() {
        let n = u64::MAX;
        let a = RefreshRatio {
            lag_ns: i128::from(n - 2),
            interval_ns: n - 1,
        };
        let b = RefreshRatio {
            lag_ns: i128::from(n - 1),
            interval_ns: n,
        };
        assert_eq!(RefreshRatio::compare(&a, &b), Ordering::Less);
        let neg = |r: RefreshRatio| RefreshRatio {
            lag_ns: -r.lag_ns,
            ..r
        };
        assert_eq!(RefreshRatio::compare(&neg(a), &neg(b)), Ordering::Greater);
        assert_eq!(RefreshRatio::compare(&neg(b), &a), Ordering::Less);
    }

    #[test]
    fn wake_count_requires_known_requests_and_needed_render_ends() {
        for (asked, end, expected) in [(true, 1000, 1), (true, 1001, 0), (false, 300, 0)] {
            let a = Draw {
                render_end: Some(end),
                next: Some(asked),
                ..draw(1000, 1000, Some(2000))
            };
            let b = draw(3000, 1000, Some(4000));
            assert_eq!(undispatched(&[a, b]), Some(expected));
            assert_eq!(undispatched(&[Draw { next: None, ..a }, b]), None);
            if asked {
                assert_eq!(
                    undispatched(&[
                        Draw {
                            render_end: None,
                            ..a
                        },
                        b
                    ]),
                    None
                );
            }
        }
    }
}
