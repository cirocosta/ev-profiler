//! Processed profiles of the Firefox Profiler and of Samply. The format
//! moved its tables several times, and the layout of a file is taken
//! from the members it has, not from its version number.
//!
//! The document is walked once to its end to find the members that
//! matter, which are set aside. The call path tables become compact
//! vectors, because samples point into them at random. The columns of
//! samples and markers are read side by side, a row at a time, and are
//! never stored. What stays of them is the intervals that markers give,
//! because spans are placed in order of their start.

use crate::budget::Budget;
use crate::demangle::demangle;
use crate::error::Flaw;
use crate::index::Index;
use crate::json::{self, Json, ValueKind};
use crate::lanes::{Lanes, MAX_LANES};
use crate::text::count;
use evp_model::{
    BuildError, Builder, FrameId, Kind, LabelId, Limit, Limits, PathId, Profile, SymbolId,
    SymbolRef, ThreadCpu, TrackId, TrackSpec, Unit,
};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt::Write as _;

pub(crate) const FORMAT: &str = "firefox";

// samples and markers of all threads together, by the lengths that
// the tables declare. the bounds after it are on one table each, and
// the last is on the bytes of label text worked on over the whole file.
const MAX_ROWS: usize = 4_000_000;
const MAX_STRINGS: usize = 2_000_000;
const MAX_STACKS: usize = 2_000_000;
const MAX_FUNCS: usize = 500_000;
const MAX_RESOURCES: usize = 500_000;
const MAX_LABEL_WORK: usize = 256 * 1024 * 1024;
/// bytes of the label of one span, and of all labels that differ. A
/// label is not worth refusing a file: what is over these is left out.
const MAX_SPAN_LABEL: usize = 4096;
const MAX_SPAN_LABELS: usize = 32 * 1024 * 1024;

/// the newest version in the format's changelog when this
/// reader was written. Versions 76 to 79 changed nothing that is read.
const NEWEST: u32 = 79;

/// the name of a function or a marker whose name is blank.
const UNNAMED: &str = "(unnamed)";

// bits of `funcTable.flags`.
const HAS_RESOURCE: u8 = 4;
const HAS_FILE: u8 = 8;
const HAS_LINE: u8 = 16;

// bits of `frameTable.flags`.
const IS_INLINED: u8 = 1;
const HAS_LIBRARY: u8 = 2;
const HAS_CATEGORY: u8 = 4;
const HAS_FRAME_LINE: u8 = 16;

/// what a frame says about the category of its stack.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameCategory {
    /// the frame names no category: its stack is what its caller's is.
    Inherit,
    Idle,
    Busy,
}

const WRONG_LENGTH: &str = "a Firefox table column does not have the length of its table";
const BAD_TIME: &str = "invalid or overflowing Firefox timestamp";
const BAD_STRING: &str = "invalid Firefox string index";
const BAD_OFFSET: &str = "invalid Firefox stack offset";
const CPU_OVERFLOW: &str = "Firefox thread CPU time overflow";

/// A JSON integer from 0 to `max`. Anything else is a positional error.
fn integer_up_to(json: &mut Json<'_>, max: u64) -> Result<u64, Flaw> {
    json.peek()?;
    let at = json.offset();
    let value = json.unsigned()?;
    if value > max {
        return Err(json.invalid_at(at));
    }
    Ok(value)
}

/// A row of a table that has `rows` rows. An integer that is no such
/// row fails with `flaw`.
fn row_index(json: &mut Json<'_>, rows: usize, flaw: &'static str) -> Result<u32, Flaw> {
    let value = integer_up_to(json, u64::from(u32::MAX))?;
    match u32::try_from(value) {
        Ok(row) if (row as usize) < rows => Ok(row),
        _ => Err(flaw.into()),
    }
}

/// a signed 32-bit integer or `null`. `null` and negative
/// numbers both mean none.
fn non_negative(json: &mut Json<'_>) -> Result<Option<u32>, Flaw> {
    if json.null()? {
        return Ok(None);
    }
    let at = json.offset();
    let value = i32::try_from(json.integer()?).map_err(|_| json.invalid_at(at))?;
    Ok(u32::try_from(value).ok())
}

/// sums are made in units of 1e-15 ms. This many of them are
/// one nanosecond.
const FINE_PER_NANO: i128 = 1_000_000_000;

/// the text of a number of milliseconds, exact to the unit
/// of sums.
fn fine_from_text(text: &str) -> Result<i128, Flaw> {
    let (negative, nanos, below) = json::split(text, 6, 9).ok_or(BAD_TIME)?;
    let value = i128::from(nanos) * FINE_PER_NANO + i128::from(below);
    Ok(if negative { -value } else { value })
}

/// a time or a duration. Only a JSON number is one.
fn read_fine(json: &mut Json<'_>) -> Result<i128, Flaw> {
    if json.peek()? != ValueKind::Number {
        return Err(BAD_TIME.into());
    }
    fine_from_text(json.number()?)
}

/// whole nanoseconds, half away from zero, within 64 bits.
fn fine_to_nanos(fine: i128) -> Result<i64, Flaw> {
    let up = fine.abs() + FINE_PER_NANO / 2;
    // the divisor is 2^9 times this, so for some hours of time the
    // division is one of 64 bits, which costs a fraction of one of 128.
    let whole = match u64::try_from(up >> 9) {
        Ok(up) => i128::from(up / (1_000_000_000 >> 9)),
        Err(_) => up / FINE_PER_NANO,
    };
    i64::try_from(if fine < 0 { -whole } else { whole }).map_err(|_| BAD_TIME.into())
}

/// a count that must be whole, in any spelling.
fn count_weight(text: &str) -> Option<u64> {
    json::whole(text).map(|(_, weight)| weight)
}

/// the row count of a table and its members, set aside.
struct Table<'a, const N: usize> {
    /// where the table starts, to report a member that is missing.
    at: Json<'a>,
    length: usize,
    members: [Option<Json<'a>>; N],
}

impl<'a, const N: usize> Table<'a, N> {
    /// The declared length is held against `max` before a column is read.
    fn read(
        json: &mut Json<'a>,
        names: [&str; N],
        max: usize,
        what: &'static str,
    ) -> Result<Self, Flaw> {
        json.peek()?;
        let at = json.clone();
        json.object()?;
        let mut length = None;
        let mut members = std::array::from_fn(|_| None);
        while let Some(key) = json.key()? {
            if key == "length" {
                length = Some(json.unsigned()?);
            } else if let Some(i) = names.iter().position(|&name| name == key) {
                members[i] = json.nullable_raw()?;
            } else {
                json.skip()?;
            }
        }
        let length = length.ok_or_else(|| at.invalid())?;
        // a length that `usize` cannot hold is over every budget.
        let length = usize::try_from(length).unwrap_or(usize::MAX);
        // the message names the limit, with its value.
        Budget::new(max, what).take(length)?;
        Ok(Self {
            at,
            length,
            members,
        })
    }
}

/// one column of a table, read a row at a time.
struct Column<'a>(Json<'a>);

impl<'a> Column<'a> {
    fn open(json: Json<'a>) -> Result<Self, Flaw> {
        let mut json = json.named("Firefox column");
        json.array()?;
        Ok(Self(json))
    }

    /// The reader, standing at the value of the next row.
    fn next(&mut self) -> Result<&mut Json<'a>, Flaw> {
        if self.0.element()? {
            Ok(&mut self.0)
        } else {
            Err(WRONG_LENGTH.into())
        }
    }

    /// After the last row of the table the column must end too.
    fn close(mut self) -> Result<(), Flaw> {
        if self.0.element()? {
            Err(WRONG_LENGTH.into())
        } else {
            Ok(())
        }
    }
}

/// Read a whole column of `length` rows. `row` runs at most `length`
/// times, and the length was held against its limit.
fn for_each_row<'a>(
    json: Json<'a>,
    length: usize,
    mut row: impl FnMut(usize, &mut Json<'a>) -> Result<(), Flaw>,
) -> Result<(), Flaw> {
    let mut column = Column::open(json)?;
    for i in 0..length {
        row(i, column.next()?)?;
    }
    column.close()
}

/// A column that a file can do without, 0 for `null`. A value that is no
/// integer of 32 bits is 0 too, and a column that does not have `length`
/// rows gives none: which of them it has is not known. Either is a
/// `misfit`. A positional error would walk the document, and every table
/// of a file can have such a column.
fn spare_column<T>(
    mut json: Json<'_>,
    length: usize,
    misfit: &mut bool,
    cell: impl Fn(usize, i32) -> T,
) -> Vec<T> {
    let mut cells = Vec::new();
    if matches!(json.peek(), Ok(ValueKind::Array))
        && let Ok(mut column) = Column::open(json)
    {
        while cells.len() < length {
            let value = match column.0.few_element() {
                Some(value) => i32::try_from(value).ok(),
                None => match column.next() {
                    Ok(json) => spare_cell(json),
                    Err(_) => break,
                },
            };
            *misfit |= value.is_none();
            cells.push(cell(cells.len(), value.unwrap_or(0)));
        }
        if cells.len() == length && column.close().is_ok() {
            return cells;
        }
    }
    *misfit = true;
    Vec::new()
}

/// Passes over the value, whatever it is.
fn spare_cell(json: &mut Json<'_>) -> Option<i32> {
    match json.peek().ok()? {
        ValueKind::Number => json.number().ok()?.parse().ok(),
        kind => {
            json.skip().ok()?;
            (kind == ValueKind::Null).then_some(0)
        }
    }
}

/// The top-level members this decoder reads.
struct Document<'a> {
    meta: Json<'a>,
    threads: Json<'a>,
    shared: Option<Json<'a>>,
    libs: Option<Json<'a>>,
    /// there are counters, which are not read.
    counters: bool,
}

impl<'a> Document<'a> {
    fn find(json: Json<'a>) -> Result<Self, Flaw> {
        let mut json = json.named("Firefox profile");
        let (mut meta, mut threads, mut shared, mut libs, mut counters) =
            (None, None, None, None, None);
        json.object()?;
        while let Some(key) = json.key()? {
            // of a member that is written twice, the last counts.
            let value = json.nullable_raw()?;
            match &*key {
                "meta" => meta = value,
                "threads" => threads = value,
                "shared" => shared = value,
                "libs" => libs = value,
                "counters" => counters = value,
                _ => {}
            }
        }
        // the whole document was walked, so what was set aside
        // is known to be JSON.
        json.end()?;
        let (Some(meta), Some(threads)) = (meta, threads) else {
            return Err("expected a Firefox profile with meta and threads".into());
        };
        let counters = counters.is_some_and(|mut json| {
            matches!(json.peek(), Ok(ValueKind::Array))
                && json.array().is_ok()
                && matches!(json.element(), Ok(true))
        });
        Ok(Self {
            meta,
            threads,
            shared,
            libs,
            counters,
        })
    }
}

