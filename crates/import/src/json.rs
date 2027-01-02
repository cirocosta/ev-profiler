//! A pull reader over JSON text, and exact decimal conversion.
//!
//! The reader never builds a tree. A decoder walks the members it knows
//! and skips the rest, so memory follows what the decoder keeps and not
//! what the file holds. A value can be set aside with [`Json::raw`] and
//! read later; positions in errors stay positions in the whole document.

use crate::error::Flaw;
use crate::position::Position;
use std::borrow::Cow;

/// how deep arrays and objects may nest.
pub(crate) const MAX_DEPTH: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueKind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

/// Where the whitespace at `at` ends.
#[inline]
fn blank(bytes: &[u8], mut at: usize) -> usize {
    while let Some(b' ' | b'\t' | b'\n' | b'\r') = bytes.get(at) {
        at += 1;
    }
    at
}

// what follows is the syntax. each gives where a part ends that begins
// at `at`, or the place that is wrong. a place is all there is to say
// of an error until it is told, so walking a document moves two words.

/// How many of the next eight bytes are digits before the first that is
/// not, and those bytes, the first the lowest. `None` near the end.
#[inline]
fn eight_digits(bytes: &[u8], at: usize) -> Option<(u32, u64)> {
    let next = u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?);
    // a digit is 0x30 to 0x39: nothing is left of it above 9. a carry can
    // mark a byte wrongly, but only above one that is marked rightly.
    let value = next ^ eight(b'0');
    let other = (value.wrapping_add(eight(0x80 - 10)) | value) & eight(0x80);
    Some((other.trailing_zeros() / 8, value))
}

/// The number that eight digits write, the first the lowest byte. Pairs
/// are added up, then pairs of pairs, and then the two halves.
#[inline]
fn together(digits: u64) -> u64 {
    let pairs = (digits * 10 + (digits >> 8)) & 0x00ff_00ff_00ff_00ff;
    let fours = (pairs * 100 + (pairs >> 16)) & 0x0000_ffff_0000_ffff;
    (fours * 10_000 + (fours >> 32)) & 0xffff_ffff
}

/// An integer of one to seven digits with what ends a value right after
/// it, and its end. `None` says nothing of what is there.
#[inline]
fn few_digits(bytes: &[u8], at: usize) -> Option<(u64, usize)> {
    let (count @ 1..=7, digits) = eight_digits(bytes, at)? else {
        return None;
    };
    let end = at + count as usize;
    let ended = matches!(bytes.get(end), Some(b',' | b']' | b'}'));
    // only zero itself starts with one.
    (ended && (digits & 0xff != 0 || count == 1))
        .then(|| (together(digits << (64 - 8 * count)), end))
}

/// Pass over integers of an array, from the comma at `at` to a later
/// one or the same: between the two there are only integers and commas,
/// as JSON has them. Eight bytes are judged at once, and the first
/// eight that hold anything else are left to the caller.
fn integers(bytes: &[u8], mut at: usize) -> usize {
    // the high bit of each byte that is zero, and of no other.
    let zero = |word: u64| !(((word & eight(0x7f)) + eight(0x7f)) | word) & eight(0x80);
    let mut last = at;
    // what the last byte of the eight before was: a comma, and a zero
    // that an integer starts with.
    let (mut comma_before, mut zero_before) = (0, 0);
    while let Some(next) = bytes.get(at..).and_then(<[u8]>::first_chunk) {
        let word = u64::from_le_bytes(*next);
        let value = word ^ eight(b'0');
        let other = (((value & eight(0x7f)) + eight(0x80 - 10)) | value) & eight(0x80);
        let comma = zero(word ^ eight(b','));
        let starts = comma << 8 | comma_before;
        let zeros = zero(value) & starts;
        // a comma ends an integer, and after a zero nothing else may come.
        if other != comma || comma & starts != 0 || (zeros << 8 | zero_before) & !other != 0 {
            break;
        }
        if comma != 0 {
            last = at + 7 - comma.leading_zeros() as usize / 8;
        }
        (comma_before, zero_before) = (comma >> 56, zeros >> 56);
        at += 8;
    }
    last
}

/// The digits from `at` on, which may be none.
#[inline]
fn digits(bytes: &[u8], mut at: usize) -> usize {
    while let Some((count, _)) = eight_digits(bytes, at) {
        at += count as usize;
        if count < 8 {
            return at;
        }
    }
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    at
}

#[inline]
fn number(bytes: &[u8], at: usize) -> Result<usize, usize> {
    // at least one digit.
    let some = |at| match digits(bytes, at) {
        end if end == at => Err(at),
        end => Ok(end),
    };
    let start = at + usize::from(bytes.get(at) == Some(&b'-'));
    let mut at = match bytes.get(start) {
        Some(b'0') => start + 1,
        _ => some(start)?,
    };
    if bytes.get(at) == Some(&b'.') {
        at = some(at + 1)?;
    }
    if let Some(b'e' | b'E') = bytes.get(at) {
        let sign = matches!(bytes.get(at + 1), Some(b'+' | b'-'));
        at = some(at + 1 + usize::from(sign))?;
    }
    // `01` and `1x` are not numbers.
    match bytes.get(at) {
        Some(byte) if byte.is_ascii_alphanumeric() => Err(at),
        _ => Ok(at),
    }
}

