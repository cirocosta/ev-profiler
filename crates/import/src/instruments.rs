//! The XML of `xctrace export` for a Time Profiler table, and for the
//! signpost tables of the same run.
//!
//! The document is read once, front to back, by a small pull reader. A
//! row becomes a point when it closes, so nothing of a row outlives it.
//! What stays in memory besides the profile is the id table: the export
//! writes each value once, with an `id`, and refers to it afterwards
//! with a `ref`.

use crate::budget::Budget;
use crate::demangle::demangle;
use crate::error::Flaw;
use crate::text::{count, file_name};
use evp_model::{
    BuildError, Builder, FrameId, Limit, Limits, PathId, Profile, SymbolId, SymbolOrigin,
    SymbolRef, TrackId, TrackSpec, Unit,
};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::rc::Rc;
use xml::{Attribute, Event, Reader};

pub(crate) mod hitches;

pub(crate) const FORMAT: &str = "instruments";

/// the export command that messages tell the user to run. It selects
/// the Time Profiler table of run 1.
const EXPORT: &str = "xcrun xctrace export --input FILE.trace --xpath \
     '/trace-toc/run[@number=\"1\"]/data/table[@schema=\"time-profile\"]' --output profile.xml";

/// attributes on one element inside a row.
const MAX_ATTRIBUTES: usize = 32;
/// bytes of one attribute value, and of the text of one
/// element that is read, before unescaping.
const MAX_VALUE: usize = 65_536;
/// bytes of a process label, a binary name and a source file name.
const MAX_LABEL: usize = 4096;
/// signposts in one file.
const MAX_SIGNPOSTS: usize = 4_000_000;
/// tracks of signposts for one thread.
const MAX_LANES: usize = 8;

/// how much the decoder may keep besides the profile.
#[derive(Clone, Copy)]
struct Bounds {
    /// registered ids.
    ids: usize,
    /// process definitions, binary definitions and distinct source paths.
    entries: usize,
    /// bytes of their text together.
    bytes: usize,
}

const BOUNDS: Bounds = Bounds {
    ids: 4_000_000,
    entries: 500_000,
    bytes: 64 * 1024 * 1024,
};

const INVALID: &str = "invalid XML";
/// no entity can be declared: a document type declaration is refused.
const ENTITY: &str = "an entity that XML does not predefine, or a malformed character reference";
/// an element with a `ref` stands for a value that another element
/// defined, so `ref` is its only attribute and it holds nothing.
const CONFLICT: &str = "an element with a ref has other attributes or content";
const UNRESOLVED: &str = "a ref to an id that is not defined, or that another element defined";

/// A pull reader for the XML that this decoder meets: elements,
/// attributes, text, CDATA, the predefined entities and character
/// references. Comments and processing instructions are passed over. A
/// document type declaration is refused, so there is no entity to
/// expand. Nothing recurses and at most `MAX_DEPTH` names are held.
mod xml {
    use crate::error::Flaw;
    use crate::position::Position;

    /// how many elements may be open at once.
    pub(super) const MAX_DEPTH: usize = 32;
    /// bytes between `&` and `;`. `#x10FFFF` needs eight.
    const MAX_REFERENCE: usize = 16;

    pub(super) enum Event<'a> {
        /// a start tag. its attributes come from [`Reader::attribute`].
        Open {
            name: &'a str,
            at: usize,
        },
        /// an end tag, or the end of an empty-element tag.
        Close,
        /// character data inside an element, as written. `literal` text
        /// is from a CDATA section and holds no references.
        Text {
            raw: &'a str,
            at: usize,
            literal: bool,
        },
        End,
    }

    /// One attribute, its value as written between the quotes. `at` is
    /// where the value starts.
    #[derive(Clone, Copy)]
    pub(super) struct Attribute<'a> {
        pub name: &'a str,
        pub raw: &'a str,
        pub at: usize,
    }

    /// An element that is `<NAME ref="ID"/>` and nothing else.
    pub(super) struct Reference<'a> {
        pub name: &'a str,
        pub id: u32,
        pub at: usize,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Content,
        /// inside a start tag, before its `>`.
        Tag,
        /// an empty-element tag was read and its end is due.
        Empty,
    }

    pub(super) struct Reader<'a> {
        doc: &'a str,
        at: usize,
        /// names of the open elements, outermost first.
        open: Vec<&'a str>,
        state: State,
    }

    pub(super) fn is_space(byte: u8) -> bool {
        matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
    }

    /// The bytes that end a name, as a table: an export is mostly short
    /// names, and a lookup is one test where the set is ten.
    const ENDS_NAME: [bool; 256] = {
        let mut ends = [false; 256];
        let set = b" \t\n\r/><=\"'&";
        let mut i = 0;
        while i < set.len() {
            ends[set[i] as usize] = true;
            i += 1;
        }
        ends
    };

    /// Where the first `a` or `b` is. Eight bytes at a time: names and
    /// paths are most of the bytes of an export.
    pub(super) fn find_either(text: &[u8], a: u8, b: u8) -> Option<usize> {
        const ONES: u64 = u64::from_le_bytes([1; 8]);
        const HIGH: u64 = ONES << 7;
        // the lowest high bit that is set is at the first zero byte. a
        // borrow can set others, and only above it.
        let zeros = |word: u64| word.wrapping_sub(ONES) & !word & HIGH;
        let (a_word, b_word) = (ONES * u64::from(a), ONES * u64::from(b));
        let (words, rest) = text.as_chunks::<8>();
        for (i, word) in words.iter().enumerate() {
            let word = u64::from_le_bytes(*word);
            let found = zeros(word ^ a_word) | zeros(word ^ b_word);
            if found != 0 {
                return Some(i * 8 + found.trailing_zeros() as usize / 8);
            }
        }
        let at = rest.iter().position(|&byte| byte == a || byte == b)?;
        Some(words.len() * 8 + at)
    }

    impl<'a> Reader<'a> {
        pub fn new(doc: &'a str) -> Self {
            // leading byte order marks are not content.
            let at = doc.len() - doc.trim_start_matches('\u{feff}').len();
            Self {
                doc,
                at,
                open: Vec::with_capacity(MAX_DEPTH),
                state: State::Content,
            }
        }

        /// How many elements are open.
        pub fn depth(&self) -> usize {
            self.open.len()
        }

        /// the position of a byte offset.
        pub fn position(&self, at: usize) -> Position {
            Position::of(self.doc, at)
        }

        /// a message that holds a position and nothing
        /// of the document.
        pub fn flaw(&self, what: &str, at: usize) -> Flaw {
            format!("{what} at {}", self.position(at)).into()
        }

        /// the model refused what the element at `at` holds.
        pub fn refused(&self, error: evp_model::BuildError, at: usize) -> Flaw {
            Flaw::Build(error, Some(self.position(at).line))
        }

        /// the document ends inside markup, or with elements still
        /// open. The position is its end.
        fn truncated(&self) -> Flaw {
            self.flaw("truncated XML", self.doc.len())
        }

        /// something else was due at `at`. Past the last
        /// byte the document was cut short.
        fn unexpected(&self, at: usize) -> Flaw {
            if at >= self.doc.len() {
                self.truncated()
            } else {
                self.flaw("invalid XML", at)
            }
        }

        fn byte(&self, at: usize) -> Option<u8> {
            self.doc.as_bytes().get(at).copied()
        }

        fn skip_space(&self, mut at: usize) -> usize {
            while self.byte(at).is_some_and(is_space) {
                at += 1;
            }
            at
        }

        /// Where the name that starts at `at` ends. Every byte that ends
        /// a name is ASCII, so a name is cut at character boundaries.
        fn name_end(&self, mut at: usize) -> usize {
            while let Some(byte) = self.byte(at) {
                if ENDS_NAME[usize::from(byte)] {
                    break;
                }
                at += 1;
            }
            at
        }

        /// The offset after the next `end` at or after `from`.
        fn past(&self, from: usize, end: &str) -> Result<usize, Flaw> {
            self.doc[from..]
                .find(end)
                .map(|i| from + i + end.len())
                .ok_or_else(|| self.truncated())
        }

        /// Take the whole element that starts here when it is a plain
        /// reference, as the export writes it. Nine of ten elements of
        /// a recording are one, and this is one pass over its bytes.
        /// Any other spelling, valid or not, is left for [`Self::next`]
        /// to read and to judge.
        pub fn reference(&mut self) -> Option<Reference<'a>> {
            if self.state != State::Content || self.open.len() == MAX_DEPTH {
                return None;
            }
            let at = self.at;
            let bytes = self.doc.as_bytes();
            let end = match bytes.get(at) {
                Some(b'<') => self.name_end(at + 1),
                _ => return None,
            };
            let digits = bytes[end..].strip_prefix(b" ref=\"")?;
            let mut id = 0u32;
            let mut len = 0;
            while let Some(digit @ b'0'..=b'9') = digits.get(len) {
                id = id.checked_mul(10)?.checked_add(u32::from(digit - b'0'))?;
                len += 1;
            }
            if end == at + 1 || len == 0 || !digits[len..].starts_with(b"\"/>") {
                return None;
            }
            self.at = end + b" ref=\"\"/>".len() + len;
            let name = &self.doc[at + 1..end];
            Some(Reference { name, id, at })
        }

        pub fn next(&mut self) -> Result<Event<'a>, Flaw> {
            // the attributes that the caller did not ask for.
            while self.state == State::Tag {
                self.attribute()?;
            }
            if self.state == State::Empty {
                self.state = State::Content;
                self.open.pop();
                return Ok(Event::Close);
            }
            loop {
                let start = self.at;
                let Some(len) = find_either(&self.doc.as_bytes()[start..], b'<', b'<') else {
                    return self.rest(start);
                };
                if len > 0 {
                    self.at = start + len;
                    if !self.open.is_empty() {
                        let raw = &self.doc[start..self.at];
                        return Ok(Event::Text {
                            raw,
                            at: start,
                            literal: false,
                        });
                    }
                    self.outside(start)?;
                } else if let Some(event) = self.markup(start)? {
                    return Ok(event);
                }
            }
        }

        /// only whitespace may stand outside the root element.
        fn outside(&self, start: usize) -> Result<(), Flaw> {
            let text = &self.doc.as_bytes()[start..self.at];
            match text.iter().position(|&b| !is_space(b)) {
                Some(i) => Err(self.flaw("invalid XML", start + i)),
                None => Ok(()),
            }
        }

        /// No markup follows `start`.
        fn rest(&mut self, start: usize) -> Result<Event<'a>, Flaw> {
            if !self.open.is_empty() {
                return Err(self.truncated());
            }
            self.at = self.doc.len();
            self.outside(start)?;
            Ok(Event::End)
        }

        /// Read the markup at `start` that starts with `<!` or `<?`.
        /// Gives nothing for what is passed over.
        fn special(&mut self, start: usize) -> Result<Option<Event<'a>>, Flaw> {
            let rest = &self.doc[start..];
            // comments and processing instructions are passed over.
            if rest.starts_with("<!--") {
                self.at = self.past(start + 4, "-->")?;
                return Ok(None);
            }
            if rest.starts_with("<?") {
                self.at = self.past(start + 2, "?>")?;
                return Ok(None);
            }
            // a CDATA section is text as written. outside the root
            // element it is invalid.
            if rest.starts_with("<![CDATA[") {
                let from = start + 9;
                self.at = self.past(from, "]]>")?;
                if self.open.is_empty() {
                    return Err(self.flaw("invalid XML", start));
                }
                let raw = &self.doc[from..self.at - 3];
                let literal = true;
                let at = from;
                return Ok((!raw.is_empty()).then_some(Event::Text { raw, at, literal }));
            }
            // the start of a comment or of CDATA that the end of
            // the document cut is not a declaration.
            if "<!--".starts_with(rest) || "<![CDATA[".starts_with(rest) {
                return Err(self.truncated());
            }
            // every other `<!` is taken for a document type
            // declaration. refusing it is why no entity can be
            // declared.
            Err(self.flaw("a document type declaration is not allowed", start))
        }

        /// Read what starts with the `<` at `start`. Gives nothing for
        /// markup that is passed over.
        fn markup(&mut self, start: usize) -> Result<Option<Event<'a>>, Flaw> {
            // most markup is a tag, and one byte says so.
            let next = self.byte(start + 1);
            if matches!(next, Some(b'!' | b'?')) {
                return self.special(start);
            }
            if next == Some(b'/') {
                let end = self.name_end(start + 2);
                let close = self.skip_space(end);
                if self.byte(close) != Some(b'>') {
                    return Err(self.unexpected(close));
                }
                // a stray end tag, or one for another element.
                if self.open.pop() != Some(&self.doc[start + 2..end]) {
                    return Err(self.flaw("invalid XML", start));
                }
                self.at = close + 1;
                return Ok(Some(Event::Close));
            }
            let end = self.name_end(start + 1);
            if end == start + 1 {
                return Err(self.unexpected(end));
            }
            if self.open.len() == MAX_DEPTH {
                return Err(self.flaw(&format!("more than {MAX_DEPTH} nested elements"), start));
            }
            let name = &self.doc[start + 1..end];
            self.open.push(name);
            self.at = end;
            self.state = State::Tag;
            Ok(Some(Event::Open { name, at: start }))
        }

        /// Re-read optional identity attributes from an already validated
        /// binary definition. Keep the common open/attribute loop unchanged:
        /// frame and ref rows never pay for metadata. This temporary reader
        /// only visits the opening tag and allocates no element stack.
        pub(super) fn binary_identity(&self, start: usize) -> (Option<&'a str>, Option<&'a str>) {
            let mut reader = Self {
                doc: self.doc,
                at: self.name_end(start + 1),
                open: Vec::new(),
                state: State::Tag,
            };
            let (mut uuid, mut arch) = (None, None);
            let mut seen = 0u8;
            loop {
                match reader.attribute() {
                    Ok(Some(attribute)) => match attribute.name {
                        "UUID" => {
                            uuid = (seen & 1 == 0).then_some(attribute.raw);
                            seen |= 1;
                        }
                        "arch" => {
                            arch = (seen & 2 == 0).then_some(attribute.raw);
                            seen |= 2;
                        }
                        _ => {}
                    },
                    Ok(None) => return (uuid, arch),
                    Err(_) => return (None, None),
                }
            }
        }

        /// A source definition can name a sampled line. Re-read only its
        /// validated opening tag, never references or other hot elements.
        /// Unknown/ambiguous optional metadata must not reject the export.
        pub(super) fn source_line(&self, start: usize) -> u32 {
            let mut reader = Self {
                doc: self.doc,
                at: self.name_end(start + 1),
                open: Vec::new(),
                state: State::Tag,
            };
            let mut found = false;
            let mut line = 0;
            loop {
                match reader.attribute() {
                    Ok(Some(attribute)) if attribute.name == "line" => {
                        if found {
                            return 0;
                        }
                        found = true;
                        // A u32 decimal line fits in ten digits. Avoid parsing
                        // arbitrarily long unused attribute text.
                        if attribute.raw.len() <= 10 {
                            line = crate::text::count(attribute.raw)
                                .and_then(|n| u32::try_from(n).ok())
                                .unwrap_or(0);
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => return line,
                    Err(_) => return 0,
                }
            }
        }

        /// The next attribute of the start tag that was just opened.
        /// `None` when the tag has ended. The value is checked for its
        /// quotes only, so a value that nobody reads costs one pass.
        pub fn attribute(&mut self) -> Result<Option<Attribute<'a>>, Flaw> {
            if self.state != State::Tag {
                return Ok(None);
            }
            let start = self.skip_space(self.at);
            match self.byte(start) {
                Some(b'>') => {
                    self.at = start + 1;
                    self.state = State::Content;
                    return Ok(None);
                }
                Some(b'/') => {
                    if self.byte(start + 1) != Some(b'>') {
                        return Err(self.unexpected(start + 1));
                    }
                    self.at = start + 2;
                    self.state = State::Empty;
                    return Ok(None);
                }
                // an attribute is set off by whitespace.
                Some(_) if start > self.at => {}
                _ => return Err(self.unexpected(start)),
            }
            let end = self.name_end(start);
            let equals = self.skip_space(end);
            if end == start || self.byte(equals) != Some(b'=') {
                return Err(self.unexpected(equals));
            }
            let open = self.skip_space(equals + 1);
            let Some(quote @ (b'"' | b'\'')) = self.byte(open) else {
                return Err(self.unexpected(open));
            };
            let from = open + 1;
            let value = &self.doc.as_bytes()[from..];
            let Some(len) = find_either(value, quote, b'<') else {
                return Err(self.truncated());
            };
            if value[len] == b'<' {
                return Err(self.flaw("invalid XML", from + len));
            }
            self.at = from + len + 1;
            Ok(Some(Attribute {
                name: &self.doc[start..end],
                raw: &self.doc[from..from + len],
                at: from,
            }))
        }
    }

    /// The character production of XML 1.0.
    fn is_char(code: u32) -> bool {
        matches!(
            code,
            0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x1_0000..=0x10_FFFF
        )
    }

    /// What stands between `&` and `;`.
    fn reference(name: &str) -> Option<char> {
        let digits = |text: &str, radix: u32| {
            let plain = !text.is_empty() && text.bytes().all(|b| char::from(b).is_digit(radix));
            let code = u32::from_str_radix(text, radix).ok().filter(|_| plain)?;
            char::from_u32(code).filter(|_| is_char(code))
        };
        match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => match name.strip_prefix('#')?.strip_prefix('x') {
                Some(hex) => digits(hex, 16),
                None => digits(&name[1..], 10),
            },
        }
    }

    /// append `raw` to `out` with its references resolved. Only
    /// the five predefined entities and character references exist. On
    /// failure gives the offset in `raw` of the `&` that cannot be read.
    pub(super) fn unescape(raw: &str, out: &mut String) -> Result<(), usize> {
        let mut rest = raw;
        while let Some(amp) = rest.find('&') {
            let at = raw.len() - rest.len() + amp;
            out.push_str(&rest[..amp]);
            let after = &rest[amp + 1..];
            let end = after
                .bytes()
                .take(MAX_REFERENCE + 1)
                .position(|b| b == b';')
                .ok_or(at)?;
            out.push(reference(&after[..end]).ok_or(at)?);
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Ok(())
    }
}

