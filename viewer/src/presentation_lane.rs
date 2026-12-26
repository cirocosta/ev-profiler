//! Optional native lane. Its time ruler is independent of flame weights.
use crate::Depth;
use crate::canvas::{Canvas, Face, Fonts};
use crate::presentation::{self as p, Bucket, Projection};
use ev_ui::draw::geom::Rect;
use ev_ui::host::{Pointer, Scroll};
use ev_ui::{EventCx, Id, PaintCx, Role, Sizing, Style, Ui};
use evp_chart::{
    axis::{self, Axis, Ruler},
    scene::Scope,
};
use evp_model::{Draw, Profile, TrackId};
use evp_query::{Verdict, verdict};
use std::{
    fmt::{self, Write},
    ops::Range,
    sync::Arc,
};

const HEIGHT: f32 = 44.0;
const BACK: u32 = 0x131820;
const UNKNOWN: u8 = p::MISSING | p::UNSUBMITTED | p::NO_INTERVAL;
const CLASSES: [(u8, u32, &str); 6] = [
    (p::DROPPED, 0xd35b50, "dropped"),
    (p::LATE, 0xeaa353, "late"),
    (p::MISSING, 0xb397ed, "missing"),
    (p::UNSUBMITTED, 0x858e99, "unsubmitted"),
    (p::NO_INTERVAL, 0x79acc9, "no interval"),
    (p::ON_TIME, 0x83bf99, "on time"),
];

pub enum Action {
    Select(usize, Range<usize>),
    Brush(Range<u64>),
    Clear,
    Inspect,
}

pub struct Lane {
    projection: Projection,
    source: Arc<Profile>,
    projected: Option<(Range<u64>, u32)>,
    #[cfg(test)]
    projection_calls: usize,
    axis: Axis,
    pan_state: Depth,
    id: Id,
    buckets: Vec<Bucket>,
    selected: Option<usize>,
    focus: Option<p::FrameFocus>,
    inspect_label: String,
    detail: String,
    label: String,
    range_status: String,
    scope: Scope,
    painted: Option<Painted>,
    brush: Option<Brush>,
}

#[derive(Clone, PartialEq)]
struct Painted {
    area: Rect,
    shown: Range<u64>,
    width: u32,
    window_size: (f32, f32),
    scale: f32,
}

impl Painted {
    fn column(&self, x: f32) -> u32 {
        (((x - self.area.x) / self.area.w * self.width as f32).floor() as u32).min(self.width - 1)
    }

    fn matches_window(&self, cx: &mut EventCx) -> bool {
        cx.native_window()
            .is_some_and(|window| window.size() == self.window_size && window.scale() == self.scale)
    }

    fn contains_y(&self, y: f32) -> bool {
        y >= self.area.y && y < self.area.y + self.area.h
    }
}

struct Brush {
    painted: Painted,
    track: TrackId,
    first: u32,
    last: u32,
}

impl Brush {
    fn range(&self) -> Option<Range<u64>> {
        p::brushed_range(
            &self.painted.shown,
            self.painted.width,
            self.first,
            self.last,
        )
    }
}

struct Optional<T>(Option<T>);
impl<T: fmt::Display> fmt::Display for Optional<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(n) => n.fmt(f),
            None => f.write_str("unknown"),
        }
    }
}

fn columns(area: Rect, scale: f32) -> u32 {
    ((area.w * scale).round() as u32).min(p::MAX_COLUMNS)
}

impl Lane {
    pub fn new(projection: Projection, source: Arc<Profile>, track: TrackId) -> Self {
        let mut lane = Self {
            projection,
            axis: Axis::new(0..source.duration()),
            source,
            projected: None,
            #[cfg(test)]
            projection_calls: 0,
            pan_state: Depth::default(),
            id: Id::new("presentation-lane"),
            buckets: Vec::new(),
            selected: None,
            focus: None,
            inspect_label: String::with_capacity(48),
            detail: String::with_capacity(512),
            label: String::with_capacity(64),
            range_status: String::with_capacity(160),
            scope: Scope::of([track]),
            painted: None,
            brush: None,
        };
        lane.clear();
        lane
    }
    pub fn id(&self) -> Id {
        self.id
    }
    pub fn track(&mut self, track: TrackId) {
        self.scope = Scope::of([track]);
        self.clear();
    }
    fn clear(&mut self) {
        self.cancel_brush();
        self.selected = None;
        self.focus = None;
        self.detail.clear();
        self.detail.push_str(
            "Click a draw. Left/Right steps rows; Shift+drag brushes a matching timed UI track.",
        );
        self.scope.range = None;
    }

