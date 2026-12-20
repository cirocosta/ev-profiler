//! Processed profiles of the Firefox Profiler and of Samply. Rules are
//! FIREFOX-n in docs/spec/import-firefox.md.
//!
//! The document is walked once to its end to find the members that
//! matter, which are set aside (JSON-15, JSON-17). The call path tables
//! become compact vectors, because samples point into them at random.
//! The columns of samples and markers are read side by side, a row at a
//! time, and are never stored.

use crate::demangle::demangle;
use crate::error::Flaw;
use crate::index::Index;
use crate::json::{self, Json, ValueKind};
use crate::text::count;
use ev_profile::{
    Builder, Kind, Limits, PathId, Profile, SymbolId, SymbolRef, ThreadCpu, TrackId, TrackSpec,
    Unit,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;

pub(crate) const FORMAT: &str = "firefox";

// FIREFOX-58
const MAX_ROWS: usize = 4_000_000;
const MAX_STRINGS: usize = 2_000_000;
const MAX_STACKS: usize = 2_000_000;
const MAX_FUNCS: usize = 500_000;
const MAX_RESOURCES: usize = 500_000;
const MAX_LABEL_WORK: usize = 256 * 1024 * 1024;

/// FIREFOX-62: the newest version in the format's changelog when this
/// reader was written. Versions 76 to 79 changed nothing that is read.
const NEWEST: u32 = 79;

/// FIREFOX-18
const UNNAMED: &str = "(unnamed)";

// FIREFOX-17: bits of `funcTable.flags`.
const HAS_RESOURCE: u8 = 4;
const HAS_FILE: u8 = 8;
const HAS_LINE: u8 = 16;

// FIREFOX-64, FIREFOX-70: bits of `frameTable.flags`.
const HAS_LIBRARY: u8 = 2;
const HAS_CATEGORY: u8 = 4;

/// FIREFOX-70: what a frame says about the category of its stack.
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

/// FIREFOX-78: a limit of this decoder, with its value.
fn over(max: usize, what: &str) -> Flaw {
    format!("more than {max} {what}").into()
}

/// JSON-6: an optional member that is `null` is absent.
fn optional<'a, T>(
    json: &mut Json<'a>,
    read: impl FnOnce(&mut Json<'a>) -> Result<T, Flaw>,
) -> Result<Option<T>, Flaw> {
    if json.null()? {
        Ok(None)
    } else {
        read(json).map(Some)
    }
}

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

/// FIREFOX-16: a signed 32-bit integer or `null`. `null` and negative
/// numbers both mean none.
fn non_negative(json: &mut Json<'_>) -> Result<Option<u32>, Flaw> {
    if json.null()? {
        return Ok(None);
    }
    let at = json.offset();
    let value = i32::try_from(json.integer()?).map_err(|_| json.invalid_at(at))?;
    Ok(u32::try_from(value).ok())
}

/// FIREFOX-35: sums are made in units of 1e-15 ms. This many of them are
/// one nanosecond.
const FINE_PER_NANO: i128 = 1_000_000_000;

/// FIREFOX-35: the text of a number of milliseconds, exact to the unit
/// of sums.
fn fine_from_text(text: &str) -> Result<i128, Flaw> {
    let (negative, nanos, below) = json::split(text, 6, 9).ok_or(BAD_TIME)?;
    let value = i128::from(nanos) * FINE_PER_NANO + i128::from(below);
    Ok(if negative { -value } else { value })
}

/// FIREFOX-35: a time or a duration. Only a JSON number is one.
fn read_fine(json: &mut Json<'_>) -> Result<i128, Flaw> {
    if json.peek()? != ValueKind::Number {
        return Err(BAD_TIME.into());
    }
    fine_from_text(json.number()?)
}

/// FIREFOX-35: whole nanoseconds, half away from zero, within 64 bits.
fn fine_to_nanos(fine: i128) -> Result<i64, Flaw> {
    let whole = (fine.abs() + FINE_PER_NANO / 2) / FINE_PER_NANO;
    i64::try_from(if fine < 0 { -whole } else { whole }).map_err(|_| BAD_TIME.into())
}

/// JSON-23: a count that must be whole, in any spelling.
fn count_weight(text: &str) -> Option<u64> {
    json::whole(text).map(|(_, weight)| weight)
}

/// FIREFOX-11: the row count of a table and its members, set aside.
struct Table<'a, const N: usize> {
    /// where the table starts, to report a member that is missing.
    at: Json<'a>,
    length: usize,
    members: [Option<Json<'a>>; N],
}

impl<'a, const N: usize> Table<'a, N> {
    /// The declared length is held against `max` before a column is read.
    fn read(json: &mut Json<'a>, names: [&str; N], max: usize, what: &str) -> Result<Self, Flaw> {
        json.peek()?;
        let at = json.clone();
        json.object()?;
        let mut length = None;
        let mut members = std::array::from_fn(|_| None);
        while let Some(key) = json.key()? {
            if key == "length" {
                length = Some(json.unsigned()?);
            } else if let Some(i) = names.iter().position(|&name| name == key) {
                members[i] = optional(json, Json::raw)?;
            } else {
                json.skip()?;
            }
        }
        let length = length.ok_or_else(|| at.invalid())?;
        let length = usize::try_from(length)
            .ok()
            .filter(|&length| length <= max)
            .ok_or_else(|| over(max, what))?;
        Ok(Self {
            at,
            length,
            members,
        })
    }
}

/// FIREFOX-11: one column of a table, read a row at a time.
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

/// Read a whole column of `length` rows. LIMIT-1: `row` runs at most
/// `length` times, and the length was held against its limit.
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

/// The top-level members this decoder reads (FIREFOX-61).
struct Document<'a> {
    meta: Json<'a>,
    threads: Json<'a>,
    shared: Option<Json<'a>>,
    libs: Option<Json<'a>>,
    /// FIREFOX-76: there are counters, which are not read.
    counters: bool,
}

