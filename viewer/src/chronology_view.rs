//! A separate camera over recorded spans; it never changes the aggregate scope.
use crate::{
    BAND, COLORS, Depth, bar_name, bounded_label,
    canvas::{Canvas, Face, Fonts},
    chronology::{self, Cell, Chronologies, Key, Request, Viewport},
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
const LABELS: usize = 256;
const BACK: u32 = 0x131820;
const MIXED: u32 = 0x788491;

fn plot(area: Rect) -> Rect {
    Rect::new(area.x, area.y + HEADER, area.w, (area.h - HEADER).max(0.))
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
    revision: u64,
    wanted: Option<Key>,
    painted: Option<Painted>,
    selected: Option<u32>,
    detail: String,
    text: String,
}
impl View {
    pub fn new(profile: Arc<Profile>, waker: Waker) -> std::io::Result<Self> {
        let axis = Axis::new(0..profile.duration());
        let work = chronology::start(profile, Arc::new(move || waker.wake()))?;
        Ok(Self {
            work,
            axis,
            depth: Depth::default(),
            revision: 0,
            wanted: None,
            painted: None,
            selected: None,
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
        self.detail.clear();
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
        let plot = plot(area);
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
    ) {
        // No stale temporal identity, even if current paint is skipped or the
        // host changed geometry since the last tree was presented.
        self.painted = None;
        let scale = cx.scale().0;
        let device_width = (area.w * scale).round() as u32;
        let width = device_width as usize;
        let plot = plot(area);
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
        self.text.clear();
        write!(self.text, "{} columns", grid.width).unwrap();
        if grid.width < width {
            write!(self.text, " (downsampled from {width} device pixels)").unwrap();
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
        let column_width = plot.w / grid.width as f32;
        for tick in ruler.ticks() {
            let x = plot.x
                + edge(&key.viewport.clock, device_width, tick) as f32 * plot.w
                    / device_width as f32;
            canvas.fill(
                Rect::new(x, plot.y - 4., (1. / scale).max(0.5), 4.),
                0x9099a5,
                0.,
            );
            self.text.clear();
            write!(self.text, "{}", ruler.label(tick)).unwrap();
            canvas.fit(
                x + 2.,
                plot.y - 8.,
                (plot.x + plot.w - x - 2.).min(plot.w / 5.).max(0.),
                Face::Normal,
                0xbac5d3,
                &self.text,
            );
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
        let plot = plot(view.painted.as_ref().unwrap().area);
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