    pub fn select(&mut self, action: Action, profile: &Profile, track: TrackId) -> Option<Scope> {
        self.cancel_brush();
        let (row, bucket) = match action {
            Action::Select(row, bucket) => (row, bucket),
            Action::Inspect => return None,
            Action::Clear => {
                self.clear();
                return Some(self.scope.clone());
            }
            Action::Brush(range) => {
                if p::source_track(profile, track).is_err()
                    || range.is_empty()
                    || range.end > profile.duration()
                {
                    return None;
                }
                self.selected = None;
                self.focus = None;
                self.detail.clear();
                write!(
                    self.detail,
                    "Aggregate flame of brushed time range {}..{} ns (not exclusive frame cost)",
                    range.start, range.end
                )
                .unwrap();
                self.scope.range = Some(range);
                return Some(self.scope.clone());
            }
        };
        let Some(draw) = profile.draws().get(row) else {
            self.clear();
            return Some(self.scope.clone());
        };
        self.selected = Some(row);
        self.focus = None;
        self.detail.clear();
        write!(self.detail, "Draw {}/{}: ", row + 1, profile.draws().len()).unwrap();
        match verdict(draw) {
            Verdict::Late(n) => write!(
                self.detail,
                "late ({n} {})",
                if n == 1 { "refresh" } else { "refreshes" }
            )
            .unwrap(),
            v => self.detail.push_str(match v {
                Verdict::OnTime => "on time",
                Verdict::Dropped => "dropped",
                Verdict::Missing => "missing receipt",
                Verdict::Unsubmitted => "unsubmitted",
                Verdict::NoInterval => "no refresh interval",
                Verdict::Late(_) => unreachable!(),
            }),
        }
        write!(
            self.detail,
            " | serial {} | target {} ns, dispatch {} ns, render end {} ns, receipt {} ns",
            Optional(draw.serial),
            draw.target,
            draw.dispatch,
            Optional(draw.render_end),
            Optional(draw.presented)
        )
        .unwrap();
        let delta = |at: Option<i64>, from| at.map(|at| i128::from(at) - i128::from(from));
        write!(
            self.detail,
            " | host timing: render−target {} ns, receipt−target {} ns, dispatch→render {} ns, dispatch→receipt {} ns; refresh interval {} ns",
            Optional(delta(draw.render_end, draw.target)),
            Optional(delta(draw.presented, draw.target)),
            Optional(delta(draw.render_end, draw.dispatch)),
            Optional(delta(draw.presented, draw.dispatch)),
            Optional((draw.interval != 0).then_some(draw.interval))
        ).unwrap();
        match p::frame_match(profile, track, row) {
            Ok(matched) => {
                self.focus = Some(matched.focus);
                self.inspect_label.clear();
                write!(self.inspect_label, "Inspect draw {} in Chronology", row + 1).unwrap();
                self.detail
                    .push_str(" | Recorded temporal match (not serial association): ");
                for (i, (phase, duration)) in p::PHASES.iter().zip(matched.phases).enumerate() {
                    if i != 0 {
                        self.detail.push_str(", ");
                    }
                    write!(self.detail, "{phase} {} ns", Optional(duration)).unwrap();
                }
            }
            Err(reason) => write!(self.detail, " | No temporal frame match: {reason}").unwrap(),
        }
        if bucket.len() > 1 {
            let mask = self.projection.mask(profile.draws(), bucket.clone());
            write!(self.detail, " | selected pixel: {} draws (", bucket.len()).unwrap();
            let mut separator = "";
            for (bit, _, label) in CLASSES {
                if mask & bit != 0 {
                    write!(self.detail, "{separator}{label}").unwrap();
                    separator = ", ";
                }
            }
            self.detail.push(')');
        }
        self.scope.range = match p::interval(profile, track, row) {
            Ok(range) => {
                self.detail
                    .push_str(" | Aggregate flame of selected interval (not exclusive frame cost)");
                if profile
                    .draws()
                    .get(row + 1)
                    .is_some_and(|next| p::tick(next) < range.end)
                {
                    self.detail.push_str("; overlaps next dispatch");
                }
                Some(range)
            }
            Err(reason) => {
                write!(self.detail, " | No interval selection: {reason}").unwrap();
                None
            }
        };
        let at = p::tick(draw);
        let shown = self.axis.shown();
        if !shown.contains(&at) {
            let span = shown.end - shown.start;
            let start = at
                .saturating_sub(span / 2)
                .min(self.axis.full().end.saturating_sub(span));
            self.axis.show(start..start.saturating_add(span));
        }
        Some(self.scope.clone())
    }