impl<'a> Document<'a> {
    fn find(text: &'a str) -> Result<Self, Flaw> {
        let mut json = Json::new(text, "Firefox profile");
        let (mut meta, mut threads, mut shared, mut libs, mut counters) =
            (None, None, None, None, None);
        json.object()?;
        while let Some(key) = json.key()? {
            // JSON-37: of a member that is written twice, the last counts.
            let value = optional(&mut json, Json::raw)?;
            match &*key {
                "meta" => meta = value,
                "threads" => threads = value,
                "shared" => shared = value,
                "libs" => libs = value,
                "counters" => counters = value,
                _ => {}
            }
        }
        // JSON-15: the whole document was walked, so what was set aside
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

/// What `meta` says (FIREFOX-3).
struct Meta {
    version: u32,
    /// `symbolicated` is `false`.
    unsymbolicated: bool,
    /// FIREFOX-44: nanoseconds in one unit of thread CPU time.
    scale: Option<u64>,
    /// FIREFOX-70: which category is idle time.
    idle: Option<u32>,
    /// FIREFOX-69: the thread the file shows first.
    preferred: Option<u64>,
}

type Units<'a> = (Option<Cow<'a, str>>, Option<Cow<'a, str>>);

fn sample_units<'a>(json: &mut Json<'a>) -> Result<Units<'a>, Flaw> {
    let (mut time, mut cpu) = (None, None);
    json.object()?;
    while let Some(key) = json.key()? {
        match &*key {
            "time" => time = optional(json, Json::string)?,
            "threadCPUDelta" => cpu = optional(json, Json::string)?,
            _ => json.skip()?,
        }
    }
    Ok((time, cpu))
}

