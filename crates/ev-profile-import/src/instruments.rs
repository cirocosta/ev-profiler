//! The XML of `xctrace export` for a Time Profiler table. Rules are
//! XML-n in docs/spec/import-instruments.md.
//!
//! The document is read once, front to back, by a small pull reader. A
//! row becomes a point when it closes, so nothing of a row outlives it.
//! What stays in memory besides the profile is the id table: the export
//! writes each value once and refers to it afterwards (XML-17, XML-18).

use crate::demangle::demangle;
use crate::error::Flaw;
use crate::text::{count, file_name};
use ev_profile::{
    BuildError, Builder, Limit, Limits, PathId, Profile, SymbolId, SymbolRef, TrackId, TrackSpec,
    Unit,
};
use std::collections::HashMap;
use std::rc::Rc;
use xml::{Attribute, Event, Reader};

pub(crate) const FORMAT: &str = "instruments";

/// XML-39
const EXPORT: &str = "xcrun xctrace export --input FILE.trace --xpath \
     '/trace-toc/run[@number=\"1\"]/data/table[@schema=\"time-profile\"]' --output profile.xml";

/// XML-37: attributes on one element inside a row.
const MAX_ATTRIBUTES: usize = 32;
/// XML-37, XML-49: bytes of one attribute value, and of the text of one
/// element that is read, before unescaping.
const MAX_VALUE: usize = 65_536;
/// XML-37: bytes of a process label, a binary name and a source file name.
const MAX_LABEL: usize = 4096;

/// XML-37: what the decoder keeps besides the profile.
#[derive(Clone, Copy)]
struct Budget {
    /// registered ids.
    ids: usize,
    /// process definitions, binary definitions and distinct source paths.
    entries: usize,
    /// bytes of their text together (XML-49).
    bytes: usize,
}

const BUDGET: Budget = Budget {
    ids: 4_000_000,
    entries: 500_000,
    bytes: 64 * 1024 * 1024,
};

const INVALID: &str = "invalid XML";
/// XML-9
const ENTITY: &str = "an entity that XML does not predefine, or a malformed character reference";
/// XML-18
const CONFLICT: &str = "an element with a ref has other attributes or content";
const UNRESOLVED: &str = "a ref to an id that is not defined, or that another element defined";

/// A pull reader for the XML that this decoder meets: elements,
/// attributes, text, CDATA, the predefined entities and character
/// references. Comments and processing instructions are passed over. A
/// document type declaration is refused, so there is no entity to
/// expand (XML-9). Nothing recurses and at most `MAX_DEPTH` names are
/// held (XML-10).
mod xml {
    use crate::error::Flaw;

    /// XML-10: how many elements may be open at once.
    pub(super) const MAX_DEPTH: usize = 32;
    /// XML-50: bytes between `&` and `;`. `#x10FFFF` needs eight.
    const MAX_REFERENCE: usize = 16;

    pub(super) enum Event<'a> {
        /// a start tag. its attributes come from [`Reader::attribute`].
        Open {
            name: &'a str,
            at: usize,
        },
        /// an end tag, or the end of an empty-element tag (XML-13).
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

    impl<'a> Reader<'a> {
        pub fn new(doc: &'a str) -> Self {
            // XML-2: leading byte order marks are not content.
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

        /// XML-41: the line of a byte offset and the column in it, both
        /// from 1. A column is a character, not a byte.
        pub fn position(&self, at: usize) -> (usize, usize) {
            let before = &self.doc.as_bytes()[..at.min(self.doc.len())];
            // only on the way out with an error: speed does not matter.
            #[allow(clippy::naive_bytecount)]
            let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
            let start = before
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |i| i + 1);
            let column = before[start..]
                .iter()
                .filter(|&&b| b & 0xC0 != 0x80)
                .count()
                + 1;
            (line, column)
        }

        /// XML-40, XML-41: a message that holds a position and nothing
        /// of the document.
        pub fn flaw(&self, what: &str, at: usize) -> Flaw {
            let (line, column) = self.position(at);
            format!("{what} at line {line}, column {column}").into()
        }

        /// XML-41: the model refused what the element at `at` holds.
        pub fn refused(&self, error: ev_profile::BuildError, at: usize) -> Flaw {
            Flaw::Build(error, Some(self.position(at).0))
        }

        /// XML-12
        fn truncated(&self) -> Flaw {
            self.flaw("truncated XML", self.doc.len())
        }

