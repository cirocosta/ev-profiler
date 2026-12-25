//! A zoomable window on an integer axis, and the ruler of a clock.
//!
//! The edges of the window are integers and are computed in integers, so
//! they are exact at any distance from zero. Floating point only holds
//! what is smaller than one unit between two moves.

use std::fmt;
use std::ops::Range;

/// A full range and the part of it that is shown. Neither is empty,
/// and the shown range lies inside the full one. The two floats are
/// kept between moves so that many small zoom or pan steps add up
/// instead of each rounding to nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Axis {
    full: Range<u64>,
    shown: Range<u64>,
    /// the wanted width before rounding.
    span: f64,
    /// the part of a pan smaller than one unit.
    residual: f64,
}

// widths above 2^53 units lose their last bits here. on a clock of
// nanoseconds that is 104 days.
#[allow(clippy::cast_precision_loss)]
fn float(width: u64) -> f64 {
    width as f64
}

impl Axis {
    /// An axis that shows all of `full`. An empty range is widened to
    /// one unit, because a window cannot be empty.
    pub fn new(full: Range<u64>) -> Self {
        let end = full.end.max(full.start.saturating_add(1));
        let full = full.start.min(end - 1)..end;
        Self {
            span: float(full.end - full.start),
            shown: full.clone(),
            full,
            residual: 0.0,
        }
    }

    pub fn full(&self) -> &Range<u64> {
        &self.full
    }

    pub fn shown(&self) -> &Range<u64> {
        &self.shown
    }

    /// show a range, clipped to the full one. A range that is
    /// empty after clipping changes nothing.
    pub fn show(&mut self, range: Range<u64>) {
        let start = range.start.max(self.full.start);
        let end = range.end.min(self.full.end);
        if start < end {
            self.shown = start..end;
            self.span = float(end - start);
            self.residual = 0.0;
        }
    }

    /// zoom by `zoom` around `anchor` and pan by `pan`. The
    /// anchor is a position in the shown range from 0 to 1. A zoom below
    /// 1 zooms in. The pan is in widths of the shown range; above 0 it
    /// moves toward larger units.
    pub fn move_by(&mut self, anchor: f64, zoom: f64, pan: f64) {
        // a zoom of 0 or less, or a value that is not finite, moves
        // nothing: a NaN would stay in `span` and `residual`.
        if !(zoom.is_finite() && zoom > 0.0 && pan.is_finite() && anchor.is_finite()) {
            return;
        }
        let full = self.full.end - self.full.start;
        let old = self.shown.end - self.shown.start;
        self.span = (self.span * zoom).clamp(1.0, float(full));
        // the span is within 1..=full, so the cast cannot wrap.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        // Exactly 1.0 is the pan-only operation, not an approximate zoom.
        #[allow(clippy::float_cmp)]
        let new = if zoom == 1.0 {
            // Panning must not round the width through f64 (notably >2^53).
            old
        } else {
            (self.span.round() as u64).clamp(1, full)
        };
        let delta =
            anchor.clamp(0.0, 1.0) * (float(old) - float(new)) + pan * float(old) + self.residual;
        // a float that large saturates, and so does the sum: the clamp
        // below holds both.
        #[allow(clippy::cast_possible_truncation)]
        let origin = i128::from(self.shown.start).saturating_add(delta.round() as i128);
        let start = origin.clamp(i128::from(self.full.start), i128::from(self.full.end - new));
        let residual = delta - delta.round();
        // Do not retain distance outside either edge. A reversal starts
        // immediately, even when the outward motion rounded to zero.
        self.residual = if origin != start
            || (start == i128::from(self.full.start) && residual < 0.0)
            || (start == i128::from(self.full.end - new) && residual > 0.0)
        {
            0.0
        } else {
            residual
        };
        let start = u64::try_from(start).expect("clamped to the full range");
        self.shown = start..start + new;
    }

    /// how many times the shown range fits the full one.
    pub fn zoom(&self) -> f64 {
        float(self.full.end - self.full.start) / float(self.shown.end - self.shown.start)
    }
}

/// where a unit lies in a range, from 0 at its start to 1 at
/// its end. Only the difference becomes floating point.
pub fn position(range: &Range<u64>, unit: u64) -> f64 {
    let width = (range.end - range.start).max(1);
    float(unit.clamp(range.start, range.end) - range.start) / float(width)
}