/// One byte eight times.
const fn eight(byte: u8) -> u64 {
    u64::from_ne_bytes([byte; 8])
}

/// The high bit of each byte of `word` that is below `bound`, which is
/// at most 128. A borrow can mark a byte wrongly, but only above one
/// that is marked rightly, and the lowest is the one that is asked for.
#[inline]
fn below(word: u64, bound: u8) -> u64 {
    word.wrapping_sub(eight(bound)) & !word & eight(0x80)
}

/// The first place from `at` on where a byte is wanted, or the end.
/// `wanted` marks the high bits of such bytes in eight of them.
#[inline]
fn seek(bytes: &[u8], mut at: usize, wanted: impl Fn(u64) -> u64) -> usize {
    while let Some(next) = bytes.get(at..).and_then(<[u8]>::first_chunk) {
        let found = wanted(u64::from_le_bytes(*next));
        if found != 0 {
            return at + found.trailing_zeros() as usize / 8;
        }
        at += 8;
    }
    // the last few, with a byte after them that no test wants.
    while at < bytes.len() && wanted(eight(b' ') - u64::from(b' ') + u64::from(bytes[at])) == 0 {
        at += 1;
    }
    at
}

/// Where the text at `at` has a quote, a backslash or a control
/// character, or ends.
#[inline]
fn plain_text(bytes: &[u8], at: usize) -> usize {
    seek(bytes, at, |word| {
        below(word ^ eight(b'"'), 1) | below(word ^ eight(b'\\'), 1) | below(word, 0x20)
    })
}

/// [`value`] for a value that is known to be JSON: only the end is
/// looked for, and what is between the brackets is not read.
fn known_value(bytes: &[u8], at: usize) -> usize {
    let mut at = blank(bytes, at);
    let mut depth = 0u32;
    loop {
        match bytes.get(at) {
            Some(b'"') => {
                at += 1;
                loop {
                    at = seek(bytes, at, |word| {
                        below(word ^ eight(b'"'), 1) | below(word ^ eight(b'\\'), 1)
                    });
                    if bytes.get(at) != Some(&b'\\') {
                        break;
                    }
                    at += 2;
                }
            }
            Some(b'{' | b'[') => depth += 1,
            Some(b'}' | b']') => depth -= 1,
            // a number or a word ends before what is not of one.
            _ => {
                while bytes
                    .get(at)
                    .is_some_and(|byte| !matches!(byte, b',' | b']' | b'}' | 0..=b' '))
                {
                    at += 1;
                }
                return at;
            }
        }
        at += 1;
        if depth == 0 {
            return at;
        }
        // a column of numbers has neither a quote nor a bracket for long.
        // a block is tested without an early exit, which the compiler
        // turns into a few wide instructions.
        if bytes[at - 1] == b'[' {
            while let Some(block) = bytes.get(at..).and_then(<[u8]>::first_chunk::<32>)
                && block.iter().fold(0, |found, &byte| {
                    found | u8::from(byte == b'"') | u8::from(byte | 0x26 == 0x7f)
                }) == 0
            {
                at += 32;
            }
        }
        // outside of strings the four brackets are the only bytes that
        // these bits make 0x7f.
        at = seek(bytes, at, |word| {
            below(word ^ eight(b'"'), 1) | below((word | eight(0x26)) ^ eight(0x7f), 1)
        });
    }
}

/// The closing quote of the string whose text begins at `at`.
#[inline]
fn text(bytes: &[u8], mut at: usize) -> Result<usize, usize> {
    loop {
        at = plain_text(bytes, at);
        match bytes.get(at) {
            Some(b'"') => return Ok(at),
            Some(b'\\') => at = escape(bytes, at + 1)?.1,
            // control characters must be escaped.
            _ => return Err(at),
        }
    }
}

