//! An optional native shell over the standalone profiler's shared model.
mod canvas;
mod chronology;
mod chronology_view;
#[cfg(all(target_os = "linux", feature = "linux-preview"))]
mod close_signals;
mod presentation;
mod presentation_lane;
use canvas::{Canvas, Face, Fonts};
use ev_ui::draw::geom::{Point, Rect};
use ev_ui::host::{
    Button, Event, Key, KeyState, Modifiers, PointerKind, Scroll, ScrollPhase, ScrollUnit, Waker,
};
use ev_ui::{App, Context, EventCx, Id, PaintCx, Role, Sizing, Style, Truncate, Ui, WindowConfig};
use evp_chart::{
    axis::Axis,
    flame::{Bar, Drawn},
    latest::Latest,
    scene::{Scenes, Scope, scenes},
};
use evp_model::{Profile, TrackId, Unit};
use presentation::Projection;
use presentation_lane::{Action as DrawAction, Lane};
use std::{borrow::Cow, fmt::Write as _, path::Path, sync::Arc};
const BAND: f32 = 22.0;
const LABEL_LIMIT: usize = 1024;

// The toolkit shapes the label's natural width before trimming it to fit.
// Bound untrusted names before that work, preserving UTF-8 boundaries.
fn bounded_label(name: &str) -> Cow<'_, str> {
    if name.len() <= LABEL_LIMIT {
        return Cow::Borrowed(name);
    }
    let mut label = String::with_capacity(LABEL_LIMIT);
    label.push_str(&name[..name.floor_char_boundary(LABEL_LIMIT - 3)]);
    label.push_str("...");
    Cow::Owned(label)
}

// keep the source tail short enough to leave room for the basename and line
// in a normal window, without scanning the omitted directories.
const SOURCE_PATH_LIMIT: usize = 48;
const DETAIL_CAPACITY: usize = LABEL_LIMIT + SOURCE_PATH_LIMIT + 128;

fn append_sanitized(out: &mut String, label: &str) {
    for ch in label.chars() {
        out.push(if ch.is_control() { '?' } else { ch });
    }
}

fn append_detail_label(out: &mut String, label: &str) {
    if label.len() > LABEL_LIMIT {
        append_sanitized(out, &label[..label.floor_char_boundary(LABEL_LIMIT - 3)]);
        out.push_str("...");
    } else {
        append_sanitized(out, label);
    }
}

fn append_source_path(out: &mut String, path: &str) {
    let tail = if path.len() > SOURCE_PATH_LIMIT {
        out.push_str("...");
        // keep the entire suffix: paths with the same basename can differ
        // in the clipped directory component.
        &path[path.ceil_char_boundary(path.len() - (SOURCE_PATH_LIMIT - 3))..]
    } else {
        path
    };
    append_sanitized(out, tail);
}

struct SelectionDetail {
    text: String,
    source_at: usize,
}

impl SelectionDetail {
    fn new() -> Self {
        Self {
            text: String::with_capacity(DETAIL_CAPACITY),
            source_at: 0,
        }
    }

    fn clear(&mut self) {
        self.text.clear();
        self.source_at = 0;
    }

    fn captions(&self) -> (&str, &str) {
        self.text.split_at(self.source_at)
    }

    fn set(&mut self, profile: &Profile, bar: Bar, unit: &str) {
        self.clear();
        let out = &mut self.text;
        write!(out, "{} {}", bar.total, unit).unwrap();
        let site = profile
            .frame_site(bar.path)
            .map(|frame| profile.site(frame));
        if let Some(site) = &site {
            out.push_str(" | ");
            append_detail_label(out, &profile.symbol(site.symbol).name);
        }
        self.source_at = out.len();
        let Some(site) = site else {
            out.push_str("source unknown");
            return;
        };
        if site.recorded_inlined {
            out.push_str("recorded inline | ");
        }
        if site.file.is_empty() || site.line == 0 {
            out.push_str("source unknown");
        } else {
            out.push_str(if site.source_file.is_some() {
                "observed "
            } else {
                "symbol metadata "
            });
            append_source_path(out, site.file);
            write!(out, ":{}", site.line).unwrap();
        }
    }
}

fn bar_name(name: &str) -> &str {
    // short() looks for delimiters over the entire input. Large names are
    // instead passed straight to Canvas::fit, which clips before scanning.
    if name.len() > LABEL_LIMIT {
        name
    } else {
        evp_chart::flame::short(name)
    }
}

fn unit_label(unit: Unit) -> &'static str {
    match unit {
        Unit::Time => "ns",
        Unit::Samples => "samples",
        Unit::Bytes => "bytes",
        Unit::Count => "count",
    }
}
const COLORS: [u32; 8] = [
    0xe9c46a, 0xf4a261, 0xe76f51, 0x92c8b5, 0x90b4ea, 0xd6a9e0, 0xe4bc89, 0xa6c4e6,
];
#[derive(Default)]
struct Depth {
    row: usize,
    fraction: f64,
    cancelled: bool,
}

impl Depth {
    // Accumulate logical rows, retaining fractional trackpad input until it
    // advances a row. Clamp at the edges so reversing has no dead distance.
    fn scroll(&mut self, s: &Scroll, rows: usize, axis: &mut Axis, width: f32) -> bool {
        match s.phase {
            ScrollPhase::MayBegin => return false,
            ScrollPhase::Began => {
                self.cancelled = false;
                self.fraction = 0.0;
                axis.show(axis.shown().clone());
            }
            ScrollPhase::None => self.cancelled = false,
            ScrollPhase::Cancelled => {
                self.cancelled = true;
                self.fraction = 0.0;
                axis.show(axis.shown().clone());
                return false;
            }
            ScrollPhase::MomentumBegan | ScrollPhase::Momentum | ScrollPhase::MomentumEnded
                if self.cancelled =>
            {
                return false;
            }
            _ => {}
        }
        let old_range = axis.shown().clone();
        if s.delta.0.is_finite() && s.delta.0 != 0.0 && width.is_finite() && width > 0.0 {
            // Host deltas describe content motion. Moving content right shows
            // earlier weights. A discrete horizontal line moves one band.
            let pixels = match s.unit {
                ScrollUnit::Pixels => f64::from(s.delta.0),
                ScrollUnit::Lines => f64::from(s.delta.0) * f64::from(BAND),
            };
            axis.move_by(0.0, 1.0, -pixels / f64::from(width));
        }
        let panned = *axis.shown() != old_range;
        if !s.delta.1.is_finite() {
            return panned;
        }
        let unit = match s.unit {
            ScrollUnit::Pixels => f64::from(BAND),
            ScrollUnit::Lines => 1.0,
        };
        let old = self.row;
        let max = rows.saturating_sub(1);
        let delta = self.fraction - f64::from(s.delta.1) / unit;
        let whole = delta.trunc();
        self.row = self.row.saturating_add_signed(whole as isize).min(max);
        self.fraction = delta - whole;
        if (self.row == 0 && self.fraction < 0.0) || (self.row == max && self.fraction > 0.0) {
            self.fraction = 0.0;
        }
        panned || old != self.row
    }
}

