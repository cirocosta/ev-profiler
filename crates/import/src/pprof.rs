//! pprof: the profile message of Go's runtime and of the pprof tool.
//!
//! A writer may put the string table last, so the message is first cut
//! into its tables and only then resolved. The samples are read in a
//! second pass over the message and are not kept.

use crate::budget::Budget;
use crate::demangle::demangle;
use crate::error::Flaw;
use crate::proto::{Fields, Value};
use evp_model::{
    BuildError, Builder, FrameId, Kind, Limit, Limits, PathId, Profile, SymbolId, SymbolOrigin,
    SymbolRef, TrackId, TrackSpec, Unit,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

mod num_labels;
#[cfg(feature = "pprof-weights")]
mod weights;
pub(crate) use num_labels::inventory;
pub use num_labels::{NumericLabelInventory, NumericLabelRow, NumericLabelsQuery, NumericWeight};
#[cfg(feature = "pprof-weights")]
pub(crate) use weights::weights;
#[cfg(feature = "pprof-weights")]
pub use weights::{WeightInventory, WeightPeriod, WeightRow, WeightTotals};

pub(crate) const FORMAT: &str = "pprof";

// bounds on the tables, taken before a row is kept. an empty field is
// two bytes of the file and 8 to 40 bytes as a row, so without them the
// largest file that is read would take gigabytes.
const MAX_ROWS: usize = 2_000_000;
const MAX_LINES: usize = 4_000_000;
// the exclusive end of every resolved frame range must fit in u32.
const _: () = assert!(matches!(MAX_ROWS.checked_add(MAX_LINES), Some(n) if n <= u32::MAX as usize));
const MAX_STRINGS: usize = 4_000_000;
/// the longest build id that goes into a name.
const MAX_BUILD_ID: usize = 96;
/// how many leaps are remembered (`Reader::leaps`).
const MAX_LEAPS: usize = 2_000_000;

#[derive(Default)]
struct Function {
    name: i64,
    system_name: i64,
    filename: i64,
    start_line: i64,
}

#[derive(Default)]
struct Mapping {
    start: u64,
    limit: u64,
    offset: u64,
    filename: i64,
    build_id: i64,
}

#[derive(Default)]
struct Location {
    mapping: u64,
    address: u64,
    // inline frames, innermost first, in `Tables::lines`.
    lines: Range<usize>,
}

#[derive(Default, Clone, Copy)]
struct Line {
    function: u64,
    number: u32,
}

/// Rows of one table in file order. Writers number rows from 1 in
/// order, so an id is usually its position plus one. A map is built only
/// for files that do otherwise.
struct Table<T> {
    rows: Vec<T>,
    ids: Vec<u64>,
    index: Option<HashMap<u64, usize>>,
    budget: Budget,
}

impl<T> Table<T> {
    fn new(what: &'static str) -> Self {
        Self {
            rows: Vec::new(),
            ids: Vec::new(),
            index: None,
            budget: Budget::new(MAX_ROWS, what),
        }
    }

    fn push(&mut self, id: u64, row: T) -> Result<(), Flaw> {
        self.budget.take(1)?;
        self.ids.push(id);
        self.rows.push(row);
        Ok(())
    }

    /// an id may be defined only once.
    fn seal(&mut self, what: &str) -> Result<(), Flaw> {
        let dense = self.ids.iter().zip(1u64..).all(|(&id, n)| id == n);
        if !dense {
            let mut index = HashMap::with_capacity(self.ids.len());
            for (at, &id) in self.ids.iter().enumerate() {
                if index.insert(id, at).is_some() {
                    return Err(format!("{what} {id} is defined twice").into());
                }
            }
            self.index = Some(index);
        }
        // lookups now use the row count or the index.
        self.ids = Vec::new();
        Ok(())
    }

    fn find(&self, id: u64) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(&id).copied(),
            None => usize::try_from(id.checked_sub(1)?)
                .ok()
                .filter(|&at| at < self.rows.len()),
        }
    }
}

struct Tables<'a> {
    sample_types: Vec<(i64, i64)>,
    mappings: Table<Mapping>,
    locations: Table<Location>,
    lines: Vec<Line>,
    line_budget: Budget,
    functions: Table<Function>,
    strings: Vec<&'a [u8]>,
    time_nanos: Option<i64>,
    duration_nanos: i64,
    period_type: Option<(i64, i64)>,
    period: i64,
    default_sample_type: i64,
}

/// The requested string label, distinct from path-based stack selection.
/// An exact nonempty UTF-8 pair is compared against raw string table bytes.
#[derive(Clone, Copy, Debug)]
pub struct LabelPredicate<'a> {
    pub key: &'a str,
    pub value: &'a str,
}