    pub fn focus(&self) -> Option<p::FrameFocus> {
        self.focus
    }

    pub fn advance(&self, draws: &[Draw], right: bool) -> Option<Action> {
        if draws.is_empty() {
            return None;
        }
        let row = match self.selected {
            Some(row) if right => row.saturating_add(1).min(draws.len() - 1),
            Some(row) => row.saturating_sub(1),
            None => 0,
        };
        (self.selected != Some(row)).then_some(Action::Select(row, row..row + 1))
    }

    fn current_painted(&self, cx: &EventCx) -> Option<&Painted> {
        let area = cx.geometry().rect(self.id)?;
        let painted = self.painted.as_ref()?;
        // Input uses the actual painted geometry and time axis.
        (painted.area == area && &painted.shown == self.axis.shown() && painted.width != 0)
            .then_some(painted)
    }

    pub fn click(&self, cx: &EventCx, draws: &[Draw], x: f32, y: f32) -> Option<Action> {
        let painted = self.current_painted(cx)?;
        let area = painted.area;
        if x < area.x || x >= area.x + area.w || y < area.y || y >= area.y + HEIGHT - 18.0 {
            return None;
        }
        let width = painted.width;
        let column = painted.column(x);
        let radius = (3.0 * width as f32 / area.w).ceil() as u32;
        let rows = p::rows_near(draws, &painted.shown, width, column, radius);
        (!rows.is_empty()).then_some(Action::Select(rows.start, rows))
    }

    pub fn brushing(&self) -> bool {
        self.brush.is_some()
    }

    pub fn cancel_brush(&mut self) -> bool {
        self.brush.take().is_some()
    }

    pub fn begin_brush(
        &mut self,
        cx: &mut EventCx,
        profile: &Profile,
        track: TrackId,
        p: &Pointer,
    ) -> bool {
        if p::source_track(profile, track).is_err() {
            return false;
        }
        let Some(painted) = self.current_painted(cx) else {
            return false;
        };
        if !painted.matches_window(cx)
            || !painted
                .area
                .contains(ev_ui::draw::geom::Point::new(p.position.0, p.position.1))
        {
            return false;
        }
        let first = painted.column(p.position.0);
        self.brush = Some(Brush {
            painted: painted.clone(),
            track,
            first,
            last: first,
        });
        true
    }

    /// Return a frame request separately from the optional committed action.
    /// No analysis job is requested by motion. The old query stays intact
    /// if the gesture is canceled or did not cover a range.
    pub fn brush_pointer(
        &mut self,
        cx: &mut EventCx,
        track: TrackId,
        p: &Pointer,
        release: bool,
    ) -> (bool, Option<Action>) {
        let current = self
            .current_painted(cx)
            .filter(|painted| {
                // A native resize can precede the next painted tree. Fence at
                // both endpoints without querying the native window on motion.
                !release || painted.matches_window(cx)
            })
            .cloned();
        self.update_brush(current.as_ref(), track, p.position, release)
    }

    fn update_brush(
        &mut self,
        current: Option<&Painted>,
        track: TrackId,
        position: (f32, f32),
        release: bool,
    ) -> (bool, Option<Action>) {
        let valid = self.brush.as_ref().is_some_and(|brush| {
            current == Some(&brush.painted)
                && track == brush.track
                && brush.painted.contains_y(position.1)
                && position.0.is_finite()
        });
        if !valid {
            return (self.cancel_brush(), None);
        }
        let brush = self.brush.as_mut().expect("validated brush");
        let last = brush.painted.column(position.0);
        let changed = brush.last != last;
        brush.last = last;
        if release {
            let brush = self.brush.take().expect("validated brush");
            (true, brush.range().map(Action::Brush))
        } else {
            (changed, None)
        }
    }