/// The character an escape stands for and where the text goes on.
/// `at` is the byte after the backslash.
fn escape(bytes: &[u8], at: usize) -> Result<(char, usize), usize> {
    let hex = |at: usize| -> Option<u32> {
        bytes.get(at..at + 4)?.iter().try_fold(0, |value, &b| {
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
            let unit = hex(at + 1).ok_or(at)?;
            // a pair of surrogates is one character. half a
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
        _ => return Err(at),
    };
    Ok((c, at + 1))
}

#[inline]
fn word(bytes: &[u8], at: usize, word: &str) -> Result<usize, usize> {
    let end = at + word.len();
    match bytes.get(at..end) {
        Some(found) if found == word.as_bytes() => Ok(end),
        _ => Err(at),
    }
}

/// The name of a member and the colon after it.
#[inline]
fn name(bytes: &[u8], at: usize) -> Result<usize, usize> {
    let at = blank(bytes, at);
    if bytes.get(at) != Some(&b'"') {
        return Err(at);
    }
    let at = blank(bytes, text(bytes, at + 1)? + 1);
    match bytes.get(at) {
        Some(b':') => Ok(at + 1),
        _ => Err(at),
    }
}

/// One value of any kind, which may nest `room` deep. Nested values are
/// walked in a loop, not by recursion.
fn value(bytes: &[u8], mut at: usize, room: u32) -> Result<usize, usize> {
    // one bit per open level, the innermost the lowest: set for an
    // object.
    let mut objects = 0u128;
    let mut depth = 0;
    loop {
        at = blank(bytes, at);
        match bytes.get(at) {
            Some(b'"') => at = text(bytes, at + 1)? + 1,
            Some(b'-' | b'0'..=b'9') => {
                at = number(bytes, at)?;
                // a column of numbers is most of a large document, and
                // the next one mostly follows its comma at once.
                if depth > 0 && objects & 1 == 0 && bytes.get(at) == Some(&b',') {
                    at = integers(bytes, at);
                    while let Some([b',', b'-' | b'0'..=b'9']) = bytes.get(at..at + 2) {
                        at = number(bytes, at + 1)?;
                    }
                }
            }
            Some(&open @ (b'{' | b'[')) if depth < room => {
                let inside = blank(bytes, at + 1);
                // the closing brackets come two after the opening ones.
                if bytes.get(inside) == Some(&(open + 2)) {
                    at = inside + 1;
                } else {
                    let object = open == b'{';
                    objects = objects << 1 | u128::from(object);
                    depth += 1;
                    at = if object { name(bytes, inside)? } else { inside };
                    continue;
                }
            }
            Some(b't') => at = word(bytes, at, "true")?,
            Some(b'f') => at = word(bytes, at, "false")?,
            Some(b'n') => at = word(bytes, at, "null")?,
            _ => return Err(at),
        }
        // close what ends with this value, up to a comma.
        while depth > 0 {
            at = blank(bytes, at);
            let object = objects & 1 == 1;
            match bytes.get(at) {
                Some(b',') if object => {
                    at = name(bytes, at + 1)?;
                    break;
                }
                Some(b',') => {
                    at += 1;
                    break;
                }
                Some(b'}') if object => {}
                Some(b']') if !object => {}
                _ => return Err(at),
            }
            at += 1;
            objects >>= 1;
            depth -= 1;
        }
        if depth == 0 {
            return Ok(at);
        }
    }
}

#[derive(Clone)]
pub(crate) struct Json<'a> {
    doc: &'a str,
    at: usize,
    /// the part being decoded, for messages.
    what: &'static str,
    depth: u32,
    /// nothing was read yet in the innermost open array or object.
    first: bool,
    /// what is read was walked before, and is JSON.
    known: bool,
}

impl<'a> Json<'a> {
    pub fn new(doc: &'a str) -> Self {
        Self {
            doc,
            at: 0,
            what: "JSON",
            depth: 0,
            first: false,
            known: false,
        }
    }

    /// The reader of a document that is JSON to its end, as another
    /// reader found.
    pub fn known(mut self) -> Self {
        self.known = true;
        self
    }

    /// Name the part that is read from here on.
    pub fn about(&mut self, what: &'static str) -> &mut Self {
        self.what = what;
        self
    }

    /// The same reader under another name, for a value set aside.
    pub fn named(mut self, what: &'static str) -> Self {
        self.what = what;
        self
    }

    /// The byte offset of the next unread byte.
    pub fn offset(&self) -> usize {
        self.at
    }

    /// The document from byte `start` to the next unread one.
    pub fn since(&self, start: usize) -> &'a str {
        &self.doc[start..self.at]
    }

    /// the position of a byte offset, counted in the whole
    /// document.
    pub fn position(&self, at: usize) -> Position {
        Position::of(self.doc, at)
    }

    /// a message that holds a position and nothing of the
    /// document.
    #[cold]
    pub fn invalid_at(&self, at: usize) -> Flaw {
        format!("invalid {} at {}", self.what, self.position(at)).into()
    }

    pub fn invalid(&self) -> Flaw {
        self.invalid_at(self.at)
    }

    #[inline]
    fn byte(&self) -> Option<u8> {
        self.doc.as_bytes().get(self.at).copied()
    }

    #[inline]
    fn space(&mut self) {
        self.at = blank(self.doc.as_bytes(), self.at);
    }

    /// Go on after a value, or fail at the place that is wrong.
    #[inline]
    fn pass(&mut self, end: Result<usize, usize>) -> Result<(), Flaw> {
        self.at = end.map_err(|at| self.invalid_at(at))?;
        self.first = false;
        Ok(())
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
    pub fn ended(&mut self) -> bool {
        self.space();
        self.at == self.doc.len()
    }

    /// Nothing but whitespace may follow the top-level value.
    pub fn end(&mut self) -> Result<(), Flaw> {
        if self.ended() {
            Ok(())
        } else {
            Err(self.invalid())
        }
    }

    fn literal(&mut self, literal: &str) -> Result<(), Flaw> {
        self.pass(word(self.doc.as_bytes(), self.at, literal))
    }

    /// Consume a `null` if that is what comes next.
    pub fn null(&mut self) -> Result<bool, Flaw> {
        if self.peek()? != ValueKind::Null {
            return Ok(false);
        }
        self.literal("null")?;
        Ok(true)
    }

    /// a member that is `null` is absent. Any other value is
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

    /// set a value aside to be read later, unless it
    /// is `null`.
    pub fn nullable_raw(&mut self) -> Result<Option<Json<'a>>, Flaw> {
        self.nullable(Self::raw)
    }

    pub fn boolean(&mut self) -> Result<bool, Flaw> {
        self.space();
        let value = self.byte() == Some(b't');
        self.literal(if value { "true" } else { "false" })?;
        Ok(value)
    }

    /// The text of a number, checked against the JSON grammar and not
    /// converted. Conversion is decimal arithmetic on this text, so a
    /// value never passes through floating point.
    #[inline]
    pub fn number(&mut self) -> Result<&'a str, Flaw> {
        self.space();
        let start = self.at;
        self.pass(number(self.doc.as_bytes(), start))?;
        Ok(self.since(start))
    }

    /// A number written as an integer: no fraction and no exponent, even
    /// when the value would be whole.
    pub fn integer(&mut self) -> Result<i64, Flaw> {
        self.space();
        let start = self.at;
        let text = self.number()?;
        text.parse().map_err(|_| self.invalid_at(start))
    }

    /// An integer that is not negative. `-0` is refused too.
    #[inline]
    pub fn unsigned(&mut self) -> Result<u64, Flaw> {
        self.space();
        let start = self.at;
        // the few digits of an index or a count, and what ends them.
        // anything else is read as a number first.
        let bytes = self.doc.as_bytes();
        if let Some((value, end)) = few_digits(bytes, start) {
            self.pass(Ok(end))?;
            return Ok(value);
        }
        let (mut at, mut value) = (start, 0);
        while let Some(digit @ b'0'..=b'9') = bytes.get(at)
            && at < start + 19
        {
            value = value * 10 + u64::from(digit - b'0');
            at += 1;
        }
        if let Some(b',' | b']' | b'}') = bytes.get(at)
            && (bytes[start] != b'0' && at > start || at == start + 1)
        {
            self.pass(Ok(at))?;
            return Ok(value);
        }
        let text = self.number()?;
        text.parse().map_err(|_| self.invalid_at(start))
    }

    /// An integer of a few digits that is the next element of an array,
    /// with no space before or after it. `None` consumes nothing and
    /// says nothing of what is there.
    #[inline]
    pub fn few_element(&mut self) -> Option<u64> {
        if !self.first && self.byte() != Some(b',') {
            return None;
        }
        let at = self.at + usize::from(!self.first);
        let (value, end) = few_digits(self.doc.as_bytes(), at)?;
        self.at = end;
        self.first = false;
        Some(value)
    }

    /// [`Json::few_element`] for a value that stands at the reader.
    #[inline]
    pub fn few(&mut self) -> Option<u64> {
        let (value, end) = few_digits(self.doc.as_bytes(), self.at)?;
        self.at = end;
        self.first = false;
        Some(value)
    }

    /// The next element of an array of integers that are not negative,
    /// or `None` when the array is closed: [`Json::element`] and
    /// [`Json::unsigned`] in one step where no space is between.
    #[inline]
    pub fn unsigned_element(&mut self) -> Result<Option<u64>, Flaw> {
        if let Some(value) = self.few_element() {
            return Ok(Some(value));
        }
        if self.element()? {
            self.unsigned().map(Some)
        } else {
            Ok(None)
        }
    }

    /// Fast path for a known JSON object with just one unsigned member,
    /// where the caller supplies the exact opening bytes including its key
    /// and colon. Other shapes must be decoded with object/key.
    pub fn compact_unsigned_object(&self, prefix: &[u8]) -> Option<u64> {
        if !self.known || !self.doc.as_bytes().get(self.at..)?.starts_with(prefix) {
            return None;
        }
        let mut value = self.clone();
        value.at += prefix.len();
        let number = value.unsigned().ok()?;
        (value.byte() == Some(b'}')).then_some(number)
    }

    /// A string, with its escapes resolved.
    #[inline]
    pub fn string(&mut self) -> Result<Cow<'a, str>, Flaw> {
        self.space();
        if self.byte() != Some(b'"') {
            return Err(self.invalid());
        }
        let start = self.at + 1;
        let end = plain_text(self.doc.as_bytes(), start);
        if self.doc.as_bytes().get(end) == Some(&b'"') {
            self.pass(Ok(end + 1))?;
            return Ok(Cow::Borrowed(&self.doc[start..end]));
        }
        self.unescaped(start).map(Cow::Owned)
    }

    /// The string whose text begins at `at`, without its escapes.
    fn unescaped(&mut self, mut at: usize) -> Result<String, Flaw> {
        let bytes = self.doc.as_bytes();
        let mut out = String::new();
        loop {
            let end = plain_text(bytes, at);
            out.push_str(&self.doc[at..end]);
            match bytes.get(end) {
                Some(b'"') => {
                    self.pass(Ok(end + 1))?;
                    return Ok(out);
                }
                Some(b'\\') => {
                    let (c, next) = escape(bytes, end + 1).map_err(|at| self.invalid_at(at))?;
                    out.push(c);
                    at = next;
                }
                // control characters must be escaped.
                _ => return Err(self.invalid_at(end)),
            }
        }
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
    #[inline]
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
    pub fn object(&mut self) -> Result<(), Flaw> {
        self.open(b'{')
    }

    /// The name of the next member, whose value must then be read or
    /// skipped. `None` when the object is closed.
    #[inline]
    pub fn key(&mut self) -> Result<Option<Cow<'a, str>>, Flaw> {
        if !self.next(b'}')? {
            return Ok(None);
        }
        self.key_after_next().map(Some)
    }

    /// Chrome event keys are commonly two to four lowercase ASCII
    /// letters, immediately followed by the colon. Only this complete
    /// lexical token can skip the ordinary string and whitespace reader.
    /// Other keys use exactly the same continuation after `next`.
    #[inline]
    pub fn compact_event_key(&mut self) -> Result<Option<Cow<'a, str>>, Flaw> {
        if !self.next(b'}')? {
            return Ok(None);
        }
        let start = self.at;
        let letters = match self.doc.as_bytes().get(start..) {
            Some([b'"', b'a'..=b'z', b'a'..=b'z', b'"', b':', ..]) => 2,
            Some([b'"', b'a'..=b'z', b'a'..=b'z', b'a'..=b'z', b'"', b':', ..]) => 3,
            Some(
                [
                    b'"',
                    b'a'..=b'z',
                    b'a'..=b'z',
                    b'a'..=b'z',
                    b'a'..=b'z',
                    b'"',
                    b':',
                    ..,
                ],
            ) => 4,
            _ => return self.key_after_next().map(Some),
        };
        // The matched prefix is ASCII, so both slice boundaries are
        // UTF-8 boundaries. The full token includes its closing colon.
        let end = start + letters + 1;
        self.at = end + 2;
        self.first = false;
        Ok(Some(Cow::Borrowed(&self.doc[start + 1..end])))
    }

    #[inline]
    fn key_after_next(&mut self) -> Result<Cow<'a, str>, Flaw> {
        let key = self.string()?;
        self.space();
        if self.byte() != Some(b':') {
            return Err(self.invalid());
        }
        self.at += 1;
        Ok(key)
    }

    /// Enter an array. Follow with [`Json::element`] until it is false.
    pub fn array(&mut self) -> Result<(), Flaw> {
        self.open(b'[')
    }

    /// Whether another element follows, which must then be read or
    /// skipped. False when the array is closed.
    #[inline]
    pub fn element(&mut self) -> Result<bool, Flaw> {
        self.next(b']')
    }

    /// Pass over one value of any kind. Its syntax is checked unless it
    /// is known.
    pub fn skip(&mut self) -> Result<(), Flaw> {
        let bytes = self.doc.as_bytes();
        self.pass(if self.known {
            Ok(known_value(bytes, self.at))
        } else {
            value(bytes, self.at, MAX_DEPTH - self.depth)
        })
    }

    /// Set one value aside: pass over it and give a reader that stands
    /// at its start.
    pub fn raw(&mut self) -> Result<Json<'a>, Flaw> {
        self.space();
        let mut value = self.clone();
        value.first = false;
        self.skip()?;
        value.known = true;
        Ok(value)
    }
}