/// Exact raw signed numeric label with no recorded nonempty unit.
#[derive(Clone, Copy, Debug)]
pub struct NumericLabelPredicate<'a> {
    pub key: &'a str,
    pub value: i64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Predicate<'a> {
    String(LabelPredicate<'a>),
    Number(NumericLabelPredicate<'a>),
}

impl<'a> Predicate<'a> {
    fn key(self) -> &'a str {
        match self {
            Self::String(p) => p.key,
            Self::Number(p) => p.key,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LabelMatch {
    Other,
    Requested(bool),
    Invalid,
}

trait ClassifyLabel: Copy {
    fn classify(self, bytes: &[u8], tables: &Tables<'_>) -> LabelMatch;
}

impl ClassifyLabel for LabelPredicate<'_> {
    fn classify(self, bytes: &[u8], tables: &Tables<'_>) -> LabelMatch {
        self.parse(bytes, tables).unwrap_or(LabelMatch::Invalid)
    }
}

impl LabelPredicate<'_> {
    fn parse(self, bytes: &[u8], tables: &Tables<'_>) -> Result<LabelMatch, Flaw> {
        let mut fields = Fields::new(bytes);
        let (mut key, mut string, mut number, mut unit) = (None, None, None, None);
        while let Some((field, value)) = fields.next()? {
            let slot = match field {
                1 => &mut key,
                2 => &mut string,
                3 => &mut number,
                4 => &mut unit,
                _ => continue,
            };
            if slot.replace(value.signed()?).is_some() {
                return Ok(LabelMatch::Invalid);
            }
        }
        // Protobuf's default string index is zero. Go allows empty label
        // keys, so an omitted or explicit zero key is simply unrelated
        // to the required nonempty predicate, not an invalid sample.
        let key = tables.raw(key.unwrap_or(0))?;
        if string.is_some() && (number.is_some() || unit.is_some()) {
            return Ok(LabelMatch::Invalid);
        }
        let string = string.map(|index| tables.raw(index)).transpose()?;
        if let Some(unit) = unit {
            tables.raw(unit)?;
        }
        if key != self.key.as_bytes() {
            return Ok(LabelMatch::Other);
        }
        Ok(LabelMatch::Requested(
            string.is_some_and(|value| value == self.value.as_bytes()),
        ))
    }
}
impl ClassifyLabel for NumericLabelPredicate<'_> {
    fn classify(self, bytes: &[u8], tables: &Tables<'_>) -> LabelMatch {
        match numeric_label(self.key, bytes, tables).unwrap_or(NumericMatch::Invalid) {
            NumericMatch::Other => LabelMatch::Other,
            NumericMatch::Requested(value) => LabelMatch::Requested(value == Some(self.value)),
            NumericMatch::Invalid => LabelMatch::Invalid,
        }
    }
}

#[derive(Clone, Copy)]
enum NumericMatch {
    Other,
    Requested(Option<i64>),
    Invalid,
}

fn numeric_label(
    requested_key: &str,
    bytes: &[u8],
    tables: &Tables<'_>,
) -> Result<NumericMatch, Flaw> {
    let mut fields = Fields::new(bytes);
    let (mut key, mut string, mut number, mut unit) = (None, None, None, None);
    while let Some((field, value)) = fields.next()? {
        let slot = match field {
            1 => &mut key,
            2 => &mut string,
            3 => &mut number,
            4 => &mut unit,
            _ => continue,
        };
        if slot.replace(value.signed()?).is_some() {
            return Ok(NumericMatch::Invalid);
        }
    }
    // Protobuf's default string index is zero. Go allows empty label
    // keys, so an omitted or explicit zero key is simply unrelated
    // to the required nonempty predicate, not an invalid sample.
    let key = tables.raw(key.unwrap_or(0))?;
    if string.is_some() && (number.is_some() || unit.is_some()) {
        return Ok(NumericMatch::Invalid);
    }
    if let Some(index) = string {
        tables.raw(index)?;
    }
    let unit = unit.map(|index| tables.raw(index)).transpose()?;
    if key != requested_key.as_bytes() {
        return Ok(NumericMatch::Other);
    }
    // Require explicit num, including zero: an omitted field could
    // instead be an empty string. Do not infer or convert units.
    Ok(NumericMatch::Requested(
        number.filter(|_| unit.is_none_or(<[u8]>::is_empty)),
    ))
}

fn value_type(bytes: &[u8]) -> Result<(i64, i64), Flaw> {
    let mut fields = Fields::new(bytes);
    let (mut kind, mut unit) = (0, 0);
    while let Some((field, value)) = fields.next()? {
        match field {
            1 => kind = value.signed()?,
            2 => unit = value.signed()?,
            _ => {}
        }
    }
    Ok((kind, unit))
}

impl<'a> Tables<'a> {
    /// Everything but the samples.
    fn read(bytes: &'a [u8], limits: &Limits) -> Result<Self, Flaw> {
        let mut tables = Self {
            sample_types: Vec::new(),
            mappings: Table::new("pprof mappings"),
            locations: Table::new("pprof locations"),
            lines: Vec::new(),
            line_budget: Budget::new(MAX_LINES, "pprof lines"),
            functions: Table::new("pprof functions"),
            strings: Vec::new(),
            time_nanos: None,
            duration_nanos: 0,
            period_type: None,
            period: 0,
            default_sample_type: 0,
        };
        let mut strings = Budget::new(MAX_STRINGS, "pprof strings");
        let mut seen_time = false;
        let mut fields = Fields::new(bytes);
        while let Some((field, value)) = fields.next()? {
            match field {
                1 => {
                    // each is a track, which the model bounds, but only
                    // once all of them are here.
                    if tables.sample_types.len() == limits.tracks {
                        let max = u64::try_from(limits.tracks).unwrap_or(u64::MAX);
                        let limit = Limit::Tracks;
                        return Err(BuildError::Limit { limit, max }.into());
                    }
                    tables.sample_types.push(value_type(value.bytes()?)?);
                }
                2 => {
                    value.bytes()?;
                }
                3 => tables.mapping(value.bytes()?)?,
                4 => tables.location(value.bytes()?)?,
                5 => tables.function(value.bytes()?)?,
                6 => {
                    strings.take(1)?;
                    tables.strings.push(value.bytes()?);
                }
                9 => {
                    // Field 9 was previously ignored. Malformed/duplicate
                    // advisory metadata must not turn an old valid import
                    // into an error or guess at a timestamp.
                    tables.time_nanos = if seen_time {
                        None
                    } else {
                        value.signed().ok().filter(|&n| n != 0)
                    };
                    seen_time = true;
                }
                10 => tables.duration_nanos = value.signed()?,
                11 => tables.period_type = Some(value_type(value.bytes()?)?),
                12 => tables.period = value.signed()?,
                14 => tables.default_sample_type = value.signed()?,
                _ => {}
            }
        }
        tables.mappings.seal("mapping")?;
        tables.locations.seal("location")?;
        tables.functions.seal("function")?;
        Ok(tables)
    }

    fn mapping(&mut self, bytes: &[u8]) -> Result<(), Flaw> {
        let mut fields = Fields::new(bytes);
        let mut id = 0;
        let mut mapping = Mapping::default();
        while let Some((field, value)) = fields.next()? {
            match field {
                1 => id = value.number()?,
                2 => mapping.start = value.number()?,
                3 => mapping.limit = value.number()?,
                4 => mapping.offset = value.number()?,
                5 => mapping.filename = value.signed()?,
                6 => mapping.build_id = value.signed()?,
                _ => {}
            }
        }
        self.mappings.push(id, mapping)
    }

    fn location(&mut self, bytes: &[u8]) -> Result<(), Flaw> {
        let mut fields = Fields::new(bytes);
        let mut id = 0;
        let mut location = Location {
            lines: self.lines.len()..self.lines.len(),
            ..Location::default()
        };
        while let Some((field, value)) = fields.next()? {
            match field {
                1 => id = value.number()?,
                2 => location.mapping = value.number()?,
                3 => location.address = value.number()?,
                4 => {
                    let mut fields = Fields::new(value.bytes()?);
                    let mut line = Line::default();
                    while let Some((field, value)) = fields.next()? {
                        match field {
                            1 => line.function = value.number()?,
                            2 => line.number = u32::try_from(value.signed()?).unwrap_or(0),
                            _ => {}
                        }
                    }
                    self.line_budget.take(1)?;
                    self.lines.push(line);
                    location.lines.end += 1;
                }
                _ => {}
            }
        }
        self.locations.push(id, location)
    }

    fn function(&mut self, bytes: &[u8]) -> Result<(), Flaw> {
        let mut fields = Fields::new(bytes);
        let mut id = 0;
        let mut function = Function::default();
        while let Some((field, value)) = fields.next()? {
            match field {
                1 => id = value.number()?,
                2 => function.name = value.signed()?,
                3 => function.system_name = value.signed()?,
                4 => function.filename = value.signed()?,
                5 => function.start_line = value.signed()?,
                _ => {}
            }
        }
        self.functions.push(id, function)
    }

    /// The bytes of the string at `index`. An index that is negative or
    /// past the table is an error.
    fn raw(&self, index: i64) -> Result<&'a [u8], Flaw> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.strings.get(i).copied())
            .ok_or_else(|| format!("string {index} is not in the string table").into())
    }

    /// The string at `index`. Bytes that are not UTF-8 are read with
    /// replacement characters.
    fn string(&self, index: i64) -> Result<Cow<'a, str>, Flaw> {
        self.raw(index).map(String::from_utf8_lossy)
    }

    /// The name of an address by its place in the file of mapping
    /// `at`. a file offset is the same instruction at another load
    /// address only in the same build, so the build id is in the name,
    /// whole: a shortened id could match another build. the id is
    /// copied into the name of every such location, which bounds it:
    /// the ids of GNU ld (40 or 64 characters) and of Go (83) fit.
    fn build_offset(&self, at: usize, address: u64) -> Option<String> {
        let m = &self.mappings.rows[at];
        if address == 0 || !(m.start..m.limit).contains(&address) {
            return None;
        }
        let offset = (address - m.start).checked_add(m.offset)?;
        let id = self.raw(m.build_id).ok()?;
        if id.is_empty() || id.len() > MAX_BUILD_ID || !id.iter().all(u8::is_ascii_graphic) {
            return None;
        }
        let id = std::str::from_utf8(id).ok()?;
        Some(format!("+0x{offset:x} (build {id})"))
    }

    /// The module that the mapping in row `at` names: the last part of
    /// its file name. Only that part is read. Many locations name one
    /// mapping, and the path before the name can be long.
    fn module(&self, at: usize) -> Result<Cow<'a, str>, Flaw> {
        let path = self.raw(self.mappings.rows[at].filename)?;
        let name = match path.iter().rposition(|&byte| matches!(byte, b'/' | b'\\')) {
            Some(separator) => &path[separator + 1..],
            None => path,
        };
        Ok(String::from_utf8_lossy(name))
    }
}

