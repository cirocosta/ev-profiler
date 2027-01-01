//! Explicit raw signed pprof measurement inventory; independent of stack analysis.

use super::{Args, Failure, SCHEMA, at, json, text};
use evp_import::{Limits, MAX_BYTES};
use serde::Serialize;
use std::{fmt::Write, io};

#[derive(Serialize)]
struct Row<'a> {
    sample_type_number: usize,
    sample_type: &'a str,
    raw_unit: &'a str,
    positive_messages: u64,
    negative_messages: u64,
    zero_messages: u64,
    // Strings preserve exact totals in JSON consumers with 53-bit integers.
    positive_weight: String,
    negative_magnitude: String,
    net_weight: String,
}

#[derive(Serialize)]
struct Out<'a> {
    schema: u32,
    command: &'static str,
    sample_messages: usize,
    rows: Vec<Row<'a>>,
    note: &'static str,
}

const NOTE: &str = "Raw recorded values; no unit conversion or period scaling. Stack references and label contents are not resolved. Capture mode is unknown; a zero total is not proof of zero activity.";

#[inline(never)]
pub(super) fn reply(args: &Args) -> Result<String, Failure> {
    let path = &args.files[0];
    let inventory = if path.as_os_str() == "-" {
        evp_import::read_pprof_weights(io::stdin().lock(), Limits::default(), MAX_BYTES)
    } else {
        evp_import::open_pprof_weights(path, Limits::default(), MAX_BYTES)
    }
    .map_err(|error| at(path, error))?;
    let rows = inventory.rows.iter().enumerate().map(|(i, row)| Row {
        sample_type_number: i + 1,
        sample_type: &row.sample_type,
        raw_unit: &row.raw_unit,
        positive_messages: row.totals.positive_messages,
        negative_messages: row.totals.negative_messages,
        zero_messages: row.totals.zero_messages,
        positive_weight: row.totals.positive_weight.to_string(),
        negative_magnitude: row.totals.negative_magnitude.to_string(),
        net_weight: row.totals.net_decimal(),
    });
    if args.json {
        return Ok(json(&Out {
            schema: SCHEMA,
            command: "pprof-weights",
            sample_messages: inventory.sample_messages,
            rows: rows.collect(),
            note: NOTE,
        }));
    }
    let mut out = format!(
        "pprof raw signed measurement inventory\n{} sample messages\n\n",
        inventory.sample_messages
    );
    for row in rows {
        let _ = writeln!(
            out,
            "Sample type {}: {} ({})\n  positive: {} messages, {} weight\n  negative: {} messages, {} magnitude\n  zero: {} messages\n  signed net: {}",
            row.sample_type_number,
            text::sanitize(row.sample_type),
            text::sanitize(row.raw_unit),
            row.positive_messages,
            row.positive_weight,
            row.negative_messages,
            row.negative_magnitude,
            row.zero_messages,
            row.net_weight,
        );
    }
    let _ = writeln!(out, "\n{NOTE}");
    Ok(out)
}
