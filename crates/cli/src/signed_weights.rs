//! Optional raw signed pprof inventory companion. The ordinary CLI is
//! deliberately not linked to this code or its opt-in importer.

use evp_import::{Limits, MAX_BYTES, WeightInventory};
use evp_query::{REPLACEMENT, unsafe_to_print};
use serde::Serialize;
use std::{
    ffi::OsString,
    fmt::Write as _,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

const SCHEMA: u32 = 2;
const USAGE: &str = "usage: ev-profiler-pprof-weights FILE [--json]\nFILE may be - for stdin.\n";
const NOTE: &str = "Raw recorded values; no unit conversion or period scaling. Stack references and label contents are not resolved. Capture headers are advisory; capture mode is unknown, and a zero total is not proof of zero activity.";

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
struct Period<'a> {
    value: String,
    raw_type: &'a str,
    raw_unit: &'a str,
}

#[derive(Serialize)]
struct Out<'a> {
    schema: u32,
    command: &'static str,
    sample_messages: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_time_unix_ns: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_duration_ns: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recorded_period: Option<Period<'a>>,
    rows: Vec<Row<'a>>,
    note: &'static str,
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| if unsafe_to_print(c) { REPLACEMENT } else { c })
        .collect()
}

fn answer(inventory: &WeightInventory, json: bool) -> String {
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
    if json {
        let mut out = serde_json::to_string_pretty(&Out {
            schema: SCHEMA,
            command: "pprof-weights",
            sample_messages: inventory.sample_messages,
            capture_time_unix_ns: inventory.capture_time_unix_ns.map(|n| n.to_string()),
            capture_duration_ns: inventory.capture_duration_ns.map(|n| n.to_string()),
            recorded_period: inventory.recorded_period.as_ref().map(|period| Period {
                value: period.value.to_string(),
                raw_type: &period.raw_type,
                raw_unit: &period.raw_unit,
            }),
            rows: rows.collect(),
            note: NOTE,
        })
        .expect("plain values serialize");
        out.push('\n');
        return out;
    }
    let mut out = format!(
        "pprof raw signed measurement inventory\n{} sample messages\n\n",
        inventory.sample_messages
    );
    if let Some(n) = inventory.capture_time_unix_ns {
        let _ = writeln!(out, "Recorded capture time: {n} Unix ns (advisory)");
    }
    if let Some(n) = inventory.capture_duration_ns {
        let _ = writeln!(out, "Recorded capture duration: {n} ns (advisory)");
    }
    if let Some(period) = &inventory.recorded_period {
        let _ = writeln!(
            out,
            "Recorded period: {} {} of {} (advisory)",
            period.value,
            sanitize(&period.raw_unit),
            sanitize(&period.raw_type),
        );
    }
    if inventory.capture_time_unix_ns.is_some()
        || inventory.capture_duration_ns.is_some()
        || inventory.recorded_period.is_some()
    {
        out.push('\n');
    }
    for row in rows {
        let _ = writeln!(
            out,
            "Sample type {}: {} ({})\n  positive: {} messages, {} weight\n  negative: {} messages, {} magnitude\n  zero: {} messages\n  signed net: {}",
            row.sample_type_number,
            sanitize(row.sample_type),
            sanitize(row.raw_unit),
            row.positive_messages,
            row.positive_weight,
            row.negative_messages,
            row.negative_magnitude,
            row.zero_messages,
            row.net_weight,
        );
    }
    let _ = writeln!(out, "\n{NOTE}");
    out
}

enum Args {
    Help,
    Read { path: PathBuf, json: bool },
}

fn parse(args: impl Iterator<Item = OsString>) -> Result<Args, &'static str> {
    let (mut path, mut json, mut literal) = (None, false, false);
    for arg in args {
        if !literal && arg == "--" {
            literal = true;
        } else if !literal && (arg == "-h" || arg == "--help") {
            return Ok(Args::Help);
        } else if !literal && arg == "--json" {
            if json {
                return Err("duplicate --json");
            }
            json = true;
        } else if !literal && arg != "-" && arg.to_string_lossy().starts_with('-') {
            return Err("unsupported option");
        } else if path.replace(PathBuf::from(arg)).is_some() {
            return Err("expected one file");
        }
    }
    Ok(Args::Read {
        path: path.ok_or("expected one file")?,
        json,
    })
}

fn read(path: &Path) -> Result<WeightInventory, evp_import::ImportError> {
    if path.as_os_str() == "-" {
        evp_import::read_pprof_weights(io::stdin().lock(), Limits::default(), MAX_BYTES)
    } else {
        evp_import::open_pprof_weights(path, Limits::default(), MAX_BYTES)
    }
}

fn main() -> ExitCode {
    let out = match parse(std::env::args_os().skip(1)) {
        Ok(Args::Help) => USAGE.into(),
        Ok(Args::Read { path, json }) => match read(&path) {
            Ok(inventory) => answer(&inventory, json),
            Err(error) => {
                eprintln!(
                    "ev-profiler-pprof-weights: {}",
                    sanitize(&error.to_string())
                );
                return ExitCode::from(1);
            }
        },
        Err(error) => {
            eprintln!("ev-profiler-pprof-weights: {error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match io::stdout().lock().write_all(out.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ev-profiler-pprof-weights: cannot write the answer ({error})");
            ExitCode::from(1)
        }
    }
}