/// the cheapest look that tells a profile message from other
/// bytes: it parses, and has sample types and strings.
pub(crate) fn looks_like(bytes: &[u8]) -> bool {
    let mut fields = Fields::new(bytes);
    let (mut types, mut strings) = (false, false);
    loop {
        match fields.next() {
            Ok(Some((1, Value::Bytes(_)))) => types = true,
            Ok(Some((6, Value::Bytes(_)))) => strings = true,
            // samples, mappings, locations and functions.
            Ok(Some((2..=5, Value::Bytes(_)))) => {}
            // the first six fields are messages or strings. one of them
            // with another wire type is not pprof.
            Ok(Some((1..=6, _))) | Err(_) => return false,
            Ok(Some(_)) => {}
            Ok(None) => return types && strings,
        }
    }
}

/// The unit of a track and the factor that scales its values to it, from
/// the unit string of the sample type. A count is in samples only when the
/// type says so, and a unit that is not known is a plain count.
///
/// The unit is compared as bytes and is not copied: many sample types
/// may name one unit, of any length.
fn scale(kind: &[u8], unit: &[u8]) -> (Unit, u64) {
    const UNITS: [(&str, Unit, u64); 16] = [
        ("nanoseconds", Unit::Time, 1),
        ("ns", Unit::Time, 1),
        ("microseconds", Unit::Time, 1_000),
        ("us", Unit::Time, 1_000),
        ("milliseconds", Unit::Time, 1_000_000),
        ("ms", Unit::Time, 1_000_000),
        ("seconds", Unit::Time, 1_000_000_000),
        ("s", Unit::Time, 1_000_000_000),
        ("bytes", Unit::Bytes, 1),
        ("byte", Unit::Bytes, 1),
        ("b", Unit::Bytes, 1),
        ("kilobytes", Unit::Bytes, 1 << 10),
        ("kb", Unit::Bytes, 1 << 10),
        ("megabytes", Unit::Bytes, 1 << 20),
        ("mb", Unit::Bytes, 1 << 20),
        ("count", Unit::Samples, 1),
    ];
    let known = UNITS
        .iter()
        .find(|(name, ..)| unit.eq_ignore_ascii_case(name.as_bytes()));
    match known {
        Some(&(_, Unit::Samples, _)) if !matches!(kind, b"samples" | b"sample") => (Unit::Count, 1),
        Some(&(_, unit, factor)) => (unit, factor),
        None => (Unit::Count, 1),
    }
}

