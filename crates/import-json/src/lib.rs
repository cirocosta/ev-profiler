//! A pull reader over JSON text, and exact decimal conversion. Rules are
//! JSON-n in docs/spec/import-json.md.
//!
//! The reader never builds a tree. A decoder walks the members it knows
//! and skips the rest, so memory follows what the decoder keeps and not
//! what the file holds. A value can be set aside with [`Json::raw`] and
//! read later; positions in errors stay positions in the whole document.

use evp_import_base::Flaw;
use evp_import_base::Position;
use std::borrow::Cow;

/// JSON-33: how deep arrays and objects may nest.
pub const MAX_DEPTH: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

#[derive(Clone)]
pub struct Json<'a> {
    doc: &'a str,
    at: usize,
    /// the part being decoded, for messages (JSON-27).
    what: &'static str,
    depth: u32,
    /// nothing was read yet in the innermost open array or object.
    first: bool,
}

impl<'a> Json<'a> {
    pub fn new(doc: &'a str, what: &'static str) -> Self {
        Self {
            doc,
            at: 0,
            what,
            depth: 0,
            first: false,
        }
    }

    /// Name the part that is read from here on.
    pub fn about(&mut self, what: &'static str) -> &mut Self {
        self.what = what;
        self
    }

    /// The same reader under another name, for a value set aside.
    #[must_use]
    pub fn named(mut self, what: &'static str) -> Self {
        self.what = what;
        self
    }

    /// The byte offset of the next unread byte.
    #[inline]
    pub fn offset(&self) -> usize {
        self.at
    }

    /// JSON-34: the position of a byte offset, counted in the whole
    /// document.
    pub fn position(&self, at: usize) -> Position {
        Position::of(self.doc, at)
    }

    /// JSON-27: a message that holds a position and nothing of the
    /// document.
    pub fn invalid_at(&self, at: usize) -> Flaw {
        format!("invalid {} at {}", self.what, self.position(at)).into()
    }

    pub fn invalid(&self) -> Flaw {
        self.invalid_at(self.at)
    }

    fn byte(&self) -> Option<u8> {
        self.doc.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.byte() {
            self.at += 1;
        }
    }

    /// What kind of value comes next. Nothing is consumed but whitespace.
    #[inline]
    pub fn peek(&mut self) -> Result<ValueKind, Flaw> {
        self.space();
        match self.byte() {
            Some(b'{') => Ok(ValueKind::Object),
            Some(b'[') => Ok(ValueKind::Array),
            Some(b'"') => Ok(ValueKind::String),
            Some(b'-' | b'0'..=b'9') => Ok(ValueKind::Number),
            Some(b't' | b'f') => Ok(ValueKind::Bool),
            Some(b'n') => Ok(ValueKind::Null),
            _ => Err(self.invalid()),
        }
    }

    /// Only whitespace is left.
    #[inline]
    pub fn ended(&mut self) -> bool {
        self.space();
        self.at == self.doc.len()
    }

    /// JSON-14
    pub fn end(&mut self) -> Result<(), Flaw> {
        if self.ended() {
            Ok(())
        } else {
            Err(self.invalid())
        }
    }

    fn literal(&mut self, word: &str) -> Result<(), Flaw> {
        if !self.doc[self.at..].starts_with(word) {
            return Err(self.invalid());
        }
        self.at += word.len();
        self.first = false;
        Ok(())
    }

    /// Consume a `null` if that is what comes next.
    #[inline]
    pub fn null(&mut self) -> Result<bool, Flaw> {
        if self.peek()? != ValueKind::Null {
            return Ok(false);
        }
        self.literal("null")?;
        Ok(true)
    }