/// What `meta` says.
struct Meta {
    version: u32,
    /// `symbolicated` is `false`.
    unsymbolicated: bool,
    /// nanoseconds in one unit of thread CPU time.
    scale: Option<u64>,
    /// which category is idle time.
    idle: Option<u32>,
    /// the thread the file shows first.
    preferred: Option<u64>,
}

type Units<'a> = (Option<Cow<'a, str>>, Option<Cow<'a, str>>);

fn sample_units<'a>(json: &mut Json<'a>) -> Result<Units<'a>, Flaw> {
    let (mut time, mut cpu) = (None, None);
    json.object()?;
    while let Some(key) = json.key()? {
        match &*key {
            "time" => time = json.nullable(Json::string)?,
            "threadCPUDelta" => cpu = json.nullable(Json::string)?,
            _ => json.skip()?,
        }
    }
    Ok((time, cpu))
}

/// the place of the category named `Idle`.
fn idle_category(json: &mut Json<'_>) -> Result<Option<u32>, Flaw> {
    let mut idle = None;
    let mut place = 0u32;
    json.array()?;
    while json.element()? {
        let mut found = false;
        json.object()?;
        while let Some(key) = json.key()? {
            if key == "name" {
                found = json
                    .nullable(Json::string)?
                    .is_some_and(|name| name == "Idle");
            } else {
                json.skip()?;
            }
        }
        if found && idle.is_none() {
            idle = Some(place);
        }
        place = place.saturating_add(1);
    }
    Ok(idle)
}

/// the first of the threads that the file selects.
fn first_selected(json: &mut Json<'_>) -> Result<Option<u64>, Flaw> {
    let mut first = None;
    json.array()?;
    while json.element()? {
        let thread = json.unsigned()?;
        first.get_or_insert(thread);
    }
    Ok(first)
}

impl Meta {
    fn read(json: Json<'_>) -> Result<Self, Flaw> {
        let mut json = json.named("Firefox metadata");
        let (mut version, mut gecko, mut symbolicated) = (None, false, None);
        let (mut units, mut idle, mut preferred) = (None, None, None);
        json.object()?;
        while let Some(key) = json.key()? {
            let json = &mut json;
            match &*key {
                "preprocessedProfileVersion" => {
                    version = json.nullable(|json| integer_up_to(json, u64::from(u32::MAX)))?;
                }
                "version" => gecko = json.nullable(Json::skip)?.is_some(),
                "symbolicated" => symbolicated = json.nullable(Json::boolean)?,
                "sampleUnits" => units = json.nullable(sample_units)?,
                "categories" => idle = json.nullable(idle_category)?.flatten(),
                "initialSelectedThreads" => {
                    preferred = json.nullable(first_selected)?.flatten();
                }
                _ => json.skip()?,
            }
        }
        // `meta.preprocessedProfileVersion` is what marks a processed
        // profile. a file with `meta.version` alone is the profile as
        // the browser recorded it.
        let Some(version) = version.and_then(|version| u32::try_from(version).ok()) else {
            return Err(if gecko {
                "this is an unprocessed Gecko profile: it has meta.version and no \
                 meta.preprocessedProfileVersion. Load it in Firefox Profiler and save \
                 the profile from there"
            } else {
                "expected a processed Firefox profile. Save the profile from Firefox \
                 Profiler first"
            }
            .into());
        };
        let (time, cpu) = units.unwrap_or_default();
        // without a unit, times are milliseconds.
        if time.is_some_and(|unit| unit != "ms") {
            return Err("Firefox timeline must use milliseconds".into());
        }
        // files spell microseconds with the micro sign or with the
        // Greek letter. any other unit is unknown.
        let scale = match cpu.as_deref() {
            Some("ns") => Some(1),
            Some("\u{b5}s" | "\u{3bc}s") => Some(1000),
            _ => None,
        };
        Ok(Self {
            version,
            unsymbolicated: symbolicated == Some(false),
            scale,
            idle,
            preferred,
        })
    }
}

/// the strings of a `stringArray`. An entry may be very long, and the
/// table holds more than names, so only a string that is used as a
/// label is held against a limit on its length.
fn read_strings(json: Json<'_>) -> Result<Vec<Cow<'_, str>>, Flaw> {
    let mut json = json.named("Firefox strings");
    let mut strings = Vec::new();
    let mut budget = Budget::new(MAX_STRINGS, "Firefox strings");
    json.array()?;
    while json.element()? {
        budget.take(1)?;
        strings.push(json.string()?);
    }
    Ok(strings)
}

/// the short name of each library.
fn read_libraries(json: Json<'_>) -> Result<Vec<Cow<'_, str>>, Flaw> {
    let mut json = json.named("Firefox libraries");
    let mut libraries = Vec::new();
    let mut budget = Budget::new(MAX_RESOURCES, "Firefox libraries");
    json.array()?;
    while json.element()? {
        budget.take(1)?;
        let mut name = None;
        json.object()?;
        while let Some(key) = json.key()? {
            if key == "name" {
                name = json.nullable(Json::string)?;
            } else {
                json.skip()?;
            }
        }
        // a blank name is no name. it is decided here, once: every
        // frame of the library asks.
        let name = name.filter(|name| !name.trim().is_empty());
        libraries.push(name.unwrap_or_default());
    }
    Ok(libraries)
}

/// what a row of markers is, which says which of its
/// endpoints are used.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkerPhase {
    Instant,
    Interval,
    IntervalStart,
    IntervalEnd,
}

impl MarkerPhase {
    fn read(json: &mut Json<'_>) -> Result<Self, Flaw> {
        match integer_up_to(json, 255)? {
            0 => Ok(Self::Instant),
            1 => Ok(Self::Interval),
            2 => Ok(Self::IntervalStart),
            3 => Ok(Self::IntervalEnd),
            _ => Err("invalid Firefox marker phase".into()),
        }
    }

    fn has_start(self) -> bool {
        self != Self::IntervalEnd
    }

    fn has_end(self) -> bool {
        matches!(self, Self::Interval | Self::IntervalEnd)
    }
}

/// The column of the payloads, which is worth no error. One that does not
/// fit its table says nothing.
struct Payloads<'a> {
    column: Option<Column<'a>>,
    misfit: bool,
}

impl<'a> Payloads<'a> {
    fn open(json: Option<Json<'a>>) -> Self {
        let column = json.map(Column::open);
        Self {
            misfit: matches!(column, Some(Err(_))),
            column: column.and_then(Result::ok),
        }
    }

    fn next(&mut self, strings: usize, used: bool) -> Result<Option<Payload<'a>>, Flaw> {
        let Some(Column(json)) = &mut self.column else {
            return Ok(None);
        };
        if json.element()? {
            return Payload::read(json, strings, used);
        }
        self.column = None;
        self.misfit = true;
        Ok(None)
    }

    /// Whether the column had a row for each of its table, or is not there.
    fn fits(self) -> Result<bool, Flaw> {
        let more = match self.column {
            Some(Column(mut json)) => json.element()?,
            None => false,
        };
        Ok(!self.misfit && !more)
    }
}

/// The columns of a marker table that say what its rows are.
struct MarkerRows<'a> {
    name: Column<'a>,
    start: Column<'a>,
    end: Option<Column<'a>>,
    phase: Option<Column<'a>>,
}

struct MarkerRow {
    phase: MarkerPhase,
    /// a string index.
    name: u32,
    /// the endpoints that the phase uses.
    from: Option<i64>,
    to: Option<i64>,
}

impl<'a> MarkerRows<'a> {
    /// The columns, and that of the payloads. `None` for a table without
    /// rows, which needs no columns. Those it has are empty too.
    fn open(table: Table<'a, 6>) -> Result<Option<(Self, Option<Json<'a>>)>, Flaw> {
        let [name, start, time, end, phase, data] = table.members;
        let start = start.or(time);
        if table.length == 0 {
            for column in [name, start, end, phase].into_iter().flatten() {
                Column::open(column)?.close()?;
            }
            return Ok(None);
        }
        let rows = Self {
            name: Column::open(name.ok_or_else(|| table.at.invalid())?)?,
            start: Column::open(start.ok_or("missing Firefox marker times")?)?,
            end: end.map(Column::open).transpose()?,
            phase: phase.map(Column::open).transpose()?,
        };
        Ok(Some((rows, data)))
    }

    /// The next row, whose name is one of `strings`.
    fn next(&mut self, strings: usize) -> Result<MarkerRow, Flaw> {
        // an endpoint that the phase does not use is not read.
        let endpoint = |json: &mut Json<'_>, used: bool| -> Result<Option<i64>, Flaw> {
            if used {
                return fine_to_nanos(read_fine(json)?).map(Some);
            }
            json.skip()?;
            Ok(None)
        };
        // without a phase column every row is an instant.
        let phase = match &mut self.phase {
            Some(phase) => MarkerPhase::read(phase.next()?)?,
            None => MarkerPhase::Instant,
        };
        let name = row_index(self.name.next()?, strings, BAD_STRING)?;
        let from = endpoint(self.start.next()?, phase.has_start())?;
        let to = match &mut self.end {
            Some(end) => endpoint(end.next()?, phase.has_end())?,
            None if phase.has_end() => return Err("missing Firefox marker end".into()),
            None => None,
        };
        if let (Some(from), Some(to)) = (from, to)
            && to < from
        {
            return Err("reversed Firefox marker interval".into());
        }
        Ok(MarkerRow {
            phase,
            name,
            from,
            to,
        })
    }

    fn close(self) -> Result<(), Flaw> {
        self.name.close()?;
        self.start.close()?;
        for column in [self.end, self.phase].into_iter().flatten() {
            column.close()?;
        }
        Ok(())
    }
}

/// The text that the payload of a marker has under `name`.
enum Payload<'a> {
    Text(Cow<'a, str>),
    /// the text is this string.
    Place(u32),
}

