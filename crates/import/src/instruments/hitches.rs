//! Offline association of app hitches with their outer update intervals.
//! Never infer a thread from a process-only Instruments table.

use super::{
    MAX_ATTRIBUTES, MAX_LABEL, MAX_VALUE,
    xml::{self, Event, Reader},
};
use crate::{budget::Budget, error::Flaw, text::count};
use evp_model::{Builder, Kind, Limits, Profile, SymbolId, SymbolRef, TrackId, TrackSpec, Unit};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    run: u64,
    pid: u64,
    device_session: Rc<str>,
    display: Rc<str>,
    swap: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Update {
    key: Key,
    surface: u32,
    containment: u32,
    range: Range<u64>,
}

#[derive(Clone, Debug)]
enum Hitch {
    App { key: Key, range: Range<u64> },
    System,
    Unmatched,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Match {
    update: Update,
    hitches: usize,
    hitch_duration: u128,
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Joined {
    matches: Vec<Match>,
    unmatched: usize,
    ambiguous: usize,
    system: usize,
}

enum Outer {
    One(Match),
    Ambiguous,
}

/// Only outer updates with the exact same run/device/process/display/swap
/// identity are eligible. Distinct outer updates for one key are
/// ambiguous; repeated identical update rows and nested rows cannot add update weight.
fn join(updates: Vec<Update>, hitches: Vec<Hitch>) -> Joined {
    use std::collections::btree_map::Entry;
    let mut outer = BTreeMap::new();
    for update in updates.into_iter().filter(|u| u.containment == 0) {
        match outer.entry(update.key.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(Outer::One(Match {
                    update,
                    hitches: 0,
                    hitch_duration: 0,
                }));
            }
            Entry::Occupied(mut entry) => {
                if matches!(entry.get(), Outer::One(matched) if matched.update != update) {
                    entry.insert(Outer::Ambiguous);
                }
            }
        }
    }
    let mut joined = Joined::default();
    for hitch in hitches {
        let (key, range) = match hitch {
            Hitch::App { key, range } => (key, range),
            Hitch::System => {
                joined.system += 1;
                continue;
            }
            Hitch::Unmatched => {
                joined.unmatched += 1;
                continue;
            }
        };
        match outer.get_mut(&key) {
            Some(Outer::One(matched)) => {
                matched.hitches += 1;
                matched.hitch_duration += u128::from(range.end - range.start);
            }
            Some(Outer::Ambiguous) => joined.ambiguous += 1,
            None => joined.unmatched += 1,
        }
    }
    joined.matches = outer
        .into_values()
        .filter_map(|outer| match outer {
            Outer::One(matched) if matched.hitches != 0 => Some(matched),
            _ => None,
        })
        .collect();
    joined.matches.sort_unstable_by(|a, b| {
        (a.update.range.start, a.update.range.end, &a.update.key).cmp(&(
            b.update.range.start,
            b.update.range.end,
            &b.update.key,
        ))
    });
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(pid: u64, display: &str, swap: u32) -> Key {
        Key {
            run: 1,
            pid,
            device_session: "TODO".into(),
            display: display.into(),
            swap,
        }
    }

    fn update(key: Key, surface: u32, containment: u32, range: Range<u64>) -> Update {
        Update {
            key,
            surface,
            containment,
            range,
        }
    }

    fn hitch(key: Key, range: Range<u64>) -> Hitch {
        Hitch::App { key, range }
    }

    #[test]
    fn joins_original_sanitized_intervals_not_hitch_timestamps() {
        let a = key(42, "Display 1", 3_458_058);
        let b = key(42, "Display 1", 3_458_070);
        let range = 3_728_715_750..3_748_635_583;
        let outer = update(a.clone(), 92, 0, range.clone());
        let joined = join(
            vec![
                outer.clone(),
                update(a.clone(), 92, 1, range),
                outer.clone(),
            ],
            vec![
                hitch(a, 3_766_970_958..3_775_304_208),
                hitch(b, 3_866_970_333..3_875_303_624),
            ],
        );
        assert_eq!(
            joined.matches,
            [Match {
                update: outer,
                hitches: 1,
                hitch_duration: 8_333_250
            }]
        );
        assert_eq!(
            (joined.unmatched, joined.ambiguous, joined.system),
            (1, 0, 0)
        );
    }

    #[test]
    fn exact_identity_and_unique_outer_are_required() {
        let a = key(42, "Display 1", 7);
        let ambiguous = key(42, "Display 2", 7);
        let nested_only = key(42, "Display 1", 8);
        let mut other_run = a.clone();
        other_run.run = 2;
        let mut other_device = a.clone();
        other_device.device_session = "different".into();
        let outer = update(a.clone(), 92, 0, 10..20);
        let system = Hitch::System;
        let joined = join(
            vec![
                outer.clone(),
                update(key(43, "Display 1", 7), 92, 0, 5..6),
                update(ambiguous.clone(), 92, 0, 5..6),
                update(ambiguous.clone(), 93, 0, 5..6),
                update(nested_only.clone(), 92, 1, 10..20),
            ],
            vec![
                hitch(a.clone(), 30..40),
                hitch(a, 40..45),
                hitch(ambiguous, 30..40),
                hitch(nested_only, 30..40),
                hitch(other_run, 30..40),
                hitch(other_device, 30..40),
                hitch(key(44, "Display 1", 7), 30..40),
                system,
            ],
        );
        assert_eq!(
            joined.matches,
            [Match {
                update: outer,
                hitches: 2,
                hitch_duration: 15
            }]
        );
        assert_eq!(
            (joined.unmatched, joined.ambiguous, joined.system),
            (4, 1, 1)
        );
        assert_eq!(join(Vec::new(), Vec::new()), Joined::default());
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    rows: usize,
    ids: usize,
    text_bytes: usize,
}
const BOUNDS: Bounds = Bounds {
    rows: 1_000_000,
    ids: 4_000_000,
    text_bytes: 64 * 1024 * 1024,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Cell {
    Number(u64),
    Text(Rc<str>),
    Process { pid: u64, device: Rc<str> },
    Empty,
}

struct Values<'a> {
    ids: HashMap<u32, (&'a str, Cell)>,
    id_budget: Budget,
    text_budget: Budget,
}

impl<'a> Values<'a> {
    fn new(bounds: Bounds) -> Self {
        Self {
            ids: HashMap::new(),
            id_budget: Budget::new(bounds.ids, "hitch export ids"),
            text_budget: Budget::new(bounds.text_bytes, "hitch export text bytes"),
        }
    }

    // References are scoped to this export and checked by XML element type.
    fn read(&mut self, reader: &mut Reader<'a>, name: &'a str, at: usize) -> Result<Cell, Flaw> {
        let mut id = None;
        let mut reference = None;
        let mut attributes = 0;
        while let Some(attribute) = reader.attribute()? {
            attributes += 1;
            if attributes > MAX_ATTRIBUTES || attribute.raw.len() > MAX_VALUE {
                return Err(reader.flaw("oversized hitch attribute", attribute.at));
            }
            match attribute.name {
                "id" | "ref" => {
                    let value = count(attribute.raw)
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| reader.flaw("invalid hitch id or ref", attribute.at))?;
                    let slot = if attribute.name == "id" {
                        &mut id
                    } else {
                        &mut reference
                    };
                    if slot.replace(value).is_some() {
                        return Err(reader.flaw("duplicate hitch id or ref", attribute.at));
                    }
                }
                "fmt" => {}
                _ => return Err(reader.flaw("unexpected hitch cell attribute", attribute.at)),
            }
        }
        if let Some(reference) = reference {
            if attributes != 1 || !matches!(reader.next()?, Event::Close) {
                return Err(reader.flaw("hitch ref has other attributes or content", at));
            }
            return self
                .ids
                .get(&reference)
                .filter(|(tag, _)| *tag == name)
                .map(|(_, cell)| cell.clone())
                .ok_or_else(|| reader.flaw("unresolved or mistyped hitch ref", at));
        }
        let cell = if name == "process" {
            self.process(reader, at)?
        } else {
            let text = scalar(reader, at)?;
            match name {
                "start-time" | "duration" | "pid" | "uint32" | "boolean" => {
                    let value = count(text.trim())
                        .ok_or_else(|| reader.flaw("invalid hitch number", at))?;
                    if (name == "uint32" && u32::try_from(value).is_err())
                        || (name == "boolean" && value > 1)
                    {
                        return Err(reader.flaw("out-of-range hitch value", at));
                    }
                    Cell::Number(value)
                }
                "display-name" | "device-session" | "string" | "event-concept" => {
                    if text.len() > MAX_LABEL {
                        return Err(reader.flaw("oversized hitch label", at));
                    }
                    self.text_budget
                        .take(text.len())
                        .map_err(|what| reader.flaw(&what, at))?;
                    Cell::Text(text.into())
                }
                "sentinel" if text.trim().is_empty() => Cell::Empty,
                _ => return Err(reader.flaw("unknown hitch column element", at)),
            }
        };
        if let Some(id) = id {
            self.id_budget
                .take(1)
                .map_err(|what| reader.flaw(&what, at))?;
            if self.ids.insert(id, (name, cell.clone())).is_some() {
                return Err(reader.flaw("duplicate hitch export id", at));
            }
        }
        Ok(cell)
    }

    fn process(&mut self, reader: &mut Reader<'a>, at: usize) -> Result<Cell, Flaw> {
        let (mut pid, mut device) = (None, None);
        loop {
            match reader.next()? {
                Event::Open { name: "pid", at } if pid.is_none() => {
                    if let Cell::Number(value) = self.read(reader, "pid", at)? {
                        pid = Some(value);
                    }
                }
                Event::Open {
                    name: "device-session",
                    at,
                } if device.is_none() => {
                    if let Cell::Text(value) = self.read(reader, "device-session", at)? {
                        device = Some(value);
                    }
                }
                Event::Text { raw, .. } if raw.trim().is_empty() => {}
                Event::Close => break,
                _ => return Err(reader.flaw("invalid hitch process identity", at)),
            }
        }
        match (pid, device) {
            (Some(pid), Some(device)) if !device.is_empty() => Ok(Cell::Process { pid, device }),
            _ => Err(reader.flaw("missing hitch process identity", at)),
        }
    }
}

fn scalar(reader: &mut Reader<'_>, at: usize) -> Result<String, Flaw> {
    let mut text = String::new();
    loop {
        match reader.next()? {
            Event::Text {
                raw,
                literal,
                at: text_at,
            } => {
                if raw.len() > MAX_VALUE.saturating_sub(text.len()) {
                    return Err(reader.flaw("oversized hitch cell text", text_at));
                }
                if literal {
                    text.push_str(raw);
                } else {
                    xml::unescape(raw, &mut text).map_err(|offset| {
                        reader.flaw("invalid XML entity in hitch cell", text_at + offset)
                    })?;
                }
            }
            Event::Close => return Ok(text),
            _ => return Err(reader.flaw("invalid hitch cell content", at)),
        }
    }
}

#[cfg(test)]
mod parser_tests {
    use super::*;

    #[test]
    fn refs_resolve_only_in_one_export_and_type() {
        let xml = r#"<row><process id="1" fmt="Example (42)"><pid id="2">42</pid><device-session id="3">TODO</device-session></process><process ref="1"/><uint32 id="4">5</uint32><uint32 ref="4"/><pid ref="4"/></row>"#;
        let mut reader = Reader::new(xml);
        let mut values = Values::new(BOUNDS);
        assert!(matches!(
            reader.next().unwrap(),
            Event::Open { name: "row", .. }
        ));
        for expected in [
            Cell::Process {
                pid: 42,
                device: "TODO".into(),
            },
            Cell::Process {
                pid: 42,
                device: "TODO".into(),
            },
            Cell::Number(5),
            Cell::Number(5),
        ] {
            let Event::Open { name, at } = reader.next().unwrap() else {
                panic!("cell expected")
            };
            assert_eq!(values.read(&mut reader, name, at).unwrap(), expected);
        }
        let Event::Open { name, at } = reader.next().unwrap() else {
            panic!("cell expected")
        };
        assert!(values.read(&mut reader, name, at).is_err());
        for invalid in [
            r#"<uint32 ref="4"/>"#,
            r#"<uint32 id="4">4294967296</uint32>"#,
            "<boolean>2</boolean>",
            r#"<string ref="1">bad</string>"#,
        ] {
            let mut reader = Reader::new(invalid);
            let Event::Open { name, at } = reader.next().unwrap() else {
                panic!("cell expected")
            };
            assert!(Values::new(BOUNDS).read(&mut reader, name, at).is_err());
        }
    }
}

const HITCH_COLUMNS: &[&str] = &[
    "start",
    "duration",
    "process",
    "is-system",
    "swap-id",
    "label",
    "display",
    "narrative-description",
];
const UPDATE_COLUMNS: &[&str] = &[
    "start",
    "duration",
    "process",
    "display",
    "swap-id",
    "surface-id",
    "frame-color",
    "containment-level",
    "label",
];
const HITCH_TAGS: &[&str] = &[
    "start-time",
    "duration",
    "process",
    "boolean",
    "uint32",
    "string",
    "display-name",
    "string",
];
const UPDATE_TAGS: &[&str] = &[
    "start-time",
    "duration",
    "process",
    "display-name",
    "uint32",
    "uint32",
    "event-concept",
    "uint32",
    "string",
];

const _: () = {
    assert!(HITCH_COLUMNS.len() == HITCH_TAGS.len());
    assert!(UPDATE_COLUMNS.len() == UPDATE_TAGS.len());
};

enum Rows {
    Hitches(Vec<Hitch>),
    Updates(Vec<Update>),
}

fn next_nonspace<'a>(reader: &mut Reader<'a>) -> Result<Event<'a>, Flaw> {
    loop {
        match reader.next()? {
            Event::Text { raw, .. } if raw.trim().is_empty() => {}
            e => return Ok(e),
        }
    }
}