struct Viewer {
    profile: Arc<Profile>,
    wanted: TrackId,
    latest: Option<Latest<Scenes>>,
    error: Option<String>,
    axis: Axis,
    depth: Depth,
    selection: Option<Bar>,
    selection_detail: SelectionDetail,
    presentation: Option<Lane>,
    chronological: bool,
    chronology_track: TrackId,
    chronology: Option<chronology_view::View>,
    chronology_error: Option<String>,
    waker: Waker,
    chart: Id,
    drawn: Vec<Drawn>,
    hits: Vec<(Rect, Bar)>,
    fonts: Fonts,
    proof: bool,
    printed: bool,
}
impl Viewer {
    fn new(
        profile: Arc<Profile>,
        track: TrackId,
        projection: Option<Projection>,
        cx: &Context,
        proof: bool,
    ) -> Self {
        let waker = cx.waker.clone();
        let (latest, error) = match scenes(profile.clone(), Arc::new(move || waker.wake())) {
            Ok(mut work) => {
                work.ask(Scope::of([track]));
                (Some(work), None)
            }
            Err(error) => (None, Some(error.to_string())),
        };
        Self {
            presentation: projection.map(|p| Lane::new(p, Arc::clone(&profile), track)),
            chronological: false,
            chronology_track: track,
            chronology: None,
            chronology_error: None,
            waker: cx.waker.clone(),
            profile,
            wanted: track,
            latest,
            error,
            axis: Axis::new(0..1),
            depth: Depth::default(),
            selection: None,
            selection_detail: SelectionDetail::new(),
            chart: Id::new("flame"),
            drawn: Vec::new(),
            hits: Vec::new(),
            fonts: Fonts::new(cx.shaper.clone(), cx.atlas.clone()),
            proof,
            printed: false,
        }
    }
    fn update(&mut self) -> bool {
        let aggregate = self.update_aggregate();
        let chronology = self
            .chronology
            .as_mut()
            .is_some_and(chronology_view::View::update);
        aggregate || (self.chronological && chronology)
    }
    fn update_aggregate(&mut self) -> bool {
        let Some(work) = self.latest.as_mut() else {
            return false;
        };
        match work.update() {
            Some(Ok(())) => {
                self.axis = Axis::new(0..work.current().flame.total());
                self.depth = Depth::default();
                self.clear_selection();
                self.hits.clear();
                self.error = None;
                true
            }
            Some(Err(error)) => {
                self.error = Some(error.to_string());
                true
            }
            None => false,
        }
    }
    fn ensure_chronology(&mut self) {
        if self.chronology.is_none() && chronology::eligible(&self.profile, self.chronology_track) {
            match chronology_view::View::new(
                self.profile.clone(),
                self.waker.clone(),
                self.presentation.is_some(),
            ) {
                Ok(view) => {
                    self.chronology = Some(view);
                    self.chronology_error = None;
                }
                Err(error) => self.chronology_error = Some(format!("Chronology worker: {error}")),
            }
        }
    }
    fn toggle_chronology(&mut self) {
        if self.chronological {
            if let Some(view) = &mut self.chronology {
                view.stop();
            }
            self.chronological = false;
        } else {
            self.chronological = true;
            self.chronology_track = self.wanted;
            if let Some(lane) = &mut self.presentation {
                lane.cancel_brush();
            }
            if let Some(view) = &mut self.chronology {
                view.fit();
            }
            self.ensure_chronology();
        }
    }
    fn move_track(&mut self, right: bool) {
        let current = if self.chronological {
            self.chronology_track
        } else {
            self.wanted
        };
        let next = if right {
            current.index().saturating_add(1)
        } else {
            current.index().saturating_sub(1)
        };
        let Some(next) = self.profile.track_ids().nth(next) else {
            return;
        };
        if next == current {
            return;
        }
        if self.chronological {
            self.chronology_track = next;
            if let Some(view) = &mut self.chronology {
                view.stop();
                view.fit();
            }
            self.ensure_chronology();
            return;
        }
        self.wanted = next;
        if let Some(lane) = &mut self.presentation {
            lane.track(next);
        }
        if let Some(work) = &mut self.latest {
            work.replace(Scope::of([next]));
        }
    }
    fn select_draw(&mut self, action: DrawAction) {
        if matches!(action, DrawAction::Inspect) {
            if self.chronological {
                return;
            }
            if let Some(lane) = &mut self.presentation
                && let Some(focus) = lane.focus()
                && focus.track == self.wanted
            {
                lane.cancel_brush();
                self.chronological = true;
                self.chronology_track = focus.track;
                self.ensure_chronology();
                if let Some(view) = &mut self.chronology {
                    view.focus(focus);
                }
            }
            return;
        }
        let Some(lane) = &mut self.presentation else {
            return;
        };
        if let Some(scope) = lane.select(action, &self.profile, self.wanted)
            && let Some(work) = &mut self.latest
        {
            work.replace(scope);
        }
    }
    fn clear_selection(&mut self) {
        self.selection = None;
        self.selection_detail.clear();
    }