struct Reader<'a> {
    tables: Tables<'a>,
    builder: Builder,
    // per location row: its frames in `frames`, outermost first.
    // an empty range is unresolved: even a location without lines adds a frame.
    resolved: Vec<Range<u32>>,
    frames: Vec<FrameId>,
    /// Where a location of several frames leads from a path, by the
    /// path and the row of the location. A sample names such a location
    /// in a byte or two; without this every naming walks all of its
    /// frames again.
    leaps: HashMap<(PathId, usize), PathId>,
    /// The locations of the last sample, outermost first, and the path
    /// that each leads to. Stacks that follow each other mostly share
    /// their callers, which need not be looked up again.
    last: Vec<(u64, PathId)>,
    no_stack: Option<SymbolId>,
    unnamed_locations: usize,
}

impl Reader<'_> {
    /// The row of location `id` and its frames, outermost first. A
    /// location with several lines holds inlined calls, written
    /// innermost first. One without lines is not symbolized and is named
    /// by its address. A function goes by its name, else its system
    /// name, else the address.
    fn location(&mut self, id: u64) -> Result<(usize, Range<usize>), Flaw> {
        let tables = &self.tables;
        let at = tables
            .locations
            .find(id)
            .ok_or_else(|| format!("location {id} is not defined"))?;
        let range = &self.resolved[at];
        if !range.is_empty() {
            // both endpoints came from indices into `frames`.
            let start = usize::try_from(range.start).expect("frame index fits usize");
            let end = usize::try_from(range.end).expect("frame index fits usize");
            return Ok((at, start..end));
        }
        let location = &tables.locations.rows[at];
        let mapping = tables.mappings.find(location.mapping);
        let module = match mapping {
            Some(mapping) => tables.module(mapping)?,
            None => "".into(),
        };
        let module = &*module;
        // Most locations have names. Only format the address on fallback,
        // sharing it between unnamed inline frames at the same location.
        let address = std::cell::OnceCell::new();
        let fallback = || {
            let (name, origin) = address.get_or_init(|| {
                match mapping.and_then(|m| tables.build_offset(m, location.address)) {
                    Some(name) => (name, SymbolOrigin::BuildOffset),
                    None => (format!("0x{:x}", location.address), SymbolOrigin::Absolute),
                }
            });
            SymbolRef {
                origin: *origin,
                ..SymbolRef::new(name).module(module)
            }
        };
        let start = self.frames.len();
        // The last Line is the containing caller. Earlier entries are
        // inline expansions in the recording, even without source lines
        // or a Mapping.has_inline_frames declaration.
        let mut recorded_inlined = false;
        for &line in tables.lines[location.lines.clone()].iter().rev() {
            let row = tables
                .functions
                .find(line.function)
                .ok_or_else(|| format!("function {} is not defined", line.function))?;
            let function = &tables.functions.rows[row];
            let mut name = tables.string(function.name)?;
            // a blank name is no name: the model refuses one, and with it
            // every other measurement of the recording.
            if name.trim().is_empty() {
                name = tables.string(function.system_name)?;
            }
            let demangled;
            let symbol = if name.trim().is_empty() {
                fallback()
            } else {
                demangled = demangle(&name);
                SymbolRef::new(&demangled).module(module)
            };
            let file = tables.string(function.filename)?;
            let definition = u32::try_from(function.start_line).unwrap_or(0);
            let symbol = self.builder.symbol(symbol.file(&file, definition))?;
            // Unknown sampled lines fall back to the function definition.
            let observed = if line.number == 0 { "" } else { &file };
            let frame = if recorded_inlined {
                self.builder
                    .frame_id_with_inline(symbol, observed, line.number, true)?
            } else {
                self.builder.frame_id(symbol, observed, line.number)?
            };
            self.frames.push(frame);
            recorded_inlined = true;
        }
        if location.lines.is_empty() {
            let symbol = self.builder.symbol(fallback())?;
            self.frames.push(self.builder.frame_id(symbol, "", 0)?);
        }
        if address.get().is_some() {
            self.unnamed_locations += 1;
        }
        let range = start..self.frames.len();
        // each row resolves once: at most MAX_LINES inline frames plus
        // MAX_ROWS fallbacks for locations without lines.
        self.resolved[at] = u32::try_from(range.start).expect("bounded frame index")
            ..u32::try_from(range.end).expect("bounded frame index");
        Ok((at, range))
    }

    /// The path of a sample. Its first location is the leaf, so the path
    /// runs from the last location to the first. A sample without
    /// locations is charged to `[no stack]`.
    fn path(&mut self, locations: &[u64]) -> Result<PathId, Flaw> {
        let shared = locations
            .iter()
            .rev()
            .zip(&self.last)
            .take_while(|(id, (last, _))| *id == last)
            .count();
        self.last.truncate(shared);
        let mut path = self.last.last().map_or(PathId::ROOT, |&(_, path)| path);
        for &id in locations.iter().rev().skip(shared) {
            let (row, frames) = self.location(id)?;
            let leap = (frames.len() > 1).then_some((path, row));
            if let Some(&end) = leap.and_then(|leap| self.leaps.get(&leap)) {
                path = end;
                self.last.push((id, path));
                continue;
            }
            for at in frames {
                path = self.builder.push_frame(path, self.frames[at])?;
            }
            if let Some(leap) = leap
                && self.leaps.len() < MAX_LEAPS
            {
                self.leaps.insert(leap, path);
            }
            self.last.push((id, path));
        }
        if path == PathId::ROOT {
            let symbol = match self.no_stack {
                Some(symbol) => symbol,
                None => self.builder.symbol(SymbolRef::new("[no stack]"))?,
            };
            self.no_stack = Some(symbol);
            path = self.builder.push(path, symbol)?;
        }
        Ok(path)
    }
}

