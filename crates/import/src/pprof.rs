//! pprof: the profile message of Go's runtime and of the pprof tool.
//!
//! A writer may put the string table last, so the message is first cut
//! into its tables and only then resolved.

use crate::demangle::demangle;
use crate::error::Flaw;
use crate::proto::{Fields, Value};
use evp_model::{
    Builder, Kind, Limits, PathId, Profile, SymbolId, SymbolRef, TrackId, TrackSpec, Unit,
};
use std::collections::HashMap;
use std::ops::Range;

pub(crate) const FORMAT: &str = "pprof";

#[derive(Default)]
struct Function {
    name: i64,
    system_name: i64,
    filename: i64,
    start_line: i64,
}

#[derive(Default)]
struct Location {
    mapping: u64,
    address: u64,
    // function ids, innermost first, in `Tables::lines`.
    lines: Range<usize>,
}

/// Rows of one table in file order. Writers number rows from 1 in
/// order, so an id is usually its position plus one. A map is built only
/// for files that do otherwise.
struct Table<T> {
    rows: Vec<T>,
    ids: Vec<u64>,
    index: Option<HashMap<u64, usize>>,
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            ids: Vec::new(),
            index: None,
        }
    }
}

impl<T> Table<T> {
    fn push(&mut self, id: u64, row: T) {
        self.ids.push(id);
        self.rows.push(row);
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

#[derive(Default)]
struct Tables<'a> {
    sample_types: Vec<(i64, i64)>,
    samples: Vec<&'a [u8]>,
    mappings: Table<i64>,
    locations: Table<Location>,
    lines: Vec<u64>,
    functions: Table<Function>,
    strings: Vec<&'a [u8]>,
    duration_nanos: i64,
    period_type: Option<(i64, i64)>,
    period: i64,
    default_sample_type: i64,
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
    fn read(bytes: &'a [u8]) -> Result<Self, Flaw> {
        let mut tables = Self::default();
        let mut fields = Fields::new(bytes);
        while let Some((field, value)) = fields.next()? {
            match field {
                1 => tables.sample_types.push(value_type(value.bytes()?)?),
                2 => tables.samples.push(value.bytes()?),
                3 => tables.mapping(value.bytes()?)?,
                4 => tables.location(value.bytes()?)?,
                5 => tables.function(value.bytes()?)?,
                6 => tables.strings.push(value.bytes()?),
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
        let (mut id, mut filename) = (0, 0);
        while let Some((field, value)) = fields.next()? {
            match field {
                1 => id = value.number()?,
                5 => filename = value.signed()?,
                _ => {}
            }
        }
        self.mappings.push(id, filename);
        Ok(())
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
                    let mut line = Fields::new(value.bytes()?);
                    let mut function = 0;
                    while let Some((field, value)) = line.next()? {
                        if field == 1 {
                            function = value.number()?;
                        }
                    }
                    self.lines.push(function);
                    location.lines.end += 1;
                }
                _ => {}
            }
        }
        self.locations.push(id, location);
        Ok(())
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
        self.functions.push(id, function);
        Ok(())
    }

    /// The string at `index`. Bytes that are not UTF-8 are read with
    /// replacement characters. An index that is negative or past the table
    /// is an error.
    fn string(&self, index: i64) -> Result<std::borrow::Cow<'a, str>, Flaw> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.strings.get(i))
            .map(|bytes| String::from_utf8_lossy(bytes))
            .ok_or_else(|| format!("string {index} is not in the string table").into())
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
fn scale(kind: &str, unit: &str) -> (Unit, u64) {
    match unit.to_ascii_lowercase().as_str() {
        "nanoseconds" | "ns" => (Unit::Time, 1),
        "microseconds" | "us" => (Unit::Time, 1_000),
        "milliseconds" | "ms" => (Unit::Time, 1_000_000),
        "seconds" | "s" => (Unit::Time, 1_000_000_000),
        "bytes" | "byte" | "b" => (Unit::Bytes, 1),
        "kilobytes" | "kb" => (Unit::Bytes, 1 << 10),
        "megabytes" | "mb" => (Unit::Bytes, 1 << 20),
        "count" if matches!(kind, "samples" | "sample") => (Unit::Samples, 1),
        _ => (Unit::Count, 1),
    }
}

struct Reader<'a> {
    tables: Tables<'a>,
    builder: Builder,
    // per location row: its frames in `frames`, outermost first.
    resolved: Vec<Option<Range<usize>>>,
    frames: Vec<SymbolId>,
    no_stack: Option<SymbolId>,
    unnamed_locations: usize,
}