/// the unit at a position from 0 to 1. Position 1 is the end of
/// the range, one past its last unit.
pub fn unit_at(range: &Range<u64>, position: f64) -> u64 {
    let width = range.end - range.start;
    // a product within 0..=width, so the cast cannot wrap.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let offset = (position.clamp(0.0, 1.0) * float(width)).round() as u64;
    range.start + offset.min(width)
}

/// the pixel edge of a unit, where `shown` fills `width`
/// columns. Rounded half up, in integers, so two bars that share a unit
/// share the edge. A unit left of the range gives 0 and one right of it
/// gives `width`. A range that is turned around has no pixels: 0.
#[inline]
pub fn edge(shown: &Range<u64>, width: u32, unit: u64) -> u32 {
    if shown.end <= shown.start {
        return 0;
    }
    let span = shown.end - shown.start;
    let offset = unit.clamp(shown.start, shown.end) - shown.start;
    // round half up. when span fits u32, offset * width plus the
    // rounding bias fits u64 even at the maximum width.
    if u32::try_from(span).is_ok() {
        let edge = (offset * u64::from(width) + span / 2) / span;
        u32::try_from(edge).expect("at most the width")
    } else {
        let biased = u128::from(offset) * u128::from(width) + u128::from(span / 2);
        u32::try_from(biased / u128::from(span)).expect("at most the width")
    }
}

/// the first unit whose pixel edge is at or right of `edge`,
/// the inverse of [`edge`]. Past the last edge it is the range's end.
/// Without a column or a positive span it is the range's start.
#[inline]
pub fn unit_of(shown: &Range<u64>, width: u32, edge: u32) -> u64 {
    if width == 0 || shown.end <= shown.start {
        return shown.start;
    }
    let span = shown.end - shown.start;
    // invert the same bias as edge, rounding up to the first unit.
    let offset = if u32::try_from(span).is_ok() {
        let goal = (u64::from(edge) * span).saturating_sub(span / 2);
        goal.div_ceil(u64::from(width)).min(span)
    } else {
        let goal = (u128::from(edge) * u128::from(span)).saturating_sub(u128::from(span / 2));
        let offset = goal.div_ceil(u128::from(width)).min(u128::from(span));
        u64::try_from(offset).expect("at most the span")
    };
    shown.start + offset
}

/// A unit of time that a label is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeUnit {
    Nanoseconds,
    Microseconds,
    Milliseconds,
    Seconds,
}

impl TimeUnit {
    pub fn nanoseconds(self) -> u64 {
        match self {
            Self::Nanoseconds => 1,
            Self::Microseconds => 1000,
            Self::Milliseconds => 1_000_000,
            Self::Seconds => 1_000_000_000,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Nanoseconds => "ns",
            Self::Microseconds => "us",
            Self::Milliseconds => "ms",
            Self::Seconds => "s",
        }
    }

    /// The decimals a value in this unit has down to one nanosecond.
    fn digits(self) -> u32 {
        match self {
            Self::Nanoseconds => 0,
            Self::Microseconds => 3,
            Self::Milliseconds => 6,
            Self::Seconds => 9,
        }
    }
}

/// the divisions of a clock. Steps are round: 1, 2 or 5 times
/// a power of ten nanoseconds. Labels share one unit and one number of
/// decimals, so they can be compared at a glance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ruler {
    start: u64,
    end: u64,
    /// ticks between two divisions.
    pub step: u64,
    pub unit: TimeUnit,
    pub decimals: u32,
}

