//! A separate camera over recorded spans; it never changes the aggregate scope.
use crate::{
    BAND, COLORS, Depth, bar_name, bounded_label,
    canvas::{Canvas, Face, Fonts},
    chronology::{self, Cell, Chronologies, Key, Request, Viewport},
    presentation::FrameFocus,
    presentation_lane::Lane,
};
use ev_ui::{
    EventCx, PaintCx,
    draw::geom::{Point, Rect},
    host::{Scroll, Waker},
};
use evp_chart::{
    axis::{Axis, Ruler, edge},
    latest::Latest,
};
use evp_model::{Profile, TrackId};
use std::{fmt::Write, sync::Arc};

const HEADER: f32 = 66.;
const OBSERVED: f32 = 52.;
const LABELS: usize = 256;
const BACK: u32 = 0x131820;
const MIXED: u32 = 0x788491;

fn observed_visible(area: Rect, available: bool) -> bool {
    available && area.h >= HEADER + OBSERVED + BAND
}

fn plot(area: Rect, observed: bool) -> Rect {
    let header = HEADER
        + if observed_visible(area, observed) {
            OBSERVED
        } else {
            0.
        };
    Rect::new(area.x, area.y + header, area.w, (area.h - header).max(0.))
}

/// The source thread is provenance of the legacy draw table, not a claim
/// that any span on the same clock was caused by (or billed to) a draw.
fn observed_context(out: &mut String, profile: &Profile, track: TrackId) {
    out.clear();
    let Some((pid, tid)) = profile
        .presentation_source()
        .filter(|(p, t)| *p != 0 && *t != 0)
    else {
        out.push_str("Observed draws | source thread unknown; time context only");
        return;
    };
    let thread = profile.track(track).thread();
    let relationship = match (thread.pid, thread.tid) {
        (Some(p), Some(t)) if p != 0 && t != 0 => {
            if (p, t) == (pid, tid) {
                "matching source thread; observed timing only"
            } else {
                "other recorded thread; time context only"
            }
        }
        _ => "selected thread unproven; time context only",
    };
    write!(
        out,
        "Observed draws | source PID {pid} TID {tid} | {relationship}"
    )
    .unwrap();
}

struct Painted {
    revision: u64,
    area: Rect,
    window: (f32, f32),
    scale: f32,
}
impl Painted {
    fn native_matches(&self, cx: &mut EventCx) -> bool {
        cx.native_window()
            .is_some_and(|window| window.size() == self.window && window.scale() == self.scale)
    }
}