impl Reader<'_> {
    /// one aggregate track per sample type,
    /// with the factor that scales its values to the track's unit.
    fn tracks(&mut self) -> Result<Vec<(TrackId, u64)>, Flaw> {
        let mut tracks = Vec::new();
        let mut preferred = None;
        // the preferred track is the one that `default_sample_type`
        // names, else the last, as the pprof tool does.
        let chosen = match self.tables.default_sample_type {
            index @ 1.. => Some(self.tables.raw(index)?),
            _ => None,
        };
        for (i, &(kind, unit)) in self.tables.sample_types.iter().enumerate() {
            let named = self.tables.raw(kind)?;
            let (unit, factor) = scale(named, self.tables.raw(unit)?);
            let kind = String::from_utf8_lossy(named);
            let fallback = format!("value {}", i + 1);
            let name = if kind.trim().is_empty() {
                &fallback
            } else {
                &*kind
            };
            let track = self
                .builder
                // two value types of one unit do not add up.
                .track(TrackSpec::new(name, Kind::Aggregate, unit).event(name))?;
            if chosen == Some(named) {
                preferred = Some(track);
            }
            tracks.push((track, factor));
        }
        let last = tracks.last().expect("at least one sample type").0;
        self.builder.prefer(preferred.unwrap_or(last));
        Ok(tracks)
    }
}