impl Ruler {
    /// The ruler of the ticks `shown` with at most `most` divisions
    /// (at least one). The step is the smallest round one that fits.
    pub fn new(shown: &Range<u64>, most: usize) -> Self {
        let width = u128::from(shown.end.saturating_sub(shown.start).max(1));
        let most = most.max(1) as u128;
        let mut power = 1u128;
        let step = 'found: loop {
            for factor in [1, 2, 5] {
                // divisions are the multiples of the step in the range:
                // at most width / step, plus one.
                if width / (factor * power) < most {
                    break 'found factor * power;
                }
            }
            power *= 10;
        };
        // the largest unit that the end of the range reaches.
        let last = shown.end.saturating_sub(1);
        let unit = [
            TimeUnit::Seconds,
            TimeUnit::Milliseconds,
            TimeUnit::Microseconds,
        ]
        .into_iter()
        .find(|unit| last >= unit.nanoseconds())
        .unwrap_or(TimeUnit::Nanoseconds);
        // as many decimals as the step needs in that unit.
        let mut decimals = unit.digits();
        let mut rest = step;
        while decimals > 0 && rest % 10 == 0 {
            rest /= 10;
            decimals -= 1;
        }
        // a step above the largest tick leaves one division at most.
        let step = u64::try_from(step).unwrap_or(u64::MAX);
        Self {
            start: shown.start,
            end: shown.end,
            step,
            unit,
            decimals,
        }
    }

    /// The ticks of the divisions: the multiples of the step in the
    /// range, ascending.
    pub fn ticks(&self) -> impl Iterator<Item = u64> + use<> {
        let (step, end) = (self.step, self.end);
        let first = self.start.div_ceil(step).checked_mul(step);
        std::iter::successors(first, move |tick| tick.checked_add(step))
            .take_while(move |&tick| tick < end)
    }

    /// The label of a tick, for example `30.0718 s`.
    pub fn label(&self, tick: u64) -> Label {
        Label { ruler: *self, tick }
    }
}

/// A label that writes itself without a buffer of its own.
#[derive(Clone, Copy, Debug)]
pub struct Label {
    ruler: Ruler,
    tick: u64,
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Ruler { unit, decimals, .. } = self.ruler;
        let per = unit.nanoseconds();
        write!(f, "{}", self.tick / per)?;
        if decimals > 0 {
            // the digits below the unit, cut after `decimals` of them.
            let below = self.tick % per;
            let cut = 10u64.pow(unit.digits() - decimals);
            write!(f, ".{:0width$}", below / cut, width = decimals as usize)?;
        }
        write!(f, " {}", unit.suffix())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(axis: &Axis) -> (u64, u64) {
        (axis.shown().start, axis.shown().end)
    }

    #[test]
    fn a_pan_that_is_larger_than_any_axis_stops_at_its_end() {
        for pan in [1e6, 1e18, 1e30, 1e300] {
            let mut axis = Axis::new(1000..2000);
            axis.show(1100..1200);
            axis.move_by(0.5, 1.0, pan);
            assert_eq!(shown(&axis), (1900, 2000), "{pan:e} widths to the right");
            axis.move_by(0.5, 1.0, -pan);
            assert_eq!(shown(&axis), (1000, 1100), "{pan:e} widths to the left");
        }
    }

    #[test]
    fn a_new_axis_shows_everything_and_show_clips() {
        let mut axis = Axis::new(100..1100);
        assert_eq!(shown(&axis), (100, 1100));
        axis.show(0..300);
        assert_eq!(shown(&axis), (100, 300));
        // empty after clipping: nothing changes.
        axis.show(2000..3000);
        axis.show(250..250);
        assert_eq!(shown(&axis), (100, 300));
        assert!((axis.zoom() - 5.0).abs() < 1e-12);
        // a window is never empty.
        assert_eq!(shown(&Axis::new(7..7)), (7, 8));
        assert_eq!(
            shown(&Axis::new(u64::MAX..u64::MAX)),
            (u64::MAX - 1, u64::MAX)
        );
    }

    /// The same moves at 0, at an origin and at the far end of the axis.
    #[test]
    fn moves_add_up_and_stay_inside() {
        for origin in [0, 1 << 40, u64::MAX - 1000] {
            let at = |axis: &Axis| (axis.shown().start - origin, axis.shown().end - origin);
            let mut axis = Axis::new(origin..origin + 1000);
            axis.move_by(0.25, 0.4, 0.0);
            assert_eq!(at(&axis), (150, 550));
            // the unit under the anchor stays under it.
            assert_eq!(unit_at(axis.shown(), 0.25), origin + 250);
            axis.move_by(0.5, 1.0, -0.0005);
            axis.move_by(0.5, 1.0, -0.0005);
            assert_eq!(at(&axis), (150, 550));
            axis.move_by(0.5, 1.0, -0.0005);
            assert_eq!(at(&axis), (149, 549));
            for _ in 0..7 {
                axis.move_by(0.5, 1.0, -0.0005);
            }
            // ten pans of a fifth of a unit are two units.
            assert_eq!(at(&axis), (148, 548));
            axis.move_by(0.0, 0.0001, 99.0);
            assert_eq!(at(&axis), (999, 1000));
            axis.move_by(0.5, 1e20, 0.0);
            assert_eq!(at(&axis), (0, 1000));
        }
    }