fn open(reader: &mut Reader<'_>, expected: &str) -> Result<usize, Flaw> {
    match next_nonspace(reader)? {
        Event::Open { name, at } if name == expected => Ok(at),
        _ => Err(format!("expected hitch export {expected}").into()),
    }
}

fn close(reader: &mut Reader<'_>) -> Result<(), Flaw> {
    match next_nonspace(reader)? {
        Event::Close => Ok(()),
        _ => Err("expected end of hitch export element".into()),
    }
}

fn one_attribute(reader: &mut Reader<'_>, expected: &str, at: usize) -> Result<String, Flaw> {
    let attr = reader
        .attribute()?
        .filter(|a| a.name == expected)
        .ok_or_else(|| reader.flaw("missing hitch schema or run attribute", at))?;
    if attr.raw.len() > MAX_VALUE || reader.attribute()?.is_some() {
        return Err(reader.flaw("invalid hitch schema or run attribute", at));
    }
    let mut value = String::new();
    xml::unescape(attr.raw, &mut value)
        .map_err(|offset| reader.flaw("invalid XML entity", attr.at + offset))?;
    Ok(value)
}

fn run_number(path: &str) -> Option<u64> {
    let (run, suffix) = path
        .strip_prefix("//trace-toc[1]/run[")?
        .split_once("]/data[1]/table[")?;
    let table = count(suffix.strip_suffix(']')?)?;
    let run = count(run)?;
    (run > 0 && table > 0).then_some(run)
}