impl<'a> Payload<'a> {
    /// `null` is no payload. The file has this many `strings`.
    fn read(json: &mut Json<'a>, strings: usize, used: bool) -> Result<Option<Self>, Flaw> {
        if !used || json.peek()? != ValueKind::Object {
            json.skip()?;
            return Ok(None);
        }
        let (mut name, mut place, mut text) = (None, None, false);
        json.object()?;
        while let Some(key) = json.key()? {
            match (&*key, json.peek()?) {
                ("name", ValueKind::String) => name = Some(json.string()?),
                ("name", ValueKind::Number) => place = count_weight(json.number()?),
                ("type", ValueKind::String) => text = json.string()? == "Text",
                _ => json.skip()?,
            }
        }
        // newer files give a `Text` marker the place of its text in the
        // strings. in another payload a number is only a number.
        let place = place
            .filter(|_| text)
            .and_then(|at| u32::try_from(at).ok())
            .filter(|&at| (at as usize) < strings);
        Ok(name.map(Self::Text).or(place.map(Self::Place)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Suffix {
    Plain,
    Start,
    End,
}

impl Suffix {
    fn text(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Start => " (start)",
            Self::End => " (end)",
        }
    }
}

/// The strings in use and what hangs off them. They are those of
/// `shared` for every thread, or else each thread's own.
#[derive(Default)]
struct StringTable<'a> {
    strings: Vec<Cow<'a, str>>,
    /// the file name of each source, as a string index.
    sources: Vec<u32>,
    /// the label of each marker name that was used.
    marks: HashMap<(u32, Suffix), SymbolId>,
    /// what each string that a payload names gives as the label of a span.
    /// every row can name one long string.
    labels: HashMap<u32, Option<LabelId>>,
}

impl<'a> StringTable<'a> {
    fn read(
        array: Option<Json<'a>>,
        sources: Option<Json<'a>>,
        what: &'static str,
    ) -> Result<Self, Flaw> {
        let mut string_table = Self::default();
        if let Some(array) = array {
            string_table.strings = read_strings(array)?;
        }
        if let Some(sources) = sources {
            let names = ["filename", "name"];
            let table = Table::read(&mut sources.named(what), names, MAX_RESOURCES, RESOURCES)?;
            let [filename, name] = table.members;
            let column = filename.or(name).ok_or_else(|| table.at.invalid())?;
            let rows = string_table.strings.len();
            for_each_row(column, table.length, |_, json| {
                string_table
                    .sources
                    .push(row_index(json, rows, BAD_STRING)?);
                Ok(())
            })?;
        }
        Ok(string_table)
    }
}

const ROWS: &str = "Firefox samples or markers";
const STACKS: &str = "Firefox stacks or frames";
const RESOURCES: &str = "Firefox resources or sources";

/// a library that is not in the list, or has no name there,
/// names nothing.
fn has_name(libraries: &[Cow<'_, str>], library: u32) -> bool {
    libraries
        .get(library as usize)
        .is_some_and(|name| !name.is_empty())
}

/// one column of bits, 0 to 255 each.
fn read_flags(json: Option<Json<'_>>, length: usize) -> Result<Vec<u8>, Flaw> {
    let mut bits = Vec::new();
    if let Some(json) = json {
        for_each_row(json, length, |_, json| {
            bits.push(u8::try_from(integer_up_to(json, 255)?).unwrap_or(u8::MAX));
            Ok(())
        })?;
    }
    Ok(bits)
}

/// without flags, a value that is there is present.
/// with flags, a value is present when its bit is set, so
/// a padding 0 is not taken for row 0.
fn is_present(bits: &[u8], row: usize, bit: u8) -> bool {
    bits.get(row).is_none_or(|flags| flags & bit != 0)
}

/// What names are looked up in.
#[derive(Clone, Copy)]
struct Names<'t, 'a> {
    strings: &'t [Cow<'a, str>],
    libraries: &'t [Cow<'a, str>],
}

struct Function {
    name: u32,
    resource: Option<Index>,
    /// the string that holds the file name.
    file: Option<Index>,
    line: u32,
}

struct Resource {
    name: u32,
    /// a library that has a name, or none.
    library: Option<Index>,
}

/// The four call path tables, where they sit together: in `shared` or
/// in a thread.
struct PathTables<'a> {
    stack: Json<'a>,
    frame: Option<Json<'a>>,
    function: Option<Json<'a>>,
    resource: Option<Json<'a>>,
    what: &'static str,
}

/// The call path tables as vectors, and what was made of them so far.
#[derive(Default)]
struct Stacks {
    /// the parent row of each stack row, which is an earlier row.
    prefix: Vec<Option<Index>>,
    frame: Vec<u32>,
    /// the function of each frame.
    function: Vec<u32>,
    /// per frame. empty when categories are not known.
    class: Vec<FrameCategory>,
    /// the library of each frame that has one with a name.
    /// empty when frames do not say.
    library: Vec<Option<Index>>,
    /// the line that each frame was sampled at or called from, and 0
    /// where that is not known. empty when it is of no frame.
    line: Vec<u32>,
    /// whether the file says that a frame is the expansion of an
    /// inlined call. empty when none is.
    inlined: Vec<bool>,
    /// something in these two columns does not fit.
    misfit: bool,
    functions: Vec<Function>,
    resources: Vec<Resource>,
    /// the symbol of each function that a sample reached.
    symbols: Vec<Option<SymbolId>>,
    /// for each function, one of its frames that has an observed line.
    /// empty when no frame has one.
    observed: Vec<Option<FrameId>>,
    /// what was made of each frame that a sample reached. empty when no
    /// frame has a line or inline evidence, and each is its function.
    sites: Vec<Option<FrameId>>,
    /// the path of each stack row that a sample reached. the root path
    /// stands for "not yet": a stack row has at least one frame.
    paths: Vec<PathId>,
    /// whether each such row is idle. empty like `class`.
    idle: Vec<bool>,
    /// reused between samples.
    chain: Vec<Index>,
}