/// A JSON number as sign and digits, with the decimal point moved by
/// the exponent.
struct Decimal<'a> {
    negative: bool,
    /// the digits before the point, and those after it.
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

/// A number without an exponent and of at most 18 digits, as nearly all
/// are: its digits as one integer, and how many follow the point. Its
/// arithmetic is that of integers, and no digit is walked twice.
#[derive(Clone, Copy)]
struct Short {
    negative: bool,
    digits: u64,
    after: u32,
}

impl Short {
    /// `None` also for what is no number: [`Decimal`] tells.
    #[inline]
    fn new(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let (negative, bytes) = match bytes {
            [b'-', rest @ ..] => (true, rest),
            _ => (false, bytes),
        };
        // 18 digits and a point.
        if bytes.len() > 19 || !bytes.first()?.is_ascii_digit() {
            return None;
        }
        let (mut digits, mut point) = (0u64, None);
        for (i, &byte) in bytes.iter().enumerate() {
            match byte {
                b'0'..=b'9' => digits = digits * 10 + u64::from(byte - b'0'),
                b'.' if point.is_none() => point = Some(i),
                _ => return None,
            }
        }
        let after = point.map_or(0, |point| bytes.len() - 1 - point);
        (bytes.len() - usize::from(point.is_some()) <= 18).then_some(Self {
            negative,
            digits,
            after: u32::try_from(after).ok()?,
        })
    }