        /// XML-11, XML-12: something else was due at `at`. Past the last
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
                if is_space(byte) || matches!(byte, b'/' | b'>' | b'<' | b'=' | b'"' | b'\'' | b'&')
                {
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
                let Some(len) = self.doc[start..].find('<') else {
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

        /// XML-11: only whitespace may stand outside the root element.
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

        /// Read what starts with the `<` at `start`. Gives nothing for
        /// markup that is passed over.
        fn markup(&mut self, start: usize) -> Result<Option<Event<'a>>, Flaw> {
            let rest = &self.doc[start..];
            // XML-13
            if rest.starts_with("<!--") {
                self.at = self.past(start + 4, "-->")?;
                return Ok(None);
            }
            if rest.starts_with("<?") {
                self.at = self.past(start + 2, "?>")?;
                return Ok(None);
            }
            // XML-50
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
            if rest.starts_with("<!") {
                // the start of a comment or of CDATA that the end of
                // the document cut is not a declaration.
                if "<!--".starts_with(rest) || "<![CDATA[".starts_with(rest) {
                    return Err(self.truncated());
                }
                // XML-9
                return Err(self.flaw("a document type declaration is not allowed", start));
            }
            if rest.starts_with("</") {
                let end = self.name_end(start + 2);
                let close = self.skip_space(end);
                if self.byte(close) != Some(b'>') {
                    return Err(self.unexpected(close));
                }
                // XML-11: a stray end tag, or one for another element.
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
            // XML-10
            if self.open.len() == MAX_DEPTH {
                return Err(self.flaw(&format!("more than {MAX_DEPTH} nested elements"), start));
            }
            let name = &self.doc[start + 1..end];
            self.open.push(name);
            self.at = end;
            self.state = State::Tag;
            Ok(Some(Event::Open { name, at: start }))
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
            let Some(len) = value.iter().position(|&b| b == quote || b == b'<') else {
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

    /// XML-9: append `raw` to `out` with its references resolved. Only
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

/// XML-14, XML-46, XML-47: the elements of a row that mean something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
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
    /// XML-44: every other element.
    Other,
}

impl Kind {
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
            _ => Self::Other,
        }
    }

    /// XML-15: the elements whose text is a number.
    fn number(self) -> Option<&'static str> {
        match self {
            Self::SampleTime => Some("sample-time"),
            Self::Weight => Some("weight"),
            Self::Tid => Some("tid"),
            Self::Pid => Some("pid"),
            _ => None,
        }
    }

    /// Whether the text of the element is read.
    fn has_text(self) -> bool {
        self == Self::Path || self.number().is_some()
    }
}

/// A call path, or none for a backtrace without frames (XML-25).
type Stack = Option<PathId>;

/// XML-17: what an id stands for. It is small because a large export
/// registers millions of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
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
    Source(u32),
    Frame(SymbolId),
    Backtrace(Stack),
    Tagged(Stack),
    Sentinel,
}

impl Value {
    fn kind(self) -> Kind {
        match self {
            Self::SampleTime(_) => Kind::SampleTime,
            Self::Weight(_) => Kind::Weight,
            Self::Tid(_) => Kind::Tid,
            Self::Pid(_) => Kind::Pid,
            Self::Process(_) => Kind::Process,
            Self::Thread(_) => Kind::Thread,
            Self::Binary(_) => Kind::Binary,
            Self::Path(_) => Kind::Path,
            Self::Source(_) => Kind::Source,
            Self::Frame(_) => Kind::Frame,
            Self::Backtrace(_) => Kind::Backtrace,
            Self::Tagged(_) => Kind::Tagged,
            Self::Sentinel => Kind::Sentinel,
        }
    }
}

/// XML-17: the values by id. The export numbers its values from 1 in
/// document order, so an id is usually an index. XML-16: ids may be
/// sparse, and an id far ahead of the count goes to a map so that it
/// cannot ask for a large table.
#[derive(Default)]
struct Ids {
    dense: Vec<Option<Value>>,
    sparse: HashMap<u32, Value>,
    count: usize,
}

impl Ids {
    /// ids this far past twice the count still index the table.
    const SLACK: usize = 1024;

    fn get(&self, id: u32) -> Option<Value> {
        match self.dense.get(id as usize) {
            Some(&Some(value)) => Some(value),
            _ if self.sparse.is_empty() => None,
            _ => self.sparse.get(&id).copied(),
        }
    }

