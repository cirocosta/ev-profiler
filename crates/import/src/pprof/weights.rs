//! Inventory recorded signed measurement values without resolving stacks.
//! Units are exactly the declared raw strings; periods never scale values.

use super::{Fields, Flaw, Limits, MAX_STRINGS, value_type};
use crate::budget::Budget;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct WeightTotals {
    pub positive_messages: u64,
    pub negative_messages: u64,
    pub zero_messages: u64,
    pub positive_weight: u128,
    pub negative_magnitude: u128,
}

impl WeightTotals {
    fn add(&mut self, raw: u64) -> bool {
        // Profile Sample values are protobuf int64 (two's complement).
        let signed = i64::from_ne_bytes(raw.to_ne_bytes());
        let (total, messages) = match signed.cmp(&0) {
            std::cmp::Ordering::Greater => (&mut self.positive_weight, &mut self.positive_messages),
            std::cmp::Ordering::Less => (&mut self.negative_magnitude, &mut self.negative_messages),
            std::cmp::Ordering::Equal => {
                self.zero_messages += 1;
                return true;
            }
        };
        *messages += 1;
        match total.checked_add(u128::from(signed.unsigned_abs())) {
            Some(sum) => {
                *total = sum;
                true
            }
            None => false,
        }
    }

    pub fn net_decimal(&self) -> String {
        if self.positive_weight >= self.negative_magnitude {
            (self.positive_weight - self.negative_magnitude).to_string()
        } else {
            format!("-{}", self.negative_magnitude - self.positive_weight)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct WeightRow {
    pub sample_type: String,
    pub raw_unit: String,
    pub totals: WeightTotals,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WeightInventory {
    pub sample_messages: usize,
    pub rows: Vec<WeightRow>,
}

fn string<'a>(strings: &[&'a [u8]], index: i64, label_limit: usize) -> Result<&'a str, Flaw> {
    let raw = usize::try_from(index)
        .ok()
        .and_then(|i| strings.get(i))
        .ok_or("pprof measurement string index is not defined")?;
    if raw.len() > label_limit {
        return Err("pprof measurement name or unit exceeds the label limit".into());
    }
    std::str::from_utf8(raw).map_err(|_| "pprof measurement name or unit is not UTF-8".into())
}

// Only declaration tables and raw sample values are retained/inspected.
// Outer wire shape and packed encodings are checked; stack IDs and label
// contents aren't resolved. This intentionally isn't full profile validation.
#[cold]
#[inline(never)]
pub(crate) fn weights(bytes: &[u8], limits: Limits) -> Result<WeightInventory, Flaw> {
    let mut strings = Vec::new();
    let mut types = Vec::new();
    let mut samples = Budget::new(limits.records, "pprof weight inventory sample messages");
    let mut string_budget = Budget::new(MAX_STRINGS, "pprof strings");
    let mut fields = Fields::new(bytes);
    while let Some((field, value)) = fields.next()? {
        match field {
            1 => {
                if types.len() == limits.tracks {
                    return Err("pprof weight inventory exceeds sample type limit".into());
                }
                types.push(value_type(value.bytes()?)?);
            }
            2 => {
                value.bytes()?;
                samples.take(1)?;
            }
            3..=5 => {
                value.bytes()?;
            }
            6 => {
                string_budget.take(1)?;
                strings.push(value.bytes()?);
            }
            _ => {}
        }
    }
    if types.is_empty() || strings.first().is_none_or(|first| !first.is_empty()) {
        return Err(
            "weight inventory requires a pprof profile with sample types and initial empty string"
                .into(),
        );
    }
    let mut rows = Vec::with_capacity(types.len());
    for (kind, unit) in types {
        rows.push(WeightRow {
            sample_type: string(&strings, kind, limits.label_bytes)?.into(),
            raw_unit: string(&strings, unit, limits.label_bytes)?.into(),
            totals: WeightTotals::default(),
        });
    }
    let mut fields = Fields::new(bytes);
    while let Some((field, value)) = fields.next()? {
        if field != 2 {
            continue;
        }
        let mut sample = Fields::new(value.bytes()?);
        let mut seen = 0usize;
        let mut complete = true;
        while let Some((field, value)) = sample.next()? {
            match field {
                1 => value.numbers(|_| {})?,
                2 => value.numbers(|raw| {
                    if let Some(row) = rows.get_mut(seen) {
                        complete &= row.totals.add(raw);
                    }
                    seen += 1;
                })?,
                3 => {
                    value.bytes()?;
                }
                _ => {}
            }
        }
        if seen != rows.len() {
            return Err(
                format!("a sample has {seen} values for {} sample types", rows.len()).into(),
            );
        }
        if !complete {
            return Err("pprof weight inventory total overflows".into());
        }
    }
    Ok(WeightInventory {
        sample_messages: samples.taken(),
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_signed_and_unsigned_totals() {
        let mut totals = WeightTotals::default();
        for raw in [i64::MIN as u64, i64::MAX as u64, 0, 1] {
            assert!(totals.add(raw));
        }
        assert_eq!(totals.positive_weight, 1u128 << 63);
        assert_eq!(totals.negative_magnitude, 1u128 << 63);
        assert_eq!(totals.net_decimal(), "0");
        assert!(totals.add(i64::MIN as u64));
        assert_eq!(totals.net_decimal(), "-9223372036854775808");
        assert_eq!(totals.positive_messages, 2);
        assert_eq!(totals.negative_messages, 2);
        assert_eq!(totals.zero_messages, 1);
    }
}
