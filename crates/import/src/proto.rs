//! Just enough of the protocol buffer wire format to read a message
//! field by field, without a schema compiler. Every read is checked
//! against the bytes that remain.

use crate::error::Flaw;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Value<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

const TRUNCATED: &str = "the message is cut short";

pub(crate) struct Fields<'a> {
    bytes: &'a [u8],
}

fn varint(bytes: &mut &[u8]) -> Result<u64, Flaw> {
    let mut value = 0u64;
    for i in 0..10 {
        let (&byte, rest) = bytes.split_first().ok_or(TRUNCATED)?;
        *bytes = rest;
        // the tenth byte holds the one bit that is left.
        if i == 9 && byte > 1 {
            break;
        }
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err("a number is longer than 64 bits".into())
}

fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8], Flaw> {
    let (head, rest) = bytes.split_at_checked(n).ok_or(TRUNCATED)?;
    *bytes = rest;
    Ok(head)
}

impl<'a> Fields<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// The next field number and its value, or `None` at the end.
    pub fn next(&mut self) -> Result<Option<(u64, Value<'a>)>, Flaw> {
        if self.bytes.is_empty() {
            return Ok(None);
        }
        let key = varint(&mut self.bytes)?;
        let value = match key & 7 {
            0 => Value::Varint(varint(&mut self.bytes)?),
            1 => {
                let raw = take(&mut self.bytes, 8)?;
                Value::Fixed64(u64::from_le_bytes(raw.try_into().expect("8 bytes")))
            }
            2 => {
                let len = varint(&mut self.bytes)?;
                let len = usize::try_from(len).map_err(|_| TRUNCATED)?;
                Value::Bytes(take(&mut self.bytes, len)?)
            }
            5 => {
                let raw = take(&mut self.bytes, 4)?;
                Value::Fixed32(u32::from_le_bytes(raw.try_into().expect("4 bytes")))
            }
            // groups are long deprecated. 6 and 7 mean nothing.
            _ => return Err("the message uses an unsupported wire type".into()),
        };
        Ok(Some((key >> 3, value)))
    }
}

impl<'a> Value<'a> {
    /// a number field must arrive as a varint.
    pub fn number(self) -> Result<u64, Flaw> {
        match self {
            Self::Varint(n) => Ok(n),
            _ => Err("a number field has the wrong wire type".into()),
        }
    }

    /// An `int64` field. Negative values arrive as ten-byte varints.
    #[allow(clippy::cast_possible_wrap)]
    pub fn signed(self) -> Result<i64, Flaw> {
        self.number().map(|n| n as i64)
    }

    /// A nested message, a string or bytes.
    pub fn bytes(self) -> Result<&'a [u8], Flaw> {
        match self {
            Self::Bytes(bytes) => Ok(bytes),
            _ => Err("a message or string field has the wrong wire type".into()),
        }
    }

    /// a repeated number field, packed or one value at a time.
    pub fn numbers(self, mut each: impl FnMut(u64)) -> Result<(), Flaw> {
        match self {
            Self::Varint(n) => each(n),
            Self::Bytes(mut packed) => {
                while !packed.is_empty() {
                    each(varint(&mut packed)?);
                }
            }
            _ => return Err("a repeated number field has the wrong wire type".into()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(bytes: &[u8]) -> Result<Vec<(u64, Value<'_>)>, Flaw> {
        let mut fields = Fields::new(bytes);
        let mut out = Vec::new();
        while let Some(field) = fields.next()? {
            out.push(field);
        }
        Ok(out)
    }

    #[test]
    fn pprof_reads_each_wire_type_and_refuses_the_rest() {
        let bytes = [
            0x08, 0x96, 0x01, // field 1, varint 150
            0x12, 0x02, b'h', b'i', // field 2, two bytes
            0x19, 1, 0, 0, 0, 0, 0, 0, 0, // field 3, fixed64
            0x25, 2, 0, 0, 0, // field 4, fixed32
        ];
        assert_eq!(
            all(&bytes).unwrap(),
            [
                (1, Value::Varint(150)),
                (2, Value::Bytes(b"hi")),
                (3, Value::Fixed64(1)),
                (4, Value::Fixed32(2)),
            ]
        );
        for wire in [3, 4, 6, 7] {
            assert!(all(&[0x08 | wire, 0]).is_err(), "{wire}");
        }
    }

    #[test]
    fn pprof_a_varint_has_at_most_64_bits() {
        let max = [
            0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        assert_eq!(all(&max).unwrap(), [(1, Value::Varint(u64::MAX))]);
        let mut over = max;
        over[10] = 0x02;
        assert!(all(&over).is_err());
        let mut longer = max.to_vec();
        longer[10] = 0x81;
        longer.push(0);
        assert!(all(&longer).is_err());
        assert_eq!(Value::Varint(u64::MAX).signed().unwrap(), -1);
    }

    #[test]
    fn pprof_truncation_is_an_error_at_every_byte() {
        let bytes = [
            0x08, 0x96, 0x01, 0x12, 0x02, b'h', b'i', 0x19, 1, 0, 0, 0, 0, 0, 0, 0, 0x25, 2, 0, 0,
            0,
        ];
        let whole = [0, 3, 7, 16, 21];
        for cut in 0..=bytes.len() {
            assert_eq!(all(&bytes[..cut]).is_ok(), whole.contains(&cut), "{cut}");
        }
        // a length that runs past the end, and one that does not fit usize.
        assert!(all(&[0x12, 0x05, b'h']).is_err());
        let huge = [
            0x12, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        assert!(all(&huge).is_err());
    }

    #[test]
    fn packed_profile_numbers_preserve_mixed_widths_and_order() {
        // Profile location IDs and values can occupy different varint widths
        // within one repeated field. The encoder below is the ordinary
        // base-128 arithmetic reference, independent of our decoder.
        let mut expected: Vec<u64> = (0..=127).collect();
        for bits in (7..64).step_by(7) {
            let boundary = 1u64 << bits;
            expected.extend([boundary - 1, boundary, boundary + 1, 0, 7]);
        }
        expected.extend([u64::MAX, u64::MAX >> 1, 1u64 << 63, 1]);
        let mut bytes = Vec::new();
        for &number in &expected {
            let mut n = number;
            while n >= 128 {
                bytes.push(u8::try_from(n % 128).unwrap() + 128);
                n /= 128;
            }
            bytes.push(u8::try_from(n).unwrap());
        }
        let mut got = Vec::new();
        Value::Bytes(&bytes).numbers(|n| got.push(n)).unwrap();
        assert_eq!(got, expected);
        // A scalar stream must produce the same callback order.
        got.clear();
        for &n in &expected {
            Value::Varint(n).numbers(|n| got.push(n)).unwrap();
        }
        assert_eq!(got, expected);
    }

    #[test]
    fn pprof_repeated_numbers_come_packed_or_single() {
        let collect = |value: Value<'_>| {
            let mut out = Vec::new();
            value.numbers(|n| out.push(n)).map(|()| out)
        };
        assert_eq!(collect(Value::Varint(7)).unwrap(), [7]);
        assert_eq!(
            collect(Value::Bytes(&[1, 0x96, 0x01, 3])).unwrap(),
            [1, 150, 3]
        );
        assert_eq!(collect(Value::Bytes(&[])).unwrap(), [0u64; 0]);
        assert!(collect(Value::Bytes(&[0x96])).is_err());
        assert!(collect(Value::Fixed32(1)).is_err());
        assert!(Value::Bytes(b"x").number().is_err());
        assert!(Value::Varint(1).bytes().is_err());
        assert!(Value::Fixed64(1).number().is_err());
    }
}