    /// The value times ten to `power`: whole, and what is left in units
    /// of the last digit, with how many of them make a whole one.
    #[inline]
    fn shift(self, power: u32) -> Option<(u128, u64, u64)> {
        if let Some(down) = self.after.checked_sub(power) {
            // at most 18 digits follow the point.
            let unit = 10u64.pow(down);
            return Some((u128::from(self.digits / unit), self.digits % unit, unit));
        }
        let up = power - self.after;
        let whole = match self.digits {
            0 => 0,
            digits => u128::from(digits).checked_mul(10u128.checked_pow(up)?)?,
        };
        Some((whole, 0, 1))
    }
}

/// the value times ten to `power`, rounded half up on the
/// magnitude. Gives the sign and the magnitude, or `None` when the text
/// is not a number or the result does not fit. Nothing wraps or
/// saturates.
pub(crate) fn scaled(text: &str, power: u32) -> Option<(bool, u64)> {
    let wide = scaled_wide(text, power)?;
    Some((wide.negative, u64::try_from(wide.magnitude).ok()?))
}

/// a value that must be whole, in any spelling.
pub(crate) fn whole(text: &str) -> Option<(bool, u64)> {
    let wide = scaled_wide(text, 0).filter(|wide| wide.exact)?;
    Some((wide.negative, u64::try_from(wide.magnitude).ok()?))
}