    /// False when the id is taken.
    fn insert(&mut self, id: u32, value: Value) -> bool {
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
    /// the `fmt` of the element, for track names (XML-28).
    label: Box<str>,
    pid: Option<u64>,
}

impl Process {
    /// XML-46: the label without the ` (PID)` that the export appends.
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
/// names and source paths. XML-37: bounded in count and in bytes.
struct Labels {
    budget: Budget,
    entries: usize,
    bytes: usize,
    processes: Vec<Process>,
    modules: Vec<Box<str>>,
    /// XML-31: full source paths. They tell files with one name apart
    /// and go no further (XML-32).
    paths: Vec<Rc<str>>,
    slots: HashMap<Rc<str>, u32>,
}

impl Labels {
    fn new(budget: Budget) -> Self {
        Self {
            budget,
            entries: 0,
            bytes: 0,
            processes: Vec::new(),
            modules: Vec::new(),
            paths: Vec::new(),
            slots: HashMap::new(),
        }
    }

    /// XML-49: take one entry of `bytes` from the budget. The index it
    /// gets is the length of its table, `len`.
    fn spend(&mut self, bytes: usize, len: usize) -> Result<u32, String> {
        let index = u32::try_from(len).ok();
        let Some(index) = index.filter(|_| self.entries < self.budget.entries) else {
            return Err(format!(
                "more than {} processes, binaries and source files",
                self.budget.entries
            ));
        };
        if bytes > self.budget.bytes - self.bytes {
            return Err(format!(
                "more than {} bytes of process, binary and source file names",
                self.budget.bytes
            ));
        }
        self.entries += 1;
        self.bytes += bytes;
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

    /// XML-32, XML-37: a path that was seen before has its slot and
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
    Leaf(Kind),
    Process {
        pid: Option<u64>,
    },
    Thread {
        tid: Option<u64>,
        process: Option<u32>,
    },
    /// XML-33: `extra` when it holds more than one path.
    Source {
        path: Option<u32>,
        extra: bool,
    },
    Frame {
        binary: Option<u32>,
        source: Option<u32>,
    },
    Backtrace,
    /// XML-47: the `backtrace` inside, if that is where the frames are.
    Tagged {
        nested: Option<Stack>,
    },
}

impl Element {
    fn new(kind: Kind) -> Self {
        match kind {
            Kind::Process => Self::Process { pid: None },
            Kind::Thread => Self::Thread {
                tid: None,
                process: None,
            },
            Kind::Source => Self::Source {
                path: None,
                extra: false,
            },
            Kind::Frame => Self::Frame {
                binary: None,
                source: None,
            },
            Kind::Backtrace => Self::Backtrace,
            Kind::Tagged => Self::Tagged { nested: None },
            _ => Self::Leaf(kind),
        }
    }