fn columns(reader: &mut Reader<'_>, expected: &[&str], tags: &[&str]) -> Result<(), Flaw> {
    for (&column, &tag) in expected.iter().zip(tags) {
        open(reader, "col")?;
        let at = open(reader, "mnemonic")?;
        let name = scalar(reader, at)?;
        if name != column {
            return Err(format!("unsupported hitch column: expected {column}, got {name}").into());
        }
        // These are labels, not the source of semantic column identity.
        let at = open(reader, "name")?;
        scalar(reader, at)?;
        let at = open(reader, "engineering-type")?;
        if scalar(reader, at)? != tag {
            return Err(reader.flaw("unsupported hitch column type", at));
        }
        close(reader)?;
    }
    close(reader)
}

fn number(cell: &Cell) -> Result<u64, Flaw> {
    if let Cell::Number(value) = cell {
        Ok(*value)
    } else {
        Err("missing numeric hitch column".into())
    }
}
fn text(cell: &Cell) -> Result<Rc<str>, Flaw> {
    if let Cell::Text(value) = cell
        && !value.is_empty()
    {
        return Ok(Rc::clone(value));
    }
    Err("missing hitch identity text".into())
}
fn key_and_range(cells: &[Cell], run: u64, display: usize) -> Result<(Key, Range<u64>), Flaw> {
    let Cell::Process { pid, device } = &cells[2] else {
        return Err("missing hitch process".into());
    };
    let swap = u32::try_from(number(&cells[4])?).map_err(|_| Flaw::from("invalid hitch swap"))?;
    let start = number(&cells[0])?;
    let end = start
        .checked_add(number(&cells[1])?)
        .filter(|end| *end > start)
        .ok_or_else(|| Flaw::from("empty or overflowing hitch interval"))?;
    Ok((
        Key {
            run,
            pid: *pid,
            device_session: Rc::clone(device),
            display: text(&cells[display])?,
            swap,
        },
        start..end,
    ))
}