/// A number converted by [`scaled_wide`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Wide {
    pub negative: bool,
    pub magnitude: u128,
    /// no digit but zero was dropped below the last place kept.
    pub exact: bool,
}

/// [`scaled`] at 128 bits, for a decoder that keeps digits below its
/// unit and adds values up before it rounds them. It also says whether
/// the rounding dropped anything, which tells a whole value from one
/// with a fraction, and zero from a value too small to keep. The work
/// follows the length of the text, never the size of the exponent.
pub(crate) fn scaled_wide(text: &str, power: u32) -> Option<Wide> {
    if let Some(short) = Short::new(text) {
        let (whole, rest, unit) = short.shift(power)?;
        return Some(Wide {
            negative: short.negative,
            magnitude: whole + u128::from(rest >= unit.div_ceil(2)),
            exact: rest == 0,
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

/// the sum of two values that are not negative, times ten to
/// `power`, rounded half up once. The sum is exact: the digits below the
/// units place are added column by column and never rounded apart.
pub(crate) fn scaled_sum(a: &str, b: &str, power: u32) -> Option<u64> {
    if let (Some(a), Some(b)) = (Short::new(a), Short::new(b)) {
        if a.negative || b.negative {
            return None;
        }
        let (whole_a, rest_a, unit_a) = a.shift(power)?;
        let (whole_b, rest_b, unit_b) = b.shift(power)?;
        // the smaller of two powers of ten divides the larger.
        let unit = unit_a.max(unit_b);
        let rest = rest_a * (unit / unit_a) + rest_b * (unit / unit_b);
        let up = (rest + unit / 2) / unit;
        return u64::try_from(whole_a.checked_add(whole_b)?.checked_add(up.into())?).ok();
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

/// For a sum of fractions: the value times ten to `power` as a whole
/// part and `digits` more decimal digits, the last of them rounded half
/// up on the magnitude. Terms can then be added before anything is
/// rounded to a whole unit. Gives the sign, the whole part and the
/// fraction, which is below ten to `digits`.
pub(crate) fn split(text: &str, power: u32, digits: u32) -> Option<(bool, u64, u64)> {
    if let Some(short) = Short::new(text)
        && let Some(room) = digits.checked_sub(short.after.saturating_sub(power))
        && room <= 18
    {
        // every digit is kept.
        let (whole, rest, _) = short.shift(power)?;
        let fraction = rest.checked_mul(10u64.pow(room))?;
        return Some((short.negative, u64::try_from(whole).ok()?, fraction));
    }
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
    fn compact_event_keys_match_ordinary_keys_and_offsets() {
        for doc in [
            r#"{"ab":1,"abc":2,"abcd":3,"a":4,"abcde":5,"AB":true,"é":"value","":null,"ab":6}"#,
            r#"{ "ab" : 1, "abc":2, "abcd" :3, "a" : {}, "abcde":[]} "#,
            r#"{"a\u0062":1,"ab\u0063":2,"abc\u0064":3,"abcdefghijklmnopqrst":true}"#,
            "{}",
        ] {
            for known in [false, true] {
                let json = Json::new(doc);
                let mut ordinary = if known { json.known() } else { json };
                let mut compact = ordinary.clone();
                ordinary.object().unwrap();
                compact.object().unwrap();
                loop {
                    let expected = ordinary.key().unwrap();
                    let actual = compact.compact_event_key().unwrap();
                    assert_eq!(expected, actual, "{doc}");
                    assert_eq!(ordinary.offset(), compact.offset(), "{doc}");
                    if expected.is_none() {
                        break;
                    }
                    ordinary.skip().unwrap();
                    compact.skip().unwrap();
                    assert_eq!(ordinary.offset(), compact.offset(), "{doc}");
                }
                ordinary.end().unwrap();
                compact.end().unwrap();
            }
        }
        for input in [r#"{"ab" 1}"#, r#"{"abc"#, r#"{"abcd"}"#, r#"{"abcdef""#] {
            let mut ordinary = Json::new(input);
            let mut compact = ordinary.clone();
            ordinary.object().unwrap();
            compact.object().unwrap();
            let expected = ordinary.key().unwrap_err().in_format("test").to_string();
            let actual = compact
                .compact_event_key()
                .unwrap_err()
                .in_format("test")
                .to_string();
            assert_eq!(expected, actual, "{input}");
        }
    }

    #[test]
    fn compact_event_key_leaves_value_and_separator_validation_to_reader() {
        for input in [r#"{"ab":}"#, r#"{"abc":"#, r#"{"abcd":1 "ef":2}"#] {
            let mut ordinary = Json::new(input);
            let mut compact = ordinary.clone();
            ordinary.object().unwrap();
            compact.object().unwrap();
            assert_eq!(
                ordinary.key().unwrap(),
                compact.compact_event_key().unwrap()
            );
            assert_eq!(ordinary.offset(), compact.offset());
            let expected = ordinary.skip().and_then(|()| ordinary.key().map(|_| ()));
            let actual = compact
                .skip()
                .and_then(|()| compact.compact_event_key().map(|_| ()));
            assert_eq!(
                expected.unwrap_err().in_format("test").to_string(),
                actual.unwrap_err().in_format("test").to_string(),
                "{input}"
            );
        }
    }

    #[test]
    fn digits_are_read_alike_at_every_length_and_place() {
        // what may stand after a number in JSON, what may not, and the
        // neighbors of the digits with and without the high bit.
        let after = [
            ",", "]", "}", " ,", "", ",7", "/", ":", "x", "\u{b0}", "\u{b9}",
        ];
        for text in [
            "",
            "0",
            "7",
            "00",
            "01",
            "10",
            "90",
            "1234567",
            "0234567",
            "12345678",
            "99999999",
            "123456789",
            "1234567890123456",
            "12345678901234567890",
            "18446744073709551615",
            "18446744073709551616",
        ] {
            for after in after {
                // with and without eight more bytes to look at.
                for end in ["", "        ", "99999999"] {
                    let doc = format!("{text}{after}{end}");
                    let plain = doc.bytes().take_while(u8::is_ascii_digit).count();
                    assert_eq!(digits(doc.as_bytes(), 0), plain, "{doc:?}");
                    let written = &doc[..plain];
                    let ends = number(doc.as_bytes(), 0) == Ok(plain);
                    let expected = written.parse::<u64>().ok().filter(|_| ends);
                    let mut json = Json::new(&doc);
                    assert_eq!(json.unsigned().ok(), expected, "{doc:?}");
                    if expected.is_some() {
                        assert_eq!(json.offset(), plain, "{doc:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn integers_in_an_array_are_read_alike_in_one_step_and_in_two() {
        for doc in [
            "[]",
            "[ ]",
            "[1]",
            "[0,12,1234567,12345678,123456789012] ",
            "[ 1 , 2,3 ,4, 5]",
            "[1,,2]        ",
            "[,1]        ",
            "[1,]        ",
            "[1,02]        ",
            "[1,-0]        ",
            "[1,2.5]        ",
            "[1 2]        ",
            "[1,null]        ",
            "[1,2",
            "[1,2}        ",
            "1,2        ",
        ] {
            let (mut one, mut two) = (Json::new(doc), Json::new(doc));
            assert_eq!(one.array().is_ok(), two.array().is_ok());
            loop {
                let a = one.unsigned_element();
                let b = two
                    .element()
                    .and_then(|more| more.then(|| two.unsigned()).transpose());
                let told = |flaw: Flaw| flaw.in_format("test").to_string();
                let (a, b) = (a.map_err(told), b.map_err(told));
                assert_eq!(a, b, "{doc:?}");
                assert_eq!(one.offset(), two.offset(), "{doc:?}");
                if !matches!(a, Ok(Some(_))) {
                    break;
                }
            }
        }
    }

    #[test]
    fn columns_of_any_digits_and_commas_are_judged_alike() {
        // a fixed sequence, so that a failure comes again.
        let mut state = 1u64;
        for _ in 0..200_000 {
            let mut body = String::new();
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            for i in 0..state >> 59 {
                // mostly well formed: a comma is one in four.
                body.push(match state >> (i + 20) & 7 {
                    0 => '0',
                    1 | 2 => ',',
                    3 => '9',
                    _ => '1',
                });
            }
            let mut flaw = None;
            let mut at = 1;
            for part in body.split(',') {
                // the place of the digit that cannot be there.
                match part.as_bytes() {
                    [] => flaw = flaw.or(Some(at)),
                    [b'0', _, ..] => flaw = flaw.or(Some(at + 1)),
                    _ => {}
                }
                at += part.len() + 1;
            }
            let doc = format!("[{body}]");
            let expected = match flaw {
                Some(at) if !body.is_empty() => Err(at),
                _ => Ok(doc.len()),
            };
            assert_eq!(value(doc.as_bytes(), 0, MAX_DEPTH), expected, "{doc}");
        }
    }

    #[test]
    fn known_arrays_end_at_their_own_bracket() {
        // the end after every length that a block of bytes can cut.
        for length in 0..80 {
            let numbers = "1,".repeat(length);
            for last in ["2", "[3]", "\"]\"", "{\"a\":[4,\"}\"]}"] {
                let doc = format!("[{numbers}{last}]");
                let long = format!("{doc},[{}]", "5,".repeat(40));
                assert_eq!(value(long.as_bytes(), 0, MAX_DEPTH), Ok(doc.len()));
                assert_eq!(known_value(long.as_bytes(), 0), doc.len(), "{doc}");
            }
        }
    }

    #[test]
    fn columns_of_numbers_are_checked_to_their_end() {
        for (doc, flaw) in [
            ("[1,22,-3,4.5,6e7]", None),
            ("[1 ,2, 3,[4,5],{\"a\":6,\"b\":7}]", None),
            ("[1,2,]", Some(5)),
            ("[1,02]", Some(4)),
            ("[1,-]", Some(4)),
            ("[1,2}", Some(4)),
            ("[1,2", Some(4)),
            ("[1,", Some(3)),
            ("{\"a\":1,2}", Some(7)),
            ("1,2", None),
        ] {
            let end = if doc == "1,2" { 1 } else { doc.len() };
            let expected = flaw.map_or(Ok(end), Err);
            assert_eq!(value(doc.as_bytes(), 0, MAX_DEPTH), expected, "{doc}");
        }
    }

    #[test]
    fn a_sum_is_rounded_once() {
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

    /// Read a whole document by skipping it. One that is JSON is then
    /// passed over in the same way without being checked.
    fn check(doc: &str) -> Result<(), String> {
        let mut json = Json::new(doc).named("test");
        json.skip().map_err(message)?;
        let mut known = Json::new(doc).known();
        known.skip().map_err(message)?;
        assert_eq!(known.offset(), json.offset(), "{doc}");
        json.end().map_err(message)
    }

    #[test]
    fn strict_syntax() {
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
            // brackets and quotes in strings, at every distance from
            // the eight bytes that are looked at together.
            r#"["]","}]","a\"]","ab\\","abc\\\"]{","abcd[","]abcdefg","\u005d]"]"#,
            r#" {"}":{"\"}":["{"]},"long enough to fill words]":[-1.5e3 ,null]} "#,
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
    fn errors_give_the_position_in_the_whole_document() {
        assert_eq!(
            check("[1,\n  2,\n  \"é\" x]"),
            Err("invalid test at line 3, column 7".into())
        );
        assert_eq!(check("{"), Err("invalid test at line 1, column 2".into()));
        // a value set aside keeps its place in the document.
        let mut json = Json::new("{\"a\":\n[1, true]}").named("outer");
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
    fn strings_are_unescaped_and_borrowed_when_plain() {
        let read = |doc: &'static str| Json::new(doc).named("test").string().unwrap();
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
    fn members_are_walked_in_any_order_and_unknown_ones_skipped() {
        let doc =
            r#"{"skip":{"deep":[1,{"x":"}"}]},"n":7,"also":"]","list":[true,false],"none":null}"#;
        let mut json = Json::new(doc).named("test");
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
    fn a_null_is_absent_and_another_value_is_read_or_set_aside() {
        let mut json = Json::new("[null, \"a\", null, [7]]").named("test");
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
        assert!(Json::new("7").named("test").nullable(Json::string).is_err());
    }

    #[test]
    fn nesting_is_bounded_and_skipping_does_not_recurse() {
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
    fn integers_are_written_as_integers() {
        let integer = |doc: &'static str| Json::new(doc).named("test").integer().ok();
        let unsigned = |doc: &'static str| Json::new(doc).named("test").unsigned().ok();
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
    fn scaled_conversion_is_exact_and_rounds_half_up() {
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
    fn split_keeps_digits_below_the_unit() {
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
    fn short_numbers_convert_as_long_ones_do() {
        // with an exponent a number takes the general way.
        let long = |text: &str| format!("{text}e0");
        let texts = [
            "0",
            "-0",
            "7",
            "-7",
            "0.0",
            "0.5",
            "-0.5",
            "0.49",
            "0.4999",
            "0.05",
            "9.5",
            "9.9995",
            "1.25",
            "0012.50",
            "1.2346",
            "0.000499",
            "123456.789012",
            "1700000000123456.01",
            "999999999999999999",
            "99999999.9999999999",
            "0.99999999999999999",
            "0.00000000000000005",
            "1234567890123456789",
            "1.234567890123456789",
        ];
        for a in texts {
            for power in [0, 1, 3, 6, 9, 15, 20, 27, 40] {
                assert_eq!(
                    scaled_wide(a, power),
                    scaled_wide(&long(a), power),
                    "{a} {power}"
                );
                for b in texts {
                    let sum = scaled_sum(&long(a), &long(b), power);
                    assert_eq!(scaled_sum(a, b, power), sum, "{a} + {b} {power}");
                }
                for digits in [0, 3, 9] {
                    let parts = split(&long(a), power, digits);
                    assert_eq!(split(a, power, digits), parts, "{a} {power} +{digits}");
                }
            }
        }
        for bad in ["", "-", ".", ".5", "1.2.3", "--1", "1a", "+1"] {
            assert_eq!(scaled_wide(bad, 0), None, "{bad}");
        }
    }

    #[test]
    fn whole_numbers_in_any_spelling() {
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
    fn an_exponent_costs_nothing_to_convert() {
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
    fn wide_conversion_keeps_128_bits_and_says_what_it_dropped() {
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