/// What the file says besides its samples: the sampling period and the
/// duration, and how many values and labels were not used.
fn notes(
    tables: &Tables<'_>,
    builder: &mut Builder,
    negative: u64,
    labelled: u64,
    unnamed_locations: usize,
) -> Result<(), Flaw> {
    let (kind, unit) = if let (Some((kind, unit)), true) = (tables.period_type, tables.period > 0) {
        (tables.string(kind)?, tables.string(unit)?)
    } else {
        (Cow::Borrowed(""), Cow::Borrowed(""))
    };
    if kind == "trace" && unit == "count" {
        // Go execution trace projections use this generic period header.
        // It does not identify the producer or imply statistical sampling.
        builder.note(format!(
            "Recorded pprof period: {} count of trace.",
            tables.period
        ));
    } else if !kind.is_empty() && !unit.is_empty() {
        builder.note(format!("Period (raw): {} {unit} of {kind}.", tables.period));
    }
    builder.pprof_metadata(
        tables.time_nanos,
        tables.duration_nanos,
        tables.period,
        &kind,
        &unit,
    );
    // The existing mapping table is already parsed. Only the bounded advisory
    // catalog gets these fields; never interpret an opaque ID or address.
    builder.pprof_mappings(tables.mappings.rows.iter().map(|mapping| {
        let module = tables.raw(mapping.filename).ok().and_then(|path| {
            // A mapping may be unused, and many can refer to one long string.
            // Only inspect enough of the tail to recognize a bounded basename.
            const MAX_NAME: usize = 4096;
            let tail = &path[path.len().saturating_sub(MAX_NAME + 1)..];
            let name = match tail.iter().rposition(|&c| matches!(c, b'/' | b'\\')) {
                Some(at) => &tail[at + 1..],
                None if path.len() <= MAX_NAME => path,
                None => return None,
            };
            std::str::from_utf8(name).ok()
        });
        let build_id = tables
            .raw(mapping.build_id)
            .ok()
            .filter(|id| id.len() <= 256)
            .and_then(|id| std::str::from_utf8(id).ok());
        (module, build_id)
    }));
    if let Ok(nanos @ 1..) = u64::try_from(tables.duration_nanos) {
        let (seconds, millis) = (nanos / 1_000_000_000, nanos / 1_000_000 % 1000);
        builder.note(format!("The profile covers {seconds}.{millis:03} s."));
    }
    if negative > 0 {
        builder.note(format!(
            "Skipped {negative} negative values. This may be a difference of two profiles."
        ));
    }
    if labelled > 0 {
        builder.note(format!(
            "{labelled} samples carry labels. Labels are not used."
        ));
    }
    if unnamed_locations > 0 {
        builder.note(format!(
            "Locations using addresses for missing function names: {unnamed_locations}."
        ));
    }
    Ok(())
}

#[derive(Default)]
struct SampleStats {
    negative: u64,
    labelled: u64,
    matched: u64,
    discarded: u64,
    unresolved: u64,
    selected_positive: bool,
}

/// Read the explicitly filtered sample stream. Ordinary imports retain
/// their original hot loop; predicate work must not slow default reads.
fn read_filtered_samples<P: ClassifyLabel>(
    reader: &mut Reader<'_>,
    bytes: &[u8],
    tracks: &[(TrackId, u64)],
    predicate: P,
) -> Result<SampleStats, Flaw> {
    let (mut locations, mut values) = (Vec::new(), Vec::new());
    let mut stats = SampleStats::default();
    // Repeated label messages are common in Go profiles. The table and
    // predicate never change within an import, so reuse only exact bytes.
    let mut last_label: Option<(&[u8], LabelMatch)> = None;
    // the message once more, for its samples. it was read to its end
    // above, so what fails here is inside a sample.
    let mut message = Fields::new(bytes);
    while let Some((field, value)) = message.next()? {
        if field != 2 {
            continue;
        }
        locations.clear();
        values.clear();
        let mut labels = false;
        let (mut label_match, mut ambiguous) = (None, false);
        let mut fields = Fields::new(value.bytes()?);
        while let Some((field, value)) = fields.next()? {
            match field {
                1 => value.numbers(|id| locations.push(id))?,
                2 => value.numbers(|n| values.push(n))?,
                3 => {
                    let bytes = value.bytes()?;
                    labels = true;
                    let found = if let Some((known, found)) = last_label
                        && known == bytes
                    {
                        found
                    } else {
                        let found = predicate.classify(bytes, &reader.tables);
                        last_label = Some((bytes, found));
                        found
                    };
                    match found {
                        LabelMatch::Other => {}
                        LabelMatch::Requested(exact) => {
                            ambiguous |= label_match.replace(exact).is_some();
                        }
                        LabelMatch::Invalid => ambiguous = true,
                    }
                }
                _ => {}
            }
        }
        stats.labelled += u64::from(labels);
        if values.len() != tracks.len() {
            return Err(format!(
                "a sample has {} values for {} sample types",
                values.len(),
                tracks.len()
            )
            .into());
        }
        if ambiguous || label_match != Some(true) {
            stats.discarded += 1;
            stats.unresolved += u64::from(ambiguous);
            continue;
        }
        stats.matched += 1;
        // bit 63 set is a negative int64.
        stats.negative += values.iter().filter(|&&v| v >> 63 != 0).count() as u64;
        if values.iter().all(|&v| v == 0 || v >> 63 != 0) {
            continue;
        }
        stats.selected_positive = true;
        let path = reader.path(&locations)?;
        for (&value, &(track, factor)) in values.iter().zip(tracks) {
            if value != 0 && value >> 63 == 0 {
                let weight = value
                    .checked_mul(factor)
                    .ok_or("a sample value overflows when converted to its unit")?;
                reader.builder.add(track, weight, path)?;
            }
        }
    }
    Ok(stats)
}