fn export(reader: &mut Reader<'_>, bounds: Bounds) -> Result<(u64, Rows), Flaw> {
    let at = open(reader, "node")?;
    let path = one_attribute(reader, "xpath", at)?;
    let run = run_number(&path).ok_or_else(|| reader.flaw("unsupported hitch run xpath", at))?;
    let at = open(reader, "schema")?;
    let schema = one_attribute(reader, "name", at)?;
    let (expected, tags, hitches) = match schema.as_str() {
        "hitches" => (HITCH_COLUMNS, HITCH_TAGS, true),
        "hitches-updates" => (UPDATE_COLUMNS, UPDATE_TAGS, false),
        _ => return Err(reader.flaw("expected hitches or hitches-updates schema", at)),
    };
    columns(reader, expected, tags)?;
    let mut values = Values::new(bounds);
    let mut row_budget = Budget::new(bounds.rows, "hitch export rows");
    let mut rows = if hitches {
        Rows::Hitches(Vec::new())
    } else {
        Rows::Updates(Vec::new())
    };
    let mut cells = Vec::with_capacity(tags.len());
    loop {
        let at = match next_nonspace(reader)? {
            Event::Open { name: "row", at } => at,
            Event::Close => break,
            _ => return Err("bad hitch export row".into()),
        };
        row_budget.take(1).map_err(|what| reader.flaw(&what, at))?;
        cells.clear();
        for &tag in tags {
            match next_nonspace(reader)? {
                Event::Open { name, at } if name == tag || name == "sentinel" => {
                    cells.push(values.read(reader, name, at)?);
                }
                _ => return Err(reader.flaw("unexpected hitch row element", at)),
            }
        }
        close(reader)?;
        match &mut rows {
            Rows::Hitches(hitches) => {
                if number(&cells[3])? != 0 {
                    hitches.push(Hitch::System);
                } else if [0, 1, 2, 4, 6]
                    .iter()
                    .any(|&index| cells[index] == Cell::Empty)
                {
                    // An app row without identity or timing proves no association.
                    hitches.push(Hitch::Unmatched);
                } else {
                    let (key, range) = key_and_range(&cells, run, 6)?;
                    hitches.push(Hitch::App { key, range });
                }
            }
            Rows::Updates(updates) => {
                // Nested rows are never candidates for an outer update.
                if number(&cells[7])? != 0 {
                    continue;
                }
                let (key, range) = key_and_range(&cells, run, 3)?;
                updates.push(Update {
                    key,
                    range,
                    surface: u32::try_from(number(&cells[5])?)
                        .map_err(|_| Flaw::from("invalid surface id"))?,
                    containment: u32::try_from(number(&cells[7])?)
                        .map_err(|_| Flaw::from("invalid containment level"))?,
                });
            }
        }
    }
    close(reader)?;
    Ok((run, rows))
}