/// the elements of a row that mean something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ElementKind {
    SampleTime,
    Weight,
    Tid,
    Pid,
    Process,
    Thread,
    Binary,
    Path,
    Source,
    Frame,
    Backtrace,
    Tagged,
    Sentinel,
    /// the columns of a signpost.
    EventTime,
    EventType,
    SignpostId,
    SignpostName,
    Message,
    /// every other element.
    Other,
}

impl ElementKind {
    fn of(name: &str) -> Self {
        match name {
            "sample-time" => Self::SampleTime,
            "weight" => Self::Weight,
            "tid" => Self::Tid,
            "pid" => Self::Pid,
            "process" => Self::Process,
            "thread" => Self::Thread,
            "binary" => Self::Binary,
            "path" => Self::Path,
            "source" => Self::Source,
            "frame" => Self::Frame,
            "backtrace" => Self::Backtrace,
            "tagged-backtrace" => Self::Tagged,
            "sentinel" => Self::Sentinel,
            "event-time" => Self::EventTime,
            "event-type" => Self::EventType,
            "os-signpost-identifier" => Self::SignpostId,
            "signpost-name" => Self::SignpostName,
            "os-log-metadata" => Self::Message,
            _ => Self::Other,
        }
    }

    /// the elements whose text is a number.
    fn number_name(self) -> Option<&'static str> {
        match self {
            Self::SampleTime => Some("sample-time"),
            Self::Weight => Some("weight"),
            Self::Tid => Some("tid"),
            Self::Pid => Some("pid"),
            Self::EventTime => Some("event-time"),
            Self::SignpostId => Some("os-signpost-identifier"),
            _ => None,
        }
    }

    /// Whether the text of the element is read.
    fn has_text(self) -> bool {
        matches!(self, Self::Path | Self::EventType | Self::SignpostName)
            || self.number_name().is_some()
    }
}

/// A call path, or none for a backtrace without frames.
type Stack = Option<PathId>;

/// A source path slot plus its observed line. Use a nonzero stored path
/// so an optional source fits in the same space as the old path alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceSite {
    path: NonZeroU32,
    line: u32,
}

const _: () =
    assert!(std::mem::size_of::<Option<SourceSite>>() == std::mem::size_of::<Option<u32>>());

impl SourceSite {
    fn new(path: u32, line: u32) -> Self {
        Self {
            path: NonZeroU32::new(path + 1).expect("the bounded path table fits u32"),
            line,
        }
    }

    fn path(self) -> u32 {
        self.path.get() - 1
    }
}

/// what an id stands for. It is small because a large export
/// registers millions of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ElementValue {
    SampleTime(u64),
    Weight(u64),
    Tid(u64),
    Pid(u64),
    /// an index into [`Labels::processes`].
    Process(u32),
    Thread(TrackId),
    /// an index into [`Labels::modules`].
    Binary(u32),
    /// an index into [`Labels::paths`], also for a source.
    Path(u32),
    Source(SourceSite),
    Frame(FrameId),
    Backtrace(Stack),
    Tagged(Stack),
    Sentinel,
    EventTime(u64),
    EventType(Phase),
    SignpostId(u64),
    SignpostName(TextId),
    /// none when the signpost says nothing.
    Message(Option<TextId>),
}

/// what a signpost does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Phase {
    Begin,
    End,
    Event,
}

impl ElementValue {
    fn kind(self) -> ElementKind {
        match self {
            Self::SampleTime(_) => ElementKind::SampleTime,
            Self::Weight(_) => ElementKind::Weight,
            Self::Tid(_) => ElementKind::Tid,
            Self::Pid(_) => ElementKind::Pid,
            Self::Process(_) => ElementKind::Process,
            Self::Thread(_) => ElementKind::Thread,
            Self::Binary(_) => ElementKind::Binary,
            Self::Path(_) => ElementKind::Path,
            Self::Source(_) => ElementKind::Source,
            Self::Frame(_) => ElementKind::Frame,
            Self::Backtrace(_) => ElementKind::Backtrace,
            Self::Tagged(_) => ElementKind::Tagged,
            Self::Sentinel => ElementKind::Sentinel,
            Self::EventTime(_) => ElementKind::EventTime,
            Self::EventType(_) => ElementKind::EventType,
            Self::SignpostId(_) => ElementKind::SignpostId,
            Self::SignpostName(_) => ElementKind::SignpostName,
            Self::Message(_) => ElementKind::Message,
        }
    }
}

/// the values by id. The export numbers its values from 1 in
/// document order, so an id is usually an index. Ids may be
/// sparse, and an id far ahead of the count goes to a map so that it
/// cannot ask for a large table.
#[derive(Default)]
struct Ids {
    dense: Vec<Option<ElementValue>>,
    sparse: HashMap<u32, ElementValue>,
    count: usize,
}

impl Ids {
    /// ids this far past twice the count still index the table.
    const SLACK: usize = 1024;

    fn get(&self, id: u32) -> Option<ElementValue> {
        match self.dense.get(id as usize) {
            Some(&Some(value)) => Some(value),
            _ if self.sparse.is_empty() => None,
            _ => self.sparse.get(&id).copied(),
        }
    }

    /// False when the id is taken.
    fn insert(&mut self, id: u32, value: ElementValue) -> bool {
        if self.get(id).is_some() {
            return false;
        }
        let at = id as usize;
        if at < self.count * 2 + Self::SLACK {
            if at >= self.dense.len() {
                self.dense.resize(at + 1, None);
            }
            self.dense[at] = Some(value);
        } else {
            self.sparse.insert(id, value);
        }
        self.count += 1;
        true
    }
}