pub(crate) fn read(
    bytes: &[u8],
    limits: Limits,
    predicate: Option<Predicate<'_>>,
) -> Result<Profile, Flaw> {
    match predicate {
        Some(predicate) => read_filtered(bytes, limits, predicate),
        None => read_unfiltered(bytes, limits),
    }
}

fn read_unfiltered(bytes: &[u8], limits: Limits) -> Result<Profile, Flaw> {
    let tables = Tables::read(bytes, &limits)?;
    if tables.sample_types.is_empty() {
        return Err("the profile has no sample types".into());
    }
    if tables.strings.first().is_none_or(|first| !first.is_empty()) {
        return Err("the string table does not start with an empty string".into());
    }
    let mut reader = Reader {
        resolved: vec![0..0; tables.locations.rows.len()],
        tables,
        builder: Builder::with_limits(FORMAT, limits),
        frames: Vec::new(),
        leaps: HashMap::new(),
        last: Vec::new(),
        no_stack: None,
        unnamed_locations: 0,
    };
    let tracks = reader.tracks()?;

    let (mut locations, mut values) = (Vec::new(), Vec::new());
    let (mut negative, mut labelled) = (0u64, 0u64);
    let mut saw_sample = false;
    // the message once more, for its samples. it was read to its end
    // above, so what fails here is inside a sample.
    let mut message = Fields::new(bytes);
    while let Some((field, value)) = message.next()? {
        if field != 2 {
            continue;
        }
        saw_sample = true;
        locations.clear();
        values.clear();
        let mut labels = false;
        let mut fields = Fields::new(value.bytes()?);
        while let Some((field, value)) = fields.next()? {
            match field {
                1 => value.numbers(|id| locations.push(id))?,
                2 => value.numbers(|n| values.push(n))?,
                3 => {
                    value.bytes()?;
                    labels = true;
                }
                _ => {}
            }
        }
        labelled += u64::from(labels);
        if values.len() != tracks.len() {
            return Err(format!(
                "a sample has {} values for {} sample types",
                values.len(),
                tracks.len()
            )
            .into());
        }
        // bit 63 set is a negative int64.
        negative += values.iter().filter(|&&v| v >> 63 != 0).count() as u64;
        if values.iter().all(|&v| v == 0 || v >> 63 != 0) {
            continue;
        }
        let path = reader.path(&locations)?;
        for (&value, &(track, factor)) in values.iter().zip(&tracks) {
            if value != 0 && value >> 63 == 0 {
                let weight = value
                    .checked_mul(factor)
                    .ok_or("a sample value overflows when converted to its unit")?;
                reader.builder.add(track, weight, path)?;
            }
        }
    }

    let Reader {
        tables,
        mut builder,
        unnamed_locations,
        ..
    } = reader;
    notes(&tables, &mut builder, negative, labelled, unnamed_locations)?;
    // An empty goroutineleak/count full snapshot means zero detections,
    // but an interval delta can omit unchanged nonzero rows. Preserve the
    // recorded zero without inferring its capture mode. Do not infer
    // zero from discarded sample values, other empty profiles or periods.
    if !saw_sample
        && tables.period == 1
        && let ([(kind, unit)], Some((period_kind, period_unit))) =
            (tables.sample_types.as_slice(), tables.period_type)
        && tables.raw(*kind)? == b"goroutineleak"
        && tables.raw(*unit)? == b"count"
        && tables.raw(period_kind)? == b"goroutineleak"
        && tables.raw(period_unit)? == b"count"
    {
        builder.note("Zero recorded goroutineleak weight; deltas may cancel nonzero rows.");
        return Ok(builder.finish_empty_count_snapshot()?);
    }
    Ok(builder.finish()?)
}