/// FIREFOX-70: the place of the category named `Idle`.
fn idle_category(json: &mut Json<'_>) -> Result<Option<u32>, Flaw> {
    let mut idle = None;
    let mut place = 0u32;
    json.array()?;
    while json.element()? {
        let mut found = false;
        json.object()?;
        while let Some(key) = json.key()? {
            if key == "name" {
                found = optional(json, Json::string)?.is_some_and(|name| name == "Idle");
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

/// FIREFOX-69: the first of the threads that the file selects.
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
                    version = optional(json, |json| integer_up_to(json, u64::from(u32::MAX)))?;
                }
                "version" => gecko = optional(json, Json::skip)?.is_some(),
                "symbolicated" => symbolicated = optional(json, Json::boolean)?,
                "sampleUnits" => units = optional(json, sample_units)?,
                "categories" => idle = optional(json, idle_category)?.flatten(),
                "initialSelectedThreads" => {
                    preferred = optional(json, first_selected)?.flatten();
                }
                _ => json.skip()?,
            }
        }
        // FIREFOX-4, FIREFOX-62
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
        // FIREFOX-6
        if time.is_some_and(|unit| unit != "ms") {
            return Err("Firefox timeline must use milliseconds".into());
        }
        // FIREFOX-44. FIREFOX-72: the micro sign and the Greek letter.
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

/// FIREFOX-12
fn read_strings(json: Json<'_>) -> Result<Vec<Cow<'_, str>>, Flaw> {
    let mut json = json.named("Firefox strings");
    let mut strings = Vec::new();
    json.array()?;
    while json.element()? {
        if strings.len() == MAX_STRINGS {
            return Err(over(MAX_STRINGS, "Firefox strings"));
        }
        strings.push(json.string()?);
    }
    Ok(strings)
}

/// FIREFOX-64: the short name of each library.
fn read_libraries(json: Json<'_>) -> Result<Vec<Cow<'_, str>>, Flaw> {
    let mut json = json.named("Firefox libraries");
    let mut libraries = Vec::new();
    json.array()?;
    while json.element()? {
        if libraries.len() == MAX_RESOURCES {
            return Err(over(MAX_RESOURCES, "Firefox libraries"));
        }
        let mut name = None;
        json.object()?;
        while let Some(key) = json.key()? {
            if key == "name" {
                name = optional(&mut json, Json::string)?;
            } else {
                json.skip()?;
            }
        }
        libraries.push(name.unwrap_or_default());
    }
    Ok(libraries)
}

/// FIREFOX-52: what a row of markers is, which says which of its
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Suffix {
    Plain,
    Start,
    End,
}

/// The strings in use and what hangs off them (FIREFOX-7).
#[derive(Default)]
struct StringTable<'a> {
    strings: Vec<Cow<'a, str>>,
    /// FIREFOX-14: the file name of each source, as a string index.
    sources: Vec<u32>,
    /// FIREFOX-73: the label of each marker name that was used.
    marks: HashMap<(u32, Suffix), SymbolId>,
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

const STACKS: &str = "Firefox stacks or frames";
const RESOURCES: &str = "Firefox resources or sources";

/// FIREFOX-64: a library that is not in the list, or has no name there,
/// names nothing.
fn has_name(libraries: &[Cow<'_, str>], library: u32) -> bool {
    libraries
        .get(library as usize)
        .is_some_and(|name| !name.trim().is_empty())
}

/// FIREFOX-16, FIREFOX-17: one column of bits, 0 to 255 each.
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

/// FIREFOX-16: without flags, a value that is there is present.
/// FIREFOX-17: with flags, a value is present when its bit is set, so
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
    /// FIREFOX-64: a library that has a name, or none.
    library: Option<Index>,
}

/// The four call path tables, where they sit together (FIREFOX-8).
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
    /// FIREFOX-70: per frame. empty when categories are not known.
    class: Vec<FrameCategory>,
    /// FIREFOX-64: the library of each frame that has one with a name.
    /// empty when frames do not say.
    library: Vec<Option<Index>>,
    functions: Vec<Function>,
    resources: Vec<Resource>,
    /// FIREFOX-66: the symbol of each function that a sample reached.
    symbols: Vec<Option<SymbolId>>,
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
    ) -> Result<Self, Flaw> {
        let what = tables.what;
        // FIREFOX-11: every length is checked before a column is read.
        let names = ["frame", "prefix", "prefixOffset"];
        let stack = Table::read(&mut tables.stack.named(what), names, MAX_STACKS, STACKS)?;
        // FIREFOX-10
        let frame = tables.frame.ok_or("missing Firefox frame table")?;
        let names = ["func", "flags", "category", "lib"];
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
        // FIREFOX-13: no resource table is an empty one.
        if let Some(resource) = resource {
            stacks.read_resources(resource, string_table, libraries)?;
        }
        stacks.read_functions(function, string_table)?;
        stacks.read_frames(frame, idle, libraries)?;
        stacks.read_rows(stack)?;
        stacks.symbols = vec![None; stacks.functions.len()];
        stacks.paths = vec![PathId::ROOT; stacks.prefix.len()];
        if !stacks.class.is_empty() {
            stacks.idle = vec![false; stacks.prefix.len()];
        }
        Ok(stacks)
    }

    /// FIREFOX-13, FIREFOX-64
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

    /// FIREFOX-15 to FIREFOX-17, FIREFOX-66: every index of every row is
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
        // FIREFOX-19: the source table comes before the older column.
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

    /// FIREFOX-22, FIREFOX-64, FIREFOX-70
    fn read_frames(
        &mut self,
        table: Table<'_, 4>,
        idle: Option<u32>,
        libraries: &[Cow<'_, str>],
    ) -> Result<(), Flaw> {
        let length = table.length;
        let [function, bits, category, library] = table.members;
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

    /// FIREFOX-23 to FIREFOX-25: a parent is an earlier row, so the rows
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

    /// FIREFOX-63 to FIREFOX-66: the symbol of the function of a frame,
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
        // FIREFOX-64: the library, which the resource names in older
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
        // FIREFOX-19: a line without a file is dropped.
        let (file, line) = match row.file.and_then(|file| names.strings.get(file.get())) {
            Some(file) => (&**file, row.line),
            None => ("", 0),
        };
        decoder.spend_label_work(name.len() + module.len() + file.len())?;
        // FIREFOX-57
        decoder.unsymbolicated |= name.strip_prefix("0x").is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit())
        });
        let label = decoder.label(name);
        let symbol = SymbolRef::new(&label).module(module).file(file, line);
        let symbol = decoder.builder.symbol(symbol)?;
        self.symbols[function] = Some(symbol);
        Ok(symbol)
    }

    /// FIREFOX-26: the call path of a stack row, and whether the row is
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
            let symbol = self.symbol(frame, names, decoder)?;
            path = decoder.builder.push(path, symbol)?;
            // FIREFOX-70: a frame without a category takes its caller's.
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

