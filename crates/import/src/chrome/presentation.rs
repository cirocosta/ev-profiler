//! The optional Ev UI dispatch arguments inside the ordinary Chrome decoder.
//! No rows or extra JSON parsing for traces without dispatch markers.

use super::{Event, Json, ValueKind};
use evp_model::Draw;

type Key = (i64, i64);

#[derive(Default)]
pub(super) struct Table {
    rows: Vec<Draw>,
    thread: Option<Key>,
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

/// The writer's required fields are strict integers and booleans. An older
/// writer need not supply repeats/cause/next; a complete row can lack feedback.
fn row(event: &Event<'_>, dispatch: u64) -> Option<Draw> {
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
                cause = args.peek().ok()? != ValueKind::Null;
                args.skip().ok()?;
                128
            }
            "next" => {
                next = args.peek().ok()? != ValueKind::Null;
                args.skip().ok()?;
                256
            }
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
    Some(Draw {
        dispatch: i64::try_from(dispatch).ok()?,
        target: target?,
        interval: interval?,
        serial,
        presented,
        render_end: None,
        skipped: skipped?,
        repeats,
        dropped: dropped?,
        next: cause.then_some(next),
    })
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
        let Some(draw) = row(event, at).filter(|_| thread == first) else {
            self.invalid();
            return Ok(());
        };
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

    pub(super) fn render(&mut self, thread: Key, at: u64, end: u64) {
        if Some(thread) != self.thread {
            return;
        }
        if let Some(last) = self.rows.last_mut()
            && last.render_end.is_none()
            && i64::try_from(at).is_ok_and(|at| at >= last.dispatch)
        {
            last.render_end = i64::try_from(end).ok();
        }
    }

    pub(super) fn finish(self, cut: bool) -> (Vec<Draw>, Option<String>) {
        if self.bare == 0 && !cut {
            return (self.rows, None);
        }
        let note = self.valid.then(|| {
            if cut {
                "Skipped the presentation table: the trace may be cut short".into()
            } else {
                format!("Skipped the presentation table: dispatch markers without complete frame arguments, with contradictory or reordered feedback, or on another thread ({})", self.bare)
            }
        });
        (Vec::new(), note)
    }
}