    /// JSON-6: a member that is `null` is absent. Any other value is
    /// read by `read`.
    pub fn nullable<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, Flaw>,
    ) -> Result<Option<T>, Flaw> {
        if self.null()? {
            Ok(None)
        } else {
            read(self).map(Some)
        }
    }

    /// JSON-6, JSON-17: set a value aside to be read later, unless it
    /// is `null`.
    pub fn nullable_raw(&mut self) -> Result<Option<Json<'a>>, Flaw> {
        self.nullable(Self::raw)
    }

    #[inline]
    pub fn boolean(&mut self) -> Result<bool, Flaw> {
        self.space();
        let value = self.byte() == Some(b't');
        self.literal(if value { "true" } else { "false" })?;
        Ok(value)
    }

    /// The text of a number, checked against the JSON grammar and not
    /// converted (JSON-21).
    pub fn number(&mut self) -> Result<&'a str, Flaw> {
        self.space();
        let bytes = self.doc.as_bytes();
        let digits = |mut i: usize| {
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            i
        };
        let start = self.at;
        let mut i = start + usize::from(self.byte() == Some(b'-'));
        let whole = match bytes.get(i) {
            Some(b'0') => i + 1,
            Some(b'1'..=b'9') => digits(i),
            _ => return Err(self.invalid_at(i)),
        };
        i = whole;
        if bytes.get(i) == Some(&b'.') {
            let end = digits(i + 1);
            if end == i + 1 {
                return Err(self.invalid_at(end));
            }
            i = end;
        }
        if let Some(b'e' | b'E') = bytes.get(i) {
            i += 1;
            i += usize::from(matches!(bytes.get(i), Some(b'+' | b'-')));
            let end = digits(i);
            if end == i {
                return Err(self.invalid_at(end));
            }
            i = end;
        }
        // `01` and `1x` are not numbers.
        if bytes.get(i).is_some_and(u8::is_ascii_alphanumeric) {
            return Err(self.invalid_at(i));
        }
        self.at = i;
        self.first = false;
        Ok(&self.doc[start..i])
    }

    /// A number written as an integer: no fraction and no exponent, even
    /// when the value would be whole.
    #[inline]
    pub fn integer(&mut self) -> Result<i64, Flaw> {
        self.space();
        let start = self.at;
        let text = self.number()?;
        text.parse().map_err(|_| self.invalid_at(start))
    }

    /// An integer that is not negative. `-0` is refused too (JSON-24).
    #[inline]
    pub fn unsigned(&mut self) -> Result<u64, Flaw> {
        self.space();
        let start = self.at;
        let text = self.number()?;
        text.parse().map_err(|_| self.invalid_at(start))
    }

    /// A string, with its escapes resolved (JSON-20).
    pub fn string(&mut self) -> Result<Cow<'a, str>, Flaw> {
        self.text(true)
    }

    /// One string. When `keep` is false it is only checked, and a string
    /// with escapes comes back empty.
    fn text(&mut self, keep: bool) -> Result<Cow<'a, str>, Flaw> {
        self.space();
        if self.byte() != Some(b'"') {
            return Err(self.invalid());
        }
        let bytes = self.doc.as_bytes();
        let start = self.at + 1;
        let mut i = start;
        let mut run = start;
        let mut owned: Option<String> = None;
        loop {
            match bytes.get(i) {
                Some(b'"') => break,
                Some(b'\\') => {
                    let out = owned.get_or_insert_default();
                    if keep {
                        out.push_str(&self.doc[run..i]);
                    }
                    let (c, next) = self.escape(i + 1)?;
                    if keep {
                        out.push(c);
                    }
                    i = next;
                    run = next;
                }
                // JSON-13: control characters must be escaped.
                Some(0..0x20) | None => return Err(self.invalid_at(i)),
                Some(_) => i += 1,
            }
        }
        self.at = i + 1;
        self.first = false;
        Ok(match owned {
            Some(mut out) => {
                if keep {
                    out.push_str(&self.doc[run..i]);
                }
                Cow::Owned(out)
            }
            None => Cow::Borrowed(&self.doc[start..i]),
        })
    }

    /// The character an escape stands for and where the text goes on.
    /// `at` is the byte after the backslash.
    fn escape(&self, at: usize) -> Result<(char, usize), Flaw> {
        let bytes = self.doc.as_bytes();
        let hex = |at: usize| -> Option<u32> {
            let digits = self.doc.as_bytes().get(at..at + 4)?;
            digits.iter().try_fold(0, |value, &b| {
                Some(value << 4 | char::from(b).to_digit(16)?)
            })
        };
        let c = match bytes.get(at) {
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                let unit = hex(at + 1).ok_or_else(|| self.invalid_at(at))?;
                // JSON-35: a pair of surrogates is one character. half a
                // pair has no character and becomes U+FFFD.
                if let 0xD800..0xDC00 = unit
                    && bytes.get(at + 5..at + 7) == Some(b"\\u")
                    && let Some(low @ 0xDC00..0xE000) = hex(at + 7)
                {
                    let scalar = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                    return Ok((char::from_u32(scalar).unwrap_or('\u{FFFD}'), at + 11));
                }
                return Ok((char::from_u32(unit).unwrap_or('\u{FFFD}'), at + 5));
            }
            _ => return Err(self.invalid_at(at)),
        };
        Ok((c, at + 1))
    }

    fn open(&mut self, brace: u8) -> Result<(), Flaw> {
        self.space();
        if self.byte() != Some(brace) || self.depth == MAX_DEPTH {
            return Err(self.invalid());
        }
        self.at += 1;
        self.depth += 1;
        self.first = true;
        Ok(())
    }

    /// Whether another item follows in the array or object that is open.
    /// Consumes the comma before it, or the closing bracket.
    fn next(&mut self, close: u8) -> Result<bool, Flaw> {
        self.space();
        match self.byte() {
            Some(b) if b == close => {
                self.at += 1;
                self.depth = self.depth.saturating_sub(1);
                self.first = false;
                Ok(false)
            }
            Some(b',') if !self.first => {
                self.at += 1;
                Ok(true)
            }
            Some(_) if self.first => Ok(true),
            _ => Err(self.invalid()),
        }
    }

    /// Enter an object. Follow with [`Json::key`] until it gives `None`.
    #[inline]
    pub fn object(&mut self) -> Result<(), Flaw> {
        self.open(b'{')
    }

    /// The name of the next member, whose value must then be read or
    /// skipped. `None` when the object is closed.
    #[inline]
    pub fn key(&mut self) -> Result<Option<Cow<'a, str>>, Flaw> {
        self.member(true)
    }

    fn member(&mut self, keep: bool) -> Result<Option<Cow<'a, str>>, Flaw> {
        if !self.next(b'}')? {
            return Ok(None);
        }
        let key = self.text(keep)?;
        self.space();
        if self.byte() != Some(b':') {
            return Err(self.invalid());
        }
        self.at += 1;
        Ok(Some(key))
    }

    /// Enter an array. Follow with [`Json::element`] until it is false.
    #[inline]
    pub fn array(&mut self) -> Result<(), Flaw> {
        self.open(b'[')
    }

    /// Whether another element follows, which must then be read or
    /// skipped. False when the array is closed.
    #[inline]
    pub fn element(&mut self) -> Result<bool, Flaw> {
        self.next(b']')
    }

    /// Pass over one value of any kind, checking its syntax (JSON-18).
    /// Nested values are walked in a loop, not by recursion.
    pub fn skip(&mut self) -> Result<(), Flaw> {
        let floor = self.depth;
        // one bit per open level: set for an object.
        let mut objects = 0u128;
        loop {
            match self.peek()? {
                ValueKind::Object => {
                    self.object()?;
                    objects |= 1 << (self.depth - 1);
                }
                ValueKind::Array => {
                    self.array()?;
                    objects &= !(1 << (self.depth - 1));
                }
                ValueKind::String => {
                    self.text(false)?;
                }
                ValueKind::Number => {
                    self.number()?;
                }
                ValueKind::Bool => {
                    self.boolean()?;
                }
                ValueKind::Null => self.literal("null")?,
            }
            loop {
                if self.depth == floor {
                    return Ok(());
                }
                let more = if objects >> (self.depth - 1) & 1 == 1 {
                    self.member(false)?.is_some()
                } else {
                    self.element()?
                };
                if more {
                    break;
                }
            }
        }
    }

    /// Set one value aside: pass over it and give a reader that stands
    /// at its start (JSON-17).
    pub fn raw(&mut self) -> Result<Json<'a>, Flaw> {
        self.space();
        let mut value = self.clone();
        value.first = false;
        self.skip()?;
        Ok(value)
    }
}