pub struct View {
    work: Latest<Chronologies>,
    axis: Axis,
    depth: Depth,
    observed: bool,
    revision: u64,
    wanted: Option<Key>,
    painted: Option<Painted>,
    selected: Option<u32>,
    draw_focus: Option<FrameFocus>,
    detail: String,
    text: String,
}
impl View {
    pub fn new(profile: Arc<Profile>, waker: Waker, observed: bool) -> std::io::Result<Self> {
        let axis = Axis::new(0..profile.duration());
        let work = chronology::start(profile, Arc::new(move || waker.wake()))?;
        Ok(Self {
            work,
            axis,
            depth: Depth::default(),
            observed,
            revision: 0,
            wanted: None,
            painted: None,
            selected: None,
            draw_focus: None,
            detail: String::with_capacity(256),
            text: String::with_capacity(192),
        })
    }
    pub fn update(&mut self) -> bool {
        self.work.update().is_some()
    }
    pub fn stop(&mut self) {
        // Keep the worker alive. Replacing invalidates queued/in-flight camera
        // work and releases the old index on its thread, not via Drop/join.
        if self.wanted.take().is_some() {
            self.work.replace(Request::Inactive);
        }
        self.clear_hit();
    }
    fn clear_hit(&mut self) {
        self.painted = None;
        self.selected = None;
        self.draw_focus = None;
        self.detail.clear();
    }
    pub fn focus(&mut self, focus: FrameFocus) {
        self.clear_hit();
        self.axis.show(focus.frame.range());
        self.depth = Depth {
            row: focus.frame.depth as usize,
            ..Depth::default()
        };
        self.draw_focus = Some(focus);
    }
    pub fn fit(&mut self) {
        self.axis.show(self.axis.full().clone());
        self.depth = Depth::default();
        self.clear_hit();
    }
    pub fn zoom(&mut self, inward: bool) {
        let old = self.axis.shown().clone();
        self.axis.move_by(0.5, if inward { 0.5 } else { 2.0 }, 0.);
        if self.axis.shown() != &old {
            self.clear_hit();
        }
    }
    pub fn pan(&mut self, track: TrackId, scroll: &Scroll, width: f32) -> bool {
        // The worker, not a traversal of the span table on the UI thread,
        // supplies the number of true depths. Older camera results on this
        // same track have the same depth count.
        let scene = self.work.current();
        let depths = if scene
            .key
            .as_ref()
            .is_some_and(|k| k.viewport.track == track)
        {
            scene.depths
        } else {
            0
        };
        let changed = self.depth.scroll(scroll, depths, &mut self.axis, width);
        if changed {
            self.clear_hit();
        }
        changed
    }
    fn request(&mut self, viewport: Viewport) {
        if self
            .wanted
            .as_ref()
            .is_some_and(|key| key.viewport == viewport)
            || self.work.lost()
        {
            return;
        }
        // An explicit semantic focus survives geometry-only layout changes.
        // It is resolved again against only the new exact ready key.
        let focus = self.draw_focus.take().filter(|focus| {
            viewport.track == focus.track
                && viewport.clock == focus.frame.range()
                && viewport.rows.start == focus.frame.depth as usize
        });
        self.clear_hit();
        self.revision = self
            .revision
            .checked_add(1)
            .expect("chronology request revisions");
        let key = Key {
            revision: self.revision,
            viewport,
        };
        // Camera updates use ask, letting one earlier projection finish rather
        // than starving a cold index. Track/mode changes invalidate all old work.
        if self
            .wanted
            .as_ref()
            .is_some_and(|old| old.viewport.track == key.viewport.track)
        {
            self.work.ask(Request::View(key.clone()));
        } else {
            self.work.replace(Request::View(key.clone()));
        }
        self.draw_focus = focus;
        self.wanted = Some(key);
    }
    pub fn click(
        &mut self,
        cx: &mut EventCx,
        area: Rect,
        at: Point,
        track: TrackId,
        profile: &Profile,
    ) -> bool {
        let (Some(painted), Some(key)) = (&self.painted, &self.wanted) else {
            return false;
        };
        let scene = self.work.current();
        let plot = plot(area, self.observed);
        if self.work.lost()
            || painted.area != area
            || painted.revision != key.revision
            || scene.key.as_ref() != Some(key)
            || key.viewport.track != track
            || key.viewport.clock != *self.axis.shown()
            || key.viewport.rows.start != self.depth.row
            || !plot.contains(at)
            || !painted.native_matches(cx)
        {
            return false;
        }
        let grid = &scene.grid;
        let row = ((at.y - plot.y) / BAND).floor() as usize;
        let column =
            (((at.x - plot.x) / plot.w * grid.width as f32).floor() as usize).min(grid.width - 1);
        let Some(cell) = grid.cells.get(row * grid.width + column).copied() else {
            return false;
        };
        self.draw_focus = None;
        let (index, partial) = match cell {
            Cell::One { index, partial } => (index, partial),
            other => {
                self.selected = None;
                self.detail.clear();
                self.detail.push_str(match other {
                    Cell::Gap => "Gap: no recorded span",
                    Cell::Mixed { partial: true } => {
                        "Mixed cell includes uncovered time; zoom to distinguish occurrences"
                    }
                    Cell::Mixed { partial: false } => "Mixed cell; zoom to distinguish occurrences",
                    Cell::One { .. } => unreachable!(),
                });
                return true;
            }
        };
        let Some(span) = profile.track(track).spans().get(index as usize) else {
            return false;
        };
        self.selected = Some(index);
        self.detail.clear();
        let name = bounded_label(&profile.symbol(span.symbol).name);
        write!(
            self.detail,
            "Occurrence {} | depth {} | {}..{} ns ({} ns) | {}",
            index + 1,
            span.depth,
            span.start,
            span.end,
            span.ticks(),
            name
        )
        .unwrap();
        if let Some(label) = span.label {
            write!(self.detail, " | {}", bounded_label(profile.label(label))).unwrap();
        }
        if partial {
            self.detail
                .push_str(" | selected cell includes uncovered time");
        }
        true
    }
    pub fn paint(
        &mut self,
        cx: &mut PaintCx,
        fonts: &mut Fonts,
        area: Rect,
        track: TrackId,
        profile: &Profile,
        observed: Option<&mut Lane>,
    ) {
        debug_assert_eq!(self.observed, observed.is_some());
        // No stale temporal identity, even if current paint is skipped or the
        // host changed geometry since the last tree was presented.
        self.painted = None;
        let scale = cx.scale().0;
        let device_width = (area.w * scale).round() as u32;
        let width = device_width as usize;
        let plot = plot(area, self.observed);
        let rows = (plot.h / BAND).floor() as usize;
        if width == 0 || rows == 0 || !area.w.is_finite() || !area.h.is_finite() {
            return;
        }
        let viewport = Viewport {
            track,
            clock: self.axis.shown().clone(),
            rows: self.depth.row..self.depth.row.saturating_add(rows),
            columns: width,
        };
        self.request(viewport);
        let native_size = cx.frame().size();
        let mut canvas = Canvas::new(cx, fonts, area);
        canvas.fill(area, BACK, 0.);
        let scene = self.work.current();
        let Some(key) = self
            .wanted
            .as_ref()
            .filter(|key| !self.work.lost() && scene.key.as_ref() == Some(*key))
        else {
            let status = if self.work.lost() {
                "Chronology worker stopped"
            } else {
                "Updating chronology..."
            };
            canvas.fit(
                area.x + 4.,
                area.y + 14.,
                area.w - 8.,
                Face::Normal,
                0xbac5d3,
                status,
            );
            return;
        };
        let grid = &scene.grid;
        if grid.width == 0 {
            return;
        }
        if let Some(focus) = self.draw_focus
            && self.selected != Some(focus.index)
        {
            if key.viewport.track == focus.track
                && key.viewport.clock == focus.frame.range()
                && grid.rows.start == focus.frame.depth as usize
                && matches!(grid.cells.first(), Some(Cell::One { index, partial: false }) if *index == focus.index)
            {
                self.selected = Some(focus.index);
                write!(
                    self.detail,
                    "Recorded temporal match for draw {} | occurrence {} | frame {}..{} ns",
                    focus.row + 1,
                    focus.index + 1,
                    focus.frame.start,
                    focus.frame.end
                )
                .unwrap();
            } else {
                self.draw_focus = None;
                self.detail
                    .push_str("Exact frame occurrence unavailable in the ready view");
            }
        }
        self.text.clear();
        write!(self.text, "{} columns", grid.width).unwrap();
        if grid.width < width {
            write!(self.text, " (downsampled from {width} device pixels)").unwrap();
        }
        if self.observed && !observed_visible(area, self.observed) {
            self.text.push_str(" | observed strip hidden: short view");
        }
        write!(
            self.text,
            " | Time {}..{} ns | depths {}..{} / {}",
            key.viewport.clock.start,
            key.viewport.clock.end,
            grid.rows.start,
            grid.rows.end,
            scene.depths
        )
        .unwrap();
        canvas.fit(
            area.x + 4.,
            area.y + 14.,
            area.w - 8.,
            Face::Normal,
            0xbac5d3,
            &self.text,
        );
        let detail = if self.detail.is_empty() {
            "Color: one occurrence | gray: mixed | thin: includes gap | blank: no span; zoom to resolve mixed"
        } else {
            &self.detail
        };
        canvas.fit(
            area.x + 4.,
            area.y + 32.,
            area.w - 8.,
            Face::Normal,
            0xbac5d3,
            detail,
        );
        let ruler = Ruler::new(&key.viewport.clock, 5);
        let ruler_y = area.y + HEADER;
        let column_width = plot.w / grid.width as f32;
        for tick in ruler.ticks() {
            let x = plot.x
                + edge(&key.viewport.clock, device_width, tick) as f32 * plot.w
                    / device_width as f32;
            canvas.fill(
                Rect::new(x, ruler_y - 4., (1. / scale).max(0.5), 4.),
                0x9099a5,
                0.,
            );
            self.text.clear();
            write!(self.text, "{}", ruler.label(tick)).unwrap();
            canvas.fit(
                x + 2.,
                ruler_y - 8.,
                (plot.x + plot.w - x - 2.).min(plot.w / 5.).max(0.),
                Face::Normal,
                0xbac5d3,
                &self.text,
            );
        }
        if observed_visible(area, self.observed)
            && let Some(lane) = observed
        {
            // Both views paint from this exact ready key. Device-column
            // marks need not have the same resolution as adaptive span cells.
            observed_context(&mut self.text, profile, track);
            write!(
                self.text,
                " | {} rounded mark columns",
                device_width.min(crate::presentation::MAX_COLUMNS)
            )
            .unwrap();
            canvas.fit(
                area.x + 4.,
                ruler_y + 14.,
                area.w - 8.,
                Face::Normal,
                0xbac5d3,
                &self.text,
            );
            lane.paint_verdicts(
                &mut canvas,
                Rect::new(area.x, ruler_y + 16., area.w, 22.),
                &key.viewport.clock,
                device_width,
            );
            canvas.fit(area.x+4.,ruler_y+46.,area.w-8.,Face::Normal,0xbac5d3,"Green on time | amber late | red dropped | purple missing | gray unsubmitted | blue no interval | stripe mixed");
        }
        let mut labels = 0;
        let spans = profile.track(track).spans();
        for (row, cells) in grid.cells.chunks_exact(grid.width).enumerate() {
            let mut left = 0;
            while left < cells.len() {
                let cell = cells[left];
                let mut right = left + 1;
                while right < cells.len() && cells[right] == cell {
                    right += 1;
                }
                let y = plot.y + row as f32 * BAND;
                let mut rect = Rect::new(
                    plot.x + left as f32 * column_width,
                    y,
                    (right - left) as f32 * column_width,
                    BAND - 1.,
                );
                let (color, partial, span) = match cell {
                    Cell::Gap => {
                        left = right;
                        continue;
                    }
                    Cell::Mixed { partial } => (MIXED, partial, None),
                    Cell::One { index, partial } => {
                        let span = &spans[index as usize];
                        (
                            COLORS[span.symbol.index() % COLORS.len()],
                            partial,
                            Some((index, span)),
                        )
                    }
                };
                // A thin bar is a conservative mark for some uncovered time,
                // not a proportional estimate of how long the span was open.
                if partial {
                    rect.y += 8.;
                    rect.h = 5.;
                }
                let selected = span.is_some_and(|(id, _)| self.selected == Some(id));
                if selected {
                    canvas.bar(rect, color, Some((1., 0xffffff)));
                } else {
                    canvas.fill(rect, color, 0.);
                }
                if !partial
                    && rect.w >= 40.
                    && labels < LABELS
                    && let Some((_, span)) = span
                {
                    labels += 1;
                    canvas.fit(
                        rect.x + 4.,
                        rect.y + 14.,
                        rect.w - 8.,
                        Face::Normal,
                        0x101820,
                        bar_name(&profile.symbol(span.symbol).name),
                    );
                }
                left = right;
            }
        }
        self.painted = Some(Painted {
            revision: key.revision,
            area,
            window: (native_size.w, native_size.h),
            scale,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Viewer, tests::script_viewer};
    use ev_ui::{
        Driver, NullPresenter,
        host::{Button, Event, Pointer, PointerKind, Script, WindowId},
    };
    use evp_model::{Builder, Kind, PathId, SymbolRef, TrackSpec, Unit};
    type Rig = Script<Driver<Viewer, NullPresenter>>;
    fn settle(rig: &mut Rig, window: WindowId, chronological: bool) {
        for _ in 0..1000 {
            rig.wake_pending();
            rig.frame_now(window);
            let app = rig.handler().app();
            if !app.latest.as_ref().unwrap().busy()
                && (!chronological || app.chronology.as_ref().is_some_and(|v| v.painted.is_some()))
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let app = rig.handler().app();
        let v = app.chronology.as_ref();
        panic!(
            "did not settle chronology: mode={} active={} eligible={} error={:?} wanted={:?} current={:?} busy={:?} chart={:?}",
            app.chronological,
            chronological,
            chronology::eligible(&app.profile, app.chronology_track),
            app.chronology_error,
            v.and_then(|v| v.wanted.as_ref()),
            v.and_then(|v| v.work.current().key.as_ref()),
            v.map(|v| v.work.busy()),
            rig.handler().geometry().rect(app.chart)
        );
    }
    fn point_of(rig: &Rig, f: impl Fn(Cell) -> bool) -> ((f32, f32), Cell) {
        let view = rig.handler().app().chronology.as_ref().unwrap();
        let plot = plot(view.painted.as_ref().unwrap().area, view.observed);
        let grid = &view.work.current().grid;
        let (i, &cell) = grid
            .cells
            .iter()
            .enumerate()
            .find(|(_, c)| f(**c))
            .expect("expected cell kind");
        (
            (
                plot.x
                    + (i % grid.width) as f32 * plot.w / grid.width as f32
                    + plot.w / grid.width as f32 / 2.,
                plot.y + (i / grid.width) as f32 * BAND + BAND / 2.,
            ),
            cell,
        )
    }
    fn click(rig: &mut Rig, window: WindowId, at: (f32, f32)) {
        for kind in [PointerKind::Down, PointerKind::Up] {
            rig.send(
                window,
                Event::Pointer(
                    Pointer::new(kind, at)
                        .with_button(Button::Left)
                        .with_clicks(1),
                ),
            );
        }
    }
    fn button(rig: &mut Rig, window: WindowId, label: &str) {
        let g = rig.handler().geometry();
        let rect = (0..g.len())
            .filter_map(|i| g.node(i))
            .find(|n| n.label() == label && n.role() == ev_ui::Role::Button)
            .unwrap_or_else(|| panic!("missing button {label}"))
            .rect();
        click(rig, window, (rect.x + rect.w / 2., rect.y + rect.h / 2.));
        rig.frame_now(window);
        rig.frame_now(window);
    }
    #[test]
    fn exact_painted_hit_and_mode_camera_track_authority() {
        let profile = Arc::new(
            evp_import::decode_as(
                evp_import::Format::ChromeTrace,
                include_bytes!("../../crates/cli/tests/fixtures/presentation.json"),
                evp_import::Limits::default(),
            )
            .unwrap(),
        );
        let track = profile.track_ids().next().unwrap();
        let second = profile.track_ids().nth(1).unwrap();
        let mut rig = script_viewer(profile.clone(), track);
        let window = rig.windows()[0];
        settle(&mut rig, window, false);
        let aggregate_scope = rig
            .handler()
            .app()
            .latest
            .as_ref()
            .unwrap()
            .current()
            .scope
            .clone();
        let aggregate_axis = rig.handler().app().axis.shown().clone();
        assert!(rig.handler().app().chronology.is_none());
        button(&mut rig, window, "Chronology");
        settle(&mut rig, window, true);
        let (at, cell) = point_of(&rig, |c| matches!(c, Cell::One { .. }));
        let Cell::One { index, .. } = cell else {
            unreachable!()
        };
        click(&mut rig, window, at);
        let view = rig.handler().app().chronology.as_ref().unwrap();
        assert_eq!(view.selected, Some(index));
        let span = &profile.track(track).spans()[index as usize];
        assert!(
            view.detail
                .contains(&format!("{}..{} ns", span.start, span.end))
        );
        let (mixed, _) = point_of(&rig, |c| matches!(c, Cell::Mixed { .. }));
        click(&mut rig, window, mixed);
        assert!(
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .selected
                .is_none()
        );
        // Actual native-size update without a draw: no old hit is authorized.
        let frames = rig.frames_delivered(window);
        rig.send(
            window,
            Event::Resized {
                size: (900., 720.),
                scale: 1.,
            },
        );
        assert_eq!(rig.frames_delivered(window), frames);
        click(&mut rig, window, at);
        assert!(
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .selected
                .is_none()
        );
        rig.send(
            window,
            Event::Resized {
                size: (1000., 720.),
                scale: 1.,
            },
        );
        settle(&mut rig, window, true);
        let old = rig
            .handler()
            .app()
            .chronology
            .as_ref()
            .unwrap()
            .wanted
            .clone()
            .unwrap();
        rig.handler_mut()
            .app_mut()
            .chronology
            .as_mut()
            .unwrap()
            .zoom(true);
        click(&mut rig, window, at);
        assert!(
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .selected
                .is_none()
        );
        button(&mut rig, window, "Zoom +");
        button(&mut rig, window, "Next track"); // supersede pending cameras
        assert_eq!(rig.handler().app().chronology_track, second);
        click(&mut rig, window, at);
        assert!(
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .selected
                .is_none()
        );
        rig.frame_now(window);
        button(&mut rig, window, "Aggregate"); // cancel in-flight track
        button(&mut rig, window, "Chronology"); // new generation, same aggregate track
        settle(&mut rig, window, true);
        let app = rig.handler().app();
        let view = app.chronology.as_ref().unwrap();
        assert!(view.painted.as_ref().unwrap().revision > old.revision);
        assert_eq!(view.wanted.as_ref().unwrap().viewport.track, track);
        assert_eq!(
            view.wanted.as_ref().unwrap().viewport.clock,
            0..profile.duration()
        );
        assert_eq!(
            app.latest.as_ref().unwrap().current().scope,
            aggregate_scope
        );
        assert_eq!(*app.axis.shown(), aggregate_axis);
        assert!(!app.latest.as_ref().unwrap().busy());
        button(&mut rig, window, "Aggregate");
        settle(&mut rig, window, false);
        let app = rig.handler().app();
        assert!(app.chronology.as_ref().unwrap().wanted.is_none());
        assert_eq!(
            app.latest.as_ref().unwrap().current().scope,
            aggregate_scope
        );
    }
    #[test]
    fn inspect_selected_draw_reveals_exact_frame_without_touching_aggregate() {
        let profile = Arc::new(
            evp_import::decode_as(
                evp_import::Format::ChromeTrace,
                include_bytes!("../../crates/cli/tests/fixtures/presentation.json"),
                evp_import::Limits::default(),
            )
            .unwrap(),
        );
        let track = profile.track_ids().next().unwrap();
        let mut rig = script_viewer(profile.clone(), track);
        let window = rig.windows()[0];
        settle(&mut rig, window, false);
        button(&mut rig, window, "Zoom +");
        rig.handler_mut()
            .app_mut()
            .select_draw(crate::presentation_lane::Action::Select(3, 3..4));
        settle(&mut rig, window, false);
        let aggregate = |rig: &Rig| {
            let app = rig.handler().app();
            let (axis, scope, row, _) = app.presentation.as_ref().unwrap().alignment_probe();
            (
                axis.clone(),
                scope.clone(),
                row,
                app.axis.shown().clone(),
                app.latest.as_ref().unwrap().current().scope.clone(),
            )
        };
        let old = aggregate(&rig);
        let focus = rig
            .handler()
            .app()
            .presentation
            .as_ref()
            .unwrap()
            .focus()
            .unwrap();
        button(&mut rig, window, "Inspect draw 4 in Chronology");
        settle(&mut rig, window, true);
        let view = rig.handler().app().chronology.as_ref().unwrap();
        assert_eq!(view.axis.shown(), &focus.frame.range());
        assert_eq!(view.selected, Some(focus.index));
        assert!(view.detail.contains("Recorded temporal match for draw 4"));
        assert_eq!(
            view.painted.as_ref().unwrap().revision,
            view.wanted.as_ref().unwrap().revision
        );
        assert_eq!(aggregate(&rig), old);
        button(&mut rig, window, "Aggregate");
        settle(&mut rig, window, false);
        assert_eq!(aggregate(&rig), old);
        // A successful Inspect owns the mode switch, not a hidden brush.
        let lane_id = rig.handler().app().presentation.as_ref().unwrap().id();
        let rect = rig.handler().geometry().rect(lane_id).unwrap();
        let brush_pointer = |kind, x| {
            Event::Pointer(
                Pointer::new(kind, (rect.x + rect.w * x, rect.y + 10.))
                    .with_button(Button::Left)
                    .with_clicks(1)
                    .with_modifiers(ev_ui::host::Modifiers::SHIFT),
            )
        };
        rig.send(window, brush_pointer(PointerKind::Down, 0.25));
        rig.send(window, brush_pointer(PointerKind::Moved, 0.55));
        assert!(
            rig.handler()
                .app()
                .presentation
                .as_ref()
                .unwrap()
                .brushing()
        );
        rig.handler_mut()
            .app_mut()
            .select_draw(crate::presentation_lane::Action::Inspect);
        assert!(
            !rig.handler()
                .app()
                .presentation
                .as_ref()
                .unwrap()
                .brushing()
        );
        assert!(rig.resize(window, (1000., 720.), 2.));
        settle(&mut rig, window, true);
        button(&mut rig, window, "Aggregate");
        settle(&mut rig, window, false);
        rig.send(window, brush_pointer(PointerKind::Up, 0.55));
        settle(&mut rig, window, false);
        assert_eq!(aggregate(&rig), old);
        // Resize before the first ready result may replace its geometry key,
        // not its semantic focus. Only the exact new grid authorizes selection.
        rig.handler_mut()
            .app_mut()
            .select_draw(crate::presentation_lane::Action::Inspect);
        let view = rig.handler_mut().app_mut().chronology.as_mut().unwrap();
        // Queue a deliberately different geometry before the real resize.
        // It may finish, but must never authorize a stale painted selection.
        view.request(Viewport {
            track,
            clock: focus.frame.range(),
            rows: 0..1,
            columns: 1,
        });
        let old_revision = view.wanted.as_ref().unwrap().revision;
        assert!(rig.resize(window, (900., 680.), 1.));
        let view = rig.handler().app().chronology.as_ref().unwrap();
        assert!(view.wanted.as_ref().unwrap().revision > old_revision);
        if let Some(painted) = &view.painted {
            assert_eq!(painted.revision, view.wanted.as_ref().unwrap().revision);
        } else {
            assert!(view.selected.is_none());
        }
        settle(&mut rig, window, true);
        let view = rig.handler().app().chronology.as_ref().unwrap();
        assert_eq!(view.selected, Some(focus.index));
        assert_eq!(view.painted.as_ref().unwrap().window, (900., 680.));
        assert_eq!(view.painted.as_ref().unwrap().scale, 1.);
        assert_eq!(
            view.painted.as_ref().unwrap().revision,
            view.wanted.as_ref().unwrap().revision
        );
        assert_eq!(aggregate(&rig), old);
        button(&mut rig, window, "Aggregate");
        settle(&mut rig, window, false);
        // A superseding camera request must not resurrect the requested focus.
        rig.handler_mut()
            .app_mut()
            .select_draw(crate::presentation_lane::Action::Inspect);
        let view = rig.handler_mut().app_mut().chronology.as_mut().unwrap();
        assert!(view.draw_focus.is_some());
        view.zoom(false);
        assert!(rig.resize(window, (1000., 720.), 1.));
        settle(&mut rig, window, true);
        let view = rig.handler().app().chronology.as_ref().unwrap();
        assert!(view.draw_focus.is_none());
        assert!(view.selected.is_none());
        assert_eq!(aggregate(&rig), old);
        // Negative control: same real writer draw/affine clock, but the
        // named frame is absent. An Inspect request must be a true no-op.
        let bytes = include_str!("../../crates/cli/tests/fixtures/presentation.json").replacen(
            "\"name\":\"frame\",\"ts\":10.000",
            "\"name\":\"other\",\"ts\":10.000",
            1,
        );
        let profile = Arc::new(
            evp_import::decode_as(
                evp_import::Format::ChromeTrace,
                bytes.as_bytes(),
                evp_import::Limits::default(),
            )
            .unwrap(),
        );
        let track = profile.track_ids().next().unwrap();
        assert!(crate::presentation::frame_match(&profile, track, 0).is_err());
        let mut rig = script_viewer(profile, track);
        let window = rig.windows()[0];
        settle(&mut rig, window, false);
        rig.handler_mut()
            .app_mut()
            .select_draw(crate::presentation_lane::Action::Select(0, 0..1));
        settle(&mut rig, window, false);
        let lane_id = rig.handler().app().presentation.as_ref().unwrap().id();
        let before = aggregate(&rig);
        let rect = rig.handler().geometry().rect(lane_id).unwrap();
        rig.send(
            window,
            Event::Pointer(
                Pointer::new(PointerKind::Down, (rect.x + rect.w * 0.25, rect.y + 10.))
                    .with_button(Button::Left)
                    .with_clicks(1)
                    .with_modifiers(ev_ui::host::Modifiers::SHIFT),
            ),
        );
        assert!(
            rig.handler()
                .app()
                .presentation
                .as_ref()
                .unwrap()
                .brushing()
        );
        rig.handler_mut()
            .app_mut()
            .select_draw(crate::presentation_lane::Action::Inspect);
        assert!(!rig.handler().app().chronological);
        assert!(
            rig.handler()
                .app()
                .presentation
                .as_ref()
                .unwrap()
                .brushing()
        );
        assert_eq!(aggregate(&rig), before);
    }

    #[test]
    fn passive_observed_draws_follow_exact_camera_without_touching_aggregate() {
        let profile = Arc::new(
            evp_import::decode_as(
                evp_import::Format::ChromeTrace,
                include_bytes!("../../crates/cli/tests/fixtures/presentation.json"),
                evp_import::Limits::default(),
            )
            .unwrap(),
        );
        let ui = profile.track_ids().next().unwrap();
        let display = profile.track_ids().nth(1).unwrap();
        assert_eq!(profile.presentation_source(), Some((1, 1)));
        assert_eq!(profile.track(display).thread().tid, Some(2));
        let mut label = String::new();
        observed_context(&mut label, &profile, ui);
        assert_eq!(
            label,
            "Observed draws | source PID 1 TID 1 | matching source thread; observed timing only"
        );
        observed_context(&mut label, &profile, display);
        assert_eq!(
            label,
            "Observed draws | source PID 1 TID 1 | other recorded thread; time context only"
        );
        let marker = crate::presentation::tick(&profile.draws()[3]);
        assert_eq!(marker, 50_000_001);
        assert!(
            profile
                .track(ui)
                .spans()
                .iter()
                .any(|span| span.start == 50_010_001 && span.end == 67_666_668)
        );
        assert!(
            profile
                .track(display)
                .spans()
                .iter()
                .any(|span| span.start == marker && span.end == 66_666_668)
        );
        let mut rig = script_viewer(profile.clone(), ui);
        let window = rig.windows()[0];
        settle(&mut rig, window, false);
        button(&mut rig, window, "Zoom +"); // independent aggregate lane camera
        rig.handler_mut()
            .app_mut()
            .select_draw(crate::presentation_lane::Action::Select(3, 3..4));
        settle(&mut rig, window, false);
        let state = |rig: &Rig| {
            let app = rig.handler().app();
            let (axis, scope, selected, _) = app.presentation.as_ref().unwrap().alignment_probe();
            (axis.clone(), scope.clone(), selected)
        };
        let aggregate = state(&rig);
        assert_eq!(aggregate.2, Some(3));
        assert_eq!(aggregate.1.range, Some(marker..67_666_668));
        button(&mut rig, window, "Chronology");
        settle(&mut rig, window, true);
        let check = |rig: &Rig, track: TrackId| {
            let app = rig.handler().app();
            let view = app.chronology.as_ref().unwrap();
            let key = view.wanted.as_ref().unwrap();
            assert_eq!(key.viewport.track, track);
            assert_eq!(view.work.current().key.as_ref(), Some(key));
            let painted = view.painted.as_ref().unwrap();
            assert_eq!(painted.revision, key.revision);
            assert!(observed_visible(painted.area, view.observed));
            let (_, _, _, buckets) = app.presentation.as_ref().unwrap().alignment_probe();
            let width = (painted.area.w * painted.scale).round() as u32;
            let mut expected = Vec::new();
            crate::presentation::Projection::new(profile.draws())
                .unwrap()
                .project(profile.draws(), &key.viewport.clock, width, &mut expected);
            assert_eq!(buckets, expected); // actual displayed projection is keyed to the stack clock
            for bucket in buckets {
                for draw in &profile.draws()[bucket.first..bucket.end] {
                    let tick = crate::presentation::tick(draw);
                    assert!(key.viewport.clock.contains(&tick));
                    assert_eq!(
                        bucket.column,
                        edge(&key.viewport.clock, width, tick).min(width - 1)
                    );
                }
            }
            assert_eq!(state(rig), aggregate);
            assert_eq!(
                app.latest.as_ref().unwrap().current().scope.as_ref(),
                Some(&aggregate.1)
            );
        };
        check(&rig, ui);
        let view = rig.handler().app().chronology.as_ref().unwrap();
        assert_eq!(*view.axis.shown(), 0..profile.duration());
        let area = view.painted.as_ref().unwrap().area;
        let marker_x = area.x
            + edge(view.axis.shown(), area.w.round() as u32, marker) as f32 * area.w
                / area.w.round();
        click(&mut rig, window, (marker_x, area.y + HEADER + 25.)); // passive strip, never a stack hit
        assert!(
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .selected
                .is_none()
        );
        let camera = |rig: &Rig| {
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .axis
                .shown()
                .clone()
        };
        let pan = |rig: &mut Rig| {
            let area = rig
                .handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .painted
                .as_ref()
                .unwrap()
                .area;
            let previous = rig
                .handler()
                .app()
                .presentation
                .as_ref()
                .unwrap()
                .alignment_probe()
                .3
                .to_vec();
            rig.send(
                window,
                Event::Scroll(
                    Scroll::new((200., 0.), ev_ui::host::ScrollUnit::Pixels)
                        .with_position((area.x + area.w / 2., area.y + HEADER + 25.)),
                ),
            );
            rig.frame_now(window);
            // The first paint requests the new camera, not a separately
            // projected passive lane while the exact stack scene is pending.
            assert!(
                rig.handler()
                    .app()
                    .chronology
                    .as_ref()
                    .unwrap()
                    .painted
                    .is_none()
            );
            assert_eq!(
                rig.handler()
                    .app()
                    .presentation
                    .as_ref()
                    .unwrap()
                    .alignment_probe()
                    .3,
                previous
            );
            settle(rig, window, true);
        };
        button(&mut rig, window, "Zoom +");
        settle(&mut rig, window, true);
        check(&rig, ui);
        let zoomed = camera(&rig);
        pan(&mut rig);
        let matched = camera(&rig);
        assert!(matched.start < zoomed.start);
        assert_eq!(matched.end - matched.start, zoomed.end - zoomed.start);
        check(&rig, ui);
        button(&mut rig, window, "Next track");
        settle(&mut rig, window, true);
        check(&rig, display);
        // Existing track switch fits the clock. Reproduce the same explicit
        // camera changes, so other-thread context is evaluated at equal time.
        button(&mut rig, window, "Zoom +");
        settle(&mut rig, window, true);
        pan(&mut rig);
        assert_eq!(camera(&rig), matched);
        check(&rig, display);
        // The passive strip can be hidden on a short view, leaving a real
        // stack row. No old strip hit is legal before the resized paint.
        rig.send(
            window,
            Event::Resized {
                size: (1000., 200.),
                scale: 1.,
            },
        );
        click(&mut rig, window, (marker_x, area.y + HEADER + 25.));
        assert!(
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .selected
                .is_none()
        );
        settle(&mut rig, window, true);
        let view = rig.handler().app().chronology.as_ref().unwrap();
        assert!(!observed_visible(
            view.painted.as_ref().unwrap().area,
            view.observed
        ));
        assert!(!view.work.current().grid.rows.is_empty());
        rig.send(
            window,
            Event::Resized {
                size: (1000., 720.),
                scale: 1.,
            },
        );
        settle(&mut rig, window, true);
        check(&rig, display);
        button(&mut rig, window, "Aggregate");
        settle(&mut rig, window, false);
        assert_eq!(state(&rig), aggregate);
    }

    #[test]
    fn shared_normalization_does_not_invent_source_identity() {
        use evp_model::Draw;
        let mut b = Builder::new("offset");
        let origin = (1_u64 << 54) + 173;
        b.clock(origin);
        let track = b
            .track(TrackSpec::new("span", Kind::Intervals, Unit::Time))
            .unwrap();
        let symbol = b.symbol(SymbolRef::new("frame")).unwrap();
        b.span(track, origin + 10..origin + 100, symbol, None)
            .unwrap();
        b.presentation(
            vec![Draw {
                dispatch: (origin + 5) as i64,
                target: (origin + 20) as i64,
                interval: 15,
                serial: Some(1),
                presented: None,
                render_end: Some((origin + 100) as i64),
                skipped: false,
                repeats: None,
                dropped: false,
                next: None,
            }],
            None,
        )
        .unwrap();
        let p = b.finish().unwrap();
        assert_eq!(p.origin(), i128::from(origin));
        assert_eq!(p.draws()[0].dispatch, 5);
        assert_eq!(p.track(track).spans()[0].range(), 10..100);
        let mut label = String::new();
        observed_context(&mut label, &p, track);
        assert_eq!(
            label,
            "Observed draws | source thread unknown; time context only"
        );
        let mut out = Vec::new();
        crate::presentation::Projection::new(p.draws())
            .unwrap()
            .project(p.draws(), &(0..100), 100, &mut out);
        assert_eq!(out[0].column, 5);
    }

    #[test]
    fn unsupported_track_does_not_start_worker_or_modify_aggregate() {
        let mut b = Builder::new("test");
        let t = b
            .track(TrackSpec::new("points", Kind::Points, Unit::Samples))
            .unwrap();
        let timed = b
            .track(TrackSpec::new("spans", Kind::Intervals, Unit::Time))
            .unwrap();
        let s = b.symbol(SymbolRef::new("symbol")).unwrap();
        let path = b.push(PathId::ROOT, s).unwrap();
        b.point(t, 0, 1, path).unwrap();
        b.span(timed, 1..20, s, None).unwrap();
        let profile = Arc::new(b.finish().unwrap());
        let mut rig = script_viewer(profile, t);
        let window = rig.windows()[0];
        settle(&mut rig, window, false);
        let scope = rig
            .handler()
            .app()
            .latest
            .as_ref()
            .unwrap()
            .current()
            .scope
            .clone();
        button(&mut rig, window, "Chronology");
        assert!(rig.handler().app().chronology.is_none());
        button(&mut rig, window, "Next track");
        settle(&mut rig, window, true);
        assert_eq!(rig.handler().app().chronology_track, timed);
        button(&mut rig, window, "Previous track");
        assert!(
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .wanted
                .is_none()
        );
        assert!(
            rig.handler()
                .app()
                .chronology
                .as_ref()
                .unwrap()
                .painted
                .is_none()
        );
        assert_eq!(
            rig.handler().app().latest.as_ref().unwrap().current().scope,
            scope
        );
    }
}