/// FIREFOX-30: a process or thread id as the file writes it.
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

    /// FIREFOX-68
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
const MARKERS: [&str; 5] = ["name", "startTime", "time", "endTime", "phase"];

/// The members of one thread that are read (FIREFOX-27).
#[derive(Default)]
struct Thread<'a> {
    name: Option<Cow<'a, str>>,
    process: Option<Cow<'a, str>>,
    pid: Option<Id<'a>>,
    tid: Option<Id<'a>>,
    samples: Option<Table<'a, 6>>,
    markers: Option<Table<'a, 5>>,
    strings: Option<Json<'a>>,
    sources: Option<Json<'a>>,
    stack: Option<Json<'a>>,
    frame: Option<Json<'a>>,
    function: Option<Json<'a>>,
    resource: Option<Json<'a>>,
    libraries: Option<Json<'a>>,
    /// FIREFOX-76: there are allocation tables, which are not read.
    allocations: bool,
}

impl<'a> Thread<'a> {
    fn read(json: &mut Json<'a>) -> Result<Self, Flaw> {
        json.peek()?;
        let at = json.clone();
        json.object()?;
        json.about("Firefox thread");
        let mut thread = Self::default();
        let rows = "Firefox samples or markers";
        while let Some(key) = json.key()? {
            match &*key {
                "name" => thread.name = Some(json.string()?),
                "processName" => thread.process = optional(json, Json::string)?,
                "pid" => thread.pid = Id::read(json)?,
                "tid" => thread.tid = Id::read(json)?,
                "samples" => {
                    let read = |json: &mut _| Table::read(json, SAMPLES, MAX_ROWS, rows);
                    thread.samples = optional(json, read)?;
                }
                "markers" => {
                    let read = |json: &mut _| Table::read(json, MARKERS, MAX_ROWS, rows);
                    thread.markers = optional(json, read)?;
                }
                "stringArray" => thread.strings = optional(json, Json::raw)?,
                "sources" => thread.sources = optional(json, Json::raw)?,
                "stackTable" => thread.stack = optional(json, Json::raw)?,
                "frameTable" => thread.frame = optional(json, Json::raw)?,
                "funcTable" => thread.function = optional(json, Json::raw)?,
                "resourceTable" => thread.resource = optional(json, Json::raw)?,
                "libs" => thread.libraries = optional(json, Json::raw)?,
                "jsAllocations" | "nativeAllocations" => {
                    thread.allocations |= optional(json, Json::skip)?.is_some();
                }
                _ => json.skip()?,
            }
        }
        if thread.name.is_none() {
            return Err(at.named("Firefox thread").invalid());
        }
        Ok(thread)
    }