struct Process {
    /// the `fmt` of the element, for track names.
    label: Box<str>,
    pid: Option<u64>,
}

impl Process {
    /// the label without the ` (PID)` that the export appends.
    fn name(&self) -> &str {
        self.label
            .strip_suffix(')')
            .and_then(|label| label.rsplit_once(" ("))
            .filter(|(name, pid)| {
                !name.is_empty() && count(pid).is_some_and(|n| Some(n) == self.pid)
            })
            .map_or(&*self.label, |(name, _)| name)
    }
}

/// The text that definitions refer to by index: process labels, binary
/// names and source paths. Bounded in count and in bytes.
struct Labels {
    entries: Budget,
    bytes: Budget,
    processes: Vec<Process>,
    modules: Vec<Box<str>>,
    /// full source paths. They tell files with one name apart
    /// and never reach the profile.
    paths: Vec<Rc<str>>,
    slots: HashMap<Rc<str>, u32>,
}

impl Labels {
    fn new(bounds: Bounds) -> Self {
        Self {
            entries: Budget::new(bounds.entries, "processes, binaries and source files"),
            bytes: Budget::new(
                bounds.bytes,
                "bytes of process, binary and source file names",
            ),
            processes: Vec::new(),
            modules: Vec::new(),
            paths: Vec::new(),
            slots: HashMap::new(),
        }
    }

    /// take one entry of `bytes` from the budget. The index it
    /// gets is the length of its table, `len`.
    fn spend(&mut self, bytes: usize, len: usize) -> Result<u32, String> {
        // an index that 32 bits cannot hold is an entry too many.
        let index = u32::try_from(len).map_err(|_| self.entries.exceeded())?;
        self.entries.take(1)?;
        self.bytes.take(bytes)?;
        Ok(index)
    }

    fn process(&mut self, label: &str, pid: Option<u64>) -> Result<u32, String> {
        let index = self.spend(label.len(), self.processes.len())?;
        let label = label.into();
        self.processes.push(Process { label, pid });
        Ok(index)
    }

    fn module(&mut self, name: &str) -> Result<u32, String> {
        let index = self.spend(name.len(), self.modules.len())?;
        self.modules.push(name.into());
        Ok(index)
    }

    /// a path that was seen before has its slot and
    /// costs nothing, even when the budget is spent.
    fn path(&mut self, path: &str) -> Result<u32, String> {
        if let Some(&slot) = self.slots.get(path) {
            return Ok(slot);
        }
        let slot = self.spend(path.len(), self.paths.len())?;
        let path: Rc<str> = path.into();
        self.paths.push(Rc::clone(&path));
        self.slots.insert(path, slot);
        Ok(slot)
    }
}

/// An element of a row and what its children gave so far.
#[derive(Clone, Copy)]
enum Element {
    /// an element without children that are read.
    Leaf(ElementKind),
    Process {
        pid: Option<u64>,
    },
    Thread {
        tid: Option<u64>,
        process: Option<u32>,
    },
    /// `extra` when it holds more than one path.
    Source {
        path: Option<u32>,
        extra: bool,
    },
    Frame {
        origin: SymbolOrigin,
        recorded_inlined: bool,
        binary: Option<u32>,
        source: Option<SourceSite>,
    },
    Backtrace,
    /// the `backtrace` inside, if that is where the frames are.
    Tagged {
        nested: Option<Stack>,
    },
}

impl Element {
    fn new(kind: ElementKind, frame_origin: SymbolOrigin, recorded_inlined: bool) -> Self {
        match kind {
            ElementKind::Process => Self::Process { pid: None },
            ElementKind::Thread => Self::Thread {
                tid: None,
                process: None,
            },
            ElementKind::Source => Self::Source {
                path: None,
                extra: false,
            },
            ElementKind::Frame => Self::Frame {
                origin: frame_origin,
                recorded_inlined,
                binary: None,
                source: None,
            },
            ElementKind::Backtrace => Self::Backtrace,
            ElementKind::Tagged => Self::Tagged { nested: None },
            _ => Self::Leaf(kind),
        }
    }

    fn kind(self) -> ElementKind {
        match self {
            Self::Leaf(kind) => kind,
            Self::Process { .. } => ElementKind::Process,
            Self::Thread { .. } => ElementKind::Thread,
            Self::Source { .. } => ElementKind::Source,
            Self::Frame { .. } => ElementKind::Frame,
            Self::Backtrace => ElementKind::Backtrace,
            Self::Tagged { .. } => ElementKind::Tagged,
        }
    }
}

/// an element either says what a value is or names one.
#[derive(Clone, Copy)]
enum Role {
    Definition,
    /// the value the reference stands for. A reference that does not
    /// resolve holds none, and fails only where its value is needed.
    Reference(Option<ElementValue>),
}

/// An open element inside a row.
struct OpenElement {
    element: Element,
    /// where its tag starts, for messages.
    at: usize,
    /// the id it registers when it closes.
    id: Option<u32>,
    role: Role,
    /// the length of `Decoder::scratch` when it opened. its label or
    /// its text is what follows.
    mark: usize,
    /// the length of `Decoder::frames` when it opened.
    frames: usize,
}

/// what the direct children of a row gave.
#[derive(Default)]
struct Row {
    at: usize,
    time: Option<u64>,
    weight: Option<u64>,
    track: Option<TrackId>,
    stack: Option<Stack>,
    /// a direct child is a `sentinel`. Without a stack element, that
    /// makes the row a sample without a backtrace.
    sentinel: bool,
    /// the columns of a signpost.
    phase: Option<Phase>,
    ident: Option<u64>,
    name: Option<TextId>,
    message: Option<TextId>,
}

/// a name or a message of a signpost, as an
/// index into [`Texts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TextId(u32);

/// The names and messages of signposts, each text once. They are not
/// symbols: most are never shown (the message of an end), and the ones
/// that are become a label of a span, which the model keeps apart from
/// functions.
#[derive(Default)]
struct Texts {
    by_id: Vec<Box<str>>,
    ids: HashMap<Box<str>, TextId>,
    bytes: usize,
}

impl Texts {
    /// The id of `text`, or `None` when the texts together would be
    /// more than `max_bytes`.
    fn intern(&mut self, text: &str, max_bytes: usize) -> Option<TextId> {
        if let Some(&id) = self.ids.get(text) {
            return Some(id);
        }
        self.bytes = self.bytes.checked_add(text.len())?;
        if self.bytes > max_bytes {
            return None;
        }
        let id = TextId(u32::try_from(self.by_id.len()).ok()?);
        self.by_id.push(text.into());
        self.ids.insert(text.into(), id);
        Some(id)
    }

    fn get(&self, id: TextId) -> &str {
        &self.by_id[id.0 as usize]
    }

    fn len(&self) -> usize {
        self.by_id.len()
    }
}

/// one row of a signpost table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Signpost {
    time: u64,
    /// the thread, as an index into [`Decoder::threads`].
    thread: u32,
    phase: Phase,
    ident: u64,
    name: TextId,
    message: Option<TextId>,
}

/// what a begin and its end have in common: the process,
/// the identifier and the name.
type PairKey = (Option<u64>, u64, TextId);

/// the begins that wait for their end, as indexes into the
/// signposts. Each waits in two lists, by its key and by its key and
/// thread, so that an end finds the last begin of its own thread, or
/// of any, without a search. A begin that left through one list stays
/// in the other until it is at the end of it, and `paired` says so.
struct Waiting {
    /// the index of each begin, and its thread.
    by_key: HashMap<PairKey, Vec<(u32, u32)>>,
    by_thread: HashMap<(PairKey, u32), Vec<u32>>,
    /// by index of the signpost.
    paired: Vec<bool>,
    begun: u64,
    ended: u64,
}

impl Waiting {
    fn new(signposts: usize) -> Self {
        Self {
            by_key: HashMap::new(),
            by_thread: HashMap::new(),
            paired: vec![false; signposts],
            begun: 0,
            ended: 0,
        }
    }

    fn begin(&mut self, key: PairKey, thread: u32, index: u32) {
        self.by_key.entry(key).or_default().push((index, thread));
        self.by_thread.entry((key, thread)).or_default().push(index);
        self.begun += 1;
    }

    /// the begin that an end on `thread` closes.
    fn end(&mut self, key: PairKey, thread: u32) -> Option<u32> {
        self.settle(key, thread);
        let own = self.by_thread.get_mut(&(key, thread)).and_then(Vec::pop);
        let (index, begun_on) = match own {
            Some(index) => (index, thread),
            None => self.by_key.get_mut(&key).and_then(Vec::pop)?,
        };
        self.paired[index as usize] = true;
        self.ended += 1;
        // the other list of this begin, and both stay short.
        self.settle(key, begun_on);
        Some(index)
    }

    /// Drop the begins that were paired from the end of the two lists
    /// of a key and a thread, and a list that is left empty. Every
    /// begin is dropped once from each, so the work is paid for when it
    /// is put there.
    fn settle(&mut self, key: PairKey, thread: u32) {
        let paired = &self.paired;
        if let Some(list) = self.by_thread.get_mut(&(key, thread)) {
            while list.last().is_some_and(|&index| paired[index as usize]) {
                list.pop();
            }
            if list.is_empty() {
                self.by_thread.remove(&(key, thread));
            }
        }
        if let Some(list) = self.by_key.get_mut(&key) {
            while list
                .last()
                .is_some_and(|&(index, _)| paired[index as usize])
            {
                list.pop();
            }
            if list.is_empty() {
                self.by_key.remove(&key);
            }
        }
    }

    /// the begins that never ended.
    fn unended(&self) -> u64 {
        self.begun - self.ended
    }
}

/// of signposts that are equal, the first stays. They are
/// in order of time, so equals are in one run of an instant.
fn drop_repeats(signposts: &mut Vec<Signpost>) {
    let mut seen: HashSet<Signpost> = HashSet::new();
    let mut instant = None;
    signposts.retain(|signpost| {
        if instant != Some(signpost.time) {
            instant = Some(signpost.time);
            // a set that one crowded instant made large is not cleared
            // again for every instant after it.
            if seen.capacity() > 64 {
                seen = HashSet::new();
            } else {
                seen.clear();
            }
        }
        seen.insert(*signpost)
    });
}

/// A thread of the export, for the tracks of its signposts.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ThreadKey {
    name: Box<str>,
    pid: Option<u64>,
    tid: Option<u64>,
    process: Box<str>,
}

/// an interval between a begin and its end.
#[derive(Clone, Copy)]
struct Interval {
    start: u64,
    end: u64,
    name: SymbolId,
    /// what the begin said.
    message: Option<TextId>,
    /// the index of the begin: of two intervals with one range, the
    /// one that began first is the outer.
    begin: u32,
}

/// the signposts while they are paired, and
/// what came of them.
struct Pairing {
    waiting: Waiting,
    /// the symbol of each name that an interval has, by
    /// [`TextId`].
    symbols: Vec<Option<SymbolId>>,
    /// by thread.
    intervals: Vec<Vec<Interval>>,
    /// by thread: the time and the label of each event.
    events: Vec<Vec<(u64, SymbolId)>>,
    /// intervals with a length.
    count: u64,
    /// left out: begins that never ended and ends that nothing began.
    unmatched: u64,
    /// left out: intervals of no length.
    empty: u64,
}

/// What the kind of a row is, by the schema of its table.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Sample,
    Signpost,
}

/// what the nearest `schema` before a row says of it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Schema {
    /// the node has had no schema yet.
    Missing,
    /// another table. Its rows are passed over.
    Other,
    TimeProfile,
    /// `os-signpost`: the rows are signposts.
    Signpost,
}