impl Stacks {
    fn read(
        tables: PathTables<'_>,
        string_table: &StringTable<'_>,
        libraries: &[Cow<'_, str>],
        idle: Option<u32>,
        evidence: bool,
    ) -> Result<Self, Flaw> {
        let what = tables.what;
        // every length is checked before a column is read.
        let names = ["frame", "prefix", "prefixOffset"];
        let stack = Table::read(&mut tables.stack.named(what), names, MAX_STACKS, STACKS)?;
        // a stack table needs a frame table and a function table
        // beside it.
        let frame = tables.frame.ok_or("missing Firefox frame table")?;
        let names = ["func", "flags", "category", "lib", "line", "inlineDepth"];
        let frame = Table::read(&mut frame.named(what), names, MAX_STACKS, STACKS)?;
        let function = tables.function.ok_or("missing Firefox function table")?;
        let names = [
            "name",
            "flags",
            "resource",
            "source",
            "fileName",
            "lineNumber",
        ];
        let function = Table::read(
            &mut function.named(what),
            names,
            MAX_FUNCS,
            "Firefox functions",
        )?;
        let names = ["name", "lib"];
        let resource = tables
            .resource
            .map(|json| Table::read(&mut json.named(what), names, MAX_RESOURCES, RESOURCES))
            .transpose()?;
        let mut stacks = Self::default();
        // no resource table is an empty one.
        if let Some(resource) = resource {
            stacks.read_resources(resource, string_table, libraries)?;
        }
        stacks.read_functions(function, string_table)?;
        stacks.read_frames(frame, idle, libraries, evidence)?;
        stacks.read_rows(stack)?;
        stacks.symbols = vec![None; stacks.functions.len()];
        if !stacks.line.is_empty() {
            stacks.observed = vec![None; stacks.functions.len()];
        }
        if !stacks.line.is_empty() || !stacks.inlined.is_empty() {
            stacks.sites = vec![None; stacks.function.len()];
        }
        stacks.paths = vec![PathId::ROOT; stacks.prefix.len()];
        if !stacks.class.is_empty() {
            stacks.idle = vec![false; stacks.prefix.len()];
        }
        Ok(stacks)
    }

    /// the name of each resource and, where the table has a `lib`
    /// column, its library. Newer files name the library in the frame
    /// table.
    fn read_resources(
        &mut self,
        table: Table<'_, 2>,
        string_table: &StringTable<'_>,
        libraries: &[Cow<'_, str>],
    ) -> Result<(), Flaw> {
        let [name, library] = table.members;
        let name = name.ok_or_else(|| table.at.invalid())?;
        let strings = string_table.strings.len();
        for_each_row(name, table.length, |_, json| {
            let name = row_index(json, strings, BAD_STRING)?;
            let library = None;
            self.resources.push(Resource { name, library });
            Ok(())
        })?;
        let Some(library) = library else {
            return Ok(());
        };
        for_each_row(library, table.length, |i, json| {
            if let Some(library) = non_negative(json)?
                && has_name(libraries, library)
            {
                self.resources[i].library = Index::new(library);
            }
            Ok(())
        })
    }

    /// every index of every row is
    /// checked here, whether a sample reaches the function or not.
    fn read_functions(
        &mut self,
        table: Table<'_, 6>,
        string_table: &StringTable<'_>,
    ) -> Result<(), Flaw> {
        let length = table.length;
        let [name, bits, resource, source, file_name, line] = table.members;
        let name = name.ok_or_else(|| table.at.invalid())?;
        let strings = string_table.strings.len();
        for_each_row(name, length, |_, json| {
            self.functions.push(Function {
                name: row_index(json, strings, BAD_STRING)?,
                resource: None,
                file: None,
                line: 0,
            });
            Ok(())
        })?;
        let bits = read_flags(bits, length)?;
        let functions = &mut self.functions;
        let resources = self.resources.len();
        let mut column =
            |json: Option<Json<'_>>,
             bit: u8,
             set: &mut dyn FnMut(&mut Function, u32) -> Result<(), Flaw>| {
                let Some(json) = json else { return Ok(()) };
                for_each_row(json, length, |row, json| {
                    if let Some(value) = non_negative(json)?
                        && is_present(&bits, row, bit)
                    {
                        set(&mut functions[row], value)?;
                    }
                    Ok(())
                })
            };
        column(resource, HAS_RESOURCE, &mut |function, value| {
            if value as usize >= resources {
                return Err("invalid Firefox resource index".into());
            }
            function.resource = Index::new(value);
            Ok(())
        })?;
        column(source, HAS_FILE, &mut |function, value| {
            let file = string_table.sources.get(value as usize);
            function.file = Index::new(*file.ok_or("invalid Firefox source index")?);
            Ok(())
        })?;
        // the source table comes before the older column.
        column(file_name, HAS_FILE, &mut |function, value| {
            if value as usize >= strings {
                return Err(BAD_STRING.into());
            }
            if function.file.is_none() {
                function.file = Index::new(value);
            }
            Ok(())
        })?;
        column(line, HAS_LINE, &mut |function, value| {
            function.line = value;
            Ok(())
        })
    }

    /// the function of each frame, its library, line and inline
    /// evidence where frames say, and whether its category is the idle
    /// one.
    fn read_frames(
        &mut self,
        table: Table<'_, 6>,
        idle: Option<u32>,
        libraries: &[Cow<'_, str>],
        evidence: bool,
    ) -> Result<(), Flaw> {
        let length = table.length;
        let [function, bits, category, library, line, depth] = table.members;
        let function = function.ok_or_else(|| table.at.invalid())?;
        let functions = self.functions.len();
        for_each_row(function, length, |_, json| {
            let function = row_index(json, functions, "invalid Firefox function index")?;
            self.function.push(function);
            Ok(())
        })?;
        let bits = read_flags(bits, length)?;
        if let Some(library) = library {
            for_each_row(library, length, |row, json| {
                let library = non_negative(json)?.filter(|&library| {
                    is_present(&bits, row, HAS_LIBRARY) && has_name(libraries, library)
                });
                self.library.push(library.and_then(Index::new));
                Ok(())
            })?;
        }
        if evidence {
            self.read_evidence(line, depth, &bits, length);
        }
        // the categories are read only when one of them is idle time.
        if let (Some(idle), Some(category)) = (idle, category) {
            for_each_row(category, length, |row, json| {
                let own = non_negative(json)?.filter(|_| is_present(&bits, row, HAS_CATEGORY));
                self.class.push(match own {
                    None => FrameCategory::Inherit,
                    Some(category) if category == idle => FrameCategory::Idle,
                    Some(_) => FrameCategory::Busy,
                });
                Ok(())
            })?;
        }
        Ok(())
    }

    /// the line of each frame, and whether it is inlined. a file without
    /// them is as good, so it is not refused for what does not fit in
    /// these columns.
    fn read_evidence(
        &mut self,
        line: Option<Json<'_>>,
        depth: Option<Json<'_>>,
        bits: &[u8],
        length: usize,
    ) {
        if let Some(line) = line {
            self.line = spare_column(line, length, &mut self.misfit, |row, line| {
                let line = u32::try_from(line).unwrap_or(0);
                if is_present(bits, row, HAS_FRAME_LINE) {
                    line
                } else {
                    0
                }
            });
        }
        // the functions at one address are its outermost one, of depth 0,
        // and those that were inlined into it. files with flags have a
        // bit in place of the depth.
        if !bits.is_empty() {
            self.inlined = bits.iter().map(|bits| bits & IS_INLINED != 0).collect();
        } else if let Some(depth) = depth {
            self.inlined = spare_column(depth, length, &mut self.misfit, |_, depth| depth > 0);
        }
        // a file that was not symbolicated can have both columns and
        // nothing in them.
        if self.line.iter().all(|&line| line == 0) {
            self.line = Vec::new();
        }
        if !self.inlined.contains(&true) {
            self.inlined = Vec::new();
        }
    }

    /// a parent is an earlier row, so the rows
    /// form a forest and a walk toward the root always ends.
    fn read_rows(&mut self, table: Table<'_, 3>) -> Result<(), Flaw> {
        let [frame, prefix, offset] = table.members;
        let frame = frame.ok_or_else(|| table.at.invalid())?;
        let frames = self.function.len();
        for_each_row(frame, table.length, |_, json| {
            let frame = row_index(json, frames, "invalid Firefox frame index")?;
            self.frame.push(frame);
            Ok(())
        })?;
        match (prefix, offset) {
            (Some(prefix), None) => for_each_row(prefix, table.length, |row, json| {
                self.prefix.push(if json.null()? {
                    None
                } else {
                    Index::new(row_index(json, row, "invalid Firefox stack prefix")?)
                });
                Ok(())
            }),
            (None, Some(offset)) => for_each_row(offset, table.length, |row, json| {
                if json.null()? {
                    return Err(BAD_OFFSET.into());
                }
                let back = integer_up_to(json, u64::from(u32::MAX))?;
                // an offset of 0 is a row without a parent.
                let parent = match usize::try_from(back) {
                    Ok(0) => Some(None),
                    Ok(back) => row
                        .checked_sub(back)
                        .and_then(|row| u32::try_from(row).ok())
                        .map(Index::new),
                    Err(_) => None,
                };
                self.prefix.push(parent.ok_or(BAD_OFFSET)?);
                Ok(())
            }),
            _ => Err("expected Firefox prefix or prefixOffset".into()),
        }
    }

    /// the symbol of the function of a frame,
    /// made when a sample first reaches the function.
    fn symbol(
        &mut self,
        frame: usize,
        names: Names<'_, '_>,
        decoder: &mut Decoder,
    ) -> Result<SymbolId, Flaw> {
        let function = self.function[frame] as usize;
        if let Some(symbol) = self.symbols[function] {
            return Ok(symbol);
        }
        let row = &self.functions[function];
        let name = &*names.strings[row.name as usize];
        // the library, which the resource names in older
        // files and the frame in newer ones, before the resource.
        let resource = row
            .resource
            .and_then(|resource| self.resources.get(resource.get()));
        let library = resource
            .and_then(|resource| resource.library)
            .or_else(|| self.library.get(frame).copied().flatten())
            .and_then(|library| names.libraries.get(library.get()));
        let module = match (library, resource) {
            (Some(library), _) => &**library,
            (None, Some(resource)) => &*names.strings[resource.name as usize],
            (None, None) => "",
        };
        // a line without a file is dropped.
        let (file, line) = match row.file.and_then(|file| names.strings.get(file.get())) {
            Some(file) => (&**file, row.line),
            None => ("", 0),
        };
        decoder.spend_label_work(name.len() + module.len() + file.len())?;
        // a name that is only an address means the file was not
        // symbolicated. judged on the name as written, before it is
        // demangled.
        decoder.unsymbolicated |= name.strip_prefix("0x").is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit())
        });
        let label = decoder.label(name);
        let symbol = SymbolRef::new(&label).module(module).file(file, line);
        let symbol = decoder.builder.symbol(symbol)?;
        self.symbols[function] = Some(symbol);
        Ok(symbol)
    }

    /// a frame as the samples have it: its function, with the line and
    /// the inline evidence of the frame itself. made when a sample first
    /// reaches the frame.
    fn site(
        &mut self,
        frame: usize,
        names: Names<'_, '_>,
        decoder: &mut Decoder,
    ) -> Result<FrameId, Flaw> {
        if let Some(site) = self.sites[frame] {
            return Ok(site);
        }
        let symbol = self.symbol(frame, names, decoder)?;
        let function = self.function[frame] as usize;
        let line = self.line.get(frame).copied().unwrap_or(0);
        let inlined = self.inlined.get(frame).copied().unwrap_or(false);
        // the line is one of the file that the function is in. without
        // that file it is no place.
        let file = self.functions[function]
            .file
            .filter(|_| line != 0)
            .map_or("", |file| &*names.strings[file.get()]);
        if inlined || !file.is_empty() {
            decoder.evidence = Evidence::Found;
        }
        let builder = &mut decoder.builder;
        let site = if file.is_empty() {
            builder.frame_id_with_inline(symbol, "", 0, inlined)?
        } else {
            let site = match self.observed[function] {
                Some(other) => builder.frame_at_line(other, line, inlined)?,
                None => builder.frame_id_with_inline(symbol, file, line, inlined)?,
            };
            self.observed[function] = Some(site);
            site
        };
        self.sites[frame] = Some(site);
        Ok(site)
    }

    /// the call path of a stack row, and whether the row is
    /// idle. Climbs to the nearest row whose path is known and comes
    /// back down, so each row is worked out once and nothing recurses.
    fn path(
        &mut self,
        row: Index,
        names: Names<'_, '_>,
        decoder: &mut Decoder,
    ) -> Result<(PathId, bool), Flaw> {
        let known = |stacks: &Self, row: Index| {
            let idle = stacks.idle.get(row.get()).copied().unwrap_or(false);
            (stacks.paths[row.get()], idle)
        };
        if self.paths[row.get()] != PathId::ROOT {
            return Ok(known(self, row));
        }
        let mut chain = std::mem::take(&mut self.chain);
        let mut above = Some(row);
        while let Some(row) = above.filter(|row| self.paths[row.get()] == PathId::ROOT) {
            chain.push(row);
            above = self.prefix[row.get()];
        }
        let (mut path, mut idle) = match above {
            None => (PathId::ROOT, false),
            Some(above) => known(self, above),
        };
        while let Some(row) = chain.pop() {
            let row = row.get();
            let frame = self.frame[row] as usize;
            path = if self.sites.is_empty() {
                let symbol = self.symbol(frame, names, decoder)?;
                decoder.builder.push(path, symbol)?
            } else {
                let site = self.site(frame, names, decoder)?;
                decoder.builder.push_frame(path, site)?
            };
            // a frame without a category takes its caller's.
            idle = match self.class.get(frame) {
                Some(FrameCategory::Idle) => true,
                Some(FrameCategory::Busy) => false,
                Some(FrameCategory::Inherit) | None => idle,
            };
            self.paths[row] = path;
            if let Some(flag) = self.idle.get_mut(row) {
                *flag = idle;
            }
        }
        // the chain is empty again and keeps its room for the next row.
        self.chain = chain;
        Ok((path, idle))
    }
}

/// a process or thread id as the file writes it.
enum Id<'a> {
    Number(i64),
    Text(Cow<'a, str>),
}

impl<'a> Id<'a> {
    fn read(json: &mut Json<'a>) -> Result<Option<Self>, Flaw> {
        json.about("Firefox thread ID");
        let id = match json.peek()? {
            ValueKind::Null => {
                json.null()?;
                None
            }
            ValueKind::String => Some(Self::Text(json.string()?)),
            _ => Some(Self::Number(json.integer()?)),
        };
        json.about("Firefox thread");
        Ok(id)
    }

    /// the id as a number, when it is an integer that is not negative
    /// or a string of decimal digits. An id like `44.1` has none.
    fn number(&self) -> Option<u64> {
        match self {
            Self::Number(id) => u64::try_from(*id).ok(),
            Self::Text(id) => count(id),
        }
    }
}