    #[test]
    fn pan_keeps_exact_width_and_reverses_at_both_edges() {
        let width = (1 << 53) + 1;
        let mut axis = Axis::new(0..width * 2);
        axis.show(0..width);
        axis.move_by(0.0, 1.0, 10.0);
        assert_eq!(*axis.shown(), width..width * 2);
        axis.move_by(0.0, 1.0, -10.0);
        assert_eq!(*axis.shown(), 0..width);
        let mut axis = Axis::new(0..100);
        for (range, direction, reversed) in [(0..20, -1.0, 1..21), (80..100, 1.0, 79..99)] {
            axis.show(range);
            for _ in 0..10 {
                axis.move_by(0.0, 1.0, direction * 0.01);
            }
            axis.move_by(0.0, 1.0, -direction * 0.025);
            assert_eq!(*axis.shown(), reversed);
        }
    }

    #[test]
    fn keyboard_steps_return_to_where_they_were() {
        let mut axis = Axis::new(0..100);
        axis.move_by(0.5, 0.5, 0.0);
        assert_eq!(shown(&axis), (25, 75));
        axis.move_by(0.5, 1.0, 0.2);
        assert_eq!(shown(&axis), (35, 85));
        axis.move_by(0.5, 0.5, 0.0);
        assert_eq!(shown(&axis), (48, 73));
        axis.move_by(0.5, 2.0, 0.0);
        assert_eq!(shown(&axis), (35, 85));
    }

    #[test]
    fn a_move_that_is_not_a_number_does_nothing() {
        let mut axis = Axis::new(0..1000);
        axis.move_by(0.5, 0.5, 0.0);
        let before = axis.clone();
        for (anchor, zoom, pan) in [
            (f64::NAN, 1.0, 0.0),
            (0.5, f64::NAN, 0.0),
            (0.5, 0.0, 0.0),
            (0.5, -2.0, 0.0),
            (0.5, f64::INFINITY, 0.0),
            (0.5, 1.0, f64::NEG_INFINITY),
        ] {
            axis.move_by(anchor, zoom, pan);
            assert_eq!(axis, before);
        }
    }

    #[test]
    fn the_whole_of_64_bits_is_an_axis() {
        let mut axis = Axis::new(0..u64::MAX);
        axis.move_by(1.0, 1.0, 1.0);
        assert_eq!(shown(&axis), (0, u64::MAX));
        assert_eq!(unit_at(axis.shown(), 1.0), u64::MAX);
        axis.move_by(1.0, 1e-30, 0.0);
        assert_eq!(shown(&axis), (u64::MAX - 1, u64::MAX));
    }

    #[test]
    fn positions_and_units() {
        let range = 100..200;
        assert!((position(&range, 150) - 0.5).abs() < 1e-12);
        assert!(position(&range, 0).abs() < 1e-12);
        assert!((position(&range, 900) - 1.0).abs() < 1e-12);
        assert_eq!(unit_at(&range, 0.5), 150);
        assert_eq!(unit_at(&range, -3.0), 100);
        assert_eq!(unit_at(&range, 7.0), 200);
        assert_eq!(unit_at(&(5..5), 0.5), 5);
    }

    #[test]
    fn empty_and_reversed_axes_have_no_next_unit() {
        let reversed = Range { start: 9, end: 3 };
        for shown in [u64::MAX..u64::MAX, 11..11, reversed] {
            for width in [0, 1, u32::MAX] {
                for column in [0, 1, width] {
                    assert_eq!(unit_of(&shown, width, column), shown.start);
                }
            }
        }
    }