    pub fn build(
        &mut self,
        ui: &mut Ui,
        draws: &[Draw],
        shown_scope: Option<&Scope>,
        busy: bool,
    ) -> Option<Action> {
        let mut action = None;
        let caption = ui.theme().caption;
        ui.container(
            Id::new("presentation-tools"),
            &Style::row().gap(6.0),
            |ui| {
                ui.label(
                    Id::new("presentation-heading"),
                    "Observed draws (time, not refresh grid)",
                    &caption,
                    false,
                );
                for (id, label, zoom) in [
                    ("timeline-in", "Zoom +", 0.5),
                    ("timeline-out", "Zoom −", 2.0),
                ] {
                    if ui.button(Id::new(id), label).clicked {
                        self.cancel_brush();
                        self.axis.move_by(0.5, zoom, 0.0);
                        ui.request_frame();
                    }
                }
                if ui.button(Id::new("timeline-fit"), "Fit time").clicked {
                    self.cancel_brush();
                    self.axis.show(self.axis.full().clone());
                    ui.request_frame();
                }
                if ui.button(Id::new("draw-prev"), "Previous draw").clicked {
                    action = self.advance(draws, false);
                }
                if ui.button(Id::new("draw-next"), "Next draw").clicked {
                    action = self.advance(draws, true);
                }
                if ui.button(Id::new("draw-clear"), "Clear draw").clicked {
                    action = Some(Action::Clear);
                }
            },
        );
        self.range_status.clear();
        let describe = |out: &mut String, scope: Option<&Scope>| match scope {
            None => out.push_str("none"),
            Some(s) => match &s.range {
                Some(r) => write!(out, "{}..{} ns", r.start, r.end).unwrap(),
                None => out.push_str("whole track"),
            },
        };
        self.range_status.push_str("Flame shown: ");
        describe(&mut self.range_status, shown_scope);
        self.range_status.push_str(" | Requested: ");
        describe(&mut self.range_status, Some(&self.scope));
        if busy {
            self.range_status.push_str(" (computing)");
        }
        ui.label_truncated(Id::new("presentation-range"), &self.range_status, &caption);
        ui.label(Id::new("presentation-detail"), &self.detail, &caption, true);
        if let Some(focus) = self.focus
            && ui
                .button(
                    Id::new("inspect-draw")
                        .with(focus.track.index() as u64)
                        .with(focus.row as u64),
                    &self.inspect_label,
                )
                .clicked
        {
            action = Some(Action::Inspect);
        }
        ui.label_truncated(Id::new("presentation-legend"), "Green on time · Amber late · Red dropped · Purple missing · Gray unsubmitted · Blue no interval · Stripe mixed", &caption);
        self.id = ui
            .reserve(
                Id::new("presentation-lane"),
                Role::List,
                Sizing::GROW,
                Sizing::Fixed(HEIGHT),
            )
            .id();
        action
    }

    pub fn pan(&mut self, scroll: &Scroll, width: f32) -> bool {
        // Same residual/cancellation policy as the aggregate viewport;
        // the lane has no vertical rows, so only its horizontal axis moves.
        let canceled = self.cancel_brush();
        self.pan_state.scroll(scroll, 0, &mut self.axis, width) || canceled
    }

    fn project_buckets(&mut self, shown: &Range<u64>, width: u32) {
        if self
            .projected
            .as_ref()
            .is_some_and(|(range, cols)| range == shown && *cols == width)
        {
            return;
        }
        self.buckets
            .reserve((width as usize).saturating_sub(self.buckets.len()));
        self.projection
            .project(self.source.draws(), shown, width, &mut self.buckets);
        self.projected = Some((shown.clone(), width));
        #[cfg(test)]
        {
            self.projection_calls += 1;
        }
    }