const SAMPLES: [&str; 6] = [
    "stack",
    "time",
    "timeDeltas",
    "weight",
    "weightType",
    "threadCPUDelta",
];
const MARKERS: [&str; 6] = ["name", "startTime", "time", "endTime", "phase", "data"];

/// The members of one thread that are read.
#[derive(Default)]
struct Thread<'a> {
    name: Option<Cow<'a, str>>,
    process: Option<Cow<'a, str>>,
    pid: Option<Id<'a>>,
    tid: Option<Id<'a>>,
    samples: Option<Table<'a, 6>>,
    markers: Option<Table<'a, 6>>,
    strings: Option<Json<'a>>,
    sources: Option<Json<'a>>,
    stack: Option<Json<'a>>,
    frame: Option<Json<'a>>,
    function: Option<Json<'a>>,
    resource: Option<Json<'a>>,
    libraries: Option<Json<'a>>,
    /// there are allocation tables, which are not read.
    allocations: bool,
}

impl<'a> Thread<'a> {
    fn read(json: &mut Json<'a>) -> Result<Self, Flaw> {
        json.peek()?;
        let at = json.clone();
        json.object()?;
        json.about("Firefox thread");
        let mut thread = Self::default();
        while let Some(key) = json.key()? {
            match &*key {
                "name" => thread.name = Some(json.string()?),
                "processName" => thread.process = json.nullable(Json::string)?,
                "pid" => thread.pid = Id::read(json)?,
                "tid" => thread.tid = Id::read(json)?,
                "samples" => {
                    let read = |json: &mut _| Table::read(json, SAMPLES, MAX_ROWS, ROWS);
                    thread.samples = json.nullable(read)?;
                }
                "markers" => {
                    let read = |json: &mut _| Table::read(json, MARKERS, MAX_ROWS, ROWS);
                    thread.markers = json.nullable(read)?;
                }
                "stringArray" => thread.strings = json.nullable_raw()?,
                "sources" => thread.sources = json.nullable_raw()?,
                "stackTable" => thread.stack = json.nullable_raw()?,
                "frameTable" => thread.frame = json.nullable_raw()?,
                "funcTable" => thread.function = json.nullable_raw()?,
                "resourceTable" => thread.resource = json.nullable_raw()?,
                "libs" => thread.libraries = json.nullable_raw()?,
                "jsAllocations" | "nativeAllocations" => {
                    thread.allocations |= json.nullable(Json::skip)?.is_some();
                }
                _ => json.skip()?,
            }
        }
        if thread.name.is_none() {
            return Err(at.named("Firefox thread").invalid());
        }
        Ok(thread)
    }

    /// the track name: `PROCESS / NAME [PID:TID]`. The process is left
    /// out when it is empty or is the thread's own name, the ids when
    /// the thread has neither, and an id that is missing is `?`.
    fn title(&self) -> String {
        let name = self.name.as_deref().unwrap_or_default();
        let mut title = String::new();
        if let Some(process) = self.process.as_deref()
            && !process.is_empty()
            && process != name
        {
            title.push_str(process);
            title.push_str(" / ");
        }
        title.push_str(name);
        if self.pid.is_some() || self.tid.is_some() {
            title.push_str(" [");
            for (id, close) in [(&self.pid, ':'), (&self.tid, ']')] {
                // writing to a string cannot fail.
                let _ = match id {
                    None => write!(title, "?"),
                    Some(Id::Number(id)) => write!(title, "{id}"),
                    Some(Id::Text(id)) => write!(title, "{id}"),
                };
                title.push(close);
            }
        }
        title
    }
}

/// what the weight of a sample measures.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WeightType {
    Samples,
    Bytes,
    Tracing,
}

impl WeightType {
    fn read(member: Option<Json<'_>>) -> Result<Self, Flaw> {
        let Some(json) = member else {
            return Ok(Self::Samples);
        };
        match &*json.named("Firefox thread").string()? {
            "samples" => Ok(Self::Samples),
            "bytes" => Ok(Self::Bytes),
            "tracing-ms" => Ok(Self::Tracing),
            _ => Err("unknown Firefox sample weight type".into()),
        }
    }

    fn kind_and_unit(self) -> (Kind, Unit) {
        match self {
            Self::Samples => (Kind::Points, Unit::Samples),
            Self::Bytes => (Kind::Points, Unit::Bytes),
            Self::Tracing => (Kind::Intervals, Unit::Time),
        }
    }

    /// the weight of a row without a weight column. A count
    /// stays a count and a duration is in the unit of sums.
    fn default_amount(self) -> i128 {
        match self {
            Self::Samples | Self::Bytes => 1,
            Self::Tracing => 1_000_000 * FINE_PER_NANO,
        }
    }

    /// the weight in one cell of the weight column: a whole count, or
    /// a duration in the unit of sums. It is read for every row, also
    /// for one that gives no sample, so a bad weight is never hidden.
    fn amount(self, json: &mut Json<'_>) -> Result<i128, Flaw> {
        let whole = "expected whole Firefox sample or byte weight";
        let text = match (json.peek()?, self) {
            (ValueKind::Number, _) => json.number()?,
            (_, Self::Tracing) => return Err(BAD_TIME.into()),
            (_, Self::Samples | Self::Bytes) => return Err(whole.into()),
        };
        // also `-0`, whatever the weight measures.
        if text.starts_with('-') {
            return Err(
                "a Firefox sample weight is negative. Comparison profiles are not supported".into(),
            );
        }
        match self {
            Self::Tracing => fine_from_text(text),
            Self::Samples | Self::Bytes => match count_weight(text) {
                Some(weight) => Ok(i128::from(weight)),
                None => Err(whole.into()),
            },
        }
    }
}

/// one cell of the thread CPU column.
fn cpu_delta(json: &mut Json<'_>, scale: u64, cpu: &mut ThreadCpu) -> Result<Option<u64>, Flaw> {
    if json.null()? {
        cpu.missing += 1;
        return Ok(None);
    }
    let delta = json.unsigned()?.checked_mul(scale).ok_or(CPU_OVERFLOW)?;
    cpu.raw_ns = cpu.raw_ns.checked_add(delta).ok_or(CPU_OVERFLOW)?;
    Ok(Some(delta))
}

/// What all threads share when the file has it once: the strings, the
/// call path tables, the libraries. A file may share its strings and
/// still keep call path tables in each thread.
struct SharedTables<'a> {
    string_table: Option<StringTable<'a>>,
    stacks: Option<Stacks>,
    libraries: Option<Vec<Cow<'a, str>>>,
}

impl<'a> SharedTables<'a> {
    fn read(document: &Document<'a>, meta: &Meta, evidence: bool) -> Result<Self, Flaw> {
        let what = "Firefox shared tables";
        let (mut array, mut sources, mut resource) = (None, None, None);
        let (mut stack, mut frame, mut function) = (None, None, None);
        if let Some(shared) = &document.shared {
            let mut json = shared.clone().named(what);
            json.object()?;
            while let Some(key) = json.key()? {
                let value = json.nullable_raw()?;
                match &*key {
                    "stringArray" => array = value,
                    "sources" => sources = value,
                    "stackTable" => stack = value,
                    "frameTable" => frame = value,
                    "funcTable" => function = value,
                    "resourceTable" => resource = value,
                    _ => {}
                }
            }
        }
        let libraries = document.libs.clone().map(read_libraries).transpose()?;
        // shared sources belong to shared strings.
        let string_table = match array {
            Some(array) => Some(StringTable::read(Some(array), sources, what)?),
            None => None,
        };
        let stacks = match (stack, &string_table) {
            (Some(stack), Some(string_table)) => {
                let tables = PathTables {
                    stack,
                    frame,
                    function,
                    resource,
                    what,
                };
                let libraries = libraries.as_deref().unwrap_or_default();
                Some(Stacks::read(
                    tables,
                    string_table,
                    libraries,
                    meta.idle,
                    evidence,
                )?)
            }
            // no real layout has shared call path tables and strings
            // in each thread.
            (Some(_), None) => {
                return Err(
                    "Firefox shared call path tables need shared.stringArray for their names"
                        .into(),
                );
            }
            (None, _) => None,
        };
        Ok(Self {
            string_table,
            stacks,
            libraries,
        })
    }
}

/// An interval that a marker gives, or the two halves of one.
struct Interval {
    start: u64,
    end: u64,
    name: SymbolId,
    /// the rows it starts and ends on. They order intervals of one range,
    /// and marks of one time.
    rows: [u32; 2],
    label: Option<LabelId>,
}

/// A mark that waits for what comes of the intervals around it.
struct HeldMark {
    at: u64,
    row: u32,
    label: SymbolId,
}

/// What the marker table of a thread gives.
#[derive(Default)]
struct Markers {
    /// all starts, ends and instants. An interval has two.
    endpoints: usize,
    intervals: Vec<Interval>,
    /// the marks from the first row on that is no instant. What a start or
    /// an interval gives is known later, and marks of one time are in the
    /// order of the file.
    held: Vec<HeldMark>,
}

/// The intervals of one thread, and what their tracks need to know of it.
struct Timeline {
    /// the track of the thread itself.
    track: TrackId,
    /// that track holds no sample and no mark so far.
    bare: bool,
    title: String,
    process: String,
    number: u32,
    pid: Option<u64>,
    tid: Option<u64>,
    intervals: Vec<Interval>,
    held: Vec<HeldMark>,
}

/// What is made of the intervals of markers. A file is not refused for
/// them: when they exceed a limit it is read again with less.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spans {
    Labelled,
    Unlabelled,
    /// none. An interval is a mark at each end.
    Marks,
}

/// What is made of the lines and the inline evidence of frames. They too
/// are left out when they exceed a limit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Evidence {
    LeftOut,
    Wanted,
    /// a sample reached a frame that has some.
    Found,
}

/// How a thread ranks when the reader names no track: whether the file
/// selects it, its samples, and the endpoints of its markers.
type Rank = (bool, usize, usize);