    /// FIREFOX-29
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

/// FIREFOX-31: what the weight of a sample measures.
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

    /// FIREFOX-37: the weight of a row without a weight column. A count
    /// stays a count and a duration is in the unit of sums.
    fn default_amount(self) -> i128 {
        match self {
            Self::Samples | Self::Bytes => 1,
            Self::Tracing => 1_000_000 * FINE_PER_NANO,
        }
    }

    /// FIREFOX-37
    fn amount(self, json: &mut Json<'_>) -> Result<i128, Flaw> {
        let whole = "expected whole Firefox sample or byte weight";
        let text = match (json.peek()?, self) {
            (ValueKind::Number, _) => json.number()?,
            (_, Self::Tracing) => return Err(BAD_TIME.into()),
            (_, Self::Samples | Self::Bytes) => return Err(whole.into()),
        };
        // FIREFOX-78: also `-0`, whatever the weight measures.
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

/// FIREFOX-46, FIREFOX-47: one cell of the thread CPU column.
fn cpu_delta(json: &mut Json<'_>, scale: u64, cpu: &mut ThreadCpu) -> Result<Option<u64>, Flaw> {
    if json.null()? {
        cpu.missing += 1;
        return Ok(None);
    }
    let delta = json.unsigned()?.checked_mul(scale).ok_or(CPU_OVERFLOW)?;
    cpu.raw_ns = cpu.raw_ns.checked_add(delta).ok_or(CPU_OVERFLOW)?;
    Ok(Some(delta))
}

/// What all threads share when the file has it once (FIREFOX-7,
/// FIREFOX-8, FIREFOX-64).
struct SharedTables<'a> {
    string_table: Option<StringTable<'a>>,
    stacks: Option<Stacks>,
    libraries: Option<Vec<Cow<'a, str>>>,
}

impl<'a> SharedTables<'a> {
    fn read(document: &Document<'a>, meta: &Meta) -> Result<Self, Flaw> {
        let what = "Firefox shared tables";
        let (mut array, mut sources, mut resource) = (None, None, None);
        let (mut stack, mut frame, mut function) = (None, None, None);
        if let Some(shared) = &document.shared {
            let mut json = shared.clone().named(what);
            json.object()?;
            while let Some(key) = json.key()? {
                let value = optional(&mut json, Json::raw)?;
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
        // FIREFOX-7: shared sources belong to shared strings.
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
                Some(Stacks::read(tables, string_table, libraries, meta.idle)?)
            }
            // FIREFOX-75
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

/// One pass over the threads: the profile being built and what the
/// notes will say.
struct Decoder {
    builder: Builder,
    /// FIREFOX-77: the file time that is tick 0 of the builder.
    base: i64,
    /// the earliest file time seen. below `base` it could not be placed.
    lowest: i64,
    /// FIREFOX-58: declared sample and marker rows so far.
    rows: usize,
    /// FIREFOX-58: bytes of label text that may still be worked on.
    work: usize,
    stackless: u64,
    weightless: u64,
    rounded: u64,
    /// FIREFOX-70: samples whose category is known, and the idle ones.
    classified: u64,
    idle: u64,
    unsymbolicated: bool,
    /// FIREFOX-45: thread CPU deltas were left out for their unit.
    unscaled: bool,
    /// FIREFOX-76
    unread: bool,
}

impl Decoder {
    fn run(document: &Document<'_>, limits: Limits, base: i64) -> Result<(Self, Meta), Flaw> {
        let meta = Meta::read(document.meta.clone())?;
        let mut decoder = Self {
            builder: Builder::with_limits(FORMAT, limits),
            base,
            lowest: base,
            rows: 0,
            work: MAX_LABEL_WORK,
            stackless: 0,
            weightless: 0,
            rounded: 0,
            classified: 0,
            idle: 0,
            unsymbolicated: meta.unsymbolicated,
            unscaled: false,
            unread: document.counters,
        };
        let mut shared = SharedTables::read(document, &meta)?;
        let mut json = document.threads.clone().named("Firefox threads");
        let mut place = 0u64;
        json.array()?;
        while json.element()? {
            let thread = Thread::read(&mut json)?;
            json.about("Firefox threads");
            let track = decoder.thread(thread, &mut shared, &meta)?;
            // FIREFOX-69
            if meta.preferred == Some(place) {
                decoder.builder.prefer(track);
            }
            place += 1;
        }
        Ok((decoder, meta))
    }

    /// FIREFOX-77: where a file time lies on the builder's clock. Not at
    /// all when it is before tick 0; the lowest such time is kept.
    fn tick(&mut self, nanos: i64) -> Option<u64> {
        if nanos < self.base {
            self.lowest = self.lowest.min(nanos);
            return None;
        }
        Some(nanos.abs_diff(self.base))
    }

    /// FIREFOX-58: a small file can name one long string many times.
    fn spend_label_work(&mut self, bytes: usize) -> Result<(), Flaw> {
        self.work = self
            .work
            .checked_sub(bytes)
            .ok_or("Firefox labels expand to more than 256 MiB of text")?;
        Ok(())
    }

    /// FIREFOX-18, FIREFOX-65: a name as it is interned.
    fn label<'n>(&self, name: &'n str) -> Cow<'n, str> {
        if name.trim().is_empty() {
            UNNAMED.into()
        } else if name.len() > self.builder.limits().label_bytes {
            // FIREFOX-67: the model refuses it. megabytes are not
            // demangled first.
            name.into()
        } else {
            demangle(name)
        }
    }

    /// FIREFOX-27 to FIREFOX-31: one thread becomes one track.
    fn thread<'a>(
        &mut self,
        thread: Thread<'a>,
        shared: &mut SharedTables<'a>,
        meta: &Meta,
    ) -> Result<TrackId, Flaw> {
        // FIREFOX-58: on the declared lengths, before a column is read.
        // each length is at most the limit, so the sum cannot wrap.
        self.rows += thread.samples.as_ref().map_or(0, |table| table.length)
            + thread.markers.as_ref().map_or(0, |table| table.length);
        if self.rows > MAX_ROWS {
            return Err(over(MAX_ROWS, "Firefox samples or markers"));
        }
        self.unread |= thread.allocations;
        let weight_type = thread
            .samples
            .as_ref()
            .and_then(|table| table.members[4].clone());
        let weight_type = WeightType::read(weight_type)?;
        let (kind, unit) = weight_type.kind_and_unit();
        let title = thread.title();
        // FIREFOX-68
        let spec = TrackSpec::new(&title, kind, unit)
            .thread(
                thread.pid.as_ref().and_then(Id::number),
                thread.tid.as_ref().and_then(Id::number),
            )
            .process(thread.process.as_deref().unwrap_or_default());
        let track = self.builder.track(spec)?;
        let what = "Firefox thread tables";
        // FIREFOX-7: the thread's own strings where none are shared.
        let mut own_strings = None;
        let string_table = match &mut shared.string_table {
            Some(string_table) => string_table,
            None => own_strings.insert(StringTable::read(thread.strings, thread.sources, what)?),
        };
        // FIREFOX-64
        let own_libraries;
        let libraries = if let Some(libraries) = &shared.libraries {
            libraries
        } else {
            own_libraries = thread.libraries.map(read_libraries).transpose()?;
            own_libraries.as_deref().unwrap_or_default()
        };
        // FIREFOX-8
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
                Some(own_stacks.insert(Stacks::read(tables, string_table, libraries, meta.idle)?))
            }
            (None, None) => None,
        };
        if let Some(table) = thread.samples {
            let strings = &string_table.strings;
            let names = Names { strings, libraries };
            self.samples(table, track, weight_type, stacks, names, meta.scale)?;
        }
        if let Some(table) = thread.markers {
            self.markers(table, track, string_table)?;
        }
        Ok(track)
    }

    /// FIREFOX-32 to FIREFOX-50: the columns side by side, a row at a time.
    fn samples(
        &mut self,
        table: Table<'_, 6>,
        track: TrackId,
        weight_type: WeightType,
        mut stacks: Option<&mut Stacks>,
        names: Names<'_, '_>,
        scale: Option<u64>,
    ) -> Result<(), Flaw> {
        let length = table.length;
        let [stack, time, deltas, weight, _, cpu] = table.members;
        let mut stack = Column::open(stack.ok_or_else(|| table.at.invalid())?)?;
        // FIREFOX-33
        let (mut time, relative) = match (time, deltas) {
            (Some(time), None) => (Column::open(time)?, false),
            (None, Some(deltas)) => (Column::open(deltas)?, true),
            _ => return Err("expected Firefox time or timeDeltas".into()),
        };
        let mut weight = weight.map(Column::open).transpose()?;
        let mut cpu = match (cpu, scale) {
            (Some(cpu), Some(scale)) => Some((Column::open(cpu)?, scale)),
            // FIREFOX-45: time is not invented from an unknown unit.
            (Some(_), None) => {
                self.unscaled |= length > 0;
                None
            }
            (None, _) => None,
        };
        let mut used = ThreadCpu::default();
        let rows = stacks.as_ref().map_or(0, |stacks| stacks.prefix.len());
        let mut now = 0i128;
        for row in 0..length {
            // FIREFOX-36
            let json = stack.next()?;
            let node = if json.null()? {
                None
            } else {
                Index::new(row_index(json, rows, "invalid Firefox sample stack")?)
            };
            // FIREFOX-34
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
            // FIREFOX-39: the end is rounded from the exact sum.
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
            // FIREFOX-47: the first row has no sample before it.
            used.deltas_ns.push(delta.filter(|_| row > 0));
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
            // FIREFOX-49, FIREFOX-50
            if length > 0 {
                self.builder.thread_cpu(track, used)?;
            }
        }
        Ok(())
    }

    /// FIREFOX-38 to FIREFOX-41: a row that gives no sample is counted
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

    /// FIREFOX-51 to FIREFOX-54
    fn markers(
        &mut self,
        table: Table<'_, 5>,
        track: TrackId,
        string_table: &mut StringTable<'_>,
    ) -> Result<(), Flaw> {
        let length = table.length;
        let [name, start, time, end, phase] = table.members;
        let start = start.or(time);
        // FIREFOX-74: an empty table needs no columns. those it has are
        // empty too.
        if length == 0 {
            for column in [name, start, end, phase].into_iter().flatten() {
                Column::open(column)?.close()?;
            }
            return Ok(());
        }
        let mut name = Column::open(name.ok_or_else(|| table.at.invalid())?)?;
        let mut start = Column::open(start.ok_or("missing Firefox marker times")?)?;
        let mut end = end.map(Column::open).transpose()?;
        let mut phase = phase.map(Column::open).transpose()?;
        let strings = string_table.strings.len();
        // FIREFOX-53: an endpoint that the phase does not use is not read.
        let endpoint = |json: &mut Json<'_>, used: bool| -> Result<Option<i64>, Flaw> {
            if used {
                return fine_to_nanos(read_fine(json)?).map(Some);
            }
            json.skip()?;
            Ok(None)
        };
        for _ in 0..length {
            // FIREFOX-52
            let phase = match &mut phase {
                Some(phase) => MarkerPhase::read(phase.next()?)?,
                None => MarkerPhase::Instant,
            };
            let name = row_index(name.next()?, strings, BAD_STRING)?;
            let from = endpoint(start.next()?, phase.has_start())?;
            let to = match &mut end {
                Some(end) => endpoint(end.next()?, phase.has_end())?,
                None if phase.has_end() => return Err("missing Firefox marker end".into()),
                None => None,
            };
            if let (Some(from), Some(to)) = (from, to)
                && to < from
            {
                return Err("reversed Firefox marker interval".into());
            }
            let first = if phase == MarkerPhase::Instant {
                Suffix::Plain
            } else {
                Suffix::Start
            };
            for (at, suffix) in [(from, first), (to, Suffix::End)] {
                let Some(at) = at else { continue };
                let label = self.mark_label(string_table, name, suffix)?;
                if let Some(at) = self.tick(at) {
                    self.builder.mark(track, at, label)?;
                }
            }
        }
        name.close()?;
        start.close()?;
        for column in [end, phase].into_iter().flatten() {
            column.close()?;
        }
        Ok(())
    }

    /// FIREFOX-54, FIREFOX-73: the label of a marker name, made once.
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
        let end = match suffix {
            Suffix::Plain => "",
            Suffix::Start => " (start)",
            Suffix::End => " (end)",
        };
        self.spend_label_work(raw.len() + end.len())?;
        let mut label = self.label(raw);
        if !end.is_empty() {
            label.to_mut().push_str(end);
        }
        let label = self.builder.symbol(SymbolRef::new(&label))?;
        string_table.marks.insert((name, suffix), label);
        Ok(label)
    }

    /// FIREFOX-57 and the notes that the rewrite adds after them.
    fn finish(mut self, meta: &Meta) -> Result<Profile, Flaw> {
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
        // FIREFOX-71
        let n = self.weightless;
        note(n > 0, format!("Skipped samples with zero weight ({n})"));
        // FIREFOX-70: in tenths of a percent, without floating point.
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
        // FIREFOX-76
        note(
            self.unread,
            "Counters and allocation tables are not read.".into(),
        );
        // FIREFOX-62
        let version = meta.version;
        note(
            version > NEWEST,
            format!(
                "The profile's format version ({version}) is newer than the newest that this \
                 reader knows ({NEWEST}). Its layout was taken from the members it has."
            ),
        );
        // FIREFOX-77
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

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    let document = Document::find(text)?;
    // FIREFOX-77: the builder counts ticks from zero up, and a file may
    // hold times below its own zero. such a file is read once to find
    // its earliest time and once more from there.
    let (decoder, meta) = Decoder::run(&document, limits, 0)?;
    if decoder.lowest >= decoder.base {
        return decoder.finish(&meta);
    }
    let lowest = decoder.lowest;
    // Do not hold the first pass's builder while rebuilding.
    drop(decoder);
    let (decoder, meta) = Decoder::run(&document, limits, lowest)?;
    decoder.finish(&meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(text: &str) -> Option<i64> {
        read_fine(&mut Json::new(text, "test"))
            .and_then(fine_to_nanos)
            .ok()
    }

    #[test]
    fn firefox_37_a_count_is_whole_in_any_spelling_and_in_bounded_time() {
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
    fn firefox_35_a_time_is_exact_until_it_is_rounded_half_away_from_zero() {
        for (text, expected) in [
            ("4.123456", Some(4_123_456)),
            ("-1", Some(-1_000_000)),
            ("4e-7", Some(0)),
            ("5e-7", Some(1)),
            ("-5e-7", Some(-1)),
            ("-4.9e-7", Some(0)),
            ("0.000001499999999", Some(1)),
            // FIREFOX-35 rounds at 15 places first, and then to a tick.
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
        let step = read_fine(&mut Json::new("4e-7", "test")).unwrap();
        let sums = [step, 2 * step, 3 * step].map(|sum| fine_to_nanos(sum).ok());
        assert_eq!(sums, [Some(0), Some(1), Some(1)]);
    }
}