struct Decoder<'a> {
    reader: Reader<'a>,
    builder: Builder,
    /// the ids of one export.
    id_budget: Budget,
    ids: Ids,
    labels: Labels,
    /// root elements seen.
    roots: usize,
    /// what the rows that come next in this node are.
    schema: Schema,
    /// this node already counts as a table.
    counted: bool,
    tables: usize,
    /// the kind of the row that is open, when one is.
    in_row: Option<RowKind>,
    row: Row,
    /// the open elements below the row. The reader's limit on nesting
    /// bounds it.
    open: Vec<OpenElement>,
    /// labels and text of the open elements, innermost last. one buffer
    /// for the whole document, so a row allocates nothing.
    scratch: String,
    /// frames of the open backtraces, innermost frame first, as the
    /// export lists them.
    frames: Vec<FrameId>,
    /// the last backtrace that was defined, for the next one.
    chain: Vec<(FrameId, PathId)>,
    last_sampled_frame: Option<(SymbolId, SourceSite, bool, FrameId)>,
    /// the path of a sample without frames, once there is one.
    no_stack: Option<PathId>,
    stackless: u64,
    /// the schema of the first table of this export.
    first: Schema,
    /// the thread behind each track that a `thread`
    /// element made, by track index, as an index into `threads`.
    thread_of: Vec<u32>,
    threads: Vec<ThreadKey>,
    thread_slots: HashMap<ThreadKey, u32>,
    signposts: Vec<Signpost>,
    /// at most `MAX_SIGNPOSTS` in one file, over all its exports.
    signpost_budget: Budget,
    signpost_tables: usize,
    /// samples per track. The busiest is the preferred track when
    /// there are signposts too.
    sampled: HashMap<TrackId, u64>,
    /// the names and messages of signposts.
    texts: Texts,
    /// the bytes of all names together that the model allows.
    max_text_bytes: usize,
}

/// frames come innermost first and a path runs the other way. `chain`
/// is the stack before, outermost first, with the path down to each of
/// its frames: one stack shares its callers with the next, and a shared
/// caller needs no lookup.
fn stack(
    builder: &mut Builder,
    chain: &mut Vec<(FrameId, PathId)>,
    frames: &[FrameId],
) -> Result<Stack, BuildError> {
    let shared = frames
        .iter()
        .rev()
        .zip(&*chain)
        .take_while(|&(&frame, &(known, _))| frame == known)
        .count();
    chain.truncate(shared);
    let mut path = chain.last().map_or(PathId::ROOT, |&(_, path)| path);
    for &frame in frames.iter().rev().skip(shared) {
        path = builder.push_frame(path, frame)?;
        chain.push((frame, path));
    }
    Ok((path != PathId::ROOT).then_some(path))
}

/// the root is not `trace-query-result`, or the document has no
/// element. The table of contents of a trace is one such document.
fn not_an_export() -> Flaw {
    format!("expected an xctrace XML export of a Time Profiler table. Export one with: {EXPORT}")
        .into()
}

impl<'a> Decoder<'a> {
    fn new(text: &'a str, limits: Limits, bounds: Bounds) -> Self {
        Self {
            reader: Reader::new(text),
            builder: Builder::with_limits(FORMAT, limits),
            id_budget: Budget::new(bounds.ids, "ids"),
            ids: Ids::default(),
            labels: Labels::new(bounds),
            roots: 0,
            schema: Schema::Missing,
            counted: false,
            tables: 0,
            in_row: None,
            row: Row::default(),
            open: Vec::with_capacity(xml::MAX_DEPTH),
            scratch: String::new(),
            frames: Vec::new(),
            chain: Vec::new(),
            last_sampled_frame: None,
            no_stack: None,
            stackless: 0,
            first: Schema::Missing,
            thread_of: Vec::new(),
            threads: Vec::new(),
            thread_slots: HashMap::new(),
            signposts: Vec::new(),
            signpost_budget: Budget::new(MAX_SIGNPOSTS, "signposts"),
            signpost_tables: 0,
            sampled: HashMap::new(),
            texts: Texts::default(),
            max_text_bytes: limits.text_bytes,
        }
    }

    fn run(&mut self) -> Result<(), Flaw> {
        loop {
            if self.in_row.is_some() {
                while let Some(reference) = self.reader.reference() {
                    self.reference(&reference)?;
                }
            }
            match self.reader.next()? {
                Event::Open { name, at } => self.opened(name, at)?,
                Event::Close => self.closed()?,
                Event::Text { raw, at, literal } => self.text(raw, at, literal)?,
                Event::End => break,
            }
        }
        if self.roots == 0 {
            return Err(not_an_export());
        }
        // a file needs a time-profile table, or a signpost table with
        // a row. signposts alone are a recording of spans.
        if self.tables == 0 && self.signpost_tables == 0 {
            return Err(format!(
                "no symbolicated Time Profiler table (schema time-profile). A raw time-sample \
                 table is the usual cause. Export one with: {EXPORT}"
            )
            .into());
        }
        Ok(())
    }

    fn opened(&mut self, name: &str, at: usize) -> Result<(), Flaw> {
        match self.reader.depth() {
            // a root. a file may hold several exports, one after
            // another.
            1 => {
                if name != "trace-query-result" {
                    return Err(not_an_export());
                }
                // another export of the same run. its ids are
                // its own.
                self.roots += 1;
                self.ids = Ids::default();
                self.id_budget.refill();
                self.first = Schema::Missing;
            }
            // only a `node` stands below the root.
            2 => {
                if name != "node" {
                    return Err(self.reader.flaw(INVALID, at));
                }
                self.schema = Schema::Missing;
                self.counted = false;
            }
            3 => match name {
                "schema" => self.schema()?,
                "row" => {
                    // a row of another table is passed over.
                    self.in_row = self.row_kind()?;
                    if self.in_row == Some(RowKind::Signpost)
                        && !std::mem::replace(&mut self.counted, true)
                    {
                        self.signpost_tables += 1;
                    }
                    self.row = Row {
                        at,
                        ..Row::default()
                    };
                }
                // something else.
                _ => {}
            },
            // `schema` and `row` are children of a `node` and stand
            // nowhere else.
            _ if matches!(name, "schema" | "row") => return Err(self.reader.flaw(INVALID, at)),
            _ if self.in_row.is_some() => self.open_element(name, at)?,
            _ => {}
        }
        Ok(())
    }

    /// What the rows of the table that is open are, by its schema.
    fn row_kind(&self) -> Result<Option<RowKind>, Flaw> {
        match (self.schema, self.first) {
            (Schema::TimeProfile, _) => Ok(Some(RowKind::Sample)),
            // an export of signpost tables names the schema
            // once, and every table after it that names none holds
            // signposts too.
            (Schema::Signpost, _) | (Schema::Missing, Schema::Signpost) => {
                Ok(Some(RowKind::Signpost))
            }
            // rows that nothing describes are not passed over.
            // they may be the samples of another run.
            (Schema::Missing, _) => Err(format!(
                "a table without a schema. Only the first table of an export says \
                 what it holds, so export one table of one run with: {EXPORT}"
            )
            .into()),
            (Schema::Other, _) => Ok(None),
        }
    }

    /// the name is compared as written. The columns are not read.
    fn schema(&mut self) -> Result<(), Flaw> {
        self.schema = Schema::Other;
        while let Some(attribute) = self.reader.attribute()? {
            if attribute.name == "name" {
                self.schema = match attribute.raw {
                    "time-profile" => Schema::TimeProfile,
                    "os-signpost" => Schema::Signpost,
                    _ => Schema::Other,
                };
            }
        }
        if self.first == Schema::Missing {
            self.first = self.schema;
        }
        if self.schema == Schema::TimeProfile && !std::mem::replace(&mut self.counted, true) {
            self.tables += 1;
            // one profile is one run. the count runs over every
            // export in the file.
            if self.tables > 1 {
                return Err(format!(
                    "multiple Time Profiler tables (schema time-profile). Export one run \
                     with: {EXPORT}"
                )
                .into());
            }
        }
        Ok(())
    }

    fn closed(&mut self) -> Result<(), Flaw> {
        let Some(kind) = self.in_row else {
            return Ok(());
        };
        // the row itself is at depth 3.
        if self.reader.depth() == 2 {
            self.in_row = None;
            return match kind {
                RowKind::Signpost => self.signpost(),
                RowKind::Sample => self.sample(),
            };
        }
        self.close_element()
    }

    /// an `id` or a `ref`.
    fn id_or_ref(&self, attribute: Attribute<'_>) -> Result<u32, Flaw> {
        let number = count(attribute.raw).or_else(|| {
            let mut text = String::new();
            xml::unescape(attribute.raw, &mut text).ok()?;
            count(&text)
        });
        number.and_then(|n| u32::try_from(n).ok()).ok_or_else(|| {
            self.reader.flaw(
                "an id or a ref that is not an unsigned 32-bit integer",
                attribute.at,
            )
        })
    }

    /// a reference holds nothing, so nothing opens inside one.
    fn outside_reference(&self, at: usize) -> Result<(), Flaw> {
        match self.open.last() {
            Some(parent) if matches!(parent.role, Role::Reference(_)) => {
                Err(self.reader.flaw(CONFLICT, at))
            }
            _ => Ok(()),
        }
    }

    /// The value that the id of a reference stands for. Ids of another
    /// kind of element do not resolve.
    fn resolve(&self, kind: ElementKind, id: u32) -> Option<ElementValue> {
        self.ids.get(id).filter(|value| value.kind() == kind)
    }

    /// A plain reference inside a row: what [`Self::open_element`] and
    /// [`Self::close_element`] do for it, without an open element.
    fn reference(&mut self, reference: &xml::Reference<'_>) -> Result<(), Flaw> {
        let &xml::Reference { name, id, at } = reference;
        let kind = ElementKind::of(name);
        if kind == ElementKind::Other && matches!(name, "schema" | "row") {
            return Err(self.reader.flaw(INVALID, at));
        }
        self.outside_reference(at)?;
        if kind == ElementKind::Other {
            return Ok(());
        }
        self.give(kind, self.resolve(kind, id), at)
    }

    /// An element opened inside a row.
    fn open_element(&mut self, name: &str, at: usize) -> Result<(), Flaw> {
        const INLINE_SEEN: u8 = 32;
        const INLINE_TRUE: u8 = 64;
        self.outside_reference(at)?;
        let kind = ElementKind::of(name);
        let (mut id, mut reference) = (None, None);
        let (mut label, mut addr) = (None, None);
        // the two bounds on attributes hold for every element in a
        // row, read or not.
        let mut attributes = Budget::new(MAX_ATTRIBUTES, "attributes on one element");
        let mut seen = 0u8;
        while let Some(attribute) = self.reader.attribute()? {
            attributes
                .take(1)
                .map_err(|what| self.reader.flaw(&what, attribute.at))?;
            if attribute.raw.len() > MAX_VALUE {
                let what = format!("an attribute value of more than {MAX_VALUE} bytes");
                return Err(self.reader.flaw(&what, attribute.at));
            }
            // nothing of an unknown element is read.
            if kind == ElementKind::Other {
                continue;
            }
            // the attributes that are read.
            let bit = match attribute.name {
                "id" => 1,
                "ref" => 2,
                "name" => 4,
                "fmt" => 8,
                "addr" => 16,
                "inlined" if kind == ElementKind::Frame => {
                    // Optional metadata never makes a previously accepted
                    // export fail. Any duplicate makes the evidence unknown.
                    if seen & INLINE_SEEN == 0 && attribute.raw == "true" {
                        seen |= INLINE_TRUE;
                    } else {
                        seen &= !INLINE_TRUE;
                    }
                    seen |= INLINE_SEEN;
                    continue;
                }
                _ => continue,
            };
            // an attribute stands once on an element.
            if seen & bit != 0 {
                return Err(self.reader.flaw(INVALID, attribute.at));
            }
            seen |= bit;
            match (attribute.name, kind) {
                ("id", _) => id = Some(self.id_or_ref(attribute)?),
                ("ref", _) => reference = Some(self.id_or_ref(attribute)?),
                ("name", ElementKind::Frame | ElementKind::Binary)
                | ("fmt", ElementKind::Thread | ElementKind::Process | ElementKind::Message) => {
                    label = Some(attribute);
                }
                ("addr", ElementKind::Frame) => addr = Some(attribute),
                _ => {}
            }
        }
        // Preserve the choice of attribute, not the spelling of its value.
        let (label, frame_origin) = match label.filter(|name| !name.raw.is_empty()) {
            None if addr.is_some() => (addr, SymbolOrigin::Absolute),
            name => (name, SymbolOrigin::Named),
        };
        let mark = self.scratch.len();
        let role = match reference {
            // `ref` is the only attribute.
            Some(_) if attributes.taken() != 1 => return Err(self.reader.flaw(CONFLICT, at)),
            Some(target) => Role::Reference(self.resolve(kind, target)),
            None => {
                if let Some(Attribute { raw, at, .. }) = label {
                    xml::unescape(raw, &mut self.scratch)
                        .map_err(|offset| self.reader.flaw(ENTITY, at + offset))?;
                }
                Role::Definition
            }
        };
        self.open.push(OpenElement {
            element: Element::new(kind, frame_origin, seen & INLINE_TRUE != 0),
            at,
            id,
            role,
            mark,
            frames: self.frames.len(),
        });
        Ok(())
    }