/// One pass over the threads: the profile being built and what the
/// notes will say.
struct Decoder {
    builder: Builder,
    /// the file time that is tick 0 of the builder.
    base: i64,
    /// the earliest file time seen. below `base` it could not be placed.
    lowest: i64,
    /// declared sample and marker rows of all threads.
    row_budget: Budget,
    spans: Spans,
    evidence: Evidence,
    /// frame tables in which some of it does not fit.
    misfit_frames: u64,
    /// how many spans there are to place.
    intervals: usize,
    /// bytes of the labels of spans, each text once.
    label_budget: Budget,
    unlabelled: u64,
    /// threads whose payloads do not fit their markers.
    misfits: u64,
    /// the threads that have intervals, in file order.
    timelines: Vec<Timeline>,
    /// the tracks that the builder was asked for.
    tracks: usize,
    /// the first thread of the highest rank, by its own track.
    shown: Option<(Rank, TrackId)>,
    /// bytes of label text that may still be worked on.
    work: usize,
    stackless: u64,
    weightless: u64,
    rounded: u64,
    /// samples whose category is known, and the idle ones.
    classified: u64,
    idle: u64,
    unsymbolicated: bool,
    /// thread CPU deltas were left out for their unit.
    unscaled: bool,
    /// the file has counters or allocation tables, which are not read.
    unread: bool,
}

impl Decoder {
    fn new(
        document: &Document<'_>,
        meta: &Meta,
        limits: Limits,
        base: i64,
        spans: Spans,
        evidence: Evidence,
    ) -> Self {
        let mut builder = Builder::with_limits(FORMAT, limits);
        builder.clock_base(base.into());
        Self {
            builder,
            base,
            lowest: base,
            row_budget: Budget::new(MAX_ROWS, ROWS),
            spans,
            evidence,
            misfit_frames: 0,
            intervals: 0,
            label_budget: Budget::new(MAX_SPAN_LABELS, "bytes of Firefox payload names"),
            unlabelled: 0,
            misfits: 0,
            timelines: Vec::new(),
            tracks: 0,
            shown: None,
            work: MAX_LABEL_WORK,
            stackless: 0,
            weightless: 0,
            rounded: 0,
            classified: 0,
            idle: 0,
            unsymbolicated: meta.unsymbolicated,
            unscaled: false,
            unread: document.counters,
        }
    }

    fn run(&mut self, document: &Document<'_>, meta: &Meta) -> Result<(), Flaw> {
        let evidence = self.evidence != Evidence::LeftOut;
        let mut shared = SharedTables::read(document, meta, evidence)?;
        self.misfit_frames += u64::from(shared.stacks.as_ref().is_some_and(|s| s.misfit));
        let mut json = document.threads.clone().named("Firefox threads");
        let mut place = 0u64;
        json.array()?;
        while json.element()? {
            let thread = Thread::read(&mut json)?;
            json.about("Firefox threads");
            let (track, samples, endpoints) = self.thread(thread, &mut shared, meta)?;
            // the first thread that the file selects is the preferred
            // track.
            let selected = meta.preferred == Some(place);
            if selected {
                self.builder.prefer(track);
            }
            let rank = (selected, samples, endpoints);
            if samples + endpoints > 0 && self.shown.is_none_or(|(best, _)| rank > best) {
                self.shown = Some((rank, track));
            }
            place += 1;
        }
        Ok(())
    }

    /// where a file time lies on the builder's clock. Not at
    /// all when it is before tick 0; the lowest such time is kept.
    fn tick(&mut self, nanos: i64) -> Option<u64> {
        if nanos < self.base {
            self.lowest = self.lowest.min(nanos);
            return None;
        }
        Some(nanos.abs_diff(self.base))
    }

    /// a small file can name one long string many times.
    fn spend_label_work(&mut self, bytes: usize) -> Result<(), Flaw> {
        self.work = self
            .work
            .checked_sub(bytes)
            .ok_or("Firefox labels expand to more than 256 MiB of text")?;
        Ok(())
    }