impl Reader<'_> {
    /// The frames of location `id`, outermost first. A location with
    /// several lines holds inlined calls, written innermost first. One
    /// without lines is not symbolized and is named by its address. A
    /// function goes by its name, else its system name, else the address.
    fn location(&mut self, id: u64) -> Result<Range<usize>, Flaw> {
        let tables = &self.tables;
        let at = tables
            .locations
            .find(id)
            .ok_or_else(|| format!("location {id} is not defined"))?;
        if let Some(range) = &self.resolved[at] {
            return Ok(range.clone());
        }
        let location = &tables.locations.rows[at];
        let module = match tables.mappings.find(location.mapping) {
            Some(mapping) => tables.string(tables.mappings.rows[mapping])?,
            None => "".into(),
        };
        let module = module.rsplit(['/', '\\']).next().unwrap_or_default();
        // Most locations have names. Only format the address on fallback,
        // sharing it between unnamed inline frames at the same location.
        let address = std::cell::OnceCell::new();
        let fallback = || address.get_or_init(|| format!("0x{:x}", location.address));
        let start = self.frames.len();
        for &function in tables.lines[location.lines.clone()].iter().rev() {
            let row = tables
                .functions
                .find(function)
                .ok_or_else(|| format!("function {function} is not defined"))?;
            let function = &tables.functions.rows[row];
            let mut name = tables.string(function.name)?;
            if name.is_empty() {
                name = tables.string(function.system_name)?;
            }
            let name = if name.is_empty() {
                fallback().as_str().into()
            } else {
                demangle(&name)
            };
            let file = tables.string(function.filename)?;
            let line = u32::try_from(function.start_line).unwrap_or(0);
            let symbol = SymbolRef::new(&name).module(module).file(&file, line);
            self.frames.push(self.builder.symbol(symbol)?);
        }
        if location.lines.is_empty() {
            let symbol = SymbolRef::new(fallback()).module(module);
            self.frames.push(self.builder.symbol(symbol)?);
        }
        if address.get().is_some() {
            self.unnamed_locations += 1;
        }
        let range = start..self.frames.len();
        self.resolved[at] = Some(range.clone());
        Ok(range)
    }

    /// The path of a sample. Its first location is the leaf, so the path
    /// runs from the last location to the first. A sample without
    /// locations is charged to `[no stack]`.
    fn path(&mut self, locations: &[u64]) -> Result<PathId, Flaw> {
        let mut path = PathId::ROOT;
        for &id in locations.iter().rev() {
            for at in self.location(id)? {
                path = self.builder.push(path, self.frames[at])?;
            }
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
        for (i, &(kind, unit)) in self.tables.sample_types.iter().enumerate() {
            let kind = self.tables.string(kind)?;
            let unit = self.tables.string(unit)?;
            let (unit, factor) = scale(&kind, &unit);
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
            // the preferred track is the one that `default_sample_type`
            // names, else the last, as the pprof tool does.
            let chosen = self.tables.default_sample_type;
            if chosen > 0 && *kind == *self.tables.string(chosen)? {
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
    if let (Some((kind, unit)), true) = (tables.period_type, tables.period > 0) {
        let (kind, unit) = (tables.string(kind)?, tables.string(unit)?);
        if !kind.is_empty() && !unit.is_empty() {
            builder.note(format!("Sampled every {} {unit} of {kind}.", tables.period));
        }
    }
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

pub(crate) fn read(bytes: &[u8], limits: Limits) -> Result<Profile, Flaw> {
    let tables = Tables::read(bytes)?;
    if tables.sample_types.is_empty() {
        return Err("the profile has no sample types".into());
    }
    if tables.strings.first().is_none_or(|first| !first.is_empty()) {
        return Err("the string table does not start with an empty string".into());
    }
    let mut reader = Reader {
        resolved: vec![None; tables.locations.rows.len()],
        tables,
        builder: Builder::with_limits(FORMAT, limits),
        frames: Vec::new(),
        no_stack: None,
        unnamed_locations: 0,
    };
    let tracks = reader.tracks()?;

    let (mut locations, mut values) = (Vec::new(), Vec::new());
    let (mut negative, mut labelled) = (0u64, 0u64);
    for i in 0..reader.tables.samples.len() {
        locations.clear();
        values.clear();
        let mut labels = false;
        let mut fields = Fields::new(reader.tables.samples[i]);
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
    Ok(builder.finish()?)
}