fn read_join(xml: &str) -> Result<Joined, Flaw> {
    join_with_bounds(xml, BOUNDS, None)
}
fn join_with_bounds(xml: &str, bounds: Bounds, expected_run: Option<u64>) -> Result<Joined, Flaw> {
    let mut reader = Reader::new(xml);
    open(&mut reader, "trace-query-result")?;
    let (run, first) = export(&mut reader, bounds)?;
    if expected_run.is_some_and(|expected| run != expected) {
        return Err("hitch export does not describe the requested run".into());
    }
    match next_nonspace(&mut reader)? {
        Event::Open {
            name: "trace-query-result",
            ..
        } => {}
        _ => return Err("one hitches and one hitches-updates export are required".into()),
    }
    let (second_run, second) = export(&mut reader, bounds)?;
    if run != second_run || !matches!(next_nonspace(&mut reader)?, Event::End) {
        return Err("hitch exports must describe exactly the same one run".into());
    }
    match (first, second) {
        (Rows::Hitches(h), Rows::Updates(u)) | (Rows::Updates(u), Rows::Hitches(h)) => {
            Ok(join(u, h))
        }
        _ => Err("one hitches and one hitches-updates export are required".into()),
    }
}

#[cfg(test)]
mod export_tests {
    use super::*;
    const H: &str = include_str!("../../tests/fixtures/instruments/hitches.xml");
    const U: &str = include_str!("../../tests/fixtures/instruments/hitches-updates.xml");