    /// Passive dispatch marks for a caller's clock and horizontal extent.
    /// Only the immutable source's cached buckets change: no aggregate camera, brush, selected
    /// draw, scope, or hit geometry is borrowed by the chronology view.
    pub fn paint_verdicts(
        &mut self,
        canvas: &mut Canvas,
        area: Rect,
        shown: &Range<u64>,
        device_width: u32,
    ) {
        let width = device_width.min(p::MAX_COLUMNS);
        if width == 0 {
            return;
        }
        let scale = area.w / width as f32;
        self.project_buckets(shown, width);
        let mut i = 0;
        while i < self.buckets.len() {
            let first = self.buckets[i];
            let mut end = first.column + 1;
            i += 1;
            while i < self.buckets.len()
                && self.buckets[i].column == end
                && self.buckets[i].mask == first.mask
            {
                end += 1;
                i += 1;
            }
            let rect = Rect::new(
                area.x + first.column as f32 * scale,
                area.y + 3.0,
                (end - first.column) as f32 * scale,
                18.0,
            );
            let color = CLASSES
                .iter()
                .find(|c| first.mask & c.0 != 0)
                .map_or(BACK, |c| c.1);
            canvas.fill(rect, color, 0.0);
            if first.mask.count_ones() > 1 {
                // Visible mixed stripe; unknown stays visible beside a late/drop.
                let mixed = if first.mask & UNKNOWN != 0 {
                    0xe0bcff
                } else {
                    0xd6dde8
                };
                canvas.fill(Rect::new(rect.x, rect.y + 14.0, rect.w, 4.0), mixed, 0.0);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn alignment_probe(&self) -> (&Range<u64>, &Scope, Option<usize>, &[Bucket]) {
        (self.axis.shown(), &self.scope, self.selected, &self.buckets)
    }

    pub fn paint(&mut self, cx: &mut PaintCx, fonts: &mut Fonts) {
        let Some(area) = cx.rect(self.id) else {
            self.painted = None;
            self.cancel_brush();
            return;
        };
        let width = columns(area, cx.scale().0);
        if width == 0 {
            self.painted = None;
            self.cancel_brush();
            return;
        }
        let scale = area.w / width as f32;
        let window_size = cx.frame().size();
        let painted = Painted {
            area,
            shown: self.axis.shown().clone(),
            width,
            window_size: (window_size.w, window_size.h),
            scale: cx.scale().0,
        };
        if self
            .brush
            .as_ref()
            .is_some_and(|brush| brush.painted != painted)
        {
            self.cancel_brush();
        }
        self.painted = Some(painted);
        let shown = self.axis.shown().clone();
        let shown = &shown;
        let mut canvas = Canvas::new(cx, fonts, area);
        canvas.fill(area, BACK, 0.0);
        self.paint_verdicts(&mut canvas, area, shown, width);
        let range = self.brush.as_ref().and_then(Brush::range).or_else(|| {
            self.selected
                .is_none()
                .then(|| self.scope.range.clone())
                .flatten()
        });
        if let Some(range) = range {
            let left = axis::edge(shown, width, range.start);
            let right = axis::edge(shown, width, range.end);
            if left < right {
                let x = area.x + left as f32 * scale;
                let w = (right - left) as f32 * scale;
                // A band below the verdict cells leaves every color visible.
                canvas.fill(Rect::new(x, area.y + 22., w, 2.), 0x72d0f3, 0.0);
            }
        }
        if let Some(draw) = self.selected.and_then(|i| self.source.draws().get(i)) {
            for (at, color, y, h) in [
                (Some(draw.dispatch), 0xffffff, area.y + 1., 22.),
                (Some(draw.target), 0x72d0f3, area.y + 22., 10.),
                (draw.presented, 0xe8eee8, area.y + 22., 10.),
            ] {
                if let Some(at) = at
                    .and_then(|v| u64::try_from(v).ok())
                    .filter(|v| shown.contains(v))
                {
                    let x = area.x + axis::edge(shown, width, at).min(width - 1) as f32 * scale;
                    canvas.fill(Rect::new(x, y, scale.max(1.), h), color, 0.0);
                }
            }
        }
        let ruler = Ruler::new(shown, 5);
        for tick in ruler.ticks() {
            let x = area.x + axis::edge(shown, width, tick) as f32 * scale;
            canvas.fill(Rect::new(x, area.y + 24.0, scale, 4.0), 0x9099a5, 0.0);
            self.label.clear();
            write!(self.label, "{}", ruler.label(tick)).unwrap();
            canvas.fit(
                x + 2.0,
                area.y + 40.0,
                (area.x + area.w - x - 2.0).min(area.w / 5.0).max(0.0),
                Face::Normal,
                0xbac5d3,
                &self.label,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ev_ui::host::{ScrollPhase::*, ScrollUnit::Pixels};
    #[test]
    fn selected_draw_facts_and_temporal_focus_do_not_conflate_feedback() {
        let (profile, track, mut lane) = fixture();
        lane.select(Action::Select(0, 0..1), &profile, track)
            .unwrap();
        assert!(lane.detail.contains("render−target -16366667 ns"));
        assert!(lane.detail.contains("Recorded temporal match"));
        lane.select(Action::Select(3, 3..4), &profile, track)
            .unwrap();
        assert!(
            lane.detail
                .contains("render−target 1000000 ns, receipt−target 33333334 ns")
        );
        assert!(lane.detail.contains(
            "build 20000 ns, layout 10000 ns, hash 5000 ns, paint 30000 ns, render 17566667 ns"
        ));
        assert_eq!(lane.focus().unwrap().row, 3);
        lane.select(Action::Select(4, 4..5), &profile, track)
            .unwrap();
        assert!(lane.detail.contains("receipt−target unknown ns"));
        assert!(lane.focus().is_some());
        let other = profile.track_ids().nth(1).unwrap();
        lane.track(other);
        lane.select(Action::Select(3, 3..4), &profile, other)
            .unwrap();
        assert!(lane.detail.contains("render−target 1000000 ns"));
        assert!(lane.detail.contains("No temporal frame match"));
        assert!(lane.focus().is_none());
        assert!(lane.scope.range.is_none());
        lane.track(track);
        lane.select(Action::Select(3, 3..4), &profile, track)
            .unwrap();
        lane.select(Action::Brush(10..20), &profile, track).unwrap();
        assert!(lane.focus().is_none());
    }

    #[test]
    fn projection_reuses_only_exact_clock_and_columns() {
        let (profile, track, mut lane) = fixture();
        let clock = 0..profile.duration();
        let expected = |shown: &Range<u64>, width| {
            let mut out = Vec::new();
            Projection::new(profile.draws()).unwrap().project(
                profile.draws(),
                shown,
                width,
                &mut out,
            );
            out
        };
        lane.project_buckets(&clock, 80);
        assert_eq!(lane.buckets, expected(&clock, 80));
        lane.project_buckets(&clock, 80);
        lane.track(track);
        lane.project_buckets(&clock, 80);
        assert_eq!(lane.projection_calls, 1);
        lane.project_buckets(&clock, 81);
        assert_eq!(lane.projection_calls, 2);
        assert_eq!(lane.buckets, expected(&clock, 81));
        let shifted = 1..clock.end;
        lane.project_buckets(&shifted, 81);
        assert_eq!(lane.projection_calls, 3);
        assert_eq!(lane.buckets, expected(&shifted, 81));
        lane.project_buckets(&clock, 81);
        assert_eq!(lane.projection_calls, 4);
        assert_eq!(lane.buckets, expected(&clock, 81));
    }
    fn fixture() -> (Arc<Profile>, TrackId, Lane) {
        let profile = evp_import::decode_as(
            evp_import::Format::ChromeTrace,
            include_bytes!("../../crates/cli/tests/fixtures/presentation.json"),
            evp_import::Limits::default(),
        )
        .unwrap();
        let track = profile
            .track_ids()
            .find(|&id| p::source_track(&profile, id).is_ok())
            .unwrap();
        let profile = Arc::new(profile);
        let lane = Lane::new(
            Projection::new(profile.draws()).unwrap(),
            Arc::clone(&profile),
            track,
        );
        (profile, track, lane)
    }

    #[test]
    fn brush_motion_does_not_commit_and_release_commits_exactly_once() {
        let (profile, track, mut lane) = fixture();
        let painted = Painted {
            area: Rect::new(10., 20., 100., 44.),
            shown: 0..1000,
            width: 100,
            window_size: (120., 80.),
            scale: 1.,
        };
        let first = painted.column(30.);
        lane.brush = Some(Brush {
            painted: painted.clone(),
            track,
            first,
            last: first,
        });
        let old = lane.scope.clone();
        assert!(
            lane.update_brush(Some(&painted), track, (50., 25.), false)
                .1
                .is_none()
        );
        assert_eq!(lane.scope, old);
        assert_eq!(
            lane.brush.as_ref().unwrap().range(),
            p::brushed_range(&painted.shown, 100, 20, 40)
        );
        let (changed, action) = lane.update_brush(Some(&painted), track, (110., 25.), true);
        assert!(changed);
        let scope = lane.select(action.unwrap(), &profile, track).unwrap();
        assert_eq!(scope.range, p::brushed_range(&painted.shown, 100, 20, 99));
        assert!(
            lane.update_brush(Some(&painted), track, (110., 25.), true)
                .1
                .is_none()
        );
    }

    #[test]
    fn changed_geometry_or_track_and_cancel_cannot_commit() {
        let (profile, track, mut lane) = fixture();
        let painted = Painted {
            area: Rect::new(10., 20., 100., 44.),
            shown: 0..1000,
            width: 100,
            window_size: (120., 80.),
            scale: 1.,
        };
        let other = profile.track_ids().find(|&id| id != track).unwrap();
        let begin = |lane: &mut Lane| {
            lane.brush = Some(Brush {
                painted: painted.clone(),
                track,
                first: 20,
                last: 40,
            })
        };
        let old = lane.scope.clone();
        begin(&mut lane);
        let resized = Painted {
            width: 101,
            ..painted.clone()
        };
        assert!(
            lane.update_brush(Some(&resized), track, (60., 25.), true)
                .1
                .is_none()
        );
        begin(&mut lane);
        assert!(
            lane.update_brush(Some(&painted), other, (60., 25.), true)
                .1
                .is_none()
        );
        begin(&mut lane);
        assert!(lane.cancel_brush());
        assert!(
            lane.update_brush(Some(&painted), track, (60., 25.), true)
                .1
                .is_none()
        );
        begin(&mut lane);
        assert!(
            lane.update_brush(Some(&painted), track, (60., 65.), true)
                .1
                .is_none()
        );
        assert_eq!(lane.scope, old);
        assert!(
            lane.select(Action::Brush(10..20), &profile, other)
                .is_none()
        );
        assert_eq!(lane.scope, old);
    }

    #[test]
    fn actual_writer_brush_scope_matches_existing_range_query_and_valid_gap() {
        let (profile, track, mut lane) = fixture();
        // Covers the first two complete writer frames and the gap between.
        let range = 0..17_000_000;
        let scope = lane
            .select(Action::Brush(range.clone()), &profile, track)
            .unwrap();
        let selection = scope.select(&profile).unwrap();
        let t = profile.track(track);
        let weight: u64 = t.samples().iter().map(|&s| t.weight_in(s, &range)).sum();
        assert_eq!(selection.coverage().weight, weight);

        assert!(weight > 0);
        let gap = 2_000_000..3_000_000;
        let scope = lane.select(Action::Brush(gap), &profile, track).unwrap();
        assert_eq!(scope.select(&profile).unwrap().coverage().weight, 0);
    }

    #[test]
    fn cancelled_momentum_cannot_pan_the_observed_clock() {
        let profile = evp_import::decode_as(
            evp_import::Format::ChromeTrace,
            include_bytes!("../../crates/cli/tests/fixtures/presentation.json"),
            evp_import::Limits::default(),
        )
        .unwrap();
        let track = profile.track_ids().next().unwrap();
        let mut lane = Lane::new(
            Projection::new(profile.draws()).unwrap(),
            Arc::new(profile),
            track,
        );
        lane.axis = Axis::new(0..1000);
        lane.axis.show(100..200);
        let wheel = |dx, phase| Scroll::new((dx, 0.0), Pixels).with_phase(phase);
        assert!(lane.pan(&wheel(-10.0, Began), 100.0));
        assert_eq!(*lane.axis.shown(), 110..210);
        assert!(!lane.pan(&wheel(-0.25, Changed), 100.0));
        assert!(!lane.pan(&wheel(-20.0, Cancelled), 100.0));
        assert!(!lane.pan(&wheel(-20.0, MomentumBegan), 100.0));
        assert!(!lane.pan(&wheel(-20.0, Momentum), 100.0));
        assert_eq!(*lane.axis.shown(), 110..210);
        assert!(lane.pan(&wheel(-1.0, None), 100.0));
        assert_eq!(*lane.axis.shown(), 111..211);
        assert!(lane.pan(&wheel(-1.0, Began), 100.0));
        assert_eq!(*lane.axis.shown(), 112..212);
    }
}