    /// Text inside a row.
    fn text(&mut self, raw: &str, at: usize, literal: bool) -> Result<(), Flaw> {
        let Some(open) = self.open.last() else {
            return Ok(());
        };
        if let Role::Reference(_) = open.role {
            // a reference holds whitespace and nothing else. a CDATA
            // section is content whatever is in it.
            return match raw.bytes().position(|b| literal || !xml::is_space(b)) {
                Some(i) => Err(self.reader.flaw(CONFLICT, at + i)),
                None => Ok(()),
            };
        }
        if !open.element.kind().has_text() {
            return Ok(());
        }
        // checked before the text is copied.
        if self.scratch.len() - open.mark + raw.len() > MAX_VALUE {
            let what = format!("more than {MAX_VALUE} bytes of text in one element");
            return Err(self.reader.flaw(&what, at));
        }
        if literal {
            self.scratch.push_str(raw);
            return Ok(());
        }
        xml::unescape(raw, &mut self.scratch)
            .map_err(|offset| self.reader.flaw(ENTITY, at + offset))
    }

    /// An element of a row closed.
    fn close_element(&mut self) -> Result<(), Flaw> {
        let Some(open) = self.open.pop() else {
            return Ok(());
        };
        let value = match open.role {
            Role::Reference(found) => found,
            Role::Definition => self.define(&open)?,
        };
        self.scratch.truncate(open.mark);
        self.frames.truncate(open.frames);
        let kind = open.element.kind();
        // an unknown element gives nothing and registers nothing.
        if kind == ElementKind::Other {
            return Ok(());
        }
        // an id is registered when its element closes, so an element
        // cannot refer to itself or to one around it.
        if let (Some(id), Some(value)) = (open.id, value) {
            self.id_budget
                .take(1)
                .map_err(|what| self.reader.flaw(&what, open.at))?;
            if !self.ids.insert(id, value) {
                return Err(self.reader.flaw("an id that is defined twice", open.at));
            }
        }
        self.give(kind, value, open.at)
    }

    /// The value of a definition, from its label or text and from what
    /// its children gave.
    fn define(&mut self, open: &OpenElement) -> Result<Option<ElementValue>, Flaw> {
        let text = &self.scratch[open.mark..];
        let frames = &self.frames[open.frames..];
        let reader = &self.reader;
        let flaw = |what: &str| reader.flaw(what, open.at);
        let refused = |error: BuildError| reader.refused(error, open.at);
        Ok(Some(match open.element {
            Element::Leaf(kind) => return self.define_leaf(kind, open),
            Element::Process { pid } => {
                if text.len() > MAX_LABEL {
                    let what = format!("a process label of more than {MAX_LABEL} bytes");
                    return Err(flaw(&what));
                }
                ElementValue::Process(self.labels.process(text, pid).map_err(|what| flaw(&what))?)
            }
            Element::Thread { tid, process } => self.define_thread(open, tid, process)?,
            Element::Source { path, extra } => match path {
                Some(path) if !extra => {
                    ElementValue::Source(SourceSite::new(path, reader.source_line(open.at)))
                }
                _ => return Err(flaw("a source that does not hold exactly one path")),
            },
            Element::Frame {
                origin,
                recorded_inlined,
                binary,
                source,
            } => self.define_frame(open, origin, recorded_inlined, binary, source)?,
            Element::Backtrace => ElementValue::Backtrace(
                stack(&mut self.builder, &mut self.chain, frames).map_err(refused)?,
            ),
            Element::Tagged { nested } => ElementValue::Tagged(match nested {
                // the frames are its own or those of the `backtrace`
                // inside it, not both.
                Some(_) if !frames.is_empty() => {
                    return Err(flaw("a tagged-backtrace with frames beside its backtrace"));
                }
                Some(stack) => stack,
                None => stack(&mut self.builder, &mut self.chain, frames).map_err(refused)?,
            }),
        }))
    }

    /// The value of an element without children that are read: a name
    /// from its text, or a number.
    fn define_leaf(
        &mut self,
        kind: ElementKind,
        open: &OpenElement,
    ) -> Result<Option<ElementValue>, Flaw> {
        let text = &self.scratch[open.mark..];
        let reader = &self.reader;
        let flaw = |what: &str| reader.flaw(what, open.at);
        let max_text_bytes = self.max_text_bytes;
        let too_much_text = || {
            let max = max_text_bytes as u64;
            let limit = Limit::TextBytes;
            reader.refused(BuildError::Limit { limit, max }, open.at)
        };
        Ok(Some(match kind {
            ElementKind::Other => return Ok(None),
            ElementKind::Path => {
                // the whole path is kept, to tell files apart. only
                // its file name is shown, so that is what is bounded.
                let path = text.trim_matches([' ', '\t', '\n', '\r']);
                if file_name(path).len() > MAX_LABEL {
                    let what = format!("a source file name of more than {MAX_LABEL} bytes");
                    return Err(flaw(&what));
                }
                ElementValue::Path(self.labels.path(path).map_err(|what| flaw(&what))?)
            }
            ElementKind::Binary => {
                // the image without its directories.
                let name = file_name(text);
                if name.len() > MAX_LABEL {
                    let what = format!("a binary name of more than {MAX_LABEL} bytes");
                    return Err(flaw(&what));
                }
                let index = self.labels.module(name).map_err(|what| flaw(&what))?;
                self.builder
                    .recorded_image(name, || reader.binary_identity(open.at));
                ElementValue::Binary(index)
            }
            ElementKind::EventType => {
                ElementValue::EventType(match text.trim_matches([' ', '\t', '\n', '\r']) {
                    "Begin" => Phase::Begin,
                    "End" => Phase::End,
                    "Event" => Phase::Event,
                    _ => return Err(flaw("an event-type that is not Begin, End or Event")),
                })
            }
            ElementKind::SignpostName => {
                let name = text.trim_matches([' ', '\t', '\n', '\r']);
                if name.len() > MAX_LABEL {
                    let what = format!("a signpost name of more than {MAX_LABEL} bytes");
                    return Err(flaw(&what));
                }
                // a blank name still needs a symbol.
                let name = if name.is_empty() { "[no name]" } else { name };
                let id = self.texts.intern(name, self.max_text_bytes);
                ElementValue::SignpostName(id.ok_or_else(too_much_text)?)
            }
            // the message as the export formats it.
            ElementKind::Message => {
                // as a name: the space of the document goes first, and
                // the bound is on what is left.
                let text = text.trim_matches([' ', '\t', '\n', '\r']);
                if text.len() > MAX_LABEL {
                    let what = format!("a signpost message of more than {MAX_LABEL} bytes");
                    return Err(flaw(&what));
                }
                ElementValue::Message(if text.is_empty() {
                    None
                } else {
                    let id = self.texts.intern(text, self.max_text_bytes);
                    Some(id.ok_or_else(too_much_text)?)
                })
            }
            kind => {
                // the leaf that is left has no content: a sentinel.
                let Some(name) = kind.number_name() else {
                    return Ok(Some(ElementValue::Sentinel));
                };
                // digits only, so never through floating point.
                let number =
                    count(text.trim_matches([' ', '\t', '\n', '\r'])).ok_or_else(|| {
                        flaw(&format!("a {name} that is not an unsigned 64-bit integer"))
                    })?;
                match kind {
                    ElementKind::SampleTime => ElementValue::SampleTime(number),
                    ElementKind::Weight => ElementValue::Weight(number),
                    ElementKind::Tid => ElementValue::Tid(number),
                    ElementKind::EventTime => ElementValue::EventTime(number),
                    ElementKind::SignpostId => ElementValue::SignpostId(number),
                    _ => ElementValue::Pid(number),
                }
            }
        }))
    }

    /// A thread becomes a track. Its label is the name, and `tid` and
    /// `process` are what its children gave.
    fn define_thread(
        &mut self,
        open: &OpenElement,
        tid: Option<u64>,
        process: Option<u32>,
    ) -> Result<ElementValue, Flaw> {
        let text = &self.scratch[open.mark..];
        let reader = &self.reader;
        let process = process.and_then(|i| self.labels.processes.get(i as usize));
        // the label, or the tid for a thread without one. the process
        // follows, unless the label has `pid:` and so names it already.
        let mut name = if !text.is_empty() {
            text.to_owned()
        } else if let Some(tid) = tid {
            format!("Thread {tid}")
        } else {
            return Err(reader.flaw("a thread without a name and without a tid", open.at));
        };
        if let Some(process) = process.filter(|p| !p.label.is_empty())
            && !text.contains("pid:")
        {
            name.push_str(" \u{b7} ");
            name.push_str(&process.label);
        }
        // every definition is a track of its own, even when another
        // has its name or its tid. the track says which thread of which
        // process it is.
        let pid = process.and_then(|p| p.pid);
        let process = process.map_or("", Process::name);
        let spec = TrackSpec::new(&name, evp_model::Kind::Points, Unit::Time)
            .thread(pid, tid)
            .process(process);
        let track = self
            .builder
            .track(spec)
            .map_err(|error| reader.refused(error, open.at))?;
        // two exports define one thread twice.
        let key = ThreadKey {
            name: name.into(),
            pid,
            tid,
            process: process.into(),
        };
        let next = u32::try_from(self.threads.len()).unwrap_or(u32::MAX);
        let slot = *self.thread_slots.entry(key.clone()).or_insert_with(|| {
            self.threads.push(key);
            next
        });
        if self.thread_of.len() <= track.index() {
            self.thread_of.resize(track.index() + 1, u32::MAX);
        }
        self.thread_of[track.index()] = slot;
        Ok(ElementValue::Thread(track))
    }

