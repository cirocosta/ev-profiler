//! Exact inventory of one raw unitless numeric label and one sample type.
//! This deliberately does not resolve stack references or build a Profile.

use super::{Fields, Flaw, Limits, NumericMatch, Tables, Unit, Value, numeric_label, scale};
use crate::budget::Budget;
use std::collections::HashMap;

const MAX_GROUPS: usize = 4096;
const MAX_KEY_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug)]
pub struct NumericLabelsQuery<'a> {
    pub key: &'a str,
    /// An exact, nonempty raw sample type name, or the format's default.
    pub sample_type: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NumericWeight {
    pub messages: u64,
    /// Positive selected measurement weights in the normalized base unit.
    pub weight: u64,
}

impl NumericWeight {
    fn add(&mut self, weight: u64) -> Result<(), Flaw> {
        self.messages += 1; // Bounded by input bytes.
        self.weight = self
            .weight
            .checked_add(weight)
            .ok_or("pprof numeric label weight total overflows")?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumericLabelRow {
    pub value: i64,
    pub cost: NumericWeight,
}

#[derive(Debug)]
pub struct NumericLabelInventory {
    pub sample_type: String,
    pub sample_type_number: usize,
    pub unit: Unit,
    pub total: NumericWeight,
    pub matched: NumericWeight,
    pub unmatched: NumericWeight,
    pub unresolved: NumericWeight,
    pub zero_messages: u64,
    pub negative_messages: u64,
    /// All exact numeric classes, sorted by weight then signed value.
    pub rows: Vec<NumericLabelRow>,
}

fn select_type(tables: &Tables<'_>, requested: Option<&str>) -> Result<usize, Flaw> {
    let count = tables.sample_types.len();
    if count == 0 {
        return Err("the profile has no sample types".into());
    }
    let default = match tables.default_sample_type {
        index @ 1.. => Some(tables.raw(index)?),
        _ => None,
    };
    let mut found = None;
    for (index, &(kind, unit)) in tables.sample_types.iter().enumerate() {
        let name = tables.raw(kind)?;
        // Reject invalid indices even on another measurement, as the
        // ordinary importer does; do not retain other names or units.
        tables.raw(unit)?;
        if let Some(requested) = requested {
            if requested.as_bytes() == name && found.replace(index).is_some() {
                return Err("the requested pprof sample type name is ambiguous".into());
            }
        } else if default == Some(name) {
            found = Some(index);
        }
    }
    match (found, requested) {
        (None, Some(_)) => Err("the requested pprof sample type was not recorded".into()),
        (found, _) => Ok(found.unwrap_or(count - 1)),
    }
}

enum SampleClass {
    Matched(i64),
    Unmatched,
    Unresolved,
}

fn sample(
    bytes: &[u8],
    tables: &Tables<'_>,
    key: &str,
    chosen: usize,
) -> Result<(SampleClass, u64), Flaw> {
    let mut fields = Fields::new(bytes);
    let mut seen = 0;
    let mut measurement = 0;
    let (mut matched, mut ambiguous) = (None, false);
    while let Some((field, value)) = fields.next()? {
        match field {
            // Validate packed encoding, but do not resolve location IDs.
            1 => value.numbers(|_| {})?,
            2 => value.numbers(|v| {
                if seen == chosen {
                    measurement = v;
                }
                seen += 1;
            })?,
            3 => {
                match numeric_label(key, value.bytes()?, tables).unwrap_or(NumericMatch::Invalid) {
                    NumericMatch::Other => {}
                    NumericMatch::Requested(value) => {
                        ambiguous |= matched.replace(value).is_some();
                    }
                    NumericMatch::Invalid => ambiguous = true,
                }
            }
            _ => {}
        }
    }
    if seen != tables.sample_types.len() {
        return Err(format!(
            "a sample has {seen} values for {} sample types",
            tables.sample_types.len()
        )
        .into());
    }
    let class = if ambiguous {
        SampleClass::Unresolved
    } else if let Some(Some(raw)) = matched {
        SampleClass::Matched(raw)
    } else {
        SampleClass::Unmatched
    };
    Ok((class, measurement))
}

/// Claim pprof exactly as the ordinary shape check does, but refuse too
/// many raw sample messages before reading their tables or measurement
/// contents. The following passes see the same immutable bytes.
#[cold]
#[inline(never)]
fn check_shape(bytes: &[u8], record_limit: usize) -> Result<(), Flaw> {
    let mut fields = Fields::new(bytes);
    let mut budget = Budget::new(record_limit, "pprof numeric inventory sample messages");
    let (mut types, mut strings) = (false, false);
    loop {
        match fields.next() {
            Ok(Some((1, Value::Bytes(_)))) => types = true,
            Ok(Some((2, Value::Bytes(_)))) => budget.take(1)?,
            Ok(Some((3..=5, Value::Bytes(_)))) => {}
            Ok(Some((6, Value::Bytes(_)))) => strings = true,
            Ok(Some((1..=6, _))) | Err(_) => break,
            Ok(Some(_)) => {}
            Ok(None) if types && strings => return Ok(()),
            Ok(None) => break,
        }
    }
    Err("numeric label inventory requires a pprof profile".into())
}

pub(crate) fn inventory(
    bytes: &[u8],
    limits: Limits,
    query: NumericLabelsQuery<'_>,
) -> Result<NumericLabelInventory, Flaw> {
    if query.key.is_empty() || query.key.len() > MAX_KEY_BYTES {
        return Err(
            "pprof numeric label inventory needs a nonempty key (at most 4096 bytes)".into(),
        );
    }
    if query
        .sample_type
        .is_some_and(|name| name.is_empty() || name.len() > limits.label_bytes)
    {
        return Err(
            "pprof numeric label inventory needs a nonempty bounded sample type name".into(),
        );
    }
    check_shape(bytes, limits.records)?;
    let tables = Tables::read(bytes, &limits)?;
    if tables.strings.first().is_none_or(|first| !first.is_empty()) {
        return Err("the string table does not start with an empty string".into());
    }
    let chosen = select_type(&tables, query.sample_type)?;
    let (kind, unit) = tables.sample_types[chosen];
    let kind = tables.raw(kind)?;
    if kind.len() > limits.label_bytes {
        return Err("pprof sample type name exceeds the label limit".into());
    }
    let name = std::str::from_utf8(kind)
        .map_err(|_| "the selected pprof sample type name is not UTF-8")?;
    let (unit, factor) = scale(kind, tables.raw(unit)?);
    let mut out = NumericLabelInventory {
        sample_type: name.into(),
        sample_type_number: chosen + 1,
        unit,
        total: NumericWeight::default(),
        matched: NumericWeight::default(),
        unmatched: NumericWeight::default(),
        unresolved: NumericWeight::default(),
        zero_messages: 0,
        negative_messages: 0,
        rows: Vec::new(),
    };
    let mut groups = HashMap::<i64, NumericWeight>::new();
    let mut fields = Fields::new(bytes);
    while let Some((field, value)) = fields.next()? {
        if field != 2 {
            continue;
        }
        let (class, measurement) = sample(value.bytes()?, &tables, query.key, chosen)?;
        out.zero_messages += u64::from(measurement == 0);
        let negative = measurement >> 63 != 0;
        out.negative_messages += u64::from(negative);
        let weight = if negative {
            0
        } else {
            measurement
                .checked_mul(factor)
                .ok_or("a sample value overflows when converted to its unit")?
        };
        out.total.add(weight)?;
        match class {
            SampleClass::Unresolved => out.unresolved.add(weight)?,
            SampleClass::Unmatched => out.unmatched.add(weight)?,
            SampleClass::Matched(raw) => {
                if groups.len() == MAX_GROUPS && !groups.contains_key(&raw) {
                    return Err("pprof numeric label inventory exceeds 4096 distinct values".into());
                }
                groups.entry(raw).or_default().add(weight)?;
                out.matched.add(weight)?;
            }
        }
    }
    out.rows = groups
        .into_iter()
        .map(|(value, cost)| NumericLabelRow { value, cost })
        .collect();
    out.rows
        .sort_unstable_by_key(|row| (std::cmp::Reverse(row.cost.weight), row.value));
    Ok(out)
}