/// A JSON number as sign and digits, with the decimal point moved by
/// the exponent.
struct Decimal<'a> {
    negative: bool,
    /// digits of the whole part and of the fraction, joined.
    whole: &'a [u8],
    fraction: &'a [u8],
    exponent: i64,
}

impl<'a> Decimal<'a> {
    fn new(text: &'a str) -> Option<Self> {
        let (negative, text) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (mantissa, exponent) = match text.split_once(['e', 'E']) {
            // an exponent too long to read is as good as the largest.
            Some((mantissa, exponent)) => {
                let (sign, digits) = match exponent.as_bytes().first()? {
                    b'-' => (-1, &exponent[1..]),
                    b'+' => (1, &exponent[1..]),
                    _ => (1, exponent),
                };
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let size = digits.parse::<i64>().unwrap_or(i64::from(i32::MAX));
                (mantissa, sign * size.min(i64::from(i32::MAX)))
            }
            None => (text, 0),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || !digits(whole) || !digits(fraction) {
            return None;
        }
        Some(Self {
            negative,
            whole: whole.as_bytes(),
            fraction: fraction.as_bytes(),
            exponent,
        })
    }

    /// The value times ten to `power` as an integer magnitude, how many
    /// zeros stand between the point and the digits that fall below it,
    /// and those digits. The work follows the length of the text: the
    /// zeros of an exponent are counted, not walked.
    fn shift(&self, power: u32) -> Option<(u128, usize, impl Iterator<Item = u8> + Clone)> {
        let digits = || {
            let all = self.whole.iter().chain(self.fraction);
            all.map(|b| b - b'0')
        };
        let len = self.whole.len() + self.fraction.len();
        // how many of the digits stand left of the point.
        let point = i64::try_from(self.whole.len()).ok()? + self.exponent + i64::from(power);
        let kept = usize::try_from(point.max(0)).ok()?;
        let mut magnitude = 0u128;
        for digit in digits().take(kept) {
            magnitude = magnitude.checked_mul(10)?.checked_add(u128::from(digit))?;
        }
        // the point lies beyond the last digit: zeros fill the gap.
        for _ in len..kept {
            if magnitude == 0 {
                break;
            }
            magnitude = magnitude.checked_mul(10)?;
        }
        let gap = usize::try_from((-point).max(0)).ok()?;
        Some((magnitude, gap, digits().skip(kept)))
    }
}

/// A number that is digits and nothing else, and short enough for 64
/// bits. Most times of a trace are written so, and such a number needs
/// neither its parts taken apart nor its digits walked twice.
fn plain(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 18 {
        return None;
    }
    text.bytes().try_fold(0u64, |value, byte| {
        let digit = byte.wrapping_sub(b'0');
        (digit <= 9).then(|| value * 10 + u64::from(digit))
    })
}

/// A whole value times ten to `power`.
fn widen(value: u64, power: u32) -> Option<u128> {
    if value == 0 {
        return Some(0);
    }
    u128::from(value).checked_mul(10u128.checked_pow(power)?)
}

/// JSON-22: the value times ten to `power`, rounded half up on the
/// magnitude. Gives the sign and the magnitude, or `None` when the text
/// is not a number or the result does not fit (JSON-25).
#[inline]
pub fn scaled(text: &str, power: u32) -> Option<(bool, u64)> {
    let wide = scaled_wide(text, power)?;
    Some((wide.negative, u64::try_from(wide.magnitude).ok()?))
}

/// JSON-23: a value that must be whole, in any spelling.
#[inline]
pub fn whole(text: &str) -> Option<(bool, u64)> {
    let wide = scaled_wide(text, 0).filter(|wide| wide.exact)?;
    Some((wide.negative, u64::try_from(wide.magnitude).ok()?))
}

/// A number converted by [`scaled_wide`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wide {
    pub negative: bool,
    pub magnitude: u128,
    /// no digit but zero was dropped below the last place kept.
    pub exact: bool,
}