    /// A frame becomes a symbol. Its label is the name, and `binary`
    /// and `source` are what its children gave.
    fn define_frame(
        &mut self,
        open: &OpenElement,
        origin: SymbolOrigin,
        recorded_inlined: bool,
        binary: Option<u32>,
        source: Option<SourceSite>,
    ) -> Result<ElementValue, Flaw> {
        let text = &self.scratch[open.mark..];
        let module = binary
            .and_then(|i| self.labels.modules.get(i as usize))
            .map_or("", |module| &**module);
        // the file name is kept and the path tells two
        // files with one name apart. a path without a file name gives
        // the frame no file.
        let file = source
            .and_then(|site| {
                Some((
                    file_name(self.labels.paths.get(site.path() as usize)?),
                    site.path(),
                ))
            })
            .filter(|(file, _)| !file.is_empty());
        // demangled before it is interned, so two mangled names that
        // print the same are one symbol. the line is 0: the export has
        // the line that was running, not the line of the function, and
        // it would split one function into many symbols.
        let name = if origin == SymbolOrigin::Named {
            demangle(text)
        } else {
            text.into()
        };
        let symbol = SymbolRef {
            origin,
            ..SymbolRef::new(&name)
                .module(module)
                .file(file.map_or("", |(file, _)| file), 0)
        };
        let slot = file.map(|(_, slot)| slot);
        let refused = |error| self.reader.refused(error, open.at);
        let symbol = self.builder.symbol_in(symbol, slot).map_err(refused)?;
        // Preserve observed lines in the physical frame, not the logical
        // function. Instruments deliberately exposes only file basenames.
        let frame = match (file, source) {
            (Some((name, _)), Some(site)) if site.line != 0 => {
                if let Some((previous, previous_site, previous_inline, frame)) =
                    self.last_sampled_frame
                    && previous == symbol
                    && previous_site == site
                    && previous_inline == recorded_inlined
                {
                    frame
                } else {
                    let frame = self
                        .builder
                        .frame_id_with_inline(symbol, name, site.line, recorded_inlined)
                        .map_err(refused)?;
                    self.last_sampled_frame = Some((symbol, site, recorded_inlined, frame));
                    frame
                }
            }
            _ => self
                .builder
                .frame_id_with_inline(symbol, "", 0, recorded_inlined)
                .map_err(refused)?,
        };
        Ok(ElementValue::Frame(frame))
    }

    /// Hand the value of a closed element to its parent. A reference
    /// that did not resolve fails here, where it is needed.
    fn give(
        &mut self,
        kind: ElementKind,
        value: Option<ElementValue>,
        at: usize,
    ) -> Result<(), Flaw> {
        let reader = &self.reader;
        let unresolved = || reader.flaw(UNRESOLVED, at);
        let Some(parent) = self.open.last_mut() else {
            return self.column(kind, value, at);
        };
        match (&mut parent.element, kind) {
            (Element::Process { pid }, ElementKind::Pid) => {
                let Some(ElementValue::Pid(number)) = value else {
                    return Err(unresolved());
                };
                if pid.replace(number).is_some() {
                    return Err(reader.flaw("a process with two pids", at));
                }
            }
            (Element::Thread { tid, .. }, ElementKind::Tid) => {
                let Some(ElementValue::Tid(number)) = value else {
                    return Err(unresolved());
                };
                if tid.replace(number).is_some() {
                    return Err(reader.flaw("a thread with two tids", at));
                }
            }
            (Element::Thread { process, .. }, ElementKind::Process) => {
                let Some(ElementValue::Process(index)) = value else {
                    return Err(unresolved());
                };
                if process.replace(index).is_some() {
                    return Err(reader.flaw("a thread with two processes", at));
                }
            }
            // a source holds one path and nothing else that gives a
            // value.
            (Element::Source { path, extra }, ElementKind::Path) => {
                let Some(ElementValue::Path(slot)) = value else {
                    return Err(unresolved());
                };
                *extra |= path.replace(slot).is_some();
            }
            (Element::Source { extra, .. }, _) => *extra = true,
            (Element::Frame { binary, .. }, ElementKind::Binary) => {
                let Some(ElementValue::Binary(index)) = value else {
                    return Err(unresolved());
                };
                if binary.replace(index).is_some() {
                    return Err(reader.flaw("a frame with two binaries", at));
                }
            }
            (Element::Frame { source, .. }, ElementKind::Source) => {
                let Some(ElementValue::Source(slot)) = value else {
                    return Err(unresolved());
                };
                if source.replace(slot).is_some() {
                    return Err(reader.flaw("a frame with two sources", at));
                }
            }
            (Element::Backtrace | Element::Tagged { .. }, ElementKind::Frame) => {
                let Some(ElementValue::Frame(symbol)) = value else {
                    return Err(unresolved());
                };
                // the model would refuse the path. refuse the
                // frames before they pile up.
                let depth = self.builder.limits().depth;
                if self.frames.len() - parent.frames >= usize::from(depth) {
                    let error = BuildError::Limit {
                        limit: Limit::Depth,
                        max: depth.into(),
                    };
                    return Err(reader.refused(error, at));
                }
                self.frames.push(symbol);
            }
            // a `tagged-backtrace` may hold one `backtrace` in the
            // place of its frames.
            (Element::Tagged { nested }, ElementKind::Backtrace) => {
                let Some(ElementValue::Backtrace(stack)) = value else {
                    return Err(unresolved());
                };
                if nested.replace(stack).is_some() {
                    return Err(reader.flaw("a tagged-backtrace with two backtraces", at));
                }
            }
            // a value that its parent has no use for.
            _ => {}
        }
        Ok(())
    }

    /// a direct child of the row.
    fn column(
        &mut self,
        kind: ElementKind,
        value: Option<ElementValue>,
        at: usize,
    ) -> Result<(), Flaw> {
        let row = &mut self.row;
        let twice = match (kind, value) {
            // a signpost has its time under another name.
            (_, Some(ElementValue::SampleTime(time) | ElementValue::EventTime(time))) => {
                row.time.replace(time).is_some()
            }
            (_, Some(ElementValue::Weight(weight))) => row.weight.replace(weight).is_some(),
            (_, Some(ElementValue::Thread(track))) => row.track.replace(track).is_some(),
            // either element is the stack of the row.
            (_, Some(ElementValue::Backtrace(stack) | ElementValue::Tagged(stack))) => {
                row.stack.replace(stack).is_some()
            }
            // the columns of a signpost.
            (_, Some(ElementValue::EventType(phase))) => row.phase.replace(phase).is_some(),
            (_, Some(ElementValue::SignpostId(ident))) => row.ident.replace(ident).is_some(),
            (_, Some(ElementValue::SignpostName(name))) => row.name.replace(name).is_some(),
            (_, Some(ElementValue::Message(message))) => {
                row.message = message;
                false
            }
            (
                ElementKind::SampleTime
                | ElementKind::Weight
                | ElementKind::Thread
                | ElementKind::Backtrace
                | ElementKind::Tagged
                | ElementKind::EventTime
                | ElementKind::EventType
                | ElementKind::SignpostName,
                _,
            ) => {
                return Err(self.reader.flaw(UNRESOLVED, at));
            }
            (ElementKind::Sentinel, _) => {
                row.sentinel = true;
                false
            }
            // read, and not used.
            _ => false,
        };
        if twice {
            return Err(self.reader.flaw("a sample with one field twice", at));
        }
        Ok(())
    }

    /// the path of a sample that has no frames.
    fn no_stack_path(&mut self, at: usize) -> Result<PathId, Flaw> {
        self.stackless += 1;
        if let Some(path) = self.no_stack {
            return Ok(path);
        }
        let path = self
            .builder
            .symbol(SymbolRef::new("[no stack]"))
            .and_then(|symbol| self.builder.push(PathId::ROOT, symbol))
            .map_err(|error| self.reader.refused(error, at))?;
        Ok(*self.no_stack.insert(path))
    }

    /// the row closed and becomes a point.
    fn sample(&mut self) -> Result<(), Flaw> {
        let row = std::mem::take(&mut self.row);
        let (Some(time), Some(weight), Some(track)) = (row.time, row.weight, row.track) else {
            let what = "a sample without a sample-time, a weight or a thread";
            return Err(self.reader.flaw(what, row.at));
        };
        let path = match row.stack {
            Some(Some(path)) => path,
            // no stack element. a sentinel anywhere in the row stands
            // for the one that is missing.
            None if !row.sentinel => {
                return Err(self.reader.flaw("a sample without a backtrace", row.at));
            }
            _ => self.no_stack_path(row.at)?,
        };
        // the model refuses a weight of zero.
        self.builder
            .point(track, time, weight, path)
            .map_err(|error| self.reader.refused(error, row.at))?;
        *self.sampled.entry(track).or_default() += 1;
        Ok(())
    }

    /// the row closed and is kept until every row is read.
    fn signpost(&mut self) -> Result<(), Flaw> {
        let row = std::mem::take(&mut self.row);
        let thread = row
            .track
            .and_then(|track| self.thread_of.get(track.index()).copied());
        let (Some(time), Some(thread), Some(phase), Some(name)) =
            (row.time, thread, row.phase, row.name)
        else {
            let what = "a signpost without an event-time, a thread, an event-type or a name";
            return Err(self.reader.flaw(what, row.at));
        };
        self.signpost_budget
            .take(1)
            .map_err(|what| self.reader.flaw(&what, row.at))?;
        // the model's clock starts at the first tick of any table.
        self.builder.clock(time);
        self.signposts.push(Signpost {
            time,
            thread,
            phase,
            ident: row.ident.unwrap_or(0),
            name,
            message: row.message,
        });
        Ok(())
    }

    /// an end closes the begin that waits for it. Says
    /// whether one did.
    fn end(
        &mut self,
        signposts: &[Signpost],
        end: &Signpost,
        pairing: &mut Pairing,
    ) -> Result<bool, BuildError> {
        let pid = self.threads[end.thread as usize].pid;
        let key = (pid, end.ident, end.name);
        let Some(begin_index) = pairing.waiting.end(key, end.thread) else {
            return Ok(false);
        };
        let begin = &signposts[begin_index as usize];
        // an interval of no length is left out and counted.
        if begin.time == end.time {
            pairing.empty += 1;
            return Ok(true);
        }
        pairing.count += 1;
        let symbol = &mut pairing.symbols[begin.name.0 as usize];
        let name = if let Some(name) = *symbol {
            name
        } else {
            let name = SymbolRef::new(self.texts.get(begin.name));
            *symbol.insert(self.builder.symbol(name)?)
        };
        pairing.intervals[begin.thread as usize].push(Interval {
            start: begin.time,
            end: end.time,
            name,
            message: begin.message,
            begin: begin_index,
        });
        Ok(true)
    }

    /// pair the signposts, which are in order
    /// of time.
    fn pair(&mut self, signposts: &[Signpost]) -> Result<Pairing, BuildError> {
        let threads = self.threads.len();
        let mut pairing = Pairing {
            waiting: Waiting::new(signposts.len()),
            symbols: vec![None; self.texts.len()],
            intervals: vec![Vec::new(); threads],
            events: vec![Vec::new(); threads],
            count: 0,
            unmatched: 0,
            empty: 0,
        };
        // ends that no begin from before their instant waits for.
        let mut late: Vec<&Signpost> = Vec::new();
        let mut first = 0;
        for instant in signposts.chunk_by(|a, b| a.time == b.time) {
            // the export does not keep the order of the
            // signposts of one instant. an end is taken first: it
            // closes what began before, and an interval that begins
            // where another ended touches it.
            for signpost in instant {
                match signpost.phase {
                    Phase::Begin => {}
                    Phase::End => {
                        if !self.end(signposts, signpost, &mut pairing)? {
                            late.push(signpost);
                        }
                    }
                    Phase::Event => {
                        // an event is a mark, labelled with its name
                        // and with what it says.
                        let name = self.texts.get(signpost.name);
                        let label = match signpost.message {
                            None => self.builder.symbol(SymbolRef::new(name))?,
                            Some(message) => {
                                let label = format!("{name}: {}", self.texts.get(message));
                                self.builder.symbol(SymbolRef::new(&label))?
                            }
                        };
                        pairing.events[signpost.thread as usize].push((signpost.time, label));
                    }
                }
            }
            for (index, signpost) in instant.iter().enumerate() {
                if signpost.phase == Phase::Begin {
                    let index = u32::try_from(first + index).expect("MAX_SIGNPOSTS fits u32");
                    let pid = self.threads[signpost.thread as usize].pid;
                    let key = (pid, signpost.ident, signpost.name);
                    pairing.waiting.begin(key, signpost.thread, index);
                }
            }
            // what is left ended in the instant it began,
            // or never began.
            for signpost in late.drain(..) {
                if !self.end(signposts, signpost, &mut pairing)? {
                    pairing.unmatched += 1;
                }
            }
            first += instant.len();
        }
        pairing.unmatched += pairing.waiting.unended();
        Ok(pairing)
    }