    /// a name as it is interned.
    fn label<'n>(&self, name: &'n str) -> Cow<'n, str> {
        if name.trim().is_empty() {
            UNNAMED.into()
        } else if name.len() > self.builder.limits().label_bytes {
            // the model refuses it. megabytes are not
            // demangled first.
            name.into()
        } else {
            demangle(name)
        }
    }

    /// one thread becomes one track. Gives the track, its samples and
    /// the endpoints of its markers, of which two may be an interval.
    fn thread<'a>(
        &mut self,
        thread: Thread<'a>,
        shared: &mut SharedTables<'a>,
        meta: &Meta,
    ) -> Result<(TrackId, usize, usize), Flaw> {
        // on the declared lengths, before a column is read.
        // each length is at most the limit, so the sum cannot wrap.
        let rows = thread.samples.as_ref().map_or(0, |table| table.length)
            + thread.markers.as_ref().map_or(0, |table| table.length);
        self.row_budget.take(rows)?;
        self.unread |= thread.allocations;
        let weight_type = thread
            .samples
            .as_ref()
            .and_then(|table| table.members[4].clone());
        let weight_type = WeightType::read(weight_type)?;
        let (kind, unit) = weight_type.kind_and_unit();
        let title = thread.title();
        // the ids are in the name as the file writes them. the track
        // has them as numbers too, when they are numbers.
        let pid = thread.pid.as_ref().and_then(Id::number);
        let tid = thread.tid.as_ref().and_then(Id::number);
        let process = thread.process.as_deref().unwrap_or_default();
        // the ids can be missing, be shared or be no integers. the spans
        // of the thread are still its own.
        let number = u32::try_from(self.tracks).expect("the track limit fits u32");
        let spec = TrackSpec::new(&title, kind, unit)
            .thread(pid, tid)
            .thread_number(number)
            .process(process);
        let track = self.builder.track(spec)?;
        self.tracks += 1;
        let what = "Firefox thread tables";
        // the thread's own strings where none are shared.
        let mut own_strings = None;
        let string_table = match &mut shared.string_table {
            Some(string_table) => string_table,
            None => own_strings.insert(StringTable::read(thread.strings, thread.sources, what)?),
        };
        // and its own libraries where the top level lists none.
        let own_libraries;
        let libraries = if let Some(libraries) = &shared.libraries {
            libraries
        } else {
            own_libraries = thread.libraries.map(read_libraries).transpose()?;
            own_libraries.as_deref().unwrap_or_default()
        };
        // shared call path tables are for every thread, and a thread's
        // own are then not read. a thread without any has no call paths.
        let evidence = self.evidence != Evidence::LeftOut;
        let mut own_stacks = None;
        let stacks = match (&mut shared.stacks, thread.stack) {
            (Some(stacks), _) => Some(stacks),
            (None, Some(stack)) => {
                let tables = PathTables {
                    stack,
                    frame: thread.frame,
                    function: thread.function,
                    resource: thread.resource,
                    what,
                };
                let stacks = Stacks::read(tables, string_table, libraries, meta.idle, evidence)?;
                self.misfit_frames += u64::from(stacks.misfit);
                Some(own_stacks.insert(stacks))
            }
            (None, None) => None,
        };
        let mut samples = 0;
        if let Some(table) = thread.samples {
            let strings = &string_table.strings;
            let names = Names { strings, libraries };
            samples = self.samples(table, track, weight_type, stacks, names, meta.scale)?;
        }
        let mut endpoints = 0;
        if let Some(table) = thread.markers {
            let markers = self.markers(table, track, string_table)?;
            let Markers {
                intervals, held, ..
            } = markers;
            endpoints = markers.endpoints;
            if intervals.is_empty() {
                self.release(track, held)?;
            } else {
                self.timelines.push(Timeline {
                    track,
                    bare: samples == 0 && endpoints == 2 * intervals.len(),
                    process: process.to_owned(),
                    title,
                    number,
                    pid,
                    tid,
                    intervals,
                    held,
                });
            }
        }
        Ok((track, samples, endpoints))
    }

    /// the columns side by side, a row at a time. Gives how many samples
    /// the track got.
    fn samples(
        &mut self,
        table: Table<'_, 6>,
        track: TrackId,
        weight_type: WeightType,
        mut stacks: Option<&mut Stacks>,
        names: Names<'_, '_>,
        scale: Option<u64>,
    ) -> Result<usize, Flaw> {
        let length = table.length;
        let [stack, time, deltas, weight, _, cpu] = table.members;
        let mut stack = Column::open(stack.ok_or_else(|| table.at.invalid())?)?;
        // times are absolute in `time` or steps in `timeDeltas`. a
        // table has one of the two.
        let (mut time, relative) = match (time, deltas) {
            (Some(time), None) => (Column::open(time)?, false),
            (None, Some(deltas)) => (Column::open(deltas)?, true),
            _ => return Err("expected Firefox time or timeDeltas".into()),
        };
        let mut weight = weight.map(Column::open).transpose()?;
        let mut cpu = match (cpu, scale) {
            (Some(cpu), Some(scale)) => Some((Column::open(cpu)?, scale)),
            // time is not invented from an unknown unit.
            (Some(_), None) => {
                self.unscaled |= length > 0;
                None
            }
            (None, _) => None,
        };
        let mut used = ThreadCpu::default();
        let rows = stacks.as_ref().map_or(0, |stacks| stacks.prefix.len());
        let mut now = 0i128;
        let mut given = 0;
        for row in 0..length {
            // a row of the stack table in use, or `null` for a sample
            // without a stack.
            let json = stack.next()?;
            let node = if json.null()? {
                None
            } else {
                Index::new(row_index(json, rows, "invalid Firefox sample stack")?)
            };
            // milliseconds on the file's clock. a delta is added to
            // the time of the row before, from 0, and may be negative.
            let step = read_fine(time.next()?)?;
            now = if relative {
                now.checked_add(step).ok_or(BAD_TIME)?
            } else {
                step
            };
            let start = fine_to_nanos(now)?;
            let amount = match &mut weight {
                Some(weight) => weight_type.amount(weight.next()?)?,
                None => weight_type.default_amount(),
            };
            let delta = match &mut cpu {
                Some((cpu, scale)) => cpu_delta(cpu.next()?, *scale, &mut used)?,
                None => None,
            };
            // the end is rounded from the exact sum.
            let end = match weight_type {
                WeightType::Tracing => fine_to_nanos(now.checked_add(amount).ok_or(BAD_TIME)?)?,
                WeightType::Samples | WeightType::Bytes => start,
            };
            let kept = match weight_type {
                WeightType::Tracing => end > start,
                WeightType::Samples | WeightType::Bytes => amount > 0,
            };
            let (Some(stacks), Some(node), true) = (stacks.as_deref_mut(), node, kept) else {
                self.count_dropped(node.is_some(), amount, start, end);
                continue;
            };
            let (path, idle) = stacks.path(node, names, self)?;
            let Some(at) = self.tick(start) else { continue };
            match weight_type {
                WeightType::Tracing => {
                    let to = at.saturating_add(start.abs_diff(end));
                    self.builder.interval(track, at..to, path)?;
                }
                WeightType::Samples | WeightType::Bytes => {
                    let weight = u64::try_from(amount).unwrap_or(u64::MAX);
                    self.builder.point(track, at, weight, path)?;
                }
            }
            given += 1;
            // the first row has no sample before it.
            if cpu.is_some() {
                used.deltas_ns.push(delta.filter(|_| row > 0));
            }
            if !stacks.class.is_empty() {
                self.classified += 1;
                self.idle += u64::from(idle);
            }
        }
        stack.close()?;
        time.close()?;
        if let Some(weight) = weight {
            weight.close()?;
        }
        if let Some((cpu, _)) = cpu {
            cpu.close()?;
            // a thread without sample rows must not look measured.
            // one with rows has the column even when none gave a sample.
            if length > 0 {
                self.builder.thread_cpu(track, used)?;
            }
        }
        Ok(given)
    }

    /// a row that gives no sample is counted
    /// and still extends the clock.
    fn count_dropped(&mut self, has_stack: bool, amount: i128, start: i64, end: i64) {
        if !has_stack {
            self.stackless += 1;
        } else if amount == 0 {
            self.weightless += 1;
        } else {
            self.rounded += 1;
        }
        if let Some(tick) = self.tick(start) {
            self.builder.clock(tick);
        }
        if end > start
            && let Some(tick) = self.tick(end - 1)
        {
            self.builder.clock(tick);
        }
    }

    /// markers become marks and intervals, never samples. An instant is
    /// a mark, and so is a start or an end that has no other half: its
    /// label ends in ` (start)` or ` (end)`. An interval that takes no
    /// time is two such marks.
    fn markers<'a>(
        &mut self,
        table: Table<'a, 6>,
        track: TrackId,
        string_table: &mut StringTable<'a>,
    ) -> Result<Markers, Flaw> {
        let length = table.length;
        let Some((mut rows, data)) = MarkerRows::open(table)? else {
            return Ok(Markers::default());
        };
        let wanted = data.filter(|_| self.spans == Spans::Labelled);
        let mut payloads = Payloads::open(wanted);
        let strings = string_table.strings.len();
        let mut given = Markers::default();
        let mut hold = false;
        // the starts of each name that wait for their end, and their rows.
        let mut open: HashMap<u32, Vec<(u32, u64, Option<Payload<'a>>)>> = HashMap::new();
        for row in 0..length {
            let MarkerRow {
                phase,
                name,
                from,
                to,
            } = rows.next(strings)?;
            let payload = payloads.next(strings, phase != MarkerPhase::Instant)?;
            given.endpoints += usize::from(from.is_some()) + usize::from(to.is_some());
            // what lies before tick 0 makes the file be read again, and
            // nothing of this time is used then.
            let Some(at) = from.or(to).and_then(|at| self.tick(at)) else {
                continue;
            };
            if self.spans == Spans::Marks {
                self.endpoints(track, string_table, name, phase, [from, to])?;
                continue;
            }
            hold |= phase != MarkerPhase::Instant;
            let row = u32::try_from(row).expect("MAX_ROWS fits u32");
            let first = match phase {
                MarkerPhase::Instant => {
                    let label = self.mark_label(string_table, name, Suffix::Plain)?;
                    if hold {
                        given.held.push(HeldMark { at, row, label });
                    } else {
                        self.builder.mark(track, at, label)?;
                    }
                    continue;
                }
                MarkerPhase::IntervalStart => {
                    open.entry(name).or_default().push((row, at, payload));
                    continue;
                }
                MarkerPhase::Interval => Some((row, at, None)),
                // an end closes the last open start of its name. so does
                // the Firefox Profiler.
                MarkerPhase::IntervalEnd => open.get_mut(&name).and_then(Vec::pop),
            };
            let Some(end) = to.and_then(|to| self.tick(to)) else {
                continue;
            };
            if let Some((first_row, start, said)) = first {
                if start < end {
                    self.intervals += 1;
                    let name = self.mark_label(string_table, name, Suffix::Plain)?;
                    // what the end says stands over what the start says, as
                    // in the Firefox Profiler.
                    let label = match payload.or(said) {
                        Some(payload) => self.span_label(string_table, payload)?,
                        None => None,
                    };
                    given.intervals.push(Interval {
                        start,
                        end,
                        name,
                        rows: [first_row, row],
                        label,
                    });
                    continue;
                }
                let label = self.mark_label(string_table, name, Suffix::Start)?;
                let (at, row) = (start, first_row);
                given.held.push(HeldMark { at, row, label });
            }
            let label = self.mark_label(string_table, name, Suffix::End)?;
            given.held.push(HeldMark {
                at: end,
                row,
                label,
            });
        }
        // a start without an end is no interval: when it ended is not
        // known. by row, so that every run numbers their labels alike.
        let mut unended: Vec<_> = open
            .into_iter()
            .flat_map(|(name, starts)| starts.into_iter().map(move |(row, at, _)| (row, at, name)))
            .collect();
        unended.sort_unstable();
        for (row, at, name) in unended {
            let label = self.mark_label(string_table, name, Suffix::Start)?;
            given.held.push(HeldMark { at, row, label });
        }
        rows.close()?;
        if !payloads.fits()? {
            self.misfits += 1;
            for interval in &mut given.intervals {
                interval.label = None;
            }
        }
        Ok(given)
    }

    /// one row as marks alone.
    fn endpoints(
        &mut self,
        track: TrackId,
        string_table: &mut StringTable<'_>,
        name: u32,
        phase: MarkerPhase,
        [from, to]: [Option<i64>; 2],
    ) -> Result<(), Flaw> {
        let first = match phase {
            MarkerPhase::Instant => Suffix::Plain,
            _ => Suffix::Start,
        };
        for (at, suffix) in [(from, first), (to, Suffix::End)] {
            if let Some(at) = at.and_then(|at| self.tick(at)) {
                let label = self.mark_label(string_table, name, suffix)?;
                self.builder.mark(track, at, label)?;
            }
        }
        Ok(())
    }

    /// what the payload of a marker says, as the label of its span.
    fn span_label(
        &mut self,
        string_table: &mut StringTable<'_>,
        payload: Payload<'_>,
    ) -> Result<Option<LabelId>, Flaw> {
        let label = match payload {
            Payload::Text(text) => self.keep_label(&text)?,
            Payload::Place(at) => {
                if let Some(&label) = string_table.labels.get(&at) {
                    label
                } else {
                    let label = self.keep_label(&string_table.strings[at as usize])?;
                    string_table.labels.insert(at, label);
                    label
                }
            }
        };
        self.unlabelled += u64::from(label.is_none());
        Ok(label)
    }

    /// a text as a label, or none when it is too long or there are too many.
    fn keep_label(&mut self, text: &str) -> Result<Option<LabelId>, Flaw> {
        if text.len() > MAX_SPAN_LABEL {
            return Ok(None);
        }
        if let Some(label) = self.builder.label_id(text) {
            return Ok(Some(label));
        }
        if self.label_budget.take(text.len()).is_err() {
            return Ok(None);
        }
        Ok(Some(self.builder.label(text)?))
    }

    /// the marks that were held, in the order of the file. The model keeps
    /// that order among marks of one time.
    fn release(&mut self, track: TrackId, mut held: Vec<HeldMark>) -> Result<(), Flaw> {
        // the start and the end of one row stay in that order.
        held.sort_by_key(|mark| mark.row);
        for mark in held {
            self.builder.mark(track, mark.at, mark.label)?;
        }
        Ok(())
    }

    /// the intervals of every thread become spans, on tracks after those
    /// of the threads. Those keep their numbers, except after a thread that
    /// has nothing else: its own track is empty and goes away. An interval that
    /// finds no place stays two marks on the track of its thread. Gives
    /// how many are spans, how many of those are not on the first track
    /// of their thread, and how many found no place.
    fn place_intervals(&mut self) -> Result<[u64; 3], Flaw> {
        let (mut placed, mut crossing, mut left) = (0, 0, 0);
        let Limits { tracks, depth, .. } = *self.builder.limits();
        let mut shown = self.shown.map(|(_, track)| track);
        // the labels of the two marks of a name.
        let mut ends: HashMap<SymbolId, [SymbolId; 2]> = HashMap::new();
        for mut thread in std::mem::take(&mut self.timelines) {
            // the outer of two that start together first, and of two with
            // one range the one that the file starts first.
            thread.intervals.sort_unstable_by_key(|interval| {
                (interval.start, Reverse(interval.end), interval.rows[0])
            });
            let room = tracks.saturating_sub(self.tracks).min(MAX_LANES);
            let mut lanes = Lanes::new(room, depth.into());
            let mut on: Vec<TrackId> = Vec::new();
            for interval in &thread.intervals {
                let range = interval.start..interval.end;
                let Some(lane) = lanes.place(&range) else {
                    left += 1;
                    let labels = match ends.get(&interval.name) {
                        Some(&labels) => labels,
                        None => *ends
                            .entry(interval.name)
                            .or_insert(self.end_labels(interval.name)?),
                    };
                    for ((at, row), label) in [range.start, range.end]
                        .into_iter()
                        .zip(interval.rows)
                        .zip(labels)
                    {
                        thread.held.push(HeldMark { at, row, label });
                    }
                    thread.bare = false;
                    continue;
                };
                if lane == on.len() {
                    let mut name = match lane {
                        0 => "markers \u{b7} ".to_owned(),
                        _ => format!("markers {} \u{b7} ", lane + 1),
                    };
                    // the event keeps the spans apart from stacks that are
                    // intervals too: both added up are no time at all.
                    let event = "markers";
                    // the name of the thread fits the limit on one name, and
                    // with more before it may not.
                    let other = name.len() + event.len() + thread.process.len();
                    let fits = self.builder.limits().label_bytes.saturating_sub(other);
                    name += &thread.title[..thread.title.floor_char_boundary(fits)];
                    let spec = TrackSpec::new(&name, Kind::Intervals, Unit::Time)
                        .event(event)
                        .thread(thread.pid, thread.tid)
                        .thread_number(thread.number)
                        .process(&thread.process);
                    on.push(self.builder.track(spec)?);
                    self.tracks += 1;
                }
                placed += 1;
                crossing += u64::from(lane != 0);
                let Interval { name, label, .. } = *interval;
                self.builder.labelled_span(on[lane], range, name, label)?;
            }
            self.release(thread.track, thread.held)?;
            // the track of a thread that has nothing but spans goes away.
            if thread.bare && shown == Some(thread.track) {
                shown = on.first().copied();
            }
        }
        // spans give samples too, and must not make their track the one
        // that is shown.
        if let Some(track) = shown
            && placed > 0
        {
            self.builder.prefer(track);
        }
        Ok([placed, crossing, left])
    }

    /// the labels of the marks at the two ends of an interval.
    fn end_labels(&mut self, name: SymbolId) -> Result<[SymbolId; 2], Flaw> {
        let name = self.builder.symbol_name(name).unwrap_or_default();
        let labels = [Suffix::Start, Suffix::End].map(|end| format!("{name}{}", end.text()));
        let [start, end] = labels.each_ref().map(|label| SymbolRef::new(label));
        Ok([self.builder.symbol(start)?, self.builder.symbol(end)?])
    }

    /// the label of a marker name, made once.
    fn mark_label(
        &mut self,
        string_table: &mut StringTable<'_>,
        name: u32,
        suffix: Suffix,
    ) -> Result<SymbolId, Flaw> {
        if let Some(&label) = string_table.marks.get(&(name, suffix)) {
            return Ok(label);
        }
        let raw = &*string_table.strings[name as usize];
        let end = suffix.text();
        // a name alone is worked on once for each time the file writes it,
        // which the size of the file bounds. an interval takes that beside
        // the names of its two ends, and is not refused for it.
        if !end.is_empty() {
            self.spend_label_work(raw.len() + end.len())?;
        }
        let mut label = self.label(raw);
        if !end.is_empty() {
            label.to_mut().push_str(end);
        }
        let label = self.builder.symbol(SymbolRef::new(&label))?;
        string_table.marks.insert((name, suffix), label);
        Ok(label)
    }

    /// what became of the intervals of markers, as
    /// [`Decoder::place_intervals`] counts them.
    fn span_notes(
        &self,
        [placed, crossing, left]: [u64; 3],
        over: Option<(Limit, u64)>,
    ) -> Vec<String> {
        let mut notes = Vec::new();
        let mut note = |when: bool, text: String| {
            if when {
                notes.push(text);
            }
        };
        note(
            placed > 0,
            format!(
                "Interval markers appear as spans on the tracks named markers \
                 ({placed} intervals)."
            ),
        );
        note(
            crossing > 0,
            format!(
                "Interval markers that cross another on their thread are on a track of \
                 their own ({crossing})."
            ),
        );
        note(
            left > 0,
            format!(
                "Interval markers for which their thread has no track left stay marks at \
                 their start and end ({left})."
            ),
        );
        if let Some((limit, max)) = over {
            note(
                self.spans == Spans::Unlabelled,
                format!(
                    "Names in the payloads of markers are left out. With them the recording \
                     exceeds {max} {limit}."
                ),
            );
            note(
                self.spans == Spans::Marks,
                format!(
                    "Interval markers stay marks at their start and end. As spans they \
                     exceed {max} {limit}."
                ),
            );
        }
        let n = self.misfits;
        note(
            n > 0,
            format!(
                "The payloads of markers are not read where their column does not fit the \
                 table ({n})."
            ),
        );
        let n = self.unlabelled;
        note(
            n > 0,
            format!(
                "Names in the payloads of markers that are too long or too many are left \
                 out ({n})."
            ),
        );
        notes
    }

    /// The notes, in a fixed order, and the finished profile.
    /// `over` is the limit that the file exceeded when more was made of its
    /// intervals.
    fn finish(
        mut self,
        meta: &Meta,
        over: Option<(Limit, u64)>,
        over_lines: Option<(Limit, u64)>,
    ) -> Result<Profile, Flaw> {
        let placed = self.place_intervals()?;
        let about_spans = self.span_notes(placed, over);
        let mut note = |when: bool, text: String| {
            if when {
                self.builder.note(text);
            }
        };
        let n = self.stackless;
        note(n > 0, format!("Skipped samples without a stack ({n})"));
        note(
            self.unsymbolicated,
            "Some frames may be unsymbolicated. Only embedded names are available.".into(),
        );
        let n = self.rounded;
        note(
            n > 0,
            format!("Tracing intervals rounded to zero nanoseconds ({n})"),
        );
        note(
            self.unscaled,
            "Skipped thread CPU deltas without nanosecond or microsecond units.".into(),
        );
        let n = self.weightless;
        note(n > 0, format!("Skipped samples with zero weight ({n})"));
        // in tenths of a percent, without floating point.
        let (idle, all) = (self.idle, self.classified);
        let share = idle * 1000 / all.max(1);
        note(
            idle > 0,
            format!(
                "Samples in the Idle category count like any other ({idle} of {all} samples \
                 with a category, {}.{}%).",
                share / 10,
                share % 10
            ),
        );
        note(
            self.unread,
            "Counters and allocation tables are not read.".into(),
        );
        for text in about_spans {
            note(true, text);
        }
        if let Some((limit, max)) = over_lines {
            note(
                true,
                format!(
                    "Source lines and inline evidence of frames are left out. With them the \
                     recording exceeds {max} {limit}."
                ),
            );
        }
        let n = self.misfit_frames;
        note(
            n > 0,
            format!(
                "Source lines or inline evidence of frames are unknown where a column does \
                 not fit its table or a value is no 32-bit integer (frame tables: {n})."
            ),
        );
        let version = meta.version;
        note(
            version > NEWEST,
            format!(
                "The profile's format version ({version}) is newer than the newest that this \
                 reader knows ({NEWEST}). Its layout was taken from the members it has."
            ),
        );
        // ranges count from tick 0, so the note says where that is on the
        // file's clock.
        let base = self.base;
        note(
            base < 0,
            format!(
                "The file's clock starts below zero. Tick 0 of the profile is {base} ns on \
                 that clock."
            ),
        );
        Ok(self.builder.finish()?)
    }
}