    fn select_bar(&mut self, bar: Bar) {
        let unit = self
            .latest
            .as_ref()
            .and_then(|w| w.current().scope.as_ref()?.tracks.first().copied())
            .map_or("", |t| unit_label(self.profile.track(t).unit()));
        self.selection_detail.set(&self.profile, bar, unit);
        self.selection = Some(bar);
        self.axis.show(bar.span());
    }
}
impl App for Viewer {
    fn build(&mut self, ui: &mut Ui) {
        self.update();
        let heading = ui.theme().heading;
        let caption = ui.theme().caption;
        let page = Style::column()
            .grow()
            .pad(12.0)
            .gap(6.0)
            .fill(ui.theme().background);
        ui.container(Id::new("page"), &page, |ui| {
            ui.label(
                Id::new("title"),
                if self.chronological {
                    "EV Profiler — Chronological spans (time)"
                } else {
                    "EV Profiler — Flame graph (weight, not time)"
                },
                &heading,
                false,
            );
            ui.container(Id::new("tools"), &Style::row().gap(6.0), |ui| {
                if ui.button(Id::new("prev"), "Previous track").clicked {
                    self.move_track(false);
                    ui.request_frame();
                }
                if ui.button(Id::new("next"), "Next track").clicked {
                    self.move_track(true);
                    ui.request_frame();
                }
                if ui.button(Id::new("fit"), "Fit").clicked {
                    if self.chronological {
                        if let Some(view) = &mut self.chronology {
                            view.fit();
                        }
                    } else {
                        self.axis.show(self.axis.full().clone());
                        self.depth = Depth::default();
                        self.clear_selection();
                    }
                    ui.request_frame();
                }
                if ui
                    .button(
                        Id::new("chronology-mode"),
                        if self.chronological {
                            "Aggregate"
                        } else {
                            "Chronology"
                        },
                    )
                    .clicked
                {
                    self.toggle_chronology();
                    ui.request_frame();
                }
                if self.chronological {
                    if chronology::eligible(&self.profile, self.chronology_track)
                        && let Some(view) = &mut self.chronology
                    {
                        for (id, label, inward) in [
                            ("chronology-zoom-in", "Zoom +", true),
                            ("chronology-zoom-out", "Zoom -", false),
                        ] {
                            if ui.button(Id::new(id), label).clicked {
                                view.zoom(inward);
                                ui.request_frame();
                            }
                        }
                    }
                    ui.label_truncated(
                        Id::new("chronology-track"),
                        &bounded_label(self.profile.track(self.chronology_track).name()),
                        &caption,
                    );
                } else if let Some(work) = &self.latest {
                    let scene = work.current();
                    let shown = scene.scope.as_ref().and_then(|s| s.tracks.first()).copied();
                    let unit = shown.map_or("", |t| unit_label(self.profile.track(t).unit()));
                    let shown = shown.map_or(Cow::Borrowed("none"), |t| {
                        bounded_label(self.profile.track(t).name())
                    });
                    let requested = bounded_label(self.profile.track(self.wanted).name());
                    let status = format!(
                        "Shown: {} | Requested: {} | {} {} | {}",
                        shown,
                        requested,
                        scene.flame.total(),
                        unit,
                        if work.busy() { "Computing…" } else { "Ready" }
                    );
                    ui.label_truncated(Id::new("track"), &status, &caption);
                }
            });
            if self.chronological {
                if !chronology::eligible(&self.profile, self.chronology_track) {
                    ui.label_truncated(
                        Id::new("chronology-unavailable"),
                        "Unavailable: this track has no explicit timed spans",
                        &caption,
                    );
                } else if let Some(error) = &self.chronology_error {
                    ui.label_truncated(Id::new("chronology-error"), error, &caption);
                } else {
                    ui.label_truncated(
                        Id::new("chronology-hint"),
                        "Click one occurrence; scroll for depth or pan horizontally",
                        &caption,
                    );
                }
                self.chart = ui
                    .reserve(
                        Id::new("chronology-chart"),
                        Role::Image,
                        Sizing::GROW,
                        Sizing::GROW,
                    )
                    .id();
                return;
            }
            let (logical, source) = if let Some(error) = &self.error {
                (error.as_str(), " ")
            } else if self.selection.is_some() {
                self.selection_detail.captions()
            } else {
                (
                    "Click a bar to zoom; scroll vertically for depth, horizontally to pan",
                    " ",
                )
            };
            ui.label_truncated(Id::new("detail"), logical, &caption);
            // reserve the source line even without a selection so clicks do
            // not move the chart. Middle truncation keeps the line number.
            ui.label_truncating(Id::new("detail-source"), source, &caption, Truncate::Middle);
            if let Some(lane) = &mut self.presentation
                && let Some(action) = lane.build(
                    ui,
                    self.profile.draws(),
                    self.latest
                        .as_ref()
                        .and_then(|w| w.current().scope.as_ref()),
                    self.latest.as_ref().is_some_and(Latest::busy),
                )
            {
                self.select_draw(action);
                ui.request_frame();
                if self.chronological {
                    // Next build supplies the chronology chart, not this
                    // aggregate layout and its old hit geometry.
                    self.chart = Id::new("pending-chronology-chart");
                    return;
                }
            }
            self.chart = ui
                .reserve(Id::new("flame"), Role::Image, Sizing::GROW, Sizing::GROW)
                .id();
        });
    }
    fn wake(&mut self) -> bool {
        self.update()
    }
    fn pre_input(&mut self, cx: &mut EventCx, target: Option<Id>, event: &Event) {
        if self.chronological {
            if target == Some(self.chart)
                && chronology::eligible(&self.profile, self.chronology_track)
                && let Some(view) = &mut self.chronology
                && let Some(area) = cx.geometry().rect(self.chart)
            {
                let changed = match event {
                    Event::Pointer(p)
                        if p.kind == PointerKind::Down && p.button == Some(Button::Left) =>
                    {
                        view.click(
                            cx,
                            area,
                            Point::new(p.position.0, p.position.1),
                            self.chronology_track,
                            &self.profile,
                        )
                    }
                    Event::Scroll(scroll) => view.pan(self.chronology_track, scroll, area.w),
                    _ => return,
                };
                cx.handled();
                if changed {
                    cx.request_frame();
                }
            }
            return;
        }
        // The app owns this gesture, including its release outside the
        // hit node. There is no additional pointer capture in the toolkit.
        if let Some(lane) = &mut self.presentation
            && lane.brushing()
        {
            match event {
                Event::Pointer(p)
                    if matches!(p.kind, PointerKind::Moved | PointerKind::Up)
                        && p.button == Some(Button::Left) =>
                {
                    let (changed, action) =
                        lane.brush_pointer(cx, self.wanted, p, p.kind == PointerKind::Up);
                    cx.handled();
                    if let Some(action) = action {
                        self.select_draw(action);
                    }
                    if changed {
                        cx.request_frame();
                    }
                    return;
                }
                Event::Key(k) if k.state == KeyState::Down && k.key == Key::Escape => {
                    lane.cancel_brush();
                    cx.handled();
                    cx.request_frame();
                    return;
                }
                // Focus loss, window leave, another button or camera
                // input cancels the gesture without changing its query.
                Event::Focus(false) | Event::Pointer(_) | Event::Scroll(_) | Event::Magnify(_) => {
                    lane.cancel_brush();
                    cx.request_frame();
                }
                _ => {}
            }
        }
        if let Some(lane) = &mut self.presentation
            && target == Some(lane.id())
        {
            let action = match event {
                Event::Pointer(p)
                    if p.kind == PointerKind::Down && p.button == Some(Button::Left) =>
                {
                    if p.modifiers == Modifiers::SHIFT {
                        if lane.begin_brush(cx, &self.profile, self.wanted, p) {
                            cx.focus(lane.id());
                            cx.request_frame();
                        }
                        None
                    } else {
                        cx.focus(lane.id());
                        lane.click(cx, self.profile.draws(), p.position.0, p.position.1)
                    }
                }
                Event::Key(k)
                    if k.state == KeyState::Down
                        && k.modifiers.is_empty()
                        && matches!(k.key, Key::Left | Key::Right) =>
                {
                    lane.advance(self.profile.draws(), k.key == Key::Right)
                }
                Event::Scroll(s) => {
                    let width = cx.geometry().rect(lane.id()).map_or(0.0, |r| r.w);
                    if lane.pan(s, width) {
                        cx.request_frame();
                    }
                    None
                }
                _ => return,
            };
            cx.handled();
            if let Some(action) = action {
                self.select_draw(action);
                cx.request_frame();
            }
            return;
        }
        if target != Some(self.chart) || self.latest.as_ref().is_some_and(Latest::busy) {
            return;
        }
        match event {
            Event::Pointer(p) if p.kind == PointerKind::Down && p.button == Some(Button::Left) => {
                let at = Point::new(p.position.0, p.position.1);
                if let Some(&(_, bar)) = self.hits.iter().find(|(r, _)| r.contains(at)) {
                    self.select_bar(bar);
                    cx.handled();
                    cx.request_frame();
                }
            }
            Event::Scroll(s) => {
                let n = self.latest.as_ref().map_or(0, |w| w.current().flame.rows());
                cx.handled();
                let width = cx.geometry().rect(self.chart).map_or(0.0, |rect| rect.w);
                if self.depth.scroll(s, n, &mut self.axis, width) {
                    cx.request_frame();
                }
            }
            _ => {}
        }
    }
    fn pointer_gesture_canceled(&mut self, cx: &mut EventCx) {
        if self.presentation.as_mut().is_some_and(Lane::cancel_brush) {
            cx.request_frame();
        }
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        self.fonts.begin_frame();
        if self.chronological {
            if chronology::eligible(&self.profile, self.chronology_track)
                && let Some(view) = &mut self.chronology
                && let Some(area) = cx.rect(self.chart)
            {
                view.paint(
                    cx,
                    &mut self.fonts,
                    area,
                    self.chronology_track,
                    &self.profile,
                    self.presentation.as_mut(),
                );
            }
            return;
        }
        self.hits.clear();
        if let Some(lane) = &mut self.presentation {
            lane.paint(cx, &mut self.fonts);
        }
        let Some(area) = cx.rect(self.chart) else {
            return;
        };
        let Some(work) = &self.latest else {
            return;
        };
        let scene = work.current();
        if scene.flame.total() == 0 || area.w <= 0.0 || area.h <= 0.0 {
            return;
        }
        let scale = cx.scale().0;
        let width = (area.w * scale).round() as u32;
        if width == 0 {
            return;
        }
        let mut canvas = Canvas::new(cx, &mut self.fonts, area);
        canvas.fill(area, 0x131820, 0.0);
        let rows = (area.h / BAND).floor() as usize;
        let end = self.depth.row.saturating_add(rows).min(scene.flame.rows());
        for row in self.depth.row..end {
            scene
                .flame
                .draw(row, self.axis.shown(), width, &mut self.drawn);
            let y = area.y + (row - self.depth.row) as f32 * BAND;
            for item in &self.drawn {
                let left = item.left as f32 / scale;
                let right = item.right as f32 / scale;
                let rect = Rect::new(
                    area.x + left,
                    y,
                    (right - left - 1.0 / scale).max(1.0 / scale),
                    BAND - 1.0,
                );
                let Some(frame) = self.profile.frame(item.bar.path) else {
                    continue;
                };
                let color = COLORS[frame.symbol.index() % COLORS.len()];
                let edge = (self
                    .selection
                    .is_some_and(|selected| selected.path == item.bar.path))
                .then_some((1.0, 0xffffff));
                canvas.bar(rect, color, edge);
                if rect.w >= 28.0 {
                    let name = &self.profile.symbol(frame.symbol).name;
                    canvas.fit(
                        rect.x + 4.0,
                        rect.y + 14.0,
                        rect.w - 8.0,
                        Face::Normal,
                        0x101820,
                        bar_name(name),
                    );
                }
                self.hits.push((rect, item.bar));
            }
        }
        if self.proof && !self.printed && !self.hits.is_empty() {
            self.printed = true;
            println!(
                "VIEWER scene ready: total={} rows={} visible_bars={} scale={scale}",
                scene.flame.total(),
                scene.flame.rows(),
                self.hits.len()
            );
        }
    }
}