    /// signposts become spans and marks.
    fn place(&mut self) -> Result<(), BuildError> {
        let mut signposts = std::mem::take(&mut self.signposts);
        if signposts.is_empty() {
            return Ok(());
        }
        // in order of time. the sort is stable, so equal
        // signposts of two tables stay next to one another.
        signposts.sort_by_key(|signpost| signpost.time);
        drop_repeats(&mut signposts);
        let Pairing {
            intervals,
            events,
            count,
            unmatched,
            empty,
            ..
        } = self.pair(&signposts)?;
        drop(signposts);
        let instants: usize = events.iter().map(Vec::len).sum();
        let (mut crossing, mut dropped) = (0u64, 0u64);
        for (thread, (mut intervals, events)) in intervals.into_iter().zip(events).enumerate() {
            if intervals.is_empty() && events.is_empty() {
                continue;
            }
            // the outer of two that start together first,
            // and of two with one range the one that began first.
            intervals.sort_unstable_by_key(|interval| {
                (
                    interval.start,
                    std::cmp::Reverse(interval.end),
                    interval.begin,
                )
            });
            let (moved, left) = self.lanes(thread, &intervals, &events)?;
            crossing += moved;
            dropped += left;
        }
        // the stacks stay what a question is asked of.
        let busiest = self
            .sampled
            .iter()
            .max_by_key(|&(&track, &samples)| (samples, std::cmp::Reverse(track)));
        if let Some((&track, _)) = busiest {
            self.builder.prefer(track);
        }
        // what became of the signposts, in notes.
        // a run of events alone has marks and no span to promise.
        self.builder.note(if count == dropped {
            format!("Signposts appear as marks on the tracks named signposts ({instants} events).")
        } else {
            format!(
                "Signposts appear as spans on the tracks named signposts ({} intervals).",
                count - dropped
            )
        });
        for (n, what) in [
            (
                unmatched,
                "have a begin without an end, or an end without a begin",
            ),
            (empty, "begin and end at the same instant"),
        ] {
            if n != 0 {
                self.builder
                    .note(format!("Signposts that {what} are left out ({n})."));
            }
        }
        if crossing != 0 {
            self.builder.note(format!(
                "Signpost intervals that cross another on their thread are on a track of \
                 their own ({crossing})."
            ));
        }
        if dropped != 0 {
            self.builder.note(format!(
                "Signpost intervals that cross one another more than {MAX_LANES} deep are \
                 left out ({dropped})."
            ));
        }
        Ok(())
    }

    /// the intervals of one thread, the outer first, onto
    /// tracks on which they nest. Gives how many went to a track after
    /// the first, and how many fit none.
    fn lanes(
        &mut self,
        thread: usize,
        intervals: &[Interval],
        events: &[(u64, SymbolId)],
    ) -> Result<(u64, u64), BuildError> {
        struct Lane {
            track: TrackId,
            /// where the open intervals end, outermost first.
            open_ends: Vec<u64>,
        }
        let key = self.threads[thread].clone();
        let mut lanes: Vec<Lane> = Vec::new();
        let (mut crossing, mut dropped) = (0, 0);
        let track = |builder: &mut Builder, number: usize| {
            let name = if number == 0 {
                format!("signposts \u{b7} {}", key.name)
            } else {
                format!("signposts {} \u{b7} {}", number + 1, key.name)
            };
            let spec = TrackSpec::new(&name, evp_model::Kind::Intervals, Unit::Time)
                .thread(key.pid, key.tid)
                .process(&key.process);
            builder.track(spec)
        };
        for interval in intervals {
            // the first lane where nothing is open, or where the
            // innermost open interval ends no earlier than this one.
            let fits = lanes.iter_mut().position(|lane| {
                while lane
                    .open_ends
                    .last()
                    .is_some_and(|&end| end <= interval.start)
                {
                    lane.open_ends.pop();
                }
                lane.open_ends.last().is_none_or(|&end| end >= interval.end)
            });
            let i = match fits {
                Some(i) => i,
                // no lane takes it and the thread has all it may have.
                None if lanes.len() == MAX_LANES => {
                    dropped += 1;
                    continue;
                }
                None => {
                    let track = track(&mut self.builder, lanes.len())?;
                    lanes.push(Lane {
                        track,
                        open_ends: Vec::new(),
                    });
                    lanes.len() - 1
                }
            };
            crossing += u64::from(i != 0);
            let lane = &mut lanes[i];
            lane.open_ends.push(interval.end);
            // what a begin says is the label of its span.
            let label = interval.message.map(|message| self.texts.get(message));
            self.builder.span(
                lane.track,
                interval.start..interval.end,
                interval.name,
                label,
            )?;
        }
        if !events.is_empty() {
            let first = match lanes.first() {
                Some(lane) => lane.track,
                None => track(&mut self.builder, 0)?,
            };
            for &(time, label) in events {
                self.builder.mark(first, time, label)?;
            }
        }
        Ok((crossing, dropped))
    }

    fn finish(mut self) -> Result<Profile, Flaw> {
        // a file of signposts alone has no samples to say this of.
        if self.tables != 0 {
            self.builder
                .note("Time Profiler assigns a statistical weight to each point sample.");
        }
        self.place()?;
        if self.stackless > 0 {
            self.builder.note(format!(
                "Samples without a backtrace appear as [no stack] ({}).",
                self.stackless
            ));
        }
        Ok(self.builder.finish()?)
    }
}

fn decode(text: &str, limits: Limits, bounds: Bounds) -> Result<Profile, Flaw> {
    let mut decoder = Decoder::new(text, limits, bounds);
    decoder.run()?;
    decoder.finish()
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    decode(text, limits, BOUNDS)
}

#[cfg(test)]
mod tests {
    use super::xml::unescape;
    use super::*;
    use std::fmt::Write;

    fn message(flaw: Flaw) -> String {
        flaw.in_format(FORMAT).to_string()
    }

    /// Every event of a document, one string each: `<name a=1`, `/`,
    /// `'text` and `!cdata`.
    fn events(doc: &str) -> Result<Vec<String>, String> {
        let mut reader = Reader::new(doc);
        let mut out = Vec::new();
        loop {
            match reader.next().map_err(message)? {
                Event::Open { name, .. } => {
                    let mut tag = format!("<{name}");
                    while let Some(attribute) = reader.attribute().map_err(message)? {
                        let mut value = String::new();
                        unescape(attribute.raw, &mut value).map_err(|at| format!("entity {at}"))?;
                        write!(tag, " {}={value}", attribute.name).unwrap();
                    }
                    out.push(tag);
                }
                Event::Close => out.push("/".into()),
                Event::Text { raw, literal, .. } => {
                    out.push(format!("{}{raw}", if literal { '!' } else { '\'' }));
                }
                Event::End => return Ok(out),
            }
        }
    }

    fn table(rows: &str) -> String {
        format!(
            "<trace-query-result><node><schema name=\"time-profile\"/>\n{rows}\n</node>\
             </trace-query-result>"
        )
    }

    fn with(bounds: Bounds, rows: &str) -> Result<Profile, String> {
        decode(&table(rows), Limits::default(), bounds).map_err(message)
    }

    #[test]
    fn xml_the_reader_gives_elements_attributes_and_text() {
        let doc = "\u{feff}<?xml version=\"1.0\" encoding=\"x\"?>\n<!-- a <b> -->\n\
                   <a x = \"1 > 0\" y='\"q\"'>t<b/><![CDATA[<&>]]><c\n k=\"&lt;\"\t></c >&amp;</a>\n\
                   <?pi?> ";
        assert_eq!(
            events(doc).unwrap(),
            [
                "<a x=1 > 0 y=\"q\"",
                "'t",
                "<b",
                "/",
                "!<&>",
                "<c k=<",
                "/",
                "'&amp;",
                "/"
            ]
        );
        // attributes that nobody asks for are passed over.
        let mut reader = Reader::new("<a x='1' y='2'><b z='3'/></a>");
        let mut seen = Vec::new();
        loop {
            match reader.next().map_err(message).unwrap() {
                Event::Open { name, at } => seen.push((name, at, reader.depth())),
                Event::Close => seen.push(("/", 0, reader.depth())),
                Event::Text { .. } => panic!(),
                Event::End => break,
            }
        }
        assert_eq!(seen, [("a", 0, 1), ("b", 15, 2), ("/", 0, 1), ("/", 0, 0)]);
    }

    #[test]
    fn xml_only_predefined_entities_and_character_references_exist() {
        let read = |raw: &str| {
            let mut out = String::from(">");
            unescape(raw, &mut out).map(|()| out)
        };
        assert_eq!(
            read("a&lt;b&gt;&amp;&quot;&apos;&#65;&#x41;&#x1F600;&#10;é&#x00000000000041;")
                .unwrap(),
            ">a<b>&\"'AA\u{1F600}\néA"
        );
        assert_eq!(read("plain").unwrap(), ">plain");
        for (bad, at) in [
            ("&unknown;", 0),
            ("ab&nbsp;", 2),
            ("é&", 2),
            ("&amp", 0),
            ("&;", 0),
            ("&#;", 0),
            ("&#x;", 0),
            ("&#0;", 0),
            ("&#x1F;", 0),
            ("&#xD800;", 0),
            ("&#xFFFE;", 0),
            ("&#x110000;", 0),
            ("&#99999999999;", 0),
            ("&#+65;", 0),
            ("&#x+41;", 0),
            ("&#X41;", 0),
            ("&#6 5;", 0),
            ("&AMP;", 0),
            ("&amp;&lt ;", 5),
            ("&a-name-that-goes-on-and-on;", 0),
            ("&#x000000000000041;", 0),
        ] {
            assert_eq!(read(bad), Err(at), "{bad}");
        }
    }

    #[test]
    fn xml_malformed_and_truncated_documents_give_a_position() {
        let invalid =
            |line, column| format!("instruments: invalid XML at line {line}, column {column}");
        let truncated =
            |line, column| format!("instruments: truncated XML at line {line}, column {column}");
        for (doc, error) in [
            ("<a></b>", invalid(1, 4)),
            ("</a>", invalid(1, 1)),
            ("<a/></a>", invalid(1, 5)),
            ("<a>\n<b></a></b>", invalid(2, 4)),
            ("text<a/>", invalid(1, 1)),
            ("<a/>\n tail", invalid(2, 2)),
            ("<a/>]]>", invalid(1, 5)),
            ("< a/>", invalid(1, 2)),
            ("<>", invalid(1, 2)),
            ("<a x/>", invalid(1, 5)),
            ("<a x=1/>", invalid(1, 6)),
            ("<a x='1'y='2'/>", invalid(1, 9)),
            ("<a x='1' ='2'/>", invalid(1, 10)),
            ("<a x='<'/>", invalid(1, 7)),
            ("<a / >", invalid(1, 5)),
            ("<a></a x='1'>", invalid(1, 8)),
            ("<é>\n<é x=\"é\" é/>", invalid(2, 11)),
            ("<![CDATA[x]]><a/>", invalid(1, 1)),
            ("<a>", truncated(1, 4)),
            ("<a", truncated(1, 3)),
            ("<", truncated(1, 2)),
            ("<a x", truncated(1, 5)),
            ("<a x=", truncated(1, 6)),
            ("<a x='1", truncated(1, 8)),
            ("<a x='1'", truncated(1, 9)),
            ("<a /", truncated(1, 5)),
            ("<a>\n</a", truncated(2, 4)),
            ("<a></", truncated(1, 6)),
            ("<a><!-- c", truncated(1, 10)),
            ("<a><!-", truncated(1, 7)),
            ("<a><!", truncated(1, 6)),
            ("<a><![CDATA[ x ]]", truncated(1, 18)),
            ("<a><![CD", truncated(1, 9)),
            ("<a><?pi", truncated(1, 8)),
            ("<a>text", truncated(1, 8)),
        ] {
            assert_eq!(events(doc), Err(error), "{doc}");
        }
        // wherever a declaration stands.
        for doc in [
            "<!DOCTYPE a>",
            "<?xml version='1.0'?>\n<!DOCTYPE a [<!ENTITY b 'c'>]><a/>",
            "<a><!ENTITY b 'c'></a>",
            "<a/><!ELEMENT a ANY>",
            "<a><!x></a>",
        ] {
            let error = events(doc).unwrap_err();
            assert!(
                error
                    .starts_with("instruments: a document type declaration is not allowed at line"),
                "{doc}: {error}"
            );
        }
    }