pub(crate) fn read(json: Json<'_>, limits: Limits) -> Result<Profile, Flaw> {
    let document = Document::find(json)?;
    let meta = Meta::read(document.meta.clone())?;
    let (mut base, mut spans, mut over) = (0, Spans::Labelled, None);
    let mut over_lines = None;
    // each turn starts from an earlier time or makes less of the frames
    // or the intervals, and lets go of the turn before. there are at most
    // seven: with and without the lines for each of the three that can be
    // made of the intervals, and one to find the earliest time.
    loop {
        let evidence = match over_lines {
            None => Evidence::Wanted,
            Some(_) => Evidence::LeftOut,
        };
        let mut decoder = Decoder::new(&document, &meta, limits, base, spans, evidence);
        let read = decoder.run(&document, &meta);
        // the builder counts ticks from zero up, and a file may
        // hold times below its own zero. such a file is read once to find
        // its earliest time and once more from there.
        if read.is_ok() && decoder.lowest < base {
            base = decoder.lowest;
            continue;
        }
        let (intervals, labels) = (decoder.intervals > 0, decoder.label_budget.taken() > 0);
        let evident = decoder.evidence == Evidence::Found;
        match read.and_then(|()| decoder.finish(&meta, over, over_lines)) {
            // one function at many lines takes as many frames, and its
            // callees as many paths. those go first, so that the spans are
            // what they are in a file without lines.
            Err(Flaw::Build(
                BuildError::Limit {
                    limit: limit @ (Limit::Symbols | Limit::Paths | Limit::TextBytes),
                    max,
                },
                _,
            )) if evident => over_lines = Some((limit, max)),
            Err(Flaw::Build(BuildError::Limit { limit, max }, _)) if intervals => {
                // labels take room among the names and nowhere else.
                spans = if labels && limit == Limit::TextBytes {
                    Spans::Unlabelled
                } else {
                    Spans::Marks
                };
                over = Some((limit, max));
                // the intervals are too much without the lines too. these
                // may fit now.
                over_lines = None;
            }
            done => return done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(text: &str) -> Option<i64> {
        read_fine(&mut Json::new(text)).and_then(fine_to_nanos).ok()
    }

    #[test]
    fn a_count_is_whole_in_any_spelling_and_in_bounded_time() {
        for (text, expected) in [
            ("0", Some(0)),
            ("0.000", Some(0)),
            ("0e-99999999999999999999", Some(0)),
            ("0.0e99999999999999999999", Some(0)),
            ("7", Some(7)),
            ("1024.0", Some(1024)),
            ("2e3", Some(2000)),
            ("1.5e1", Some(15)),
            ("0.5e1", Some(5)),
            ("5000e-3", Some(5)),
            ("18446744073709551615", Some(u64::MAX)),
            ("18446744073709551616", None),
            ("1.25", None),
            ("0.5", None),
            ("0.4", None),
            ("1e-200", None),
            ("1e-99999999999999999999", None),
            ("1e200", None),
        ] {
            assert_eq!(count_weight(text), expected, "{text}");
        }
    }

    #[test]
    fn a_time_is_exact_until_it_is_rounded_half_away_from_zero() {
        for (text, expected) in [
            ("4.123456", Some(4_123_456)),
            ("-1", Some(-1_000_000)),
            ("4e-7", Some(0)),
            ("5e-7", Some(1)),
            ("-5e-7", Some(-1)),
            ("-4.9e-7", Some(0)),
            ("0.000001499999999", Some(1)),
            // rounded at 15 places first, and then to a tick.
            ("0.0000014999999999", Some(2)),
            ("1700000000123.456789", Some(1_700_000_000_123_456_789)),
            ("9223372036854.775807", Some(i64::MAX)),
            ("9223372036854.7758074", Some(i64::MAX)),
            ("9223372036854.7758075", None),
            ("-9223372036854.775808", Some(i64::MIN)),
            ("-9223372036854.7758085", None),
            ("1e25", None),
            ("null", None),
            ("\"1\"", None),
        ] {
            assert_eq!(time(text), expected, "{text}");
        }
        // sums are made before rounding: 0.4 ns three times is 1.2 ns.
        let step = read_fine(&mut Json::new("4e-7")).unwrap();
        let sums = [step, 2 * step, 3 * step].map(|sum| fine_to_nanos(sum).ok());
        assert_eq!(sums, [Some(0), Some(1), Some(1)]);
    }
}
