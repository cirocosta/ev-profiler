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
pub struct WeightPeriod {
    pub value: u64,
    pub raw_type: String,
    pub raw_unit: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WeightInventory {
    pub sample_messages: usize,
    /// Producer-reported header values, not a clock or capture-mode inference.
    pub capture_time_unix_ns: Option<i64>,
    pub capture_duration_ns: Option<u64>,
    pub recorded_period: Option<Box<WeightPeriod>>,
    pub rows: Vec<WeightRow>,
}

// A malformed or repeated advisory field is unknown, not a reason to
// discard otherwise readable measurements.
#[derive(Default)]
struct Advisory<T> {
    seen: bool,
    value: Option<T>,
}

impl<T> Advisory<T> {
    fn observe(&mut self, value: Result<T, Flaw>) {
        self.value = if self.seen { None } else { value.ok() };
        self.seen = true;
    }
}

// The raw inventory treats a malformed or ambiguous optional declaration as
// unknown. Do not change the ordinary importer's ValueType handling.
fn period_type(bytes: &[u8]) -> Result<(i64, i64), Flaw> {
    let mut fields = Fields::new(bytes);
    let (mut kind, mut unit) = (Advisory::default(), Advisory::default());
    while let Some((field, value)) = fields.next()? {
        match field {
            1 => kind.observe(value.signed()),
            2 => unit.observe(value.signed()),
            _ => {}
        }
    }
    kind.value
        .zip(unit.value)
        .ok_or_else(|| "ambiguous pprof period type".into())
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

#[cold]
#[inline(never)]
fn resolve_period(
    period: Option<i64>,
    period_kind: Option<(i64, i64)>,
    strings: &[&[u8]],
    limits: Limits,
    text: &mut Budget,
) -> Option<Box<WeightPeriod>> {
    let value = u64::try_from(period?).ok().filter(|&n| n > 0)?;
    let (kind, unit) = period_kind?;
    let kind = string(strings, kind, limits.label_bytes).ok()?;
    let unit = string(strings, unit, limits.label_bytes).ok()?;
    if kind.is_empty() || unit.is_empty() {
        return None;
    }
    // Optional metadata never invalidates the already-resolved rows.
    text.take(kind.len().checked_add(unit.len())?).ok()?;
    Some(Box::new(WeightPeriod {
        value,
        raw_type: kind.into(),
        raw_unit: unit.into(),
    }))
}

// The first sample establishes a provisional width. Declarations can
// appear before or after samples, so resolve that width only at the end.
// A bounded vector is enough even when the string table is last.
fn sample_totals(
    bytes: &[u8],
    totals: &mut Vec<WeightTotals>,
    first: bool,
    track_limit: usize,
) -> Result<(), Flaw> {
    let mut sample = Fields::new(bytes);
    let mut seen = 0usize;
    let mut complete = true;
    while let Some((field, value)) = sample.next()? {
        match field {
            1 => value.numbers(|_| {})?,
            2 => value.numbers(|raw| {
                if first && totals.len() < track_limit {
                    totals.push(WeightTotals::default());
                }
                if let Some(total) = totals.get_mut(seen) {
                    complete &= total.add(raw);
                }
                seen += 1;
            })?,
            3 => {
                value.bytes()?;
            }
            _ => {}
        }
    }
    if seen != totals.len() {
        return Err(format!(
            "a sample has {seen} values for {} accumulated measurement columns",
            totals.len()
        )
        .into());
    }
    if !complete {
        return Err("pprof weight inventory total overflows".into());
    }
    Ok(())
}

// Only declaration tables and raw sample values are retained/inspected.
// Outer wire shape and packed encodings are checked; stack IDs and label
// contents aren't resolved. This intentionally isn't full profile validation.
#[cold]
#[inline(never)]
pub(crate) fn weights(bytes: &[u8], limits: Limits) -> Result<WeightInventory, Flaw> {
    let mut strings = Vec::new();
    let mut types = Vec::new();
    let mut totals = Vec::new();
    let mut samples = Budget::new(limits.records, "pprof weight inventory sample messages");
    let mut string_budget = Budget::new(MAX_STRINGS, "pprof strings");
    let mut time = Advisory::default();
    let mut duration = Advisory::default();
    let mut period = Advisory::default();
    let mut period_kind = Advisory::default();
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
                let bytes = value.bytes()?;
                samples.take(1)?;
                sample_totals(bytes, &mut totals, samples.taken() == 1, limits.tracks)?;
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
            11 => period_kind.observe(value.bytes().and_then(period_type)),
            12 => period.observe(value.signed()),
            _ => {}
        }
    }
    if types.is_empty() || strings.first().is_none_or(|first| !first.is_empty()) {
        return Err(
            "weight inventory requires a pprof profile with sample types and initial empty string"
                .into(),
        );
    }
    if samples.taken() != 0 && totals.len() != types.len() {
        return Err(format!(
            "a sample has {} values for {} sample types",
            totals.len(),
            types.len()
        )
        .into());
    }
    let mut rows = Vec::with_capacity(types.len());
    let mut text = Budget::new(limits.text_bytes, "pprof measurement text bytes");
    let mut totals = totals.into_iter();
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
            // A sample-free capture needs no temporary totals allocation.
            totals: totals.next().unwrap_or_default(),
        });
    }
    let recorded_period =
        resolve_period(period.value, period_kind.value, &strings, limits, &mut text);
    Ok(WeightInventory {
        sample_messages: samples.taken(),
        capture_time_unix_ns: time.value.filter(|&n| n != 0),
        capture_duration_ns: duration
            .value
            .and_then(|n| u64::try_from(n).ok())
            .filter(|&n| n > 0),
        recorded_period,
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
    fn samples_can_precede_and_interleave_declarations() {
        let mut ordered = Vec::new();
        declaration(&mut ordered, 1, 2);
        declaration(&mut ordered, 3, 2);
        sample(&mut ordered, &[i64::MIN, 4], true);
        sample(&mut ordered, &[7, -9], false);
        for value in [b"".as_slice(), b"first", b"count", b"second"] {
            bytes_field(&mut ordered, 6, value);
        }

        let mut interleaved = Vec::new();
        sample(&mut interleaved, &[i64::MIN, 4], true);
        declaration(&mut interleaved, 1, 2);
        sample(&mut interleaved, &[7, -9], false);
        declaration(&mut interleaved, 3, 2);
        for value in [b"".as_slice(), b"first", b"count", b"second"] {
            bytes_field(&mut interleaved, 6, value);
        }
        let expected = weights(&ordered, Limits::default()).unwrap();
        assert_eq!(weights(&interleaved, Limits::default()).unwrap(), expected);
        assert_eq!(
            expected.rows[0].totals.net_decimal(),
            "-9223372036854775801"
        );
        assert_eq!(expected.rows[1].totals.net_decimal(), "-5");

        // The first sample must not dictate unbounded storage, and late
        // declarations must match all provisional measurement columns.
        let narrow = Limits {
            tracks: 1,
            ..Limits::default()
        };
        assert!(weights(&interleaved, narrow).is_err());
        let mut extra_column = interleaved.clone();
        declaration(&mut extra_column, 1, 2);
        assert!(weights(&extra_column, Limits::default()).is_err());

        for values in [&[1][..], &[1, 2, 3][..], &[][..]] {
            let mut mismatch = interleaved.clone();
            sample(&mut mismatch, values, true);
            assert!(weights(&mismatch, Limits::default()).is_err());
        }
        // Even if the eventual declarations match its prefix, a first
        // sample wider than the track limit is not accepted.
        let mut too_wide = Vec::new();
        sample(&mut too_wide, &[1, 2], true);
        declaration(&mut too_wide, 1, 2);
        strings(&mut too_wide, b"");
        assert!(weights(&too_wide, narrow).is_err());

        // A repeated measurement field may mix scalar, empty packed and
        // nonempty packed segments within the same sample.
        let mut mixed = Vec::new();
        declaration(&mut mixed, 1, 2);
        declaration(&mut mixed, 1, 2);
        let mut row = Vec::new();
        number(&mut row, 2, 3);
        bytes_field(&mut row, 2, &[]);
        bytes_field(&mut row, 2, &[7]);
        bytes_field(&mut mixed, 2, &row);
        strings(&mut mixed, b"");
        let mixed = weights(&mixed, Limits::default()).unwrap();
        assert_eq!(mixed.rows[0].totals.net_decimal(), "3");
        assert_eq!(mixed.rows[1].totals.net_decimal(), "7");

        // A zero-width first sample cannot hide a later valid sample.
        let mut zero_first = Vec::new();
        sample(&mut zero_first, &[], true);
        zero_first.extend_from_slice(&ordered);
        assert!(weights(&zero_first, Limits::default()).is_err());

        // Location encodings still need to be valid even though they are
        // not resolved. Reject a malformed late sample before returning.
        let mut malformed = interleaved.clone();
        bytes_field(&mut malformed, 2, &[0x0a, 1, 0x80, 0x12, 2, 1, 2]);
        assert!(weights(&malformed, Limits::default()).is_err());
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

    fn period_fixture() -> (Vec<u8>, Vec<u8>) {
        let mut profile = Vec::new();
        declaration(&mut profile, 1, 2);
        sample(&mut profile, &[-3], true);
        for s in [
            b"".as_slice(),
            b"measure",
            b"raw-unit",
            b"cadence",
            b"unconverted",
            &[0xff],
        ] {
            bytes_field(&mut profile, 6, s);
        }
        let mut kind = Vec::new();
        number(&mut kind, 1, 3);
        number(&mut kind, 2, 4);
        (profile, kind)
    }

    #[test]
    fn advisory_period_is_exact_and_charges_optional_text() {
        let (profile, kind) = period_fixture();
        let baseline = weights(&profile, Limits::default()).unwrap();
        assert_eq!(baseline.recorded_period, None);
        let mut exact = Vec::new();
        bytes_field(&mut exact, 11, &kind);
        number(&mut exact, 12, i64::MAX.cast_unsigned());
        // Metadata can precede the string table.
        exact.extend_from_slice(&profile);
        let result = weights(&exact, Limits::default()).unwrap();
        assert_eq!(
            result.recorded_period,
            Some(Box::new(WeightPeriod {
                value: i64::MAX.cast_unsigned(),
                raw_type: "cadence".into(),
                raw_unit: "unconverted".into(),
            }))
        );
        assert_eq!(result.rows, baseline.rows);
        assert_eq!(result.sample_messages, baseline.sample_messages);
        for limit in [32, 33] {
            let limits = Limits {
                text_bytes: limit,
                ..Limits::default()
            };
            let out = weights(&exact, limits).unwrap();
            assert_eq!(out.recorded_period.is_some(), limit == 33);
            assert_eq!(out.rows, baseline.rows);
        }
        let labels = Limits {
            label_bytes: 10,
            ..Limits::default()
        };
        assert_eq!(weights(&exact, labels).unwrap(), baseline);
    }

    #[test]
    fn ambiguous_or_malformed_period_never_changes_rows() {
        let (profile, kind) = period_fixture();
        let baseline = weights(&profile, Limits::default()).unwrap();
        let mut exact = profile.clone();
        bytes_field(&mut exact, 11, &kind);
        number(&mut exact, 12, 1);
        let mut variants = Vec::new();
        // Each individual invalid tuple is still a valid raw-weight input.
        for (ty, raw) in [
            (0, 4),
            (3, 0),
            (9, 4),
            (5, 4),
            (i64::MIN.cast_unsigned(), 4),
        ] {
            let mut bad = profile.clone();
            let mut fields = Vec::new();
            number(&mut fields, 1, ty);
            number(&mut fields, 2, raw);
            bytes_field(&mut bad, 11, &fields);
            number(&mut bad, 12, 1);
            variants.push(bad);
        }
        for raw in [0, i64::MIN.cast_unsigned()] {
            let mut bad = profile.clone();
            bytes_field(&mut bad, 11, &kind);
            number(&mut bad, 12, raw);
            variants.push(bad);
        }
        // Absent half, duplicate outer fields, duplicated nested type,
        // wrong wire kinds and malformed nested framing.
        let mut duplicate_type = exact.clone();
        bytes_field(&mut duplicate_type, 11, &kind);
        variants.push(duplicate_type);
        let mut duplicate_value = exact.clone();
        number(&mut duplicate_value, 12, 1);
        variants.push(duplicate_value);
        for malformed in [11, 12] {
            let mut bad = profile.clone();
            if malformed == 11 {
                number(&mut bad, 11, 1);
                number(&mut bad, 12, 1);
            } else {
                bytes_field(&mut bad, 12, b"x");
                bytes_field(&mut bad, 11, &kind);
            }
            // A valid declaration later does not rescue a malformed one.
            if malformed == 11 {
                bytes_field(&mut bad, 11, &kind);
            } else {
                number(&mut bad, 12, 1);
            }
            variants.push(bad);
        }
        for nested in [
            &[8, 3][..],
            &[8, 3, 8, 3, 16, 4][..],
            &[8, 3, 16, 4, 16, 4][..],
            &[0x0a, 1, 1, 16, 4][..],
            &[8, 0x80][..],
        ] {
            let mut bad = profile.clone();
            bytes_field(&mut bad, 11, nested);
            number(&mut bad, 12, 1);
            variants.push(bad);
        }
        let mut no_type = profile.clone();
        number(&mut no_type, 12, 1);
        variants.push(no_type);
        let mut no_period = profile.clone();
        bytes_field(&mut no_period, 11, &kind);
        variants.push(no_period);
        for bad in variants {
            assert_eq!(weights(&bad, Limits::default()).unwrap(), baseline);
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
