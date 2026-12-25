//! Opt-in multi-window frame markers. The metadata is a single upfront M
//! event, on the same UI thread as every dispatch, never inferred from names.
use super::{Event, Field, Json, ValueKind, presentation};
use evp_model::{BuildError, FrameWork, Limit, MultiPresentation, WindowPresentation};

type Key = (i64, i64);
const META: &str = "ev_ui.multi_window";
const FRAME: &str = "ev_ui.multi_frame";
const START: &str = "ev_ui.multi_capture";

#[derive(Default)]
pub(super) struct Table {
    capture: Option<Box<MultiPresentation>>,
    expected: [u64; 4],
    thread: Option<Key>,
    anchor: bool,
    invalid: bool,
    sequence: u64,
    last_dispatch: Option<i64>,
}

fn read_window(json: &mut Json<'_>) -> Option<(WindowPresentation, u64)> {
    let mut seen = 0_u8;
    let (mut window_id, mut draws, mut overflow, mut evicted, mut incomplete) = (0, 0, 0, 0, false);
    json.object().ok()?;
    while let Some(key) = json.key().ok()? {
        let bit = match &*key {
            "window_id" => {
                window_id = json.number().ok()?.parse().ok()?;
                1
            }
            "draws" => {
                draws = json.number().ok()?.parse().ok()?;
                2
            }
            "overflow" => {
                overflow = json.number().ok()?.parse().ok()?;
                4
            }
            "evicted" => {
                evicted = json.number().ok()?.parse().ok()?;
                8
            }
            "incomplete" => {
                incomplete = json.boolean().ok()?;
                16
            }
            _ => {
                json.skip().ok()?;
                0
            }
        };
        if seen & bit != 0 {
            return None;
        }
        seen |= bit;
    }
    (seen == 31).then_some((
        WindowPresentation {
            window_id,
            overflow,
            evicted,
            incomplete,
            draws: Vec::new(),
            work: Vec::new(),
        },
        draws,
    ))
}

fn metadata(event: &Event<'_>) -> Option<(MultiPresentation, [u64; 4])> {
    let mut json = event.args.clone()?;
    if json.peek().ok()? != ValueKind::Object {
        return None;
    }
    let (mut seen, mut origin_ns, mut incomplete) = (0_u8, 0_u64, false);
    let mut windows = Vec::new();
    let mut expected = [0; 4];
    json.object().ok()?;
    while let Some(key) = json.key().ok()? {
        let bit = match &*key {
            "version" => {
                if json.number().ok()? != "1" {
                    return None;
                }
                1
            }
            "clock" => {
                if json.string().ok()? != "shared_monotonic" {
                    return None;
                }
                2
            }
            "origin_ns" => {
                origin_ns = json.number().ok()?.parse().ok()?;
                4
            }
            "incomplete" => {
                incomplete = json.boolean().ok()?;
                8
            }
            "windows" => {
                json.array().ok()?;
                while json.element().ok()? {
                    if windows.len() == expected.len() {
                        return None;
                    }
                    let (w, count) = read_window(&mut json)?;
                    if windows
                        .iter()
                        .any(|old: &WindowPresentation| old.window_id == w.window_id)
                    {
                        return None;
                    }
                    expected[windows.len()] = count;
                    windows.push(w);
                }
                if windows.len() < 2 {
                    return None;
                }
                16
            }
            _ => {
                json.skip().ok()?;
                0
            }
        };
        if seen & bit != 0 {
            return None;
        }
        seen |= bit;
    }
    (seen == 31).then_some((
        MultiPresentation {
            origin_ns,
            incomplete,
            windows,
        },
        expected,
    ))
}

impl Table {
    pub(super) fn relevant(name: &str) -> bool {
        matches!(name, META | FRAME | START)
    }
    pub(super) fn present(&self) -> bool {
        self.invalid || self.capture.is_some() || self.anchor || self.sequence != 0
    }
    pub(super) fn reject(&mut self) {
        self.invalid = true;
        self.capture = None;
    }