/// JSON-22 at 128 bits, for a decoder that keeps digits below its unit
/// and adds values up before it rounds them. It also says whether the
/// rounding dropped anything, which tells a whole value (JSON-23) and
/// tells zero from a value too small to keep. The work follows the
/// length of the text, never the size of the exponent.
#[inline]
pub fn scaled_wide(text: &str, power: u32) -> Option<Wide> {
    if let Some(value) = plain(text) {
        return Some(Wide {
            negative: false,
            magnitude: widen(value, power)?,
            exact: true,
        });
    }
    let decimal = Decimal::new(text)?;
    let (magnitude, gap, mut below) = decimal.shift(power)?;
    let exact = below.clone().all(|digit| digit == 0);
    // with zeros between the point and the digits, the digit that
    // decides the rounding is one of the zeros.
    let up = gap == 0 && below.next().is_some_and(|digit| digit >= 5);
    Some(Wide {
        negative: decimal.negative,
        magnitude: magnitude.checked_add(u128::from(up))?,
        exact,
    })
}

/// TRACE-15: the sum of two values that are not negative, times ten to
/// `power`, rounded half up once. The sum is exact: the digits below the
/// units place are added column by column and never rounded apart.
#[inline]
pub fn scaled_sum(a: &str, b: &str, power: u32) -> Option<u64> {
    if let (Some(a), Some(b)) = (plain(a), plain(b)) {
        // both are below ten to the 18th: the sum fits.
        return u64::try_from(widen(a + b, power)?).ok();
    }
    let (a, b) = (Decimal::new(a)?, Decimal::new(b)?);
    if a.negative || b.negative {
        return None;
    }
    let (whole_a, gap_a, below_a) = a.shift(power)?;
    let (whole_b, gap_b, below_b) = b.shift(power)?;
    let mut below_a = std::iter::repeat_n(0, gap_a).chain(below_a);
    let mut below_b = std::iter::repeat_n(0, gap_b).chain(below_b);
    // one column of the two fractions, from the tenths down. it holds
    // at most 18.
    let mut columns = std::iter::from_fn(|| match (below_a.next(), below_b.next()) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
    });
    let tenths = columns.next().unwrap_or(0);
    // the columns below carry into the tenths when the first one that
    // is not 9 holds more than 9. a column of two zeros ends the
    // search, so the zeros of an exponent are never walked.
    let carry = columns.find(|&column| column != 9).is_some_and(|c| c > 9);
    // the fractions add up to less than 2: this is 0, 1 or 2.
    let up = (tenths + u8::from(carry) + 5) / 10;
    let sum = whole_a.checked_add(whole_b)?.checked_add(u128::from(up))?;
    u64::try_from(sum).ok()
}