// Keep the opt-in label machinery out of the ordinary dispatch's code layout.
#[cold]
#[inline(never)]
fn read_filtered(bytes: &[u8], limits: Limits, predicate: Predicate<'_>) -> Result<Profile, Flaw> {
    let valid = match predicate {
        Predicate::String(p) => {
            !p.key.is_empty()
                && !p.value.is_empty()
                && p.key.len().saturating_add(p.value.len()) <= 4096
        }
        Predicate::Number(p) => {
            let digits = p.value.unsigned_abs().checked_ilog10().unwrap_or(0) + 1;
            let width = usize::try_from(digits).expect("signed decimal width fits usize")
                + usize::from(p.value < 0);
            !p.key.is_empty() && p.key.len().saturating_add(width) <= 4096
        }
    };
    if !valid {
        return Err("pprof label requires a nonempty key and value (at most 4096 bytes)".into());
    }
    let tables = Tables::read(bytes, &limits)?;
    if tables.sample_types.is_empty() {
        return Err("the profile has no sample types".into());
    }
    if tables.strings.first().is_none_or(|first| !first.is_empty()) {
        return Err("the string table does not start with an empty string".into());
    }
    let mut reader = Reader {
        resolved: vec![0..0; tables.locations.rows.len()],
        tables,
        builder: Builder::with_limits(FORMAT, limits),
        frames: Vec::new(),
        leaps: HashMap::new(),
        last: Vec::new(),
        no_stack: None,
        unnamed_locations: 0,
    };
    let tracks = reader.tracks()?;

    let SampleStats {
        negative,
        labelled,
        matched,
        discarded,
        unresolved,
        selected_positive,
    } = match predicate {
        Predicate::String(p) => read_filtered_samples(&mut reader, bytes, &tracks, p),
        Predicate::Number(p) => read_filtered_samples(&mut reader, bytes, &tracks, p),
    }?;

    let Reader {
        tables,
        mut builder,
        unnamed_locations,
        ..
    } = reader;
    if matched == 0 {
        return Err(match predicate {
            Predicate::String(_) => "no pprof sample messages match the requested string label",
            Predicate::Number(_) => {
                "no pprof sample messages match the requested unitless numeric label"
            }
        }
        .into());
    }
    if !selected_positive {
        return Err("matching pprof sample messages have no positive measurements".into());
    }
    notes(&tables, &mut builder, negative, 0, unnamed_locations)?;
    builder.pprof_label_filter(evp_model::PprofLabelFilter {
        key: predicate.key().into(),
        value: match predicate {
            Predicate::String(p) => p.value.into(),
            Predicate::Number(p) => p.value.to_string().into_boxed_str(),
        },
        numeric_unitless: matches!(predicate, Predicate::Number(_)),
        matched,
        labelled,
        discarded,
        unresolved,
    });
    Ok(builder.finish()?)
}

#[cfg(test)]
mod table_tests {
    use super::*;

    #[test]
    fn table_seals_in_file_order_for_dense_and_sparse_ids() {
        for ids in [
            &[][..],
            &[1],
            &[1, 2, 3, 4],
            &[10, 1, 2, 3],
            &[1, 2, 10, 3],
            &[1, 2, 3, 10],
            &[1, 2, u64::MAX, 4, 3],
            &[1, 2, 0, 4, 3],
            &[0],
        ] {
            let mut table = Table::new("rows");
            for (row, &id) in ids.iter().enumerate() {
                table.push(id, row + 100).unwrap();
            }
            table.seal("row").unwrap();
            assert_eq!(table.rows, (100..100 + ids.len()).collect::<Vec<_>>());
            for id in (0..=12).chain([u64::MAX]) {
                assert_eq!(
                    table.find(id),
                    ids.iter().position(|&candidate| candidate == id),
                    "ids {ids:?}, lookup {id}"
                );
            }
        }
    }

    #[test]
    fn table_reports_first_duplicate_at_seal_including_dense_prefix() {
        for (ids, duplicate) in [
            (&[1, 2, 3, 2][..], 2),
            (&[1, 2, 9, 3, 1, 9], 1),
            (&[1, 2, 9, 9, 1], 9),
            (&[0, 1, 0], 0),
            (&[1, u64::MAX, u64::MAX], u64::MAX),
        ] {
            let mut table = Table::new("rows");
            for (row, &id) in ids.iter().enumerate() {
                table.push(id, row).unwrap();
            }
            let error = table.seal("row").unwrap_err().in_format(FORMAT);
            assert_eq!(
                error.to_string(),
                format!("pprof: row {duplicate} is defined twice")
            );
        }
    }

    #[test]
    fn table_checks_row_budget_before_retaining_or_sealing() {
        for ids in [[1, 2, 3], [1, 2, 9], [1, 2, 2]] {
            let mut table = Table::new("rows");
            table.budget = Budget::new(3, "rows");
            for (row, id) in ids.into_iter().enumerate() {
                table.push(id, row).unwrap();
            }
            let error = table.push(100, 99).unwrap_err().in_format(FORMAT);
            assert_eq!(error.to_string(), "pprof: more than 3 rows");
            assert_eq!(table.rows, [0, 1, 2]);
            if ids[2] == 2 {
                let error = table.seal("row").unwrap_err().in_format(FORMAT);
                assert_eq!(error.to_string(), "pprof: row 2 is defined twice");
            } else {
                table.seal("row").unwrap();
                assert_eq!(table.find(100), None);
                assert_eq!(table.find(ids[2]), Some(2));
            }
        }
    }
}