fn launch() -> Result<(), String> {
    const USAGE: &str = "usage: ev-profiler-viewer FILE [--proof]";
    let mut args = std::env::args_os().skip(1);
    let file = args.next().ok_or(USAGE)?;
    if file == "--help" || file == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    let proof = match args.next() {
        None => false,
        Some(arg) if arg == "--proof" => true,
        Some(_) => return Err(USAGE.into()),
    };
    if args.next().is_some() {
        return Err(USAGE.into());
    }
    #[cfg(all(target_os = "linux", feature = "linux-preview"))]
    let close = close_signals::install().map_err(|error| format!("close signal setup: {error}"))?;
    let profile = Arc::new(
        evp_import::open(Path::new(&file), &evp_import::Options::default())
            .map_err(|error| error.to_string())?,
    );
    let projection = Projection::new(profile.draws());
    let track = evp_query::default_track(&profile, false).ok_or("recording has no tracks")?;
    let mut config = WindowConfig::default();
    config.options.title = "EV Profiler Viewer".into();
    config.options.size = (1000.0, 720.0);
    #[cfg(target_os = "macos")]
    {
        config.run(
            move |cx| Viewer::new(profile, track, projection, cx, proof),
            Context::system_theme,
        )
    }
    #[cfg(all(target_os = "linux", feature = "linux-preview"))]
    // SAFETY: this is the initial thread and owns the one SDL/X11 window.
    unsafe {
        let app = move |cx: &Context| Viewer::new(profile, track, projection, cx, proof);
        if let Some((_registration, reader)) = close {
            // The guard outlives SDL's event loop and its worker threads.
            config.run_with_close_source(app, Context::system_theme, reader)
        } else {
            config.run(app, Context::system_theme)
        }
    }
    #[cfg(not(any(
        target_os = "macos",
        all(target_os = "linux", feature = "linux-preview")
    )))]
    {
        let _ = (config, profile, track, projection, proof);
        Err("enable linux-preview on Linux".into())
    }
}
fn main() {
    if let Err(error) = launch() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(crate) fn script_viewer(
        profile: Arc<Profile>,
        track: TrackId,
    ) -> ev_ui::host::Script<ev_ui::Driver<Viewer, ev_ui::NullPresenter>> {
        use ev_draw::{
            arena::{Arena, HeapBlocks},
            atlas::Atlas,
            render::NullRenderer,
            text::{FixedShaper, ShapeCache, Shaper},
        };
        use ev_ui::{
            Driver, NullPresenter, Theme,
            host::{Appearance, Script, WindowOptions},
            surface::Pool,
        };
        Script::with_waker(|waker| {
            let heap = Arc::new(HeapBlocks::new());
            let arena = Arena::new(heap.clone(), 1 << 14);
            let atlas = Atlas::default();
            let shaper: Arc<dyn Shaper> = Arc::new(FixedShaper);
            let cx = Context {
                shaper: shaper.clone(),
                shapes: Arc::new(ShapeCache::new(0)),
                atlas: atlas.clone(),
                arena: arena.clone(),
                scale: 1.,
                waker,
                appearance: Appearance::Dark,
                pool: Arc::new(Pool::new(
                    1,
                    shaper.clone(),
                    atlas.clone(),
                    arena.clone(),
                    Arc::new(|| {}),
                )),
            };
            let projection = Projection::new(profile.draws());
            let viewer = Viewer::new(profile, track, projection, &cx, false);
            let renderer = NullRenderer::new(arena.clone(), heap, atlas.clone());
            let theme = Theme::dark(&*shaper);
            Driver::new(
                viewer,
                NullPresenter(renderer),
                shaper,
                atlas,
                arena,
                WindowOptions {
                    size: (1000., 720.),
                    ..WindowOptions::default()
                },
                theme,
            )
        })
    }

    #[test]
    fn brush_refuses_unpainted_window_resize_and_scale_change() {
        use ev_ui::host::Pointer;
        let profile = Arc::new(
            evp_import::decode_as(
                evp_import::Format::ChromeTrace,
                include_bytes!("../../crates/cli/tests/fixtures/presentation.json"),
                evp_import::Limits::default(),
            )
            .unwrap(),
        );
        let track = evp_query::default_track(&profile, false).unwrap();
        let mut script = script_viewer(profile, track);
        let window = script.windows()[0];
        for _ in 0..1000 {
            script.wake_pending();
            script.frame_now(window);
            if !script.handler().app().latest.as_ref().unwrap().busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!script.handler().app().latest.as_ref().unwrap().busy());
        let lane = script.handler().app().presentation.as_ref().unwrap().id();
        let rect = script.handler().geometry().rect(lane).unwrap();
        let start = (rect.x + rect.w * 0.25, rect.y + 10.);
        let end = (rect.x + rect.w * 0.55, rect.y + 10.);
        let pointer = |kind, position| {
            Event::Pointer(
                Pointer::new(kind, position)
                    .with_button(Button::Left)
                    .with_clicks(1)
                    .with_modifiers(Modifiers::SHIFT),
            )
        };
        for (size, scale) in [((900., 720.), 1.), ((1000., 720.), 2.)] {
            script.send(window, pointer(PointerKind::Down, start));
            assert!(
                script
                    .handler()
                    .app()
                    .presentation
                    .as_ref()
                    .unwrap()
                    .brushing()
            );
            script.send(window, pointer(PointerKind::Moved, end));
            assert!(!script.handler().app().latest.as_ref().unwrap().busy());
            let frames = script.frames_delivered(window);
            script.send(window, Event::Resized { size, scale });
            assert_eq!(script.frames_delivered(window), frames);
            script.send(window, pointer(PointerKind::Up, end));
            assert!(
                !script
                    .handler()
                    .app()
                    .presentation
                    .as_ref()
                    .unwrap()
                    .brushing()
            );
            assert!(
                !script.handler().app().latest.as_ref().unwrap().busy(),
                "unpainted resize committed stale query"
            );
            script.send(window, pointer(PointerKind::Down, start));
            assert!(
                !script
                    .handler()
                    .app()
                    .presentation
                    .as_ref()
                    .unwrap()
                    .brushing(),
                "unpainted resize began stale brush"
            );
            script.send(window, pointer(PointerKind::Up, end));
            script.send(
                window,
                Event::Resized {
                    size: (1000., 720.),
                    scale: 1.,
                },
            );
            script.frame_now(window);
        }
        script.send(window, pointer(PointerKind::Down, start));
        script.send(window, pointer(PointerKind::Moved, end));
        assert!(!script.handler().app().latest.as_ref().unwrap().busy());
        script.send(window, pointer(PointerKind::Up, end));
        assert!(
            script.handler().app().latest.as_ref().unwrap().busy(),
            "valid release must request range"
        );
    }

    #[test]
    fn selected_physical_bar_details_survive_frames_and_reset() {
        use ev_draw::text::{FixedShaper, StyleRun, shape};
        use ev_ui::host::Pointer;
        use evp_model::{Builder, Kind, PathId, SymbolRef, TrackSpec};
        type Rig = ev_ui::host::Script<ev_ui::Driver<Viewer, ev_ui::NullPresenter>>;
        let mut b = Builder::new("source evidence");
        let first = b
            .track(TrackSpec::new("first", Kind::Aggregate, Unit::Samples))
            .unwrap();
        let second = b
            .track(TrackSpec::new("second", Kind::Aggregate, Unit::Bytes))
            .unwrap();
        let work = b
            .symbol(SymbolRef::new("work").file("definition.rs", 7))
            .unwrap();
        let other = b.symbol(SymbolRef::new("other")).unwrap();
        let prefix = "/shared-directory".repeat(90);
        let one = b
            .push_site(PathId::ROOT, work, &format!("{prefix}/one.rs"), 3)
            .unwrap();
        let inline = b
            .frame_id_with_inline(work, &format!("{prefix}/two.rs"), 3, true)
            .unwrap();
        let two = b.push_frame(PathId::ROOT, inline).unwrap();
        let fallback = b.push(PathId::ROOT, work).unwrap();
        let missing = b.push(PathId::ROOT, other).unwrap();
        for (path, weight) in [(one, 8), (two, 4), (fallback, 2), (missing, 1)] {
            b.add(first, weight, path).unwrap();
        }
        b.add(second, 5, one).unwrap();
        let mut rig = script_viewer(Arc::new(b.finish().unwrap()), first);
        let window = rig.windows()[0];
        rig.send(
            window,
            Event::Resized {
                size: (800., 720.),
                scale: 1.,
            },
        );
        let settle = |rig: &mut Rig| {
            // Same bounded ready wait as the existing brush exercise.
            for _ in 0..1000 {
                rig.wake_pending();
                rig.frame_now(window);
                if !rig.handler().app().latest.as_ref().unwrap().busy() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(!rig.handler().app().latest.as_ref().unwrap().busy());
        };
        let click = |rig: &mut Rig, at| {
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
            rig.frame_now(window);
        };
        let button = |rig: &mut Rig, label: &str| {
            let g = rig.handler().geometry();
            let rect = (0..g.len())
                .filter_map(|i| g.node(i))
                .find(|n| n.label() == label && n.role() == Role::Button)
                .unwrap_or_else(|| panic!("missing button {label}"))
                .rect();
            click(rig, (rect.x + rect.w / 2., rect.y + rect.h / 2.));
        };
        settle(&mut rig);
        let ptr = rig.handler().app().selection_detail.text.as_ptr();
        let capacity = rig.handler().app().selection_detail.text.capacity();
        let chart = rig.handler().app().chart;
        let chart_rect = rig.handler().geometry().rect(chart).unwrap();
        let caption = ev_ui::Theme::dark(&FixedShaper).caption;
        for (path, logical, prefix, suffix) in [
            (one, "8 samples | work", "observed ...", "one.rs:3"),
            (
                two,
                "4 samples | work",
                "recorded inline | observed ...",
                "two.rs:3",
            ),
            (
                fallback,
                "2 samples | work",
                "symbol metadata ",
                "definition.rs:7",
            ),
            (
                missing,
                "1 samples | other",
                "source unknown",
                "source unknown",
            ),
        ] {
            let &(rect, _) = rig
                .handler()
                .app()
                .hits
                .iter()
                .find(|(_, bar)| bar.path == path)
                .unwrap();
            click(&mut rig, (rect.x + rect.w / 2., rect.y + rect.h / 2.));
            assert_eq!(rig.handler().app().selection.unwrap().path, path);
            let g = rig.handler().geometry();
            let nodes = || (0..g.len()).filter_map(|i| g.node(i));
            let source = nodes()
                .find(|n| n.label().starts_with(prefix) && n.label().ends_with(suffix))
                .unwrap_or_else(|| panic!("missing source caption for {logical} at {suffix}"));
            let logical = nodes()
                .find(|n| n.label() == logical)
                .unwrap_or_else(|| panic!("missing logical caption: {logical}"));
            // Geometry's label is the untruncated accessibility text. Compare
            // its shaped width to the layout to also check that it fits.
            for node in [source, logical] {
                let text = node.label();
                let shaped = shape(
                    &FixedShaper,
                    text,
                    &[StyleRun {
                        len: u32::try_from(text.len()).unwrap(),
                        style: caption,
                    }],
                );
                // Committed geometry snaps both edges to device pixels.
                assert!(
                    shaped.width() <= node.rect().w + 1.0 && shaped.width() < chart_rect.w,
                    "caption clips at 800 px: {text}"
                );
            }
            assert_eq!(g.rect(chart).unwrap(), chart_rect);
            let detail = rig.handler().app().selection_detail.text.clone();
            for _ in 0..10 {
                assert!(rig.resize(window, (800., 720.), 1.));
                let cached = &rig.handler().app().selection_detail.text;
                assert_eq!(*cached, detail);
                assert_eq!(cached.as_ptr(), ptr);
                assert_eq!(cached.capacity(), capacity);
            }
            button(&mut rig, "Fit");
            assert!(rig.handler().app().selection.is_none());
            assert_eq!(rig.handler().app().selection_detail.captions(), ("", ""));
            assert_eq!(rig.handler().geometry().rect(chart).unwrap(), chart_rect);
        }
        let &(rect, _) = rig
            .handler()
            .app()
            .hits
            .iter()
            .find(|(_, bar)| bar.path == one)
            .unwrap();
        click(&mut rig, (rect.x + rect.w / 2., rect.y + rect.h / 2.));
        // Move content left by half the chart width, toward larger weights.
        let zoomed = rig.handler().app().axis.shown().clone();
        let detail = rig.handler().app().selection_detail.text.clone();
        rig.send(
            window,
            Event::Scroll(
                Scroll::new((-chart_rect.w / 2., 0.), ScrollUnit::Pixels).with_position((
                    chart_rect.x + chart_rect.w / 2.,
                    chart_rect.y + chart_rect.h / 2.,
                )),
            ),
        );
        let panned = rig.handler().app().axis.shown();
        assert!(panned.start > zoomed.start, "pan did not move the axis");
        assert_eq!(panned.end - panned.start, zoomed.end - zoomed.start);
        rig.frame_now(window);
        let app = rig.handler().app();
        assert_eq!(app.selection.unwrap().path, one);
        assert_eq!(app.selection_detail.text, detail);
        assert_eq!(app.selection_detail.text.as_ptr(), ptr);
        assert_eq!(app.selection_detail.text.capacity(), capacity);
        button(&mut rig, "Next track");
        settle(&mut rig);
        assert_eq!(rig.handler().app().wanted, second);
        assert!(rig.handler().app().selection.is_none());
        assert_eq!(rig.handler().app().selection_detail.captions(), ("", ""));
        let &(rect, _) = rig
            .handler()
            .app()
            .hits
            .iter()
            .find(|(_, bar)| bar.path == one)
            .unwrap();
        click(&mut rig, (rect.x + rect.w / 2., rect.y + rect.h / 2.));
        let detail = &rig.handler().app().selection_detail;
        let (logical, source) = detail.captions();
        assert_eq!(logical, "5 bytes | work");
        assert!(source.starts_with("observed ..."));
        assert!(source.ends_with("one.rs:3"));
        assert_eq!(detail.text.as_ptr(), ptr);
        assert_eq!(detail.text.capacity(), capacity);
    }

    #[test]
    fn source_caption_keeps_distinguishing_directory_suffix() {
        let prefix = format!("/checkout/{}", "x".repeat(50));
        let shorten = |branch: &str| {
            let mut out = String::new();
            append_source_path(&mut out, &format!("{prefix}-{branch}/src/work.rs"));
            assert!(out.len() <= SOURCE_PATH_LIMIT);
            out
        };
        assert!(shorten("one").ends_with("-one/src/work.rs"));
        assert!(shorten("two").ends_with("-two/src/work.rs"));
    }

    #[test]
    fn detail_labels_are_bounded_sanitized_and_utf8_safe() {
        let mut out = String::with_capacity(DETAIL_CAPACITY);
        let ptr = out.as_ptr();
        let raw = format!(
            "{}\n\t調{}",
            "a".repeat(LABEL_LIMIT - 8),
            "b".repeat(10_000)
        );
        append_detail_label(&mut out, &raw);
        assert!(out.len() <= LABEL_LIMIT);
        assert!(out.ends_with("??調..."));
        assert!(!out.chars().any(char::is_control));
        assert_eq!(out.as_ptr(), ptr);
        out.clear();
        append_detail_label(&mut out, "short\nlabel");
        assert_eq!(out, "short?label");
        assert_eq!(out.as_ptr(), ptr);
        out.clear();
        let tail = format!("{}\n調.rs", "x".repeat(SOURCE_PATH_LIMIT - 12));
        let path = format!("{}調{tail}", "a".repeat(10_000));
        append_source_path(&mut out, &path);
        assert_eq!(out, format!("...{}", tail.replace('\n', "?")));
        assert!(out.len() <= SOURCE_PATH_LIMIT);
        assert_eq!(out.as_ptr(), ptr);

        use evp_model::{Builder, Kind, PathId, SymbolRef, TrackSpec};
        let mut b = Builder::new("bounded selection");
        let track = b
            .track(TrackSpec::new("test", Kind::Aggregate, Unit::Count))
            .unwrap();
        let unknown = b.symbol(SymbolRef::new("inline source-less")).unwrap();
        let f = b.frame_id_with_inline(unknown, "", 0, true).unwrap();
        let unknown = b.push_frame(PathId::ROOT, f).unwrap();
        let long = b.symbol(SymbolRef::new(&"a".repeat(2048))).unwrap();
        let f = b
            .frame_id_with_inline(long, &"b".repeat(2048), u32::MAX, true)
            .unwrap();
        let long = b.push_frame(PathId::ROOT, f).unwrap();
        b.add(track, 1, unknown).unwrap();
        b.add(track, 1, long).unwrap();
        let profile = b.finish().unwrap();
        let mut detail = SelectionDetail::new();
        let ptr = detail.text.as_ptr();
        detail.set(
            &profile,
            Bar {
                path: unknown,
                offset: 0,
                total: 1,
            },
            "count",
        );
        assert_eq!(
            detail.captions(),
            (
                "1 count | inline source-less",
                "recorded inline | source unknown"
            )
        );
        detail.set(
            &profile,
            Bar {
                path: long,
                offset: 0,
                total: u64::MAX,
            },
            "count",
        );
        let (logical, source) = detail.captions();
        assert!(logical.starts_with("18446744073709551615 count | "));
        assert!(logical.ends_with("..."));
        assert!(source.starts_with("recorded inline | observed ..."));
        assert!(source.ends_with(":4294967295"));
        assert!(detail.text.len() <= DETAIL_CAPACITY);
        assert_eq!(detail.text.as_ptr(), ptr);
        assert_eq!(detail.text.capacity(), DETAIL_CAPACITY);
    }

    #[test]
    fn external_names_are_bounded_before_paint() {
        assert!(matches!(bounded_label("crate::function"), Cow::Borrowed(_)));
        assert_eq!(bar_name("crate::function"), "function");
        let name = format!("{}調::tail", "a".repeat(LABEL_LIMIT - 4));
        let label = bounded_label(&name);
        assert!(label.len() <= LABEL_LIMIT);
        assert!(label.ends_with("..."));
        assert_eq!(
            label.as_ref(),
            format!("{}...", "a".repeat(LABEL_LIMIT - 4))
        );
        // A name with an enormous suffix isn't repeatedly traversed to find
        // delimiters; the canvas will read only the bounded prefix.
        let long = format!("crate::{}::tail", "調".repeat(22_000));
        for _ in 0..1024 {
            let bar = bar_name(&long);
            assert_eq!(bar.as_ptr(), long.as_ptr());
            assert_eq!(bar.len(), long.len());
        }
    }

    #[test]
    fn fractional_scroll_moves_only_after_a_full_row() {
        let mut depth = Depth::default();
        let mut axis = Axis::new(0..1);
        let wheel = |delta, unit, phase| Scroll::new((0.0, delta), unit).with_phase(phase);
        use ScrollPhase::*;
        use ScrollUnit::*;
        assert!(!depth.scroll(&wheel(-11.0, Pixels, MayBegin), 4, &mut axis, 100.0));
        assert!(!depth.scroll(&wheel(-5.5, Pixels, Began), 4, &mut axis, 100.0));
        assert!(!depth.scroll(&wheel(-5.5, Pixels, Changed), 4, &mut axis, 100.0));
        assert!(!depth.scroll(&wheel(-5.5, Pixels, Ended), 4, &mut axis, 100.0));
        assert!(depth.scroll(&wheel(-5.5, Pixels, MomentumBegan), 4, &mut axis, 100.0));
        assert_eq!(depth.row, 1);
        assert!(!depth.scroll(&wheel(-11.0, Pixels, Momentum), 4, &mut axis, 100.0));
        assert!(!depth.scroll(&wheel(-11.0, Pixels, Cancelled), 4, &mut axis, 100.0));
        assert!(!depth.scroll(&wheel(-22.0, Pixels, Momentum), 4, &mut axis, 100.0));
        assert!(!depth.scroll(&wheel(f32::NAN, Pixels, Began), 4, &mut axis, 100.0));
        assert!(!depth.scroll(&wheel(f32::INFINITY, Lines, None), 4, &mut axis, 100.0));
        assert!(!depth.scroll(&wheel(-0.5, Lines, None), 4, &mut axis, 100.0));
        assert!(depth.scroll(&wheel(-0.5, Lines, None), 4, &mut axis, 100.0));
        assert_eq!(depth.row, 2);
        assert!(depth.scroll(&wheel(-f32::MAX, Lines, None), 4, &mut axis, 100.0));
        assert_eq!(depth.row, 3);
        assert!(!depth.scroll(&wheel(-0.5, Lines, None), 4, &mut axis, 100.0));
        assert!(depth.scroll(&wheel(1.0, Lines, None), 4, &mut axis, 100.0));
        assert_eq!(depth.row, 2);
        assert!(depth.scroll(&wheel(f32::MAX, Pixels, None), 4, &mut axis, 100.0));
        assert_eq!(depth.row, 0);
        assert!(!depth.scroll(&wheel(0.75, Lines, None), 4, &mut axis, 100.0));
        assert!(depth.scroll(&wheel(-1.0, Lines, None), 4, &mut axis, 100.0));
        assert_eq!(depth.row, 1);
    }

    #[test]
    fn horizontal_pan_preserves_width_and_vertical_depth() {
        let mut depth = Depth::default();
        let mut axis = Axis::new(0..100);
        axis.show(20..40);
        use ScrollPhase::*;
        use ScrollUnit::*;
        let wheel = |x, y, unit, phase| Scroll::new((x, y), unit).with_phase(phase);
        let mut scroll = |axis: &mut Axis, x, y, unit, phase| {
            depth.scroll(&wheel(x, y, unit, phase), 4, axis, 100.0)
        };
        // Five one-pixel steps add up to exactly one weight unit.
        for phase in [MayBegin, Began, Changed] {
            assert!(!scroll(&mut axis, -1.0, 0.0, Pixels, phase));
        }
        assert!(scroll(&mut axis, -1.0, 0.0, Pixels, Changed));
        assert!(!scroll(&mut axis, -1.0, 0.0, Pixels, Ended));
        assert!(!scroll(&mut axis, -1.0, 0.0, Pixels, MomentumBegan));
        assert_eq!(*axis.shown(), 21..41);
        assert!(!scroll(&mut axis, -1.25, 0.0, Pixels, Cancelled));
        assert!(!scroll(&mut axis, -100.0, 0.0, Pixels, Momentum));
        assert_eq!(*axis.shown(), 21..41);
        // Fractional wheels and diagonal input use both independent axes.
        assert!(scroll(&mut axis, -0.5, -1.0, Lines, None));
        assert_eq!(*axis.shown(), 23..43);
        assert!(scroll(&mut axis, 0.5, 1.0, Lines, None));
        assert_eq!(*axis.shown(), 21..41);
        assert_eq!(depth.row, 0);
        assert!(!depth.scroll(
            &wheel(f32::NAN, f32::INFINITY, Lines, None),
            4,
            &mut axis,
            100.0
        ));
        assert!(!depth.scroll(&wheel(100.0, 0.0, Pixels, None), 4, &mut axis, 0.0));
        assert!(depth.scroll(&wheel(-f32::MAX, 0.0, Lines, None), 4, &mut axis, 100.0));
        assert_eq!(*axis.shown(), 80..100);
        // Outward subunit gestures at the edge do not accumulate dead distance.
        for _ in 0..10 {
            assert!(!depth.scroll(&wheel(-1.0, 0.0, Pixels, None), 4, &mut axis, 100.0));
        }
        assert!(depth.scroll(&wheel(2.5, 0.0, Pixels, None), 4, &mut axis, 100.0));
        assert_eq!(*axis.shown(), 79..99);
        axis.show(axis.full().clone());
        assert!(!depth.scroll(&wheel(-100.0, 0.0, Pixels, None), 4, &mut axis, 100.0));
        assert_eq!(*axis.shown(), 0..100);
    }

    #[test]
    fn fixture_uses_shared_import_and_scene_worker() {
        let profile = Arc::new(
            evp_import::decode(
                "example.folded",
                include_bytes!("../example.folded"),
                &evp_import::Options::default(),
            )
            .unwrap(),
        );
        let track = evp_query::default_track(&profile, false).unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        let mut worker = scenes(
            profile,
            Arc::new(move || {
                let _ = send.send(());
            }),
        )
        .unwrap();
        worker.ask(Scope::of([track]));
        recv.recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(matches!(worker.update(), Some(Ok(()))));
        let scene = worker.current();
        assert_eq!(scene.costs.total(), 108);
        assert_eq!(scene.flame.total(), 108);
        assert_eq!(scene.flame.rows(), 4);
        let mut drawn = Vec::new();
        let count: usize = (0..scene.flame.rows())
            .map(|row| {
                scene.flame.draw(row, &(0..108), 1000, &mut drawn);
                drawn.len()
            })
            .sum();
        assert_eq!(count, 6);
    }
}