    #[test]
    fn actual_exports_join_with_file_local_refs_and_exact_run() {
        let joined = read_join(&format!("{H}{U}")).unwrap();
        assert_eq!(joined.matches.len(), 1);
        let m = &joined.matches[0];
        assert_eq!(m.update.range, 3_728_715_750..3_748_635_583);
        assert_eq!(
            (
                m.update.key.pid,
                m.update.key.swap,
                m.update.surface,
                m.hitches,
                m.hitch_duration
            ),
            (42, 3_458_058, 92, 1, 8_333_250)
        );
        assert_eq!(joined.unmatched, 1);
        assert_eq!(joined, read_join(&format!("{U}{H}")).unwrap());
        for bad in [
            format!("{H}{}", U.replace("run[1]", "run[2]")),
            format!("{H}{}", U.replace("ref=\"1\"", "ref=\"99999\"")),
            format!("{H}{H}"),
            H.to_owned(),
            format!(
                "{H}{}",
                U.replace("<mnemonic>swap-id</mnemonic>", "<mnemonic>other</mnemonic>")
            ),
        ] {
            assert!(read_join(&bad).is_err());
        }
    }
}

/// Inspect just the first table header. Ordinary Time Profiler and
/// signpost exports stay on the existing decoder; no full extra scan.
#[inline(never)]
pub(crate) fn recognizes(text: &str) -> bool {
    fn schema(text: &str) -> Result<String, Flaw> {
        let mut reader = Reader::new(text);
        open(&mut reader, "trace-query-result")?;
        open(&mut reader, "node")?;
        let at = open(&mut reader, "schema")?;
        one_attribute(&mut reader, "name", at)
    }
    matches!(schema(text).as_deref(), Ok("hitches" | "hitches-updates"))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Group {
    pid: u64,
    device: Rc<str>,
    display: Rc<str>,
}
impl From<&Key> for Group {
    fn from(key: &Key) -> Self {
        Self {
            pid: key.pid,
            device: Rc::clone(&key.device_session),
            display: Rc::clone(&key.display),
        }
    }
}

struct Lanes {
    symbol: SymbolId,
    name: String,
    // Each lane holds non-overlapping updates. The span query takes the
    // union across lanes, so simultaneous surfaces never double count.
    tracks: BinaryHeap<Reverse<(u64, TrackId)>>,
}

#[inline(never)]
pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    let joined = read_join(text)?;
    build(joined, limits)
}

