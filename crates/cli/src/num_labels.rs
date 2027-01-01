//! Opt-in pprof metadata inventory, independent of the stack-query model.

use super::{Args, Failure, SCHEMA, at, json, text};
use evp_import::{Limits, MAX_BYTES, NumericLabelsQuery, NumericWeight};
use evp_model::Unit;
use serde::Serialize;
use std::{fmt::Write, io};

#[derive(Serialize)]
struct Cost {
    messages: u64,
    weight: u64,
}

impl From<NumericWeight> for Cost {
    fn from(value: NumericWeight) -> Self {
        Self {
            messages: value.messages,
            weight: value.weight,
        }
    }
}

#[derive(Serialize)]
struct Row {
    // A decimal string preserves signed int64 even in JS.
    value: String,
    #[serde(flatten)]
    cost: Cost,
}

#[derive(Serialize)]
struct Out<'a> {
    schema: u32,
    command: &'static str,
    label_key: &'a str,
    sample_type: &'a str,
    sample_type_number: usize,
    unit: String,
    total: Cost,
    matched: Cost,
    unmatched: Cost,
    unresolved: Cost,
    zero_messages: u64,
    negative_messages: u64,
    count: usize,
    rows: Vec<Row>,
}

// Keep this separate command out of ordinary CLI and importer code layout.
#[inline(never)]
pub(super) fn reply(args: &Args) -> Result<String, Failure> {
    let asked = args.numeric_labels.as_ref().expect("validated label key");
    let query = NumericLabelsQuery {
        key: &asked.key,
        sample_type: asked.sample_type.as_deref(),
    };
    let path = &args.files[0];
    let inventory = if path.as_os_str() == "-" {
        evp_import::read_pprof_num_labels(io::stdin().lock(), query, Limits::default(), MAX_BYTES)
    } else {
        evp_import::open_pprof_num_labels(path, query, Limits::default(), MAX_BYTES)
    }
    .map_err(|error| at(path, error))?;
    let count = inventory.rows.len();
    let rows = inventory.rows.iter().take(args.row_limit().rows());
    if args.json {
        return Ok(json(&Out {
            schema: SCHEMA,
            command: "pprof-num-labels",
            label_key: &asked.key,
            sample_type: &inventory.sample_type,
            sample_type_number: inventory.sample_type_number,
            unit: inventory.unit.to_string(),
            total: inventory.total.into(),
            matched: inventory.matched.into(),
            unmatched: inventory.unmatched.into(),
            unresolved: inventory.unresolved.into(),
            zero_messages: inventory.zero_messages,
            negative_messages: inventory.negative_messages,
            count,
            rows: rows
                .map(|row| Row {
                    value: row.value.to_string(),
                    cost: row.cost.into(),
                })
                .collect(),
        }));
    }

    let unit = match inventory.unit {
        Unit::Time => "ns",
        Unit::Bytes => "bytes",
        Unit::Samples => "samples",
        Unit::Count => "count",
    };
    let mut out = format!(
        "pprof unitless numeric label: {}\nSample type {}: {} (weights in {unit})\n\n",
        text::sanitize(&asked.key),
        inventory.sample_type_number,
        text::sanitize(&inventory.sample_type),
    );
    for (label, cost) in [
        ("Total", inventory.total),
        ("Matched", inventory.matched),
        ("Unmatched", inventory.unmatched),
        ("Unresolved", inventory.unresolved),
    ] {
        let _ = writeln!(
            out,
            "{label}: {} messages, {} weight",
            cost.messages, cost.weight
        );
    }
    let _ = writeln!(
        out,
        "Selected measurement: {} zero, {} negative messages (no positive weight).\n",
        inventory.zero_messages, inventory.negative_messages
    );
    let _ = writeln!(out, "   value               messages      weight");
    let shown = rows.len();
    for row in rows {
        let _ = writeln!(
            out,
            "{:>20} {:>10} {:>15}",
            row.value, row.cost.messages, row.cost.weight
        );
    }
    let _ = writeln!(
        out,
        "\nShowing {shown} of {count} distinct values. Only explicit unitless numeric labels on the requested key match; other label values are not retained."
    );
    out.push_str("Weights count sample measurements, not allocations or calls. Stack references are not resolved.\n");
    Ok(out)
}
