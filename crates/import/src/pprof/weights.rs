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
    /// Producer-reported header values, not a clock or capture-mode inference.
    pub capture_time_unix_ns: Option<i64>,
    pub capture_duration_ns: Option<u64>,
    pub rows: Vec<WeightRow>,
}

// A malformed or repeated advisory scalar is unknown, not a reason to
// discard otherwise readable measurements.
#[derive(Default)]
struct AdvisoryInt {
    seen: bool,
    value: Option<i64>,
}

impl AdvisoryInt {
    fn observe(&mut self, value: Result<i64, Flaw>) {
        self.value = if self.seen { None } else { value.ok() };
        self.seen = true;
    }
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
    let mut time = AdvisoryInt::default();
    let mut duration = AdvisoryInt::default();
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
            9 => time.observe(value.signed()),
            10 => duration.observe(value.signed()),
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
    let mut text = Budget::new(limits.text_bytes, "pprof measurement text bytes");
    for (kind, unit) in types {
        let name = string(&strings, kind, limits.label_bytes)?;
        let unit = string(&strings, unit, limits.label_bytes)?;
        // A compact string table can be referenced by many declarations.
        // Bound all retained copies, rather than only their source bytes.
        text.take(name.len())?;
        text.take(unit.len())?;
        rows.push(WeightRow {
            sample_type: name.into(),
            raw_unit: unit.into(),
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
        capture_time_unix_ns: time.value.filter(|&n| n != 0),
        capture_duration_ns: duration
            .value
            .and_then(|n| u64::try_from(n).ok())
            .filter(|&n| n > 0),
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_signed_and_unsigned_totals() {
        let mut totals = WeightTotals::default();
        for raw in [i64::MIN.cast_unsigned(), i64::MAX.cast_unsigned(), 0, 1] {
            assert!(totals.add(raw));
        }
        assert_eq!(totals.positive_weight, 1u128 << 63);
        assert_eq!(totals.negative_magnitude, 1u128 << 63);
        assert_eq!(totals.net_decimal(), "0");
        assert!(totals.add(i64::MIN.cast_unsigned()));
        assert_eq!(totals.net_decimal(), "-9223372036854775808");
        assert_eq!(totals.positive_messages, 2);
        assert_eq!(totals.negative_messages, 2);
        assert_eq!(totals.zero_messages, 1);
    }
    fn varint(out: &mut Vec<u8>, mut n: u64) {
        while n >= 128 {
            out.push(u8::try_from(n & 127).unwrap() | 128);
            n >>= 7;
        }
        out.push(u8::try_from(n).unwrap());
    }

    fn number(out: &mut Vec<u8>, field: u64, n: u64) {
        varint(out, field << 3);
        varint(out, n);
    }

    fn bytes_field(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
        varint(out, field << 3 | 2);
        varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }

    fn declaration(out: &mut Vec<u8>, kind: u64, unit: u64) {
        let mut value = Vec::new();
        number(&mut value, 1, kind);
        number(&mut value, 2, unit);
        bytes_field(out, 1, &value);
    }

    fn sample(out: &mut Vec<u8>, values: &[i64], packed: bool) {
        let mut row = Vec::new();
        number(&mut row, 1, 123); // unresolved location, valid wire encoding
        if packed {
            let mut payload = Vec::new();
            for &value in values {
                varint(&mut payload, u64::from_ne_bytes(value.to_ne_bytes()));
            }
            bytes_field(&mut row, 2, &payload);
        } else {
            for &value in values {
                number(&mut row, 2, u64::from_ne_bytes(value.to_ne_bytes()));
            }
        }
        bytes_field(out, 2, &row);
    }

    fn strings(out: &mut Vec<u8>, first: &[u8]) {
        for value in [first, b"measure", b"raw-unit"] {
            bytes_field(out, 6, value);
        }
    }

    #[test]
    fn raw_rows_keep_duplicates_and_exact_signed_extremes() {
        let mut profile = Vec::new();
        // Duplicate names are separate declarations in file order.
        declaration(&mut profile, 1, 2);
        declaration(&mut profile, 1, 2);
        sample(&mut profile, &[i64::MIN, i64::MAX], true);
        sample(&mut profile, &[i64::MIN, 1], false);
        sample(&mut profile, &[0, i64::MAX], true);
        strings(&mut profile, b"");
        let result = weights(&profile, Limits::default()).unwrap();
        assert_eq!(result.sample_messages, 3);
        assert_eq!(result.rows.len(), 2);
        assert_eq!(result.rows[0].sample_type, "measure");
        assert_eq!(result.rows[0].raw_unit, "raw-unit");
        assert_eq!(result.rows[0].totals.negative_messages, 2);
        assert_eq!(result.rows[0].totals.zero_messages, 1);
        assert_eq!(result.rows[0].totals.negative_magnitude, 1u128 << 64);
        assert_eq!(result.rows[0].totals.net_decimal(), "-18446744073709551616");
        assert_eq!(result.rows[1].totals.positive_messages, 3);
        assert_eq!(result.rows[1].totals.net_decimal(), "18446744073709551615");
    }

    #[test]
    fn time_unit_and_period_are_not_normalized() {
        let mut profile = Vec::new();
        declaration(&mut profile, 1, 2);
        number(&mut profile, 12, 100);
        sample(&mut profile, &[7], true);
        sample(&mut profile, &[-3], false);
        for value in [b"".as_slice(), b"delay", b"milliseconds"] {
            bytes_field(&mut profile, 6, value);
        }
        let result = weights(&profile, Limits::default()).unwrap();
        let row = &result.rows[0];
        assert_eq!(row.raw_unit, "milliseconds");
        assert_eq!(row.totals.positive_weight, 7);
        assert_eq!(row.totals.negative_magnitude, 3);
        assert_eq!(row.totals.net_decimal(), "4");
    }

    #[test]
    fn advisory_capture_headers_preserve_exact_values_and_unknowns() {
        let mut profile = Vec::new();
        declaration(&mut profile, 1, 2);
        strings(&mut profile, b"");
        let before = weights(&profile, Limits::default()).unwrap();
        assert_eq!(before.capture_time_unix_ns, None);
        assert_eq!(before.capture_duration_ns, None);

        let mut exact = profile.clone();
        number(&mut exact, 9, i64::MIN.cast_unsigned());
        number(&mut exact, 10, i64::MAX.cast_unsigned());
        let out = weights(&exact, Limits::default()).unwrap();
        assert_eq!(out.capture_time_unix_ns, Some(i64::MIN));
        assert_eq!(out.capture_duration_ns, Some(i64::MAX.cast_unsigned()));
        assert_eq!(before.rows, out.rows);
        assert_eq!(before.sample_messages, out.sample_messages);

        for raw in [0, i64::MIN.cast_unsigned(), i64::MAX.cast_unsigned()] {
            let mut duplicate = exact.clone();
            number(&mut duplicate, 9, raw);
            number(&mut duplicate, 10, raw);
            let out = weights(&duplicate, Limits::default()).unwrap();
            assert_eq!(out.capture_time_unix_ns, None);
            assert_eq!(out.capture_duration_ns, None);
            assert_eq!(before.rows, out.rows);
        }
        let mut malformed = profile.clone();
        bytes_field(&mut malformed, 9, b"not a number");
        bytes_field(&mut malformed, 10, b"not a number");
        let result = weights(&malformed, Limits::default()).unwrap();
        assert_eq!(result, before);
        for raw in [0, i64::MIN.cast_unsigned()] {
            let mut invalid = profile.clone();
            number(&mut invalid, 9, 0);
            number(&mut invalid, 10, raw);
            assert_eq!(weights(&invalid, Limits::default()).unwrap(), before);
        }
    }

    #[test]
    fn declared_empty_measurement_and_invalid_shapes() {
        let mut empty = Vec::new();
        declaration(&mut empty, 1, 2);
        strings(&mut empty, b"");
        let result = weights(&empty, Limits::default()).unwrap();
        assert_eq!(result.sample_messages, 0);
        assert_eq!(result.rows[0].totals, WeightTotals::default());

        let mut wrong_count = empty.clone();
        sample(&mut wrong_count, &[1, 2], true);
        assert!(weights(&wrong_count, Limits::default()).is_err());
        let mut no_values = empty.clone();
        sample(&mut no_values, &[], false);
        assert!(weights(&no_values, Limits::default()).is_err());
        let mut malformed = empty.clone();
        bytes_field(&mut malformed, 2, &[0x12, 1, 0x80]);
        assert!(weights(&malformed, Limits::default()).is_err());

        for (kind, unit, first) in [(9, 2, b"".as_slice()), (1, 9, b""), (1, 2, b"x")] {
            let mut invalid = Vec::new();
            declaration(&mut invalid, kind, unit);
            strings(&mut invalid, first);
            assert!(weights(&invalid, Limits::default()).is_err());
        }
        let mut invalid_utf8 = Vec::new();
        declaration(&mut invalid_utf8, 1, 2);
        bytes_field(&mut invalid_utf8, 6, b"");
        bytes_field(&mut invalid_utf8, 6, &[0xff]);
        bytes_field(&mut invalid_utf8, 6, b"count");
        assert!(weights(&invalid_utf8, Limits::default()).is_err());
    }

    #[test]
    fn repeated_declarations_charge_aggregate_retained_text() {
        let mut profile = Vec::new();
        declaration(&mut profile, 1, 2);
        declaration(&mut profile, 1, 2);
        strings(&mut profile, b"");
        let exactly = Limits {
            text_bytes: 30,
            ..Limits::default()
        };
        assert_eq!(weights(&profile, exactly).unwrap().rows.len(), 2);
        let below = Limits {
            text_bytes: 29,
            ..Limits::default()
        };
        let error = weights(&profile, below)
            .unwrap_err()
            .in_format(super::super::FORMAT);
        assert_eq!(
            error.to_string(),
            "pprof: more than 29 pprof measurement text bytes"
        );
    }

    #[test]
    fn inventory_limits_and_arithmetic_failure() {
        let mut profile = Vec::new();
        declaration(&mut profile, 1, 2);
        sample(&mut profile, &[1], true);
        strings(&mut profile, b"");

        for limits in [
            Limits {
                records: 0,
                ..Limits::default()
            },
            Limits {
                tracks: 0,
                ..Limits::default()
            },
            Limits {
                label_bytes: 3,
                ..Limits::default()
            },
        ] {
            assert!(weights(&profile, limits).is_err());
        }
        let mut too_large = WeightTotals {
            positive_weight: u128::MAX,
            ..WeightTotals::default()
        };
        assert!(!too_large.add(1));
    }
}