    #[test]
    fn xml_nesting_is_bounded_and_nothing_recurses() {
        let nested = |depth: usize| format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth));
        assert_eq!(events(&nested(32)).unwrap().len(), 64);
        assert_eq!(
            events(&nested(33)),
            Err("instruments: more than 32 nested elements at line 1, column 97".into())
        );
        // far past the limit: refused at once, and not as truncated.
        assert_eq!(
            events(&"<a>".repeat(5_000_000)),
            Err("instruments: more than 32 nested elements at line 1, column 97".into())
        );
        // wide is fine.
        let wide = format!("<a>{}</a>", "<b><c/></b>".repeat(100_000));
        assert_eq!(events(&wide).unwrap().len(), 400_002);
    }

    #[test]
    fn xml_ids_index_a_table_and_far_ids_go_to_a_map() {
        // millions of ids are held, so one must stay small.
        assert!(size_of::<Option<ElementValue>>() <= 16);
        let mut ids = Ids::default();
        for id in [1, 2, 3, 0, 1024, u32::MAX, 5_000_000] {
            assert!(ids.insert(id, ElementValue::Tid(u64::from(id))), "{id}");
            assert!(!ids.insert(id, ElementValue::Sentinel), "{id}");
        }
        for id in [1, 2, 3, 0, 1024, u32::MAX, 5_000_000] {
            assert_eq!(ids.get(id), Some(ElementValue::Tid(u64::from(id))), "{id}");
        }
        assert_eq!((ids.get(4), ids.get(4_999_999)), (None, None));
        // the far ids did not grow the table.
        assert_eq!((ids.dense.len(), ids.sparse.len(), ids.count), (1025, 2, 7));
        // an id that the table has grown past is still found in the map.
        let mut ids = Ids::default();
        assert!(ids.insert(3000, ElementValue::Sentinel));
        for id in 0..2000 {
            assert!(ids.insert(id, ElementValue::Sentinel));
        }
        assert!(ids.insert(3001, ElementValue::Sentinel));
        assert!(ids.dense.len() > 3000 && ids.sparse.len() == 1);
        assert!(!ids.insert(3000, ElementValue::Sentinel));
        assert_eq!(ids.get(3000), Some(ElementValue::Sentinel));
    }

    #[test]
    fn xml_a_plain_reference_is_read_as_any_other_spelling_of_it() {
        // what a row says, or why it is refused, without the place: the
        // two spellings differ in length.
        let read = |row: &str| {
            with(BOUNDS, row)
                .map(|profile| format!("{profile:?}"))
                .map_err(|error| {
                    let end = error.find(", column").unwrap_or(error.len());
                    error[..end].to_owned()
                })
        };
        let first = "<row><sample-time id=\"1\">1</sample-time><thread id=\"2\" fmt=\"t\"/>\
             <weight id=\"3\">1</weight><backtrace id=\"4\"><frame id=\"5\" name=\"f\"/>\
             <frame id=\"6\" name=\"g\"><binary id=\"7\" name=\"b\"/></frame></backtrace></row>\n";
        let row = |time: &str, stack: &str| {
            format!("{first}<row>{time}<thread REF=\"2\"/><weight REF=\"3\"/>{stack}</row>")
        };
        let time = "<sample-time REF=\"1\"/>";
        let whole = "<backtrace REF=\"4\"/>";
        let mut accepted = 0;
        for doc in [
            row(time, whole),
            row(
                time,
                "<backtrace><frame REF=\"5\"/>\n<frame REF=\"6\"/></backtrace>",
            ),
            row(
                time,
                "<backtrace><frame REF=\"6\"/><frame REF=\"6\"/></backtrace>",
            ),
            row(time, &format!("{whole}<core REF=\"99\"/>")),
            row(time, "<backtrace REF=\"004\"/>"),
            // another kind, no such id, and ids that are no number.
            row(time, "<backtrace REF=\"5\"/>"),
            row(time, "<backtrace REF=\"99\"/>"),
            row(time, "<backtrace REF=\"4294967296\"/>"),
            row(time, "<backtrace REF=\"\"/>"),
            row(time, "<backtrace REF=\"4x\"/>"),
            row(time, "<backtrace><frame REF=\"99\"/></backtrace>"),
            row("<sample-time REF=\"2\"/>", whole),
            row(&time.repeat(2), whole),
            // what stands nowhere in a row, and nothing in a reference.
            row(time, "<row REF=\"4\"/>"),
            row(time, "<schema REF=\"4\"/>"),
            row(time, "<backtrace ref='4'><frame REF=\"5\"/></backtrace>"),
            row(time, "<backtrace REF=\"4\" id=\"8\"/>"),
            row(time, "<backtrace REF=\"4\" />"),
            row(time, "<backtrace REF=\"4\"></backtrace>"),
            row(time, "<backtrace REF=\"4\"/"),
        ] {
            let plain = read(&doc.replace("REF", "ref"));
            assert_eq!(plain, read(&doc.replace("REF", " ref")), "{doc}");
            accepted += usize::from(plain.is_ok());
        }
        assert_eq!(accepted, 7);
    }

    #[test]
    fn xml_stacks_that_share_callers_keep_their_own_paths() {
        let row = |names: &str| {
            let frames = names.chars().fold(String::new(), |mut frames, name| {
                write!(frames, "<frame name=\"{name}\"/>").unwrap();
                frames
            });
            format!("<row>{SAMPLE}<backtrace>{frames}</backtrace></row>")
        };
        // innermost first. longer, shorter, equal, unrelated and empty.
        let stacks = ["cba", "dcba", "ba", "xba", "xba", "aba", "a", "", "ba", "z"];
        let rows: String = stacks.into_iter().map(row).collect();
        let profile = with(BOUNDS, &rows).unwrap();
        let read: Vec<String> = profile
            .tracks()
            .iter()
            .flat_map(evp_model::Track::samples)
            .map(|sample| {
                let mut names = String::new();
                for &symbol in profile.frames(sample.path).iter().rev() {
                    names.push_str(&profile.symbols()[symbol.index()].name);
                }
                names
            })
            .collect();
        let expected = stacks.map(|names| {
            if names.is_empty() {
                "[no stack]"
            } else {
                names
            }
        });
        assert_eq!(read, expected);
    }

    #[test]
    fn xml_the_first_of_two_bytes_is_found_at_any_offset() {
        // `=` and `!` differ from `<` and `"` in the lowest bit, where a
        // borrow from the byte below would show.
        for len in 0..40 {
            let plain = "=!\u{e9}".repeat(20).into_bytes();
            assert_eq!(xml::find_either(&plain[..len], b'"', b'<'), None);
            for at in 0..len {
                for (byte, next) in [(b'"', b'<'), (b'<', b'"'), (b'"', b'#')] {
                    let mut text = plain[..len].to_vec();
                    text[at] = byte;
                    if at + 1 < len {
                        text[at + 1] = next;
                    }
                    assert_eq!(xml::find_either(&text, b'"', b'<'), Some(at));
                }
            }
        }
    }

    const SAMPLE: &str = "<sample-time>1</sample-time><thread fmt=\"t\"/><weight>1</weight>";

    #[test]
    fn xml_registered_ids_are_bounded() {
        let rows = |ids: usize| {
            let frames = (0..ids).fold(String::new(), |mut frames, id| {
                write!(frames, "<frame id=\"{id}\" name=\"f\"/>").unwrap();
                frames
            });
            format!("<row>{SAMPLE}<backtrace>{frames}</backtrace></row>")
        };
        // the sizes in use. the tests below run on smaller ones.
        assert_eq!(
            (BOUNDS.ids, BOUNDS.entries, BOUNDS.bytes),
            (4_000_000, 500_000, 67_108_864)
        );
        let budget = Bounds { ids: 3, ..BOUNDS };
        assert!(with(budget, &rows(3)).is_ok());
        assert_eq!(
            with(budget, &rows(4)).unwrap_err(),
            "instruments: more than 3 ids at line 2, column 152"
        );
        // an element without an id, and a reference, register nothing.
        let free = format!(
            "{}<row>{SAMPLE}<backtrace><frame name=\"g\"/><frame ref=\"2\"/></backtrace></row>",
            rows(3)
        );
        assert!(with(budget, &free).is_ok());
    }

    #[test]
    fn xml_processes_binaries_and_source_paths_share_a_budget() {
        let frame = |binary: &str, path: &str| {
            format!(
                "<frame name=\"f\"><binary name=\"{binary}\"/>\
                 <source><path>{path}</path></source></frame>"
            )
        };
        let row = |thread: &str, frames: &str| {
            format!(
                "<row><sample-time>1</sample-time>{thread}<weight>1</weight>\
                 <backtrace>{frames}</backtrace></row>"
            )
        };
        let thread = "<thread fmt=\"t\"><process fmt=\"p\"/></thread>";
        // one process, one binary and one path are three entries.
        let entries = |entries| Bounds { entries, ..BOUNDS };
        let one = row(thread, &frame("b", "/s/a.c"));
        assert!(with(entries(3), &one).is_ok());
        assert_eq!(
            with(entries(2), &one).unwrap_err(),
            "instruments: more than 2 processes, binaries and source files at line 2, column 148"
        );
        // a path that was seen costs no entry. a binary of the same
        // name is a definition of its own.
        let again = row(
            thread,
            &format!(
                "{}<frame name=\"g\"><source><path>/s/a.c</path></source></frame>",
                frame("b", "/s/a.c")
            ),
        );
        assert!(with(entries(3), &again).is_ok());
        let again = row(thread, &format!("{0}{0}", frame("b", "/s/a.c")));
        assert!(with(entries(3), &again).is_err());
        assert!(with(entries(4), &again).is_ok());

        // bytes: the process label, the binary name and the path.
        let bytes = |bytes| Bounds { bytes, ..BOUNDS };
        assert!(with(bytes(8), &one).is_ok());
        assert_eq!(
            with(bytes(7), &one).unwrap_err(),
            "instruments: more than 7 bytes of process, binary and source file names at line 2, \
             column 148"
        );
        // a repeated path is free even when the budget is spent.
        let spent = format!(
            "{one}{}",
            row(
                "<thread fmt=\"u\"/>",
                "<frame name=\"h\"><source><path> /s/a.c\n</path></source></frame>"
            )
        );
        let p = with(bytes(8), &spent).unwrap();
        assert_eq!(p.symbols().len(), 2);
        let other = spent.replace(" /s/a.c\n", "/s/b.c");
        assert!(
            with(bytes(8), &other)
                .unwrap_err()
                .contains("more than 8 bytes")
        );
        // the binary is charged for its name, not for its directories.
        let deep = one.replace("name=\"b\"", "name=\"/a/long/way/down/b\"");
        assert!(with(bytes(8), &deep).is_ok());
    }

    #[test]
    fn xml_a_process_name_is_its_label_without_the_pid() {
        let name = |label: &str, pid| {
            let label = label.into();
            Process { label, pid }.name().to_owned()
        };
        assert_eq!(name("demo (6)", Some(6)), "demo");
        assert_eq!(name("My App (v2) (92854)", Some(92854)), "My App (v2)");
        assert_eq!(name("demo (6)", Some(7)), "demo (6)");
        assert_eq!(name("demo (6)", None), "demo (6)");
        assert_eq!(name("demo (x)", Some(6)), "demo (x)");
        assert_eq!(name("demo(6)", Some(6)), "demo(6)");
        assert_eq!(name(" (6)", Some(6)), " (6)");
        assert_eq!(name("", Some(6)), "");
    }
}