/// JSON-22 for a sum of fractions: the value times ten to `power` as a
/// whole part and `digits` more decimal digits, the last of them rounded
/// half up on the magnitude. Terms can then be added before anything is
/// rounded to a whole unit. Gives the sign, the whole part and the
/// fraction, which is below ten to `digits`.
#[inline]
pub fn split(text: &str, power: u32, digits: u32) -> Option<(bool, u64, u64)> {
    let wide = scaled_wide(text, power.checked_add(digits)?)?;
    let unit = 10u128.checked_pow(digits)?;
    let whole = u64::try_from(wide.magnitude / unit).ok()?;
    let fraction = u64::try_from(wide.magnitude % unit).ok()?;
    Some((wide.negative, whole, fraction))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_22_trace_15_a_sum_is_rounded_once() {
        for (a, b, power, expected) in [
            ("1.2346", "1.5006", 3, Some(2735)),
            ("0.0004", "0.0004", 3, Some(1)),
            ("0.0002", "0.0002", 3, Some(0)),
            ("0.00049", "0.00001", 3, Some(1)),
            ("0.000499", "0.0000009", 3, Some(0)),
            ("0.0004999", "0.0000001", 3, Some(1)),
            ("0.0009", "0.0009", 3, Some(2)),
            ("0.00075", "0.00075", 3, Some(2)),
            ("0.00074", "0.00075", 3, Some(1)),
            ("0.9", "0.9", 0, Some(2)),
            ("1e-2147483647", "0.4", 0, Some(0)),
            ("1e-2147483647", "0.5", 0, Some(1)),
            ("0.49999999999999999999", "1e-20", 0, Some(1)),
            ("0.49999999999999999999", "1e-21", 0, Some(0)),
            ("7", "5", 0, Some(12)),
            ("2e3", "1.5e1", 0, Some(2015)),
            ("18446744073709551", "0.615", 3, Some(u64::MAX)),
            ("18446744073709551", "0.6155", 3, None),
            ("18446744073709551", "1", 3, None),
            ("18446744073709551.6154", "0.0001", 3, None),
            ("1e200", "0", 0, None),
            ("-1", "2", 0, None),
            ("2", "-1", 0, None),
            ("2", "-0", 0, None),
            ("x", "1", 0, None),
        ] {
            assert_eq!(scaled_sum(a, b, power), expected, "{a} + {b} e{power}");
            assert_eq!(scaled_sum(b, a, power), expected, "{b} + {a} e{power}");
        }
    }

    fn message(flaw: Flaw) -> String {
        match flaw {
            Flaw::Malformed(what) => what.into_owned(),
            Flaw::Build(..) => panic!("not a syntax error"),
        }
    }

    /// Read a whole document by skipping it.
    fn check(doc: &str) -> Result<(), String> {
        let mut json = Json::new(doc, "test");
        json.skip().and_then(|()| json.end()).map_err(message)
    }

    #[test]
    fn json_13_14_strict_syntax() {
        for good in [
            "null",
            " true ",
            "false",
            "0",
            "-0",
            "-12.5e+3",
            "1E-2",
            "\"\"",
            "\"a\\n\\u00e9\\ud83d\\ude00\\\"\"",
            "[]",
            "{}",
            "[1,[2,{\"a\":[]}],\"x\"]",
            "{\"a\":{\"b\":[null,true]},\"a\":1}",
            "\t[\r\n1 , 2 ]\n",
        ] {
            assert_eq!(check(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            " ",
            "nul",
            "True",
            "NaN",
            "Infinity",
            "+1",
            "01",
            "1.",
            ".5",
            "1e",
            "1e+",
            "0x10",
            "-",
            "'a'",
            "\"a",
            "\"a\nb\"",
            "\"\\x\"",
            "\"\\u12\"",
            "\"\\u12g4\"",
            "[1,]",
            "[,1]",
            "[1 2]",
            "[1",
            "{\"a\":1,}",
            "{\"a\"}",
            "{\"a\" 1}",
            "{a:1}",
            "{1:1}",
            "{\"a\":}",
            "[1] 2",
            "[1]]",
            "{} {}",
            "// c\n1",
            "[1 /* c */]",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn json_27_34_errors_give_the_position_in_the_whole_document() {
        assert_eq!(
            check("[1,\n  2,\n  \"é\" x]"),
            Err("invalid test at line 3, column 7".into())
        );
        assert_eq!(check("{"), Err("invalid test at line 1, column 2".into()));
        // a value set aside keeps its place in the document.
        let mut json = Json::new("{\"a\":\n[1, true]}", "outer");
        json.object().unwrap();
        assert_eq!(json.key().unwrap().as_deref(), Some("a"));
        let mut inner = json.raw().unwrap().named("inner");
        assert_eq!(json.key().unwrap(), None);
        json.end().unwrap();
        inner.array().unwrap();
        assert!(inner.element().unwrap());
        assert_eq!(inner.unsigned().unwrap(), 1);
        assert!(inner.element().unwrap());
        assert_eq!(
            message(inner.unsigned().unwrap_err()),
            "invalid inner at line 2, column 5"
        );
    }

    #[test]
    fn json_20_35_strings_are_unescaped_and_borrowed_when_plain() {
        let read = |doc: &'static str| Json::new(doc, "test").string().unwrap();
        assert!(matches!(read("\"λ plain\""), Cow::Borrowed("λ plain")));
        assert_eq!(
            read(r#""a\"b\\c\/d\b\f\n\r\t""#),
            "a\"b\\c/d\u{8}\u{c}\n\r\t"
        );
        assert_eq!(read(r#""\u00e9\u00E9é""#), "ééé");
        assert_eq!(read(r#""x\ud83d\ude00y""#), "x😀y");
        // half a pair, in either half, and a pair in the wrong order.
        assert_eq!(read(r#""\ud83d""#), "\u{FFFD}");
        assert_eq!(read(r#""\ude00!""#), "\u{FFFD}!");
        assert_eq!(read(r#""\ud83d\u0041""#), "\u{FFFD}A");
        assert_eq!(read(r#""\ude00\ud83d""#), "\u{FFFD}\u{FFFD}");
        assert_eq!(read(r#""\u0000""#), "\0");
    }

    #[test]
    fn json_8_18_members_are_walked_in_any_order_and_unknown_ones_skipped() {
        let doc =
            r#"{"skip":{"deep":[1,{"x":"}"}]},"n":7,"also":"]","list":[true,false],"none":null}"#;
        let mut json = Json::new(doc, "test");
        let (mut n, mut list, mut none) = (0, Vec::new(), false);
        json.object().unwrap();
        while let Some(key) = json.key().unwrap() {
            match &*key {
                "n" => n = json.integer().unwrap(),
                "list" => {
                    json.array().unwrap();
                    while json.element().unwrap() {
                        list.push(json.boolean().unwrap());
                    }
                }
                "none" => none = json.null().unwrap(),
                _ => json.skip().unwrap(),
            }
        }
        json.end().unwrap();
        assert_eq!((n, list, none), (7, vec![true, false], true));
        assert_eq!(json.offset(), doc.len());
    }

    #[test]
    fn json_6_17_a_null_is_absent_and_another_value_is_read_or_set_aside() {
        let mut json = Json::new("[null, \"a\", null, [7]]", "test");
        json.array().unwrap();
        assert!(json.element().unwrap());
        assert_eq!(json.nullable(Json::string).unwrap(), None);
        assert!(json.element().unwrap());
        assert_eq!(json.nullable(Json::string).unwrap().as_deref(), Some("a"));
        assert!(json.element().unwrap());
        assert!(json.nullable_raw().unwrap().is_none());
        assert!(json.element().unwrap());
        let mut aside = json.nullable_raw().unwrap().unwrap();
        assert!(!json.element().unwrap());
        json.end().unwrap();
        aside.array().unwrap();
        assert!(aside.element().unwrap());
        assert_eq!(aside.unsigned().unwrap(), 7);
        // the value is still held to its kind.
        assert!(Json::new("7", "test").nullable(Json::string).is_err());
    }

    #[test]
    fn json_33_nesting_is_bounded_and_skipping_does_not_recurse() {
        let nested = |depth: usize, open: &str, close: &str| {
            format!("{}{}", open.repeat(depth), close.repeat(depth))
        };
        assert_eq!(check(&nested(128, "[", "]")), Ok(()));
        assert_eq!(
            check(&nested(128, "{\"a\":", "}").replace(":}", ":1}")),
            Ok(())
        );
        let error = check(&nested(129, "[", "]")).unwrap_err();
        assert_eq!(error, "invalid test at line 1, column 129");
        // far past the limit: refused at once, without using the stack.
        assert!(check(&"[".repeat(5_000_000)).is_err());
        // wide is fine.
        let wide = format!("[{}0]", "[[]],{\"a\":{}},".repeat(100_000));
        assert_eq!(check(&wide), Ok(()));
    }

    #[test]
    fn json_23_26_integers_are_written_as_integers() {
        let integer = |doc: &'static str| Json::new(doc, "test").integer().ok();
        let unsigned = |doc: &'static str| Json::new(doc, "test").unsigned().ok();
        assert_eq!(integer("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(integer("9223372036854775808"), None);
        assert_eq!(unsigned("18446744073709551615"), Some(u64::MAX));
        assert_eq!(unsigned("18446744073709551616"), None);
        for bad in ["1.0", "1e3", "\"12\"", "null", "true", "[1]"] {
            assert_eq!(integer(bad), None, "{bad}");
            assert_eq!(unsigned(bad), None, "{bad}");
        }
        assert_eq!(
            (unsigned("-0"), unsigned("-1"), integer("-0")),
            (None, None, Some(0))
        );
    }

    #[test]
    fn json_22_scaled_conversion_is_exact_and_rounds_half_up() {
        for (text, power, expected) in [
            ("1.2346", 3, Some(1235)),
            ("0.0004", 3, Some(0)),
            ("0.0005", 3, Some(1)),
            ("0.00049999999999999999999999", 3, Some(0)),
            ("1700000000123456.001", 3, Some(1_700_000_000_123_456_001)),
            (
                "1.700000000123456004e15",
                3,
                Some(1_700_000_000_123_456_004),
            ),
            ("18446744073709551.615", 3, Some(u64::MAX)),
            ("18446744073709551.6155", 3, None),
            ("18446744073709551616", 3, None),
            ("18446744073709551615", 0, Some(u64::MAX)),
            ("18446744073709551615.5", 0, None),
            ("1e200", 3, None),
            ("1e99999999999999999999", 0, None),
            ("0e99999999999999999999", 0, Some(0)),
            ("0.000e400", 6, Some(0)),
            ("1e-200", 3, Some(0)),
            ("1e-99999999999999999999", 0, Some(0)),
            ("5e-1", 0, Some(1)),
            ("4.9e-1", 0, Some(0)),
            ("12", 9, Some(12_000_000_000)),
            ("0012.50", 1, Some(125)),
            ("2E3", 0, Some(2000)),
            ("1.5e+1", 0, Some(15)),
            ("12345e-2", 0, Some(123)),
            ("12355e-2", 1, Some(1236)),
        ] {
            assert_eq!(
                scaled(text, power).map(|(_, value)| value),
                expected,
                "{text} e{power}"
            );
        }
        assert_eq!(scaled("-1.5", 0), Some((true, 2)));
        assert_eq!(scaled("-0", 0), Some((true, 0)));
        for bad in [
            "", "-", "abc", "1e", "1e+", "1.2.3", "\"12\"", "1 ", "+1", "١",
        ] {
            assert_eq!(scaled(bad, 0), None, "{bad}");
        }
    }

    #[test]
    fn json_22_split_keeps_digits_below_the_unit() {
        for (text, power, digits, expected) in [
            ("4e-7", 6, 9, Some((0, 400_000_000))),
            ("1.25", 6, 9, Some((1_250_000, 0))),
            ("0.000001", 6, 9, Some((1, 0))),
            ("4.1234567894", 6, 3, Some((4_123_456, 789))),
            ("4.1234567895", 6, 3, Some((4_123_456, 790))),
            // nines carry into the whole part.
            ("0.9995", 0, 3, Some((1, 0))),
            ("0.9994", 0, 3, Some((0, 999))),
            ("12", 0, 0, Some((12, 0))),
            ("12.5", 0, 0, Some((13, 0))),
            ("1e-99999999999999999999", 6, 9, Some((0, 0))),
            ("18446744073709551615", 0, 9, Some((u64::MAX, 0))),
            ("18446744073709551615.9999999995", 0, 9, None),
            ("1e25", 6, 9, None),
            ("1", 0, 20, Some((1, 0))),
            ("0.99999999999999999999", 0, 20, None),
            ("abc", 0, 3, None),
        ] {
            let got = split(text, power, digits).map(|(_, whole, fraction)| (whole, fraction));
            assert_eq!(got, expected, "{text} e{power} +{digits}");
        }
        assert_eq!(split("-0.5", 0, 1), Some((true, 0, 5)));
        // the same value as the rounded conversion when no digit is kept.
        for text in ["1.2346", "0.0005", "5e-1", "12355e-2"] {
            let (_, whole, _) = split(text, 3, 0).unwrap();
            assert_eq!(Some(whole), scaled(text, 3).map(|(_, value)| value));
        }
    }

    #[test]
    fn json_23_whole_numbers_in_any_spelling() {
        for (text, expected) in [
            ("1024", Some(1024)),
            ("1024.0", Some(1024)),
            ("2e3", Some(2000)),
            ("1.5e1", Some(15)),
            ("1500e-2", Some(15)),
            ("0.0", Some(0)),
            ("1.25", None),
            ("1.00001", None),
            ("1e-200", None),
            ("15e-1", None),
            ("1e200", None),
        ] {
            assert_eq!(whole(text).map(|(_, value)| value), expected, "{text}");
        }
        assert_eq!(whole("-3.0"), Some((true, 3)));
    }

    #[test]
    fn json_25_an_exponent_costs_nothing_to_convert() {
        // each of these once walked as many zeros as the exponent says.
        let started = std::time::Instant::now();
        for _ in 0..1000 {
            assert_eq!(whole("1e-99999999999"), None);
            assert_eq!(whole("0e-2147483647"), Some((false, 0)));
            assert_eq!(scaled("9e-2147483647", 9), Some((false, 0)));
            assert_eq!(scaled("1e2147483647", 0), None);
            assert_eq!(scaled_sum("1e-2147483647", "0.5", 0), Some(1));
            assert_eq!(scaled_sum("9e-99999999999", "0.49999999", 0), Some(0));
            assert_eq!(
                scaled_wide("0.0e99999999999", 27).map(|w| w.magnitude),
                Some(0)
            );
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn json_22_25_wide_conversion_keeps_128_bits_and_says_what_it_dropped() {
        let wide = |text, power| scaled_wide(text, power).map(|w| (w.magnitude, w.exact));
        // wherever the result fits 64 bits it is the result of `scaled`.
        for (text, power) in [
            ("1.2346", 3),
            ("0.0005", 3),
            ("0.00049999999999999999999999", 3),
            ("1.700000000123456004e15", 3),
            ("18446744073709551.615", 3),
            ("0e99999999999999999999", 0),
            ("1e-99999999999999999999", 0),
            ("5e-1", 0),
            ("4.9e-1", 0),
            ("0012.50", 1),
            ("12355e-2", 1),
            ("-1.5", 0),
        ] {
            let narrow = scaled(text, power).unwrap();
            let w = scaled_wide(text, power).unwrap();
            assert_eq!((w.negative, w.magnitude), (narrow.0, u128::from(narrow.1)));
        }
        for (text, power, expected) in [
            (
                "1700000000.123456789",
                27,
                Some((1_700_000_000_123_456_789 * 10u128.pow(18), true)),
            ),
            ("18446744073709551616", 0, Some((1 << 64, true))),
            (
                "340282366920938463463374607431768211455",
                0,
                Some((u128::MAX, true)),
            ),
            ("340282366920938463463374607431768211455.5", 0, None),
            ("340282366920938463463374607431768211456", 0, None),
            ("1e200", 0, None),
            ("1e99999999999999999999", 0, None),
            ("0.000e400", 6, Some((0, true))),
            // exact says what `whole` says, also for a point far to the left.
            ("1024.0", 0, Some((1024, true))),
            ("1.5e1", 0, Some((15, true))),
            ("1.00001", 0, Some((1, false))),
            ("1.5", 0, Some((2, false))),
            ("0.5", 0, Some((1, false))),
            ("0.05", 0, Some((0, false))),
            ("1e-200", 0, Some((0, false))),
            ("9e-99999999999999999999", 27, Some((0, false))),
            ("0e-99999999999999999999", 27, Some((0, true))),
            ("-0.0", 9, Some((0, true))),
        ] {
            assert_eq!(wide(text, power), expected, "{text} e{power}");
        }
        assert!(scaled_wide("-0", 0).unwrap().negative);
        for bad in ["", "-", "1e", "1.2.3", "\"12\"", "+1"] {
            assert_eq!(scaled_wide(bad, 0), None, "{bad}");
        }
    }
}