    fn kind(self) -> Kind {
        match self {
            Self::Leaf(kind) => kind,
            Self::Process { .. } => Kind::Process,
            Self::Thread { .. } => Kind::Thread,
            Self::Source { .. } => Kind::Source,
            Self::Frame { .. } => Kind::Frame,
            Self::Backtrace => Kind::Backtrace,
            Self::Tagged { .. } => Kind::Tagged,
        }
    }
}

/// XML-17, XML-18: an element either says what a value is or names one.
#[derive(Clone, Copy)]
enum Role {
    Definition,
    /// the value the reference stands for. XML-45: a reference that
    /// does not resolve holds none, and fails only where its value is
    /// needed.
    Reference(Option<Value>),
}

/// An open element inside a row.
struct Open {
    element: Element,
    /// where its tag starts, for messages.
    at: usize,
    /// XML-17: the id it registers when it closes.
    id: Option<u32>,
    role: Role,
    /// the length of `Decoder::scratch` when it opened. its label or
    /// its text is what follows.
    mark: usize,
    /// the length of `Decoder::frames` when it opened.
    frames: usize,
}

/// XML-20: what the direct children of a row gave.
#[derive(Default)]
struct Row {
    at: usize,
    time: Option<u64>,
    weight: Option<u64>,
    track: Option<TrackId>,
    stack: Option<Stack>,
    /// XML-48
    sentinel: bool,
}

/// XML-6: what the nearest `schema` before a row says of it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Schema {
    /// XML-55: the node has had no schema yet.
    Missing,
    /// XML-7
    Other,
    TimeProfile,
}

struct Decoder<'a> {
    reader: Reader<'a>,
    builder: Builder,
    max_ids: usize,
    ids: Ids,
    labels: Labels,
    /// XML-3: root elements seen.
    roots: usize,
    /// what the rows that come next in this node are.
    schema: Schema,
    /// XML-8: this node already counts as a table.
    counted: bool,
    tables: usize,
    in_row: bool,
    row: Row,
    /// the open elements below the row. XML-10 bounds it.
    open: Vec<Open>,
    /// labels and text of the open elements, innermost last. one buffer
    /// for the whole document, so a row allocates nothing.
    scratch: String,
    /// frames of the open backtraces, innermost frame first (XML-23).
    frames: Vec<SymbolId>,
    /// XML-25: the path of a sample without frames, once there is one.
    no_stack: Option<PathId>,
    stackless: u64,
}

/// XML-23: frames come innermost first and a path runs the other way.
fn stack(builder: &mut Builder, frames: &[SymbolId]) -> Result<Stack, BuildError> {
    let mut path = PathId::ROOT;
    for &symbol in frames.iter().rev() {
        path = builder.push(path, symbol)?;
    }
    Ok((path != PathId::ROOT).then_some(path))
}

/// XML-3
fn expected() -> Flaw {
    format!("expected an xctrace XML export of a Time Profiler table. Export one with: {EXPORT}")
        .into()
}

impl<'a> Decoder<'a> {
    fn new(text: &'a str, limits: Limits, budget: Budget) -> Self {
        Self {
            reader: Reader::new(text),
            builder: Builder::with_limits(FORMAT, limits),
            max_ids: budget.ids,
            ids: Ids::default(),
            labels: Labels::new(budget),
            roots: 0,
            schema: Schema::Missing,
            counted: false,
            tables: 0,
            in_row: false,
            row: Row::default(),
            open: Vec::with_capacity(xml::MAX_DEPTH),
            scratch: String::new(),
            frames: Vec::new(),
            no_stack: None,
            stackless: 0,
        }
    }

    fn run(&mut self) -> Result<(), Flaw> {
        loop {
            match self.reader.next()? {
                Event::Open { name, at } => self.opened(name, at)?,
                Event::Close => self.closed()?,
                Event::Text { raw, at, literal } => self.text(raw, at, literal)?,
                Event::End => break,
            }
        }
        if self.roots == 0 {
            return Err(expected());
        }
        // XML-8
        if self.tables == 0 {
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
            // XML-3
            1 => {
                if name != "trace-query-result" || self.roots > 0 {
                    return Err(expected());
                }
                self.roots += 1;
            }
            // XML-4
            2 => {
                if name != "node" {
                    return Err(self.reader.flaw(INVALID, at));
                }
                self.schema = Schema::Missing;
                self.counted = false;
            }
            3 => match name {
                "schema" => self.schema()?,
                // XML-55: rows that nothing describes are not passed
                // over. they may be the samples of another run.
                "row" if self.schema == Schema::Missing => {
                    return Err(format!(
                        "a table without a schema. Only the first table of an export says \
                         what it holds, so export one table of one run with: {EXPORT}"
                    )
                    .into());
                }
                "row" if self.schema == Schema::TimeProfile => {
                    self.in_row = true;
                    self.row = Row {
                        at,
                        ..Row::default()
                    };
                }
                // XML-7: a row of another table, or something else.
                _ => {}
            },
            // XML-5
            _ if matches!(name, "schema" | "row") => return Err(self.reader.flaw(INVALID, at)),
            _ if self.in_row => self.enter(name, at)?,
            _ => {}
        }
        Ok(())
    }