    #[test]
    fn edges_are_exact_and_units_invert_them() {
        // a chart of 100 columns over [0, 1000).
        let shown = 0..1000;
        let edges: Vec<_> = [0, 4, 7, 9, 19, 1000]
            .iter()
            .map(|&unit| edge(&shown, 100, unit))
            .collect();
        assert_eq!(edges, [0, 0, 1, 1, 2, 100]);
        // the first unit at or right of an edge is half a column before
        // the column starts.
        assert_eq!(unit_of(&shown, 100, 0), 0);
        assert_eq!(unit_of(&shown, 100, 1), 5);
        assert_eq!(unit_of(&shown, 100, 2), 15);
        assert_eq!(unit_of(&shown, 100, 100), 995);
        // exact at the far end of the axis and for odd spans.
        for (shown, width) in [
            (u64::MAX - 977..u64::MAX, 1272u32),
            (0..u64::MAX, 3840),
            (10..17, 1000),
            (3..4, 1),
        ] {
            assert_eq!(edge(&shown, width, shown.start), 0);
            assert_eq!(edge(&shown, width, shown.end), width);
            for at in [0, 1, width / 3, width / 2, width - 1, width] {
                let unit = unit_of(&shown, width, at);
                assert!(edge(&shown, width, unit) >= at || unit == shown.end);
                if unit > shown.start {
                    assert!(edge(&shown, width, unit - 1) < at);
                }
            }
        }
        assert_eq!(edge(&(0..10), 0, 5), 0);
    }

    #[test]
    fn pixel_rounding_matches_the_wide_formula_at_both_sizes() {
        for span in [
            1,
            2,
            17,
            u64::from(u32::MAX) - 1,
            u64::from(u32::MAX),
            1 << 32,
            u64::MAX,
        ] {
            let shown = u64::MAX - span..u64::MAX;
            let n = u128::from(span);
            for width in [1, 17, 1536, u32::MAX] {
                let w = u128::from(width);
                for offset in [0, 1, span / 2, span - 1, span] {
                    let expected = (2 * u128::from(offset) * w + n) / (2 * n);
                    assert_eq!(
                        u128::from(edge(&shown, width, shown.start + offset)),
                        expected
                    );
                }
                for column in [0, 1, width / 2, width - 1, width, u32::MAX] {
                    let need = (2 * u128::from(column) * n).saturating_sub(n);
                    let expected = need.div_ceil(2 * w).min(n);
                    assert_eq!(
                        u128::from(unit_of(&shown, width, column) - shown.start),
                        expected
                    );
                }
            }
        }
    }

    fn ruler(shown: Range<u64>, most: usize) -> (u64, Vec<String>) {
        let ruler = Ruler::new(&shown, most);
        let labels = ruler
            .ticks()
            .map(|tick| ruler.label(tick).to_string())
            .collect();
        (ruler.step, labels)
    }

    #[test]
    fn divisions_are_round_and_labels_share_a_unit() {
        // 10 ms in at most 9 divisions: every 2 ms.
        let (step, labels) = ruler(0..10_000_000, 9);
        assert_eq!(step, 2_000_000);
        assert_eq!(labels, ["0 ms", "2 ms", "4 ms", "6 ms", "8 ms"]);
        // deep in a long recording the unit stays the second.
        let (step, labels) = ruler(30_071_700_000..30_072_400_000, 5);
        assert_eq!(step, 200_000);
        assert_eq!(labels, ["30.0718 s", "30.0720 s", "30.0722 s"]);
        let (step, labels) = ruler(1_200_000..1_200_007, 20);
        assert_eq!(step, 1);
        assert_eq!(labels.first().unwrap(), "1.200000 ms");
        assert_eq!(labels.len(), 7);
        let (step, labels) = ruler(0..750, 4);
        assert_eq!(step, 200);
        assert_eq!(labels, ["0 ns", "200 ns", "400 ns", "600 ns"]);
        let (step, labels) = ruler(500..2500, 3);
        assert_eq!(step, 1000);
        assert_eq!(labels, ["1 us", "2 us"]);
    }

    #[test]
    fn a_ruler_holds_at_the_ends_of_the_clock() {
        let (step, labels) = ruler(u64::MAX - 10..u64::MAX, 4);
        assert_eq!(step, 5);
        assert_eq!(
            labels,
            ["18446744073.709551605 s", "18446744073.709551610 s"]
        );
        let (step, labels) = ruler(0..u64::MAX, 1);
        assert_eq!(step, u64::MAX);
        assert_eq!(labels, ["0 s"]);
        let (_, labels) = ruler(0..u64::MAX, 3);
        assert_eq!(labels, ["0 s", "10000000000 s"]);
        // never more divisions than asked for.
        for most in 1..40 {
            for shown in [0..1, 0..7, 13..977, 5..1_000_003, 999..123_456_789_012] {
                let ruler = Ruler::new(&shown, most);
                assert!(ruler.ticks().count() <= most, "{shown:?} {most}");
            }
        }
    }
}
