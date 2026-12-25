//! The optional Ev UI dispatch arguments inside the ordinary Chrome decoder.
//! No rows or extra JSON parsing for traces without dispatch markers.

use super::{Event, Field, Json, ValueKind};
use evp_model::Draw;

type Key = (i64, i64);

#[derive(Default)]
pub(super) struct Table {
    rows: Vec<Draw>,
    thread: Option<Key>,
    source: Option<(u64, u64)>,
    bare: usize,
    valid: bool,
}

fn number<T: std::str::FromStr>(json: &mut Json<'_>) -> Option<T> {
    json.number().ok()?.parse().ok()
}

fn nullable<T>(
    json: &mut Json<'_>,
    read: impl FnOnce(&mut Json<'_>) -> Option<T>,
) -> Result<Option<T>, ()> {
    if json.null().map_err(|_| ())? {
        Ok(None)
    } else {
        read(json).map(Some).ok_or(())
    }
}

fn cause_present(args: &mut Json<'_>, multi: bool) -> Option<bool> {
    if multi {
        Some(
            nullable(args, |a| Some(!a.string().ok()?.is_empty()))
                .ok()?
                .unwrap_or(false),
        )
    } else {
        let present = args.peek().ok()? != ValueKind::Null;
        args.skip().ok()?;
        Some(present)
    }
}

/// The writer's required fields are strict integers and booleans. An older
/// writer need not supply repeats/cause/next; a complete row can lack feedback.
pub(super) struct Parsed {
    pub draw: Draw,
    pub window: u64,
    pub sequence: u64,
    pub build_begin: Option<i64>,
}

#[derive(Default)]
struct MultiFields {
    window: u64,
    sequence: u64,
    build_begin: Option<i64>,
    render_end: Option<i64>,
}

impl MultiFields {
    fn read(&mut self, key: &str, args: &mut Json<'_>) -> Option<u16> {
        Some(match key {
            "window_id" => {
                self.window = number(args)?;
                512
            }
            "frame_seq" => {
                self.sequence = number(args)?;
                1024
            }
            "build_begin_ns" => {
                self.build_begin = nullable(args, number).ok()?;
                2048
            }
            "render_end_ns" => {
                self.render_end = nullable(args, number).ok()?;
                4096
            }
            "kind" => {
                if !matches!(&*args.string().ok()?, "Clock" | "Immediate" | "Resize") {
                    return None;
                }
                8192
            }
            _ => {
                args.skip().ok()?;
                0
            }
        })
    }
}

pub(super) fn row(event: &Event<'_>, dispatch: u64, multi: bool) -> Option<Parsed> {
    let mut args = event.args.clone()?;
    if args.peek().ok()? != ValueKind::Object {
        return None;
    }
    args.object().ok()?;
    let mut target = None;
    let mut interval = None;
    let mut serial = None;
    let mut presented = None;
    let mut skipped = None;
    let mut dropped = None;
    let mut repeats = None;
    let mut cause = false;
    let mut next = false;
    let mut seen = 0_u16;
    let mut fields = MultiFields::default();
    while let Some(key) = args.key().ok()? {
        let bit = match &*key {
            "target_ns" => {
                target = Some(number(&mut args)?);
                1
            }
            "interval_ns" => {
                interval = Some(number(&mut args)?);
                2
            }
            "serial" => {
                serial = nullable(&mut args, number).ok()?;
                4
            }
            "presented_ns" => {
                presented = nullable(&mut args, number).ok()?;
                8
            }
            "skipped" => {
                skipped = Some(args.boolean().ok()?);
                16
            }
            "dropped" => {
                dropped = Some(args.boolean().ok()?);
                32
            }
            "repeats" => {
                repeats = nullable(&mut args, |a| a.boolean().ok()).ok()?;
                64
            }
            "cause" => {
                cause = cause_present(&mut args, multi)?;
                128
            }
            "next" => {
                next = cause_present(&mut args, multi)?;
                256
            }
            _ if multi => fields.read(&key, &mut args)?,
            _ => {
                args.skip().ok()?;
                0
            }
        };
        // A duplicate known argument makes the diagnostic ambiguous, even
        // though the ordinary event decoder uses last-member-wins.
        if seen & bit != 0 {
            return None;
        }
        seen |= bit;
    }
    if multi
        && (seen & 0x3fff != 0x3fff || fields.build_begin.is_some() != fields.render_end.is_some())
    {
        return None;
    }
    Some(Parsed {
        window: fields.window,
        sequence: fields.sequence,
        build_begin: fields.build_begin,
        draw: Draw {
            dispatch: i64::try_from(dispatch).ok()?,
            target: target?,
            interval: interval?,
            serial,
            presented,
            render_end: fields.render_end,
            skipped: skipped?,
            repeats,
            dropped: dropped?,
            // Multi markers explicitly carry a nullable next request. A
            // non-null request is known true even without a cause. A valid
            // work hull proves frame_finished ran, so null then means false;
            // without a hull null may instead mean the finish was missing.
            next: if multi {
                (next || fields.build_begin.is_some()).then_some(next)
            } else {
                cause.then_some(next)
            },
        },
    })
}

fn explicit_source(event: &Event<'_>) -> Option<(u64, u64)> {
    let (Field::Is(pid), Field::Is(tid)) = (&event.pid, &event.tid) else {
        return None;
    };
    let (pid, tid) = (u64::try_from(*pid).ok()?, u64::try_from(*tid).ok()?);
    // The general Chrome decoder maps missing IDs to zero. Even an
    // explicitly written zero can therefore alias unrelated timed rows;
    // retain feedback but do not claim an unambiguous source track.
    (pid != 0 && tid != 0).then_some((pid, tid))
}

impl Table {
    pub(super) fn invalid(&mut self) {
        self.bare += 1;
        // A table with a hole would invent gaps. Don't keep its rows.
        self.rows = Vec::new();
    }

    pub(super) fn dispatch(
        &mut self,
        event: &Event<'_>,
        thread: Key,
        at: u64,
        max_rows: usize,
    ) -> Result<(), evp_model::BuildError> {
        let first = *self.thread.get_or_insert(thread);
        let Some(draw) = row(event, at, false)
            .map(|r| r.draw)
            .filter(|_| thread == first)
        else {
            self.invalid();
            return Ok(());
        };
        let source = explicit_source(event);
        if !self.valid {
            self.source = source;
        } else if self.source != source {
            self.source = None;
        }
        self.valid = true;
        // The writer emits a nondecreasing dispatch clock. Contradictory
        // feedback or a reordered dispatch cannot safely define a run,
        // a presentation gap, or a missed wake in file order.
        if draw.presented.is_some_and(|at| {
            at < draw.dispatch || draw.serial.is_none() || draw.skipped || draw.dropped
        }) || self
            .rows
            .last()
            .is_some_and(|last| last.dispatch > draw.dispatch)
        {
            self.invalid();
            return Ok(());
        }
        if self.bare == 0 {
            if self.rows.len() >= max_rows {
                return Err(evp_model::BuildError::Limit {
                    limit: evp_model::Limit::Records,
                    max: max_rows.try_into().unwrap_or(u64::MAX),
                });
            }
            self.rows.push(draw);
        }
        Ok(())
    }

    pub(super) fn render(&mut self, event: &Event<'_>, thread: Key, at: u64, end: u64) {
        if Some(thread) != self.thread {
            return;
        }
        if let Some(last) = self.rows.last_mut()
            && last.render_end.is_none()
            && i64::try_from(at).is_ok_and(|at| at >= last.dispatch)
        {
            last.render_end = i64::try_from(end).ok();
            if self.source != explicit_source(event) {
                self.source = None;
            }
        }
    }

    pub(super) fn finish(self, cut: bool) -> (Vec<Draw>, Option<(u64, u64)>, Option<String>) {
        if self.bare == 0 && !cut {
            return (self.rows, self.source, None);
        }
        let note = self.valid.then(|| {
            if cut {
                "Skipped the presentation table: the trace may be cut short".into()
            } else {
                format!("Skipped the presentation table: dispatch markers without complete frame arguments, with contradictory or reordered feedback, or on another thread ({})", self.bare)
            }
        });
        (Vec::new(), None, note)
    }
}