    pub(super) fn event(
        &mut self,
        event: &Event<'_>,
        ph: char,
        name: &str,
        max: usize,
    ) -> Result<(), BuildError> {
        if self.invalid {
            return Ok(());
        }
        // Explicit IDs: missing pid/tid cannot silently become zero.
        let (Field::Is(pid), Field::Is(tid)) = (&event.pid, &event.tid) else {
            self.reject();
            return Ok(());
        };
        let key = (*pid, *tid);
        match (name, ph) {
            (META, 'M') if !self.present() => {
                let Some((capture, expected)) = metadata(event) else {
                    self.reject();
                    return Ok(());
                };
                self.thread = Some(key);
                self.capture = Some(Box::new(capture));
                self.expected = expected;
            }
            (START, 'i' | 'I')
                if Some(key) == self.thread
                    && !self.anchor
                    && event.timestamp().ok() == Some(0) =>
            {
                self.anchor = true;
            }
            (FRAME, 'i' | 'I') if Some(key) == self.thread && self.anchor => {
                let Some(parsed) = event
                    .timestamp()
                    .ok()
                    .and_then(|at| presentation::row(event, at, true))
                else {
                    self.reject();
                    return Ok(());
                };
                let Some(capture) = &mut self.capture else {
                    self.reject();
                    return Ok(());
                };
                let Some(index) = capture
                    .windows
                    .iter()
                    .position(|w| w.window_id == parsed.window)
                else {
                    self.reject();
                    return Ok(());
                };
                let d = parsed.draw;
                let work = parsed.build_begin;
                if self.sequence.checked_add(1) != Some(parsed.sequence)
                    || (!capture.incomplete
                        && (self.last_dispatch.is_some_and(|last| last > d.dispatch)
                            || (self.sequence == 0 && d.dispatch != 0)))
                    || (d.skipped && d.serial.is_some())
                    || (d.dropped && (d.serial.is_none() || d.skipped))
                    || d.serial == Some(0)
                    || d.presented.is_some_and(|at| {
                        at < d.dispatch || d.serial.is_none() || d.skipped || d.dropped
                    })
                    || work
                        .zip(d.render_end)
                        .is_some_and(|(begin, end)| begin < d.dispatch || end <= begin)
                    || d.serial.is_some_and(|serial| {
                        capture.windows[index]
                            .draws
                            .iter()
                            .rev()
                            .find_map(|draw| draw.serial)
                            .is_some_and(|prior| prior >= serial)
                    })
                    || capture.windows[index].draws.len() as u64 >= self.expected[index]
                {
                    self.reject();
                    return Ok(());
                }
                if self.sequence >= max as u64 {
                    return Err(BuildError::Limit {
                        limit: Limit::Records,
                        max: max.try_into().unwrap_or(u64::MAX),
                    });
                }
                self.sequence = parsed.sequence;
                // Incomplete nested captures may be written in completion order;
                // preserve their earliest dispatch to verify the shared origin.
                self.last_dispatch = Some(if capture.incomplete {
                    self.last_dispatch
                        .map_or(d.dispatch, |first| first.min(d.dispatch))
                } else {
                    d.dispatch
                });
                capture.windows[index].draws.push(d);
                capture.windows[index].work.push(FrameWork {
                    sequence: parsed.sequence,
                    build_begin: work,
                });
            }
            _ => self.reject(),
        }
        Ok(())
    }

    pub(super) fn finish(
        self,
        cut: bool,
        legacy: bool,
    ) -> (Option<Box<MultiPresentation>>, Option<String>) {
        if !self.present() {
            return (None, None);
        }
        if !self.invalid
            && !cut
            && !legacy
            && self.anchor
            && let Some(capture) = self.capture
            && ((self.sequence != 0 && (!capture.incomplete || self.last_dispatch == Some(0)))
                || (self.sequence == 0 && capture.origin_ns == 0))
            && capture
                .windows
                .iter()
                .zip(self.expected)
                .all(|(w, n)| w.draws.len() as u64 == n)
        {
            return (Some(capture), None);
        }
        (None, Some("Skipped the multi-window presentation table: missing, mixed, incomplete, or inconsistent capture metadata/markers".into()))
    }
}