    /// XML-6: the name is compared as written. The columns are not read.
    fn schema(&mut self) -> Result<(), Flaw> {
        self.schema = Schema::Other;
        while let Some(attribute) = self.reader.attribute()? {
            if attribute.name == "name" {
                self.schema = match attribute.raw {
                    "time-profile" => Schema::TimeProfile,
                    _ => Schema::Other,
                };
            }
        }
        if self.schema == Schema::TimeProfile && !std::mem::replace(&mut self.counted, true) {
            self.tables += 1;
            // XML-8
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
        if !self.in_row {
            return Ok(());
        }
        // the row itself is at depth 3.
        if self.reader.depth() == 2 {
            self.in_row = false;
            return self.sample();
        }
        self.leave()
    }

    /// XML-16: an `id` or a `ref`.
    fn index(&self, attribute: Attribute<'_>) -> Result<u32, Flaw> {
        let number = if attribute.raw.contains('&') {
            let mut text = String::new();
            xml::unescape(attribute.raw, &mut text)
                .ok()
                .and_then(|()| count(&text))
        } else {
            count(attribute.raw)
        };
        number.and_then(|n| u32::try_from(n).ok()).ok_or_else(|| {
            self.reader.flaw(
                "an id or a ref that is not an unsigned 32-bit integer",
                attribute.at,
            )
        })
    }

    /// An element opened inside a row.
    fn enter(&mut self, name: &str, at: usize) -> Result<(), Flaw> {
        // XML-18: a reference holds nothing.
        if let Some(Role::Reference(_)) = self.open.last().map(|up| up.role) {
            return Err(self.reader.flaw(CONFLICT, at));
        }
        let kind = Kind::of(name);
        let (mut id, mut reference) = (None, None);
        let (mut label, mut addr) = (None, None);
        let (mut attributes, mut seen) = (0, 0u8);
        while let Some(attribute) = self.reader.attribute()? {
            attributes += 1;
            // XML-37
            if attributes > MAX_ATTRIBUTES {
                let what = format!("more than {MAX_ATTRIBUTES} attributes on one element");
                return Err(self.reader.flaw(&what, attribute.at));
            }
            if attribute.raw.len() > MAX_VALUE {
                let what = format!("an attribute value of more than {MAX_VALUE} bytes");
                return Err(self.reader.flaw(&what, attribute.at));
            }
            // XML-44: nothing of an unknown element is read.
            if kind == Kind::Other {
                continue;
            }
            // XML-16: the attributes that are read.
            let bit = match attribute.name {
                "id" => 1,
                "ref" => 2,
                "name" => 4,
                "fmt" => 8,
                "addr" => 16,
                _ => continue,
            };
            // XML-50: an attribute stands once on an element.
            if seen & bit != 0 {
                return Err(self.reader.flaw(INVALID, attribute.at));
            }
            seen |= bit;
            match (attribute.name, kind) {
                ("id", _) => id = Some(self.index(attribute)?),
                ("ref", _) => reference = Some(self.index(attribute)?),
                ("name", Kind::Frame | Kind::Binary) | ("fmt", Kind::Thread | Kind::Process) => {
                    label = Some(attribute);
                }
                ("addr", Kind::Frame) => addr = Some(attribute),
                _ => {}
            }
        }
        let mark = self.scratch.len();
        let role = match reference {
            // XML-18: `ref` is the only attribute.
            Some(_) if attributes != 1 => return Err(self.reader.flaw(CONFLICT, at)),
            Some(target) => {
                Role::Reference(self.ids.get(target).filter(|value| value.kind() == kind))
            }
            None => {
                // XML-31: a frame without a name goes by its address.
                let label = label.filter(|name| !name.raw.is_empty()).or(addr);
                if let Some(Attribute { raw, at, .. }) = label {
                    xml::unescape(raw, &mut self.scratch)
                        .map_err(|offset| self.reader.flaw(ENTITY, at + offset))?;
                }
                Role::Definition
            }
        };
        self.open.push(Open {
            element: Element::new(kind),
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
            // XML-18
            return match raw.bytes().position(|b| literal || !xml::is_space(b)) {
                Some(i) => Err(self.reader.flaw(CONFLICT, at + i)),
                None => Ok(()),
            };
        }
        if !open.element.kind().has_text() {
            return Ok(());
        }
        // XML-37, XML-49: checked before the text is copied.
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
    fn leave(&mut self) -> Result<(), Flaw> {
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
        // XML-44: an unknown element gives nothing and registers nothing.
        if kind == Kind::Other {
            return Ok(());
        }
        // XML-17
        if let (Some(id), Some(value)) = (open.id, value) {
            if self.ids.count == self.max_ids {
                let what = format!("more than {} ids", self.max_ids);
                return Err(self.reader.flaw(&what, open.at));
            }
            if !self.ids.insert(id, value) {
                return Err(self.reader.flaw("an id that is defined twice", open.at));
            }
        }
        self.give(kind, value, open.at)
    }

    /// The value of a definition, from its label or text and from what
    /// its children gave.
    fn define(&mut self, open: &Open) -> Result<Option<Value>, Flaw> {
        let text = &self.scratch[open.mark..];
        let frames = &self.frames[open.frames..];
        let reader = &self.reader;
        let at = open.at;
        let flaw = |what: &str| reader.flaw(what, at);
        let refused = |error: BuildError| reader.refused(error, at);
        Ok(Some(match open.element {
            Element::Leaf(Kind::Other) => return Ok(None),
            Element::Leaf(Kind::Path) => {
                // XML-31
                let path = text.trim_matches([' ', '\t', '\n', '\r']);
                if file_name(path).len() > MAX_LABEL {
                    let what = format!("a source file name of more than {MAX_LABEL} bytes");
                    return Err(flaw(&what));
                }
                Value::Path(self.labels.path(path).map_err(|what| flaw(&what))?)
            }
            Element::Leaf(Kind::Binary) => {
                // XML-31: the image without its directories.
                let name = file_name(text);
                if name.len() > MAX_LABEL {
                    let what = format!("a binary name of more than {MAX_LABEL} bytes");
                    return Err(flaw(&what));
                }
                Value::Binary(self.labels.module(name).map_err(|what| flaw(&what))?)
            }
            Element::Leaf(kind) => {
                // the leaf that is left has no content: a sentinel.
                let Some(name) = kind.number() else {
                    return Ok(Some(Value::Sentinel));
                };
                // XML-15: digits only, so never through floating point.
                let number =
                    count(text.trim_matches([' ', '\t', '\n', '\r'])).ok_or_else(|| {
                        flaw(&format!("a {name} that is not an unsigned 64-bit integer"))
                    })?;
                match kind {
                    Kind::SampleTime => Value::SampleTime(number),
                    Kind::Weight => Value::Weight(number),
                    Kind::Tid => Value::Tid(number),
                    _ => Value::Pid(number),
                }
            }
            Element::Process { pid } => {
                if text.len() > MAX_LABEL {
                    let what = format!("a process label of more than {MAX_LABEL} bytes");
                    return Err(flaw(&what));
                }
                Value::Process(self.labels.process(text, pid).map_err(|what| flaw(&what))?)
            }
            Element::Thread { tid, process } => {
                let process = process.and_then(|i| self.labels.processes.get(i as usize));
                // XML-28
                let mut name = if !text.is_empty() {
                    text.to_owned()
                } else if let Some(tid) = tid {
                    format!("Thread {tid}")
                } else {
                    return Err(flaw("a thread without a name and without a tid"));
                };
                if let Some(process) = process.filter(|p| !p.label.is_empty())
                    && !text.contains("pid:")
                {
                    name.push_str(" \u{b7} ");
                    name.push_str(&process.label);
                }
                // XML-27, XML-46
                let spec = TrackSpec::new(&name, ev_profile::Kind::Points, Unit::Time)
                    .thread(process.and_then(|p| p.pid), tid)
                    .process(process.map_or("", Process::name));
                Value::Thread(self.builder.track(spec).map_err(refused)?)
            }
            Element::Source { path, extra } => match path {
                Some(path) if !extra => Value::Source(path),
                // XML-33
                _ => return Err(flaw("a source that does not hold exactly one path")),
            },
            Element::Frame { binary, source } => {
                let module = binary
                    .and_then(|i| self.labels.modules.get(i as usize))
                    .map_or("", |module| &**module);
                // XML-32: the file name is kept and the path tells two
                // files with one name apart. XML-52: no name, no file.
                let file = source
                    .and_then(|slot| Some((file_name(self.labels.paths.get(slot as usize)?), slot)))
                    .filter(|(file, _)| !file.is_empty());
                // XML-42, XML-43
                let name = demangle(text);
                let symbol = SymbolRef::new(&name)
                    .module(module)
                    .file(file.map_or("", |(file, _)| file), 0);
                let slot = file.map(|(_, slot)| slot);
                Value::Frame(self.builder.symbol_in(symbol, slot).map_err(refused)?)
            }
            Element::Backtrace => {
                Value::Backtrace(stack(&mut self.builder, frames).map_err(refused)?)
            }
            Element::Tagged { nested } => Value::Tagged(match nested {
                // XML-47
                Some(_) if !frames.is_empty() => {
                    return Err(flaw("a tagged-backtrace with frames beside its backtrace"));
                }
                Some(stack) => stack,
                None => stack(&mut self.builder, frames).map_err(refused)?,
            }),
        }))
    }

    /// Hand the value of a closed element to its parent. XML-45: a
    /// reference that did not resolve fails here, where it is needed.
    fn give(&mut self, kind: Kind, value: Option<Value>, at: usize) -> Result<(), Flaw> {
        let reader = &self.reader;
        let unresolved = || reader.flaw(UNRESOLVED, at);
        let Some(up) = self.open.last_mut() else {
            return self.column(kind, value, at);
        };
        match (&mut up.element, kind) {
            // XML-51
            (Element::Process { pid }, Kind::Pid) => {
                let Some(Value::Pid(number)) = value else {
                    return Err(unresolved());
                };
                if pid.replace(number).is_some() {
                    return Err(reader.flaw("a process with two pids", at));
                }
            }
            // XML-29
            (Element::Thread { tid, .. }, Kind::Tid) => {
                let Some(Value::Tid(number)) = value else {
                    return Err(unresolved());
                };
                if tid.replace(number).is_some() {
                    return Err(reader.flaw("a thread with two tids", at));
                }
            }
            (Element::Thread { process, .. }, Kind::Process) => {
                let Some(Value::Process(index)) = value else {
                    return Err(unresolved());
                };
                if process.replace(index).is_some() {
                    return Err(reader.flaw("a thread with two processes", at));
                }
            }
            // XML-33
            (Element::Source { path, extra }, Kind::Path) => {
                let Some(Value::Path(slot)) = value else {
                    return Err(unresolved());
                };
                *extra |= path.replace(slot).is_some();
            }
            (Element::Source { extra, .. }, _) => *extra = true,
            (Element::Frame { binary, .. }, Kind::Binary) => {
                let Some(Value::Binary(index)) = value else {
                    return Err(unresolved());
                };
                if binary.replace(index).is_some() {
                    return Err(reader.flaw("a frame with two binaries", at));
                }
            }
            (Element::Frame { source, .. }, Kind::Source) => {
                let Some(Value::Source(slot)) = value else {
                    return Err(unresolved());
                };
                if source.replace(slot).is_some() {
                    return Err(reader.flaw("a frame with two sources", at));
                }
            }
            (Element::Backtrace | Element::Tagged { .. }, Kind::Frame) => {
                let Some(Value::Frame(symbol)) = value else {
                    return Err(unresolved());
                };
                // XML-24: the model would refuse the path. refuse the
                // frames before they pile up.
                let depth = self.builder.limits().depth;
                if self.frames.len() - up.frames >= usize::from(depth) {
                    let error = BuildError::Limit {
                        limit: Limit::Depth,
                        max: depth.into(),
                    };
                    return Err(reader.refused(error, at));
                }
                self.frames.push(symbol);
            }
            // XML-47
            (Element::Tagged { nested }, Kind::Backtrace) => {
                let Some(Value::Backtrace(stack)) = value else {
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

    /// XML-20: a direct child of the row.
    fn column(&mut self, kind: Kind, value: Option<Value>, at: usize) -> Result<(), Flaw> {
        let row = &mut self.row;
        let twice = match (kind, value) {
            (_, Some(Value::SampleTime(time))) => row.time.replace(time).is_some(),
            (_, Some(Value::Weight(weight))) => row.weight.replace(weight).is_some(),
            (_, Some(Value::Thread(track))) => row.track.replace(track).is_some(),
            // XML-47: either element is the stack of the row.
            (_, Some(Value::Backtrace(stack) | Value::Tagged(stack))) => {
                row.stack.replace(stack).is_some()
            }
            (
                Kind::SampleTime | Kind::Weight | Kind::Thread | Kind::Backtrace | Kind::Tagged,
                _,
            ) => {
                return Err(self.reader.flaw(UNRESOLVED, at));
            }
            (Kind::Sentinel, _) => {
                row.sentinel = true;
                false
            }
            // XML-45: read, and not used.
            _ => false,
        };
        if twice {
            return Err(self.reader.flaw("a sample with one field twice", at));
        }
        Ok(())
    }

    /// XML-25: the path of a sample that has no frames.
    fn bare(&mut self, at: usize) -> Result<PathId, Flaw> {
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

    /// XML-21: the row closed and becomes a point.
    fn sample(&mut self) -> Result<(), Flaw> {
        let row = std::mem::take(&mut self.row);
        let (Some(time), Some(weight), Some(track)) = (row.time, row.weight, row.track) else {
            let what = "a sample without a sample-time, a weight or a thread";
            return Err(self.reader.flaw(what, row.at));
        };
        let path = match row.stack {
            Some(Some(path)) => path,
            // XML-26, XML-48
            None if !row.sentinel => {
                return Err(self.reader.flaw("a sample without a backtrace", row.at));
            }
            _ => self.bare(row.at)?,
        };
        // XML-22: the model refuses a weight of zero.
        self.builder
            .point(track, time, weight, path)
            .map_err(|error| self.reader.refused(error, row.at))
    }

    fn finish(mut self) -> Result<Profile, Flaw> {
        // XML-36
        self.builder
            .note("Time Profiler assigns a statistical weight to each point sample.");
        if self.stackless > 0 {
            self.builder.note(format!(
                "Samples without a backtrace appear as [no stack] ({}).",
                self.stackless
            ));
        }
        Ok(self.builder.finish()?)
    }
}

fn decode(text: &str, limits: Limits, budget: Budget) -> Result<Profile, Flaw> {
    let mut decoder = Decoder::new(text, limits, budget);
    decoder.run()?;
    decoder.finish()
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    decode(text, limits, BUDGET)
}

#[cfg(test)]
mod tests {
    use super::xml::unescape;
    use super::*;
    use std::fmt::Write;

    fn message(flaw: Flaw) -> String {
        flaw.tag(FORMAT).to_string()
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

    fn with(budget: Budget, rows: &str) -> Result<Profile, String> {
        decode(&table(rows), Limits::default(), budget).map_err(message)
    }

    #[test]
    fn xml_13_50_the_reader_gives_elements_attributes_and_text() {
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
    fn xml_9_only_predefined_entities_and_character_references_exist() {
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
    fn xml_11_12_41_malformed_and_truncated_documents_give_a_position() {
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
        // XML-9: wherever a declaration stands.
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
    fn xml_10_nesting_is_bounded_and_nothing_recurses() {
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
    fn xml_16_17_ids_index_a_table_and_far_ids_go_to_a_map() {
        // millions of ids are held, so one must stay small.
        assert!(size_of::<Option<Value>>() <= 16);
        let mut ids = Ids::default();
        for id in [1, 2, 3, 0, 1024, u32::MAX, 5_000_000] {
            assert!(ids.insert(id, Value::Tid(u64::from(id))), "{id}");
            assert!(!ids.insert(id, Value::Sentinel), "{id}");
        }
        for id in [1, 2, 3, 0, 1024, u32::MAX, 5_000_000] {
            assert_eq!(ids.get(id), Some(Value::Tid(u64::from(id))), "{id}");
        }
        assert_eq!((ids.get(4), ids.get(4_999_999)), (None, None));
        // the far ids did not grow the table.
        assert_eq!((ids.dense.len(), ids.sparse.len(), ids.count), (1025, 2, 7));
        // an id that the table has grown past is still found in the map.
        let mut ids = Ids::default();
        assert!(ids.insert(3000, Value::Sentinel));
        for id in 0..2000 {
            assert!(ids.insert(id, Value::Sentinel));
        }
        assert!(ids.insert(3001, Value::Sentinel));
        assert!(ids.dense.len() > 3000 && ids.sparse.len() == 1);
        assert!(!ids.insert(3000, Value::Sentinel));
        assert_eq!(ids.get(3000), Some(Value::Sentinel));
    }

    const SAMPLE: &str = "<sample-time>1</sample-time><thread fmt=\"t\"/><weight>1</weight>";

    #[test]
    fn xml_37_49_registered_ids_are_bounded() {
        let rows = |ids: usize| {
            let frames = (0..ids).fold(String::new(), |mut frames, id| {
                write!(frames, "<frame id=\"{id}\" name=\"f\"/>").unwrap();
                frames
            });
            format!("<row>{SAMPLE}<backtrace>{frames}</backtrace></row>")
        };
        // the sizes of XML-37. the tests below run on smaller ones.
        assert_eq!(
            (BUDGET.ids, BUDGET.entries, BUDGET.bytes),
            (4_000_000, 500_000, 67_108_864)
        );
        let budget = Budget { ids: 3, ..BUDGET };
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
    fn xml_37_49_processes_binaries_and_source_paths_share_a_budget() {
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
        let entries = |entries| Budget { entries, ..BUDGET };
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
        let bytes = |bytes| Budget { bytes, ..BUDGET };
        assert!(with(bytes(8), &one).is_ok());
        assert_eq!(
            with(bytes(7), &one).unwrap_err(),
            "instruments: more than 7 bytes of process, binary and source file names at line 2, \
             column 148"
        );
        // XML-37: a repeated path is free even when the budget is spent.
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
    fn xml_46_a_process_name_is_its_label_without_the_pid() {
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