pub(crate) fn read_for_run(text: &str, limits: Limits, run: u32) -> Result<Profile, Flaw> {
    build(
        join_with_bounds(text, BOUNDS, Some(u64::from(run)))?,
        limits,
    )
}

fn build(joined: Joined, limits: Limits) -> Result<Profile, Flaw> {
    if joined.matches.is_empty() {
        return Err(format!(
            "valid hitch exports, no matched app updates ({} unmatched, {} ambiguous, {} system hitches)",
            joined.unmatched, joined.ambiguous, joined.system
        ).into());
    }
    let mut builder = Builder::with_limits(super::FORMAT, limits);
    let mut groups: BTreeMap<Group, Lanes> = BTreeMap::new();
    let matched = joined.matches.len();
    let (mut hitches, mut duration) = (0usize, 0u128);
    for m in joined.matches {
        let group = Group::from(&m.update.key);
        let lanes = match groups.entry(group.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                let name = format!(
                    "hitched-update pid {} device {:?} display {:?}",
                    group.pid, group.device, group.display
                );
                let symbol = builder.symbol(SymbolRef::new(&name))?;
                entry.insert(Lanes {
                    symbol,
                    name,
                    tracks: BinaryHeap::new(),
                })
            }
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        };
        let range = m.update.range;
        let track = if lanes
            .tracks
            .peek()
            .is_some_and(|Reverse((end, _))| *end <= range.start)
        {
            let Reverse((_, track)) = lanes.tracks.pop().expect("available lane");
            track
        } else {
            let name = format!("{} · lane {}", lanes.name, lanes.tracks.len() + 1);
            builder.track(
                TrackSpec::new(&name, Kind::Intervals, Unit::Time).thread(Some(group.pid), None),
            )?
        };
        let label = format!(
            "swap {}; surface {}; {} hitch(es); hitch duration {} ns",
            m.update.key.swap, m.update.surface, m.hitches, m.hitch_duration
        );
        builder.span(track, range.clone(), lanes.symbol, Some(&label))?;
        lanes.tracks.push(Reverse((range.end, track)));
        hitches += m.hitches;
        duration += m.hitch_duration;
    }
    builder.note(format!("Hitch joins: {matched} matched outer updates, {hitches} matched app hitches, {duration} ns summed hitch duration; {} unmatched, {} ambiguous, {} system hitches excluded.",joined.unmatched,joined.ambiguous,joined.system));
    builder.note("Update intervals are associated by run, device session, PID, display and swap. The exports must originate in the same capture; a run number alone cannot establish that. No thread is identified. Select the CPU track explicitly with --track, and use the qualified span name. Sample weight, update duration and hitch duration are different quantities; this is not causal attribution.");
    Ok(builder.finish()?)
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    const H: &str = include_str!("../../tests/fixtures/instruments/hitches.xml");
    const U: &str = include_str!("../../tests/fixtures/instruments/hitches-updates.xml");

    #[test]
    fn empty_and_system_only_pairs_are_distinct_from_missing_exports() {
        let no_rows = format!(
            "{}{}",
            H.split_once("<row>").unwrap().0,
            "</node></trace-query-result>"
        );
        let valid = read(&format!("{no_rows}{U}"), Limits::default()).unwrap_err();
        assert!(valid.in_format(super::super::FORMAT).to_string().contains("valid hitch exports, no matched app updates (0 unmatched, 0 ambiguous, 0 system hitches)"));
        let missing = read(&no_rows, Limits::default()).unwrap_err();
        assert!(
            !missing
                .in_format(super::super::FORMAT)
                .to_string()
                .contains("valid hitch exports")
        );
        let system_row = "<row><sentinel/><sentinel/><sentinel/><boolean>1</boolean><sentinel/><sentinel/><sentinel/><sentinel/></row>";
        let system = no_rows.replace("</node>", &format!("{system_row}</node>"));
        let valid = read(&format!("{system}{U}"), Limits::default()).unwrap_err();
        assert!(
            valid
                .in_format(super::super::FORMAT)
                .to_string()
                .contains("1 system hitches")
        );
    }

    #[test]
    fn matching_requires_expected_column_types_and_complete_app_keys() {
        let bad = U.replace(
            "<engineering-type>display-name</engineering-type>",
            "<engineering-type>uint32</engineering-type>",
        );
        assert!(read_join(&format!("{H}{bad}")).is_err());
        let incomplete = H
            .replace(
                "<display-name id=\"9\" fmt=\"Display 1\">Display 1</display-name>",
                "<sentinel/>",
            )
            .replace(
                "<display-name ref=\"9\"/>",
                "<display-name>Display 1</display-name>",
            );
        let actual = read_join(&format!("{incomplete}{U}")).unwrap();
        assert_eq!(actual.matches, []);
        assert_eq!(actual.unmatched, 2);
        let bad = U.replace("<uint32 id=\"8\" fmt=\"92\">92</uint32>", "<sentinel/>");
        assert!(
            read_join(&format!("{H}{bad}"))
                .unwrap_err()
                .in_format(super::super::FORMAT)
                .to_string()
                .contains("missing numeric hitch column")
        );
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::*;
    const H: &str = include_str!("../../tests/fixtures/instruments/hitches.xml");
    const U: &str = include_str!("../../tests/fixtures/instruments/hitches-updates.xml");

    #[test]
    fn independent_budgets_refuse_before_retaining_extra_rows_or_values() {
        let both = format!("{H}{U}");
        for (bounds, expected) in [
            (
                Bounds { rows: 1, ..BOUNDS },
                "more than 1 hitch export rows",
            ),
            (Bounds { ids: 2, ..BOUNDS }, "more than 2 hitch export ids"),
            (
                Bounds {
                    text_bytes: 2,
                    ..BOUNDS
                },
                "more than 2 hitch export text bytes",
            ),
        ] {
            let error = join_with_bounds(&both, bounds, None)
                .unwrap_err()
                .in_format(super::super::FORMAT)
                .to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn refs_do_not_cross_exports_and_nested_missing_identity_is_irrelevant() {
        let extra = r#"<row><start-time id="20">10</start-time><sentinel/><sentinel/><boolean>1</boolean><sentinel/><sentinel/><sentinel/><sentinel/></row>"#;
        let h = H.replace("</node>", &format!("{extra}</node>"));
        assert!(read_join(&format!("{h}{U}")).is_ok());
        let u = U.replace("<start-time ref=\"1\"/>", "<start-time ref=\"20\"/>");
        let error = read_join(&format!("{h}{u}"))
            .unwrap_err()
            .in_format(super::super::FORMAT)
            .to_string();
        assert!(
            error.contains("unresolved or mistyped hitch ref"),
            "{error}"
        );
        let nested = "<row><sentinel/><sentinel/><sentinel/><sentinel/><sentinel/><sentinel/><sentinel/><uint32>1</uint32><sentinel/></row>";
        let u = U.replace("</node>", &format!("{nested}</node>"));
        let joined = read_join(&format!("{H}{u}")).unwrap();
        assert_eq!(joined.matches.len(), 1);
    }
}
