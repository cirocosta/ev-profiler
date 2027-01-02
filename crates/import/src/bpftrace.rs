//! The maps that bpftrace prints, as text or as JSON. A map whose key
//! holds a stack is a weighted list of call paths. The output says
//! neither what a value measures nor which function aggregated it, so the
//! unit comes from the name of the map and nothing else is assumed.

use crate::budget::Budget;
use crate::demangle::demangle_rest;
use crate::error::Flaw;
use crate::json::{Json, ValueKind};
use crate::position::Position;
use crate::text::{count, file_name};
use evp_model::{Builder, Kind, Limits, PathId, Profile, SymbolOrigin, SymbolRef, TrackSpec, Unit};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

pub(crate) const FORMAT: &str = "bpftrace";

/// bpftrace has no bound of its own. names go into notes and messages.
const MAX_MAP_NAME: usize = 256;
/// how the text form indents a function of a stack.
const INDENT: &str = "        ";
/// The module of the frame that holds the scalar parts of a key.
const KEY_MODULE: &str = "[map key]";

/// What bpftrace prints when a probe could not store a value, such as in
/// a map that is full. Other warnings are about the program.
const FAILED_HELPER: &str = "Additional Info - helper: ";

const NO_STACK: &str = "its key holds no stack";
const NO_INTEGER: &str = "its values are not integers, and only a count or a sum is a weight";
const MANY_STACKS: &str = "its key holds more than two stacks, which are not one call path";
const SAME_SIDE: &str = "its key holds two stacks of the kernel or two of the program, \
     which are not one call path";
const OTHER_STACK: &str = "a stack in its key is not in stack mode bpftrace or perf, \
     or it is inside a tuple";
const LINE_BREAK: &str = "a string in its key holds a line break, which JSON writes like the \
     start of a stack. Save the text output instead, or leave the string out of the key";
const PERF_IN_JSON: &str = "its stacks are in stack mode perf, which loses its spaces in JSON. \
     Save the text output instead";

/// The types of the objects that bpftrace writes. It has names for
/// more kinds of output than a map.
pub(crate) const TYPES: [&str; 14] = [
    "attached_probes",
    "cat",
    "errorf",
    "helper_error",
    "hist",
    "join",
    "lost_events",
    "map",
    "printf",
    "stats",
    "syscall",
    "time",
    "tseries",
    "value",
];

/// Whether any line starts an entry of a map that has a key. Before it can
/// be what the program printed.
pub(crate) fn looks_like(text: &str) -> bool {
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if starts_entry(line, lines.peek().copied().unwrap_or_default()) {
            return true;
        }
    }
    false
}

/// Whether the first line that is not empty starts an entry.
pub(crate) fn starts(text: &str) -> bool {
    let mut lines = text.lines().skip_while(|line| line.trim().is_empty());
    lines
        .next()
        .is_some_and(|line| starts_entry(line, lines.next().unwrap_or_default()))
}

/// The key ends on the same line, before an integer or a histogram, or a
/// stack starts on the next.
fn starts_entry(line: &str, next: &str) -> bool {
    let Some(key) = header(line).and_then(|(_, rest)| rest.strip_prefix('[')) else {
        return false;
    };
    let key = key.trim_end();
    integer_at_end(line).is_some()
        || key.ends_with("]:")
        || (key.is_empty() || key.ends_with(','))
            && (next.starts_with(INDENT) || next.starts_with(['\t', ',', ']']) || is_address(next))
}

/// The name of the map on the first line of an entry, with its `@`, and
/// what follows: `[` and a key, or `:` and the value of a map without one.
fn header(line: &str) -> Option<(&str, &str)> {
    let name = line.strip_prefix('@')?;
    let len = name.bytes().take_while(|&b| in_name(b)).count();
    let (name, rest) = line.split_at(1 + len);
    (rest.starts_with('[') || rest.starts_with(": ") || rest.trim_end() == ":")
        .then_some((name, rest))
}

fn in_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// What the last word of the name of a map says about its values, and
/// what one of them is in the unit of the model.
fn unit(name: &str) -> (Unit, u64) {
    match name.trim_start_matches('@').rsplit('_').next() {
        Some("ns") => (Unit::Time, 1),
        Some("us") => (Unit::Time, 1_000),
        Some("ms") => (Unit::Time, 1_000_000),
        Some("bytes") => (Unit::Bytes, 1),
        _ => (Unit::Count, 1),
    }
}

struct Entry<'a> {
    key: Cow<'a, str>,
    weight: u64,
    /// where the entry starts in the text.
    at: usize,
}

struct Map<'a> {
    name: Cow<'a, str>,
    entries: Vec<Entry<'a>>,
    negative: usize,
    /// why the map is no measurement of call paths.
    problem: Option<&'static str>,
    /// where the map starts for a second time.
    again: Option<usize>,
    /// where a value is smaller than the one before. A print of a map is
    /// sorted from the smallest value, if none is negative.
    smaller: Option<usize>,
}

impl Map<'_> {
    fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.negative == 0
    }

    /// How many entries have a key that an entry before them has. bpftrace
    /// keeps the stacks of two processes apart that are written the same.
    fn repeats(&self) -> usize {
        let mut seen = HashSet::new();
        let keys = self.entries.iter();
        keys.filter(|entry| !seen.insert(&*entry.key)).count()
    }

    /// A print of the map starts at `at`.
    fn starts(&mut self, at: usize) {
        if !self.is_empty() {
            self.again.get_or_insert(at);
        }
    }
}

/// Everything that was printed, before it is known how the two stacks of
/// a key go together: the evidence can be in any entry of a map.
struct Maps<'a> {
    all: Vec<Map<'a>>,
    by_name: HashMap<Cow<'a, str>, usize>,
    /// the map that the last entry belongs to and the value of that entry,
    /// until something else is printed.
    open: Option<(usize, i128)>,
    names: Budget,
    entries: Budget,
    /// lines or events that say that something was lost.
    lost: usize,
    /// what the program printed besides its maps.
    other: usize,
}

impl<'a> Maps<'a> {
    fn new(limits: &Limits) -> Self {
        Self {
            all: Vec::new(),
            by_name: HashMap::new(),
            open: None,
            names: Budget::new(limits.tracks, "bpftrace maps"),
            entries: Budget::new(limits.records, "entries of bpftrace maps"),
            lost: 0,
            other: 0,
        }
    }

    fn map(&mut self, name: Cow<'a, str>) -> Result<usize, Flaw> {
        if let Some(&map) = self.by_name.get(&name) {
            return Ok(map);
        }
        if name.len() > MAX_MAP_NAME {
            return Err(format!("the name of a map is longer than {MAX_MAP_NAME} bytes").into());
        }
        self.names.take(1)?;
        let map = self.all.len();
        self.by_name.insert(name.clone(), map);
        self.all.push(Map {
            name,
            entries: Vec::new(),
            negative: 0,
            problem: None,
            again: None,
            smaller: None,
        });
        Ok(map)
    }

    /// The map is no measurement. The first reason is the one that is told.
    fn leave_out(&mut self, map: usize, why: &'static str) {
        let map = &mut self.all[map];
        map.problem.get_or_insert(why);
        map.entries = Vec::new();
    }

    fn add(&mut self, map: usize, key: Cow<'a, str>, value: i128, at: usize) -> Result<(), Flaw> {
        let to = &mut self.all[map];
        if to.problem.is_some() {
            return Ok(());
        }
        if value < 0 {
            to.negative += 1;
        } else if value > 0 {
            let weight =
                u64::try_from(value).map_err(|_| "a value of a map is larger than 64 bits")?;
            self.entries.take(1)?;
            to.entries.push(Entry { key, weight, at });
        }
        Ok(())
    }
}

/// an integer as bpftrace prints it, or nothing.
fn integer(text: &str) -> Option<i128> {
    match text.strip_prefix('-') {
        Some(digits) => count(digits).map(|number| -i128::from(number)),
        None => count(text).map(i128::from),
    }
}

/// The line at `at` without its end, and where the next one starts.
fn line_at(text: &str, at: usize) -> Option<(&str, usize)> {
    let rest = text.get(at..).filter(|rest| !rest.is_empty())?;
    let line = rest.split_inclusive('\n').next()?;
    Some((line.trim_end_matches(['\n', '\r']), at + line.len()))
}

/// Where the key that starts at `from` ends, its value, and where the
/// line after the value starts.
fn close(text: &str, from: usize) -> Option<(usize, &str, usize)> {
    let mut at = from;
    while let Some((line, next)) = line_at(text, at) {
        let first = at == from;
        // most lines are functions of a stack, and they end in an offset.
        if let Some(end) = integer_at_end(line) {
            return Some((at + end, line[end + 3..].trim(), next));
        }
        // a function can have a name such as `operator[]`.
        let in_stack = !first && (line.starts_with(INDENT) || line.starts_with('\t'));
        if !in_stack {
            if !first && header(line).is_some() {
                return None;
            }
            // from the end: a string in the key can hold a bracket.
            if let Some(end) = line.rfind("]: ") {
                return Some((at + end, line[end + 3..].trim(), next));
            }
            if let Some(key) = line.trim_end().strip_suffix("]:") {
                return Some((at + key.len(), "", next));
            }
        }
        at = next;
    }
    None
}

/// Where a line that ends with an integer value has the end of the key.
fn integer_at_end(line: &str) -> Option<usize> {
    let rest = line.trim_end();
    let key = rest.trim_end_matches(|c: char| c.is_ascii_digit());
    if key.len() == rest.len() {
        return None;
    }
    let key = key.strip_suffix('-').unwrap_or(key);
    key.strip_suffix("]: ").map(str::len)
}

fn read_text<'a>(text: &'a str, maps: &mut Maps<'a>) -> Result<(), Flaw> {
    let mut at = 0;
    // a histogram or a stack follows the line that names its map, up to an
    // empty line.
    let mut in_value = false;
    let mut weights = false;
    while let Some((line, next)) = line_at(text, at) {
        let Some((name, rest)) = header(line) else {
            maps.open = None;
            if line.trim().is_empty() {
                in_value = false;
            } else if weights && integer_at_end(line).is_some() {
                // the entry before it was not the whole one.
                let line = Position::of(text, at).line;
                return Err(format!(
                    "line {line} ends a key that no line starts. A string in a key holds what \
                     ends a key and a line break: leave that string out of the key"
                )
                .into());
            } else if line.starts_with("Lost ") || line.starts_with(FAILED_HELPER) {
                maps.lost += 1;
            } else if !in_value && !line.starts_with("Attach") {
                maps.other += 1;
            }
            at = next;
            continue;
        };
        let map = maps.map(name.into())?;
        let from = at + name.len() + 1;
        let keyed = rest.starts_with('[');
        let (key, value, next) = if keyed {
            let (end, value, next) = close(text, from).ok_or_else(|| {
                let line = Position::of(text, at).line;
                format!("the key of the map entry on line {line} has no end")
            })?;
            (&text[from..end], value, next)
        } else {
            ("", rest[1..].trim(), next)
        };
        in_value = value.is_empty();
        if !keyed {
            maps.open = None;
            maps.leave_out(map, NO_STACK);
        } else if let Some(value) = integer(value) {
            weights = true;
            let to = &mut maps.all[map];
            match maps.open.replace((map, value)) {
                Some((open, last)) if open == map => {
                    if value < last {
                        to.smaller.get_or_insert(at);
                    }
                }
                _ => to.starts(at),
            }
            maps.add(map, key.into(), value, at)?;
        } else {
            maps.open = None;
            maps.leave_out(map, NO_INTEGER);
        }
        at = next;
    }
    Ok(())
}

/// One object for everything that is printed, each on its own line.
fn read_json<'a>(text: &'a str, maps: &mut Maps<'a>) -> Result<(), Flaw> {
    let mut json = Json::new(text).named("bpftrace JSON");
    while !json.ended() {
        let at = json.offset();
        let (mut kind, mut data) = (None, None);
        json.object()?;
        while let Some(key) = json.key()? {
            match &*key {
                "type" => kind = Some(json.string()?),
                "data" => data = Some(json.raw()?),
                _ => json.skip()?,
            }
        }
        let (Some(kind), data) = (kind, data) else {
            return Err(json.invalid_at(at));
        };
        match (&*kind, data) {
            ("map", Some(mut data)) => {
                data.object()?;
                while let Some(name) = data.key()? {
                    read_map(name, &mut data, at, maps)?;
                }
            }
            // what bpftrace prints of a map in any other way is a histogram
            // or statistics.
            ("hist" | "stats" | "tseries", Some(mut data)) => {
                data.object()?;
                while let Some(name) = data.key()? {
                    let map = maps.map(name)?;
                    maps.leave_out(map, NO_INTEGER);
                    data.skip()?;
                }
            }
            ("lost_events" | "helper_error", _) => maps.lost += 1,
            ("attached_probes", _) => {}
            _ => maps.other += 1,
        }
    }
    Ok(())
}

fn read_map<'a>(
    name: Cow<'a, str>,
    data: &mut Json<'a>,
    at: usize,
    maps: &mut Maps<'a>,
) -> Result<(), Flaw> {
    let map = maps.map(name)?;
    if data.peek()? != ValueKind::Object {
        maps.leave_out(map, NO_STACK);
        return data.skip();
    }
    maps.all[map].starts(at);
    data.object()?;
    while let Some(key) = data.key()? {
        if data.peek()? != ValueKind::Number {
            maps.leave_out(map, NO_INTEGER);
            data.skip()?;
            continue;
        }
        match integer(data.number()?) {
            Some(value) => maps.add(map, key, value, at)?,
            None => maps.leave_out(map, NO_INTEGER),
        }
    }
    Ok(())
}

/// A function of a stack, or the address of one without a name.
struct Frame<'k> {
    name: &'k str,
    module: &'k str,
    address: Option<u64>,
}

/// An address of at most 64 bits after `0x`.
fn address(text: &str) -> Option<u64> {
    let digits = text.strip_prefix("0x")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u64::from_str_radix(digits, 16).ok())?
}

/// `NAME+OFFSET` with the offset in decimal, or an address.
fn plain_frame(line: &str) -> Option<Frame<'_>> {
    if let Some(address) = address(line) {
        return Some(Frame {
            name: line,
            module: "",
            address: Some(address),
        });
    }
    let (name, offset) = line.rsplit_once('+')?;
    (!name.is_empty() && count(offset).is_some()).then_some(Frame {
        name,
        module: "",
        address: None,
    })
}

/// `PC NAME+OFFSET (IMAGE)`, where the name can be the address again.
fn perf_frame(line: &str) -> Option<Frame<'_>> {
    let (pc, rest) = line.split_once(' ')?;
    let pc = u64::from_str_radix(pc, 16).ok()?;
    // the image is last. only the kernel's functions come without one.
    let (name, image) = match rest.strip_suffix(')').and_then(|r| r.rsplit_once(" (")) {
        Some((name, image)) if image != "[unknown]" => (name, file_name(image)),
        Some((name, _)) => (name, ""),
        None => (rest, ""),
    };
    Some(Frame {
        module: image,
        address: Some(pc),
        ..plain_frame(name)?
    })
}

impl Frame<'_> {
    fn named(&self) -> bool {
        address(self.name).is_none()
    }

    /// Whether the kernel is entered through this function. One of them is
    /// at the outer end of every complete stack of the kernel.
    fn is_entry(&self) -> bool {
        const ENTRIES: [&str; 7] = [
            "el0t_",
            "el1h_",
            "entry_SYSCALL_",
            "asm_exc_",
            "asm_sysvec_",
            "ret_from_fork",
            "secondary_startup_",
        ];
        ENTRIES.iter().any(|entry| self.name.starts_with(entry))
    }

    /// The kernel has the upper half of the addresses.
    fn in_upper_half(&self) -> Option<bool> {
        self.address.map(|address| address >> 63 != 0)
    }
}

/// A key taken apart: the text between the stacks, and the stacks as they
/// are written, innermost function first.
#[derive(Default)]
struct Key<'k> {
    labels: Vec<&'k str>,
    stacks: Vec<Vec<Frame<'k>>>,
}

impl<'k> Key<'k> {
    /// A stack starts with a line feed and has one function a line. The
    /// line after it is empty at the end of the key and starts with a
    /// comma otherwise. Text has `, ` between two parts and JSON `,`.
    fn read(text: &'k str, json: bool) -> Result<Self, &'static str> {
        let mut key = Self::default();
        let mut from = 0;
        while let Some(start) = next_stack(text, from, json)? {
            if key.stacks.len() == 2 {
                return Err(MANY_STACKS);
            }
            // the comma before the stack.
            let label = text[from..start].trim_end();
            key.label(label.strip_suffix(',').unwrap_or(label));
            let mut stack = Vec::new();
            from = start + 1;
            loop {
                let (line, next) = line_at(text, from).unwrap_or(("", from));
                if line.starts_with(',') || next == from {
                    break;
                }
                stack.push(if let Some(line) = line.strip_prefix('\t') {
                    if json {
                        return Err(PERF_IN_JSON);
                    }
                    perf_frame(line.trim()).ok_or(OTHER_STACK)?
                } else if json || line.starts_with(INDENT) {
                    plain_frame(line.trim()).ok_or(OTHER_STACK)?
                } else {
                    return Err(OTHER_STACK);
                });
                from = next;
            }
            key.stacks.push(stack);
        }
        key.label(&text[from..]);
        if key.stacks.is_empty() {
            return Err(NO_STACK);
        }
        Ok(key)
    }

    /// The text beside the stacks. After one it starts with a comma.
    fn label(&mut self, text: &'k str) {
        let text = match text.strip_prefix(',') {
            Some(rest) if !self.stacks.is_empty() => rest,
            _ => text,
        };
        let text = text.trim();
        if !text.is_empty() {
            self.labels.push(text);
        }
    }
}

/// The line feed from `from` on that starts a stack. Any other is in a
/// string of the key.
fn next_stack(text: &str, from: usize, json: bool) -> Result<Option<usize>, &'static str> {
    for (at, _) in text[from..].match_indices('\n') {
        let at = from + at;
        let (before, after) = (&text[from..at], &text[at + 1..]);
        if json {
            return if before.is_empty() || before.ends_with(',') {
                Ok(Some(at))
            } else if before.ends_with('(') {
                Err(OTHER_STACK)
            } else {
                Err(LINE_BREAK)
            };
        }
        let line = after.lines().next().unwrap_or_default();
        let indented = line.starts_with(INDENT) || line.starts_with('\t');
        let function = match line.strip_prefix('\t') {
            Some(line) => perf_frame(line.trim()).is_some(),
            None => indented && plain_frame(line.trim()).is_some(),
        };
        let before = before.trim_end_matches('\r');
        // an editor may have removed the space at the end of the line.
        let apart =
            before.is_empty() || before.ends_with(", ") || function && before.ends_with(',');
        if apart && (indented || after.is_empty() || line.starts_with(',')) {
            return Ok(Some(at));
        }
        // in a tuple, or in another stack mode.
        if function || apart && is_address(line) {
            return Err(OTHER_STACK);
        }
    }
    Ok(None)
}

/// A line of a stack in mode `raw` or `build_id`, which is not read.
fn is_address(line: &str) -> bool {
    let hex = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit());
    match line.split_once(" 0x") {
        Some((build, offset)) => hex(build) && hex(offset),
        None => hex(line),
    }
}

/// What the keys of a map show about one of its stacks. Of the addresses
/// only the innermost counts, which is where the processor was. The others
/// come from walking the stack, and a broken frame pointer gives any number.
#[derive(Clone, Copy, Default)]
struct Evidence {
    /// stacks that have functions.
    stacks: usize,
    /// of these, the stacks with a function that enters the kernel.
    entered: usize,
    /// of these, the stacks that start in each half of the addresses.
    upper: usize,
    lower: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Kernel,
    User,
    Unknown,
}

impl Evidence {
    fn add(&mut self, stack: &[Frame]) {
        let Some(innermost) = stack.first() else {
            return;
        };
        self.stacks += 1;
        self.entered += usize::from(stack.iter().any(Frame::is_entry));
        match innermost.in_upper_half() {
            Some(true) => self.upper += 1,
            Some(false) => self.lower += 1,
            None => {}
        }
    }

    fn side(self) -> Side {
        let most = |some: usize| some > self.stacks / 2;
        match (self.entered > 0, most(self.lower)) {
            (true, false) => Side::Kernel,
            (false, true) => Side::User,
            (false, false) if most(self.upper) => Side::Kernel,
            // nothing shows it, or the names and the addresses contradict
            // each other.
            (false, false) | (true, true) => Side::Unknown,
        }
    }
}

/// Which stack of a key is the callee of the other, and whether the keys
/// show it. `None` when they are on the same side.
fn innermost([first, second]: [Evidence; 2]) -> Option<(usize, bool)> {
    match (first.side(), second.side()) {
        (Side::Kernel, Side::Kernel) | (Side::User, Side::User) => None,
        (Side::Kernel, _) => Some((0, true)),
        (_, Side::Kernel) => Some((1, true)),
        // the order does not matter when one of them has no functions.
        _ => Some((0, first.stacks == 0 || second.stacks == 0)),
    }
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    let json = text.trim_start().starts_with('{');
    let mut maps = Maps::new(&limits);
    if json {
        read_json(text, &mut maps)?;
    } else {
        read_text(text, &mut maps)?;
    }
    let mut builder = Builder::with_limits(FORMAT, limits);
    builder.note(
        "The unit of a map comes from its name, and its values are taken as counts or sums: \
         the output says neither.",
    );
    if maps.lost > 0 {
        builder.note(format!(
            "bpftrace reported lost events or values {} times: whether the maps are complete \
             is not known.",
            maps.lost
        ));
    }
    let mut left_out = Vec::new();
    let mut notes = Vec::new();
    // how many entries repeat a key, and the first map that has one.
    let mut repeated: (usize, Cow<str>) = (0, "".into());
    let mut usable = false;
    for map in maps.all {
        let problem = match map.problem {
            Some(problem) => Some(problem),
            None => build(&mut builder, &mut notes, &map, text, json)?,
        };
        if let Some(problem) = problem {
            left_out.push((map.name, problem));
            continue;
        }
        usable |= !map.entries.is_empty();
        // json has an event for each print, so that a second one was refused.
        let repeats = if json { 0 } else { map.repeats() };
        if repeated.0 == 0 {
            repeated.1 = map.name;
        }
        repeated.0 += repeats;
    }
    if !usable {
        return Err(match left_out.first() {
            Some((name, problem)) => format!("no map can be read. {name}: {problem}").into(),
            None => "no map holds a weight. Aggregate by stack, \
                     as in @[kstack, ustack] = count()"
                .into(),
        });
    }
    if repeated.0 > 0 {
        builder.note(format!(
            "{} entries repeat a key of their map, first of {}, and are added up. That is \
             right for stacks of several processes. It counts events more than once if the \
             map was printed more than once: print it once, when the recording ends.",
            repeated.0, repeated.1
        ));
    }
    for note in notes {
        builder.note(note);
    }
    for (name, problem) in left_out {
        builder.note(format!("Map {name} is left out: {problem}."));
    }
    if maps.other > 0 {
        builder.note(format!(
            "What was printed besides the maps is left out: {} lines or events.",
            maps.other
        ));
    }
    Ok(builder.finish()?)
}

/// Make a track of `map`, or say why it is none. Nothing is added for a
/// map of which one key cannot be read: the rest would not be all of it.
fn build(
    builder: &mut Builder,
    notes: &mut Vec<String>,
    map: &Map,
    text: &str,
    json: bool,
) -> Result<Option<&'static str>, Flaw> {
    if map.is_empty() {
        return Ok(None);
    }
    // an error is at most once in a run, and counts the lines to it.
    let line = |at| Position::of(text, at).line;
    let mut evidence = [Evidence::default(); 2];
    let mut nameless = 0;
    for entry in &map.entries {
        let key = match Key::read(&entry.key, json) {
            Ok(key) => key,
            Err(problem) => return Ok(Some(problem)),
        };
        for (evidence, stack) in evidence.iter_mut().zip(&key.stacks) {
            evidence.add(stack);
            nameless += usize::from(!stack.is_empty() && !stack.iter().any(Frame::named));
        }
    }
    let Some((inner, known)) = innermost(evidence) else {
        return Ok(Some(SAME_SIDE));
    };
    let smaller = map.smaller.filter(|_| map.negative == 0);
    if let Some(at) = map.again.or(smaller) {
        return Err(format!(
            "map {} is printed again on line {}. Whether two prints hold the same events is \
             not recorded: print it once, when the recording ends",
            map.name,
            line(at)
        )
        .into());
    }
    let (unit, scale) = unit(&map.name);
    // the event keeps the weights of two maps from being added up.
    let track = builder.track(TrackSpec::new(&map.name, Kind::Aggregate, unit).event(&map.name))?;
    for entry in &map.entries {
        let refused = |error| Flaw::Build(error, Some(line(entry.at)));
        let key = Key::read(&entry.key, json).expect("the key was read before");
        let mut path = PathId::ROOT;
        for label in &key.labels {
            let symbol = builder
                .symbol(SymbolRef::new(label).module(KEY_MODULE))
                .map_err(refused)?;
            path = builder.push(path, symbol).map_err(refused)?;
        }
        let outer = key.stacks.get(1 - inner);
        let inner = key.stacks.get(inner);
        let frames = outer.into_iter().chain(inner).flat_map(|s| s.iter().rev());
        let mut empty = true;
        for frame in frames {
            empty = false;
            let symbol = if frame.named() {
                builder.symbol(SymbolRef::new(&demangle_rest(frame.name)).module(frame.module))
            } else {
                builder.symbol(SymbolRef {
                    origin: SymbolOrigin::Absolute,
                    ..SymbolRef::new(frame.name).module(frame.module)
                })
            }
            .map_err(refused)?;
            path = builder.push(path, symbol).map_err(refused)?;
        }
        if empty {
            let symbol = builder
                .symbol(SymbolRef::new("[no stack]"))
                .map_err(refused)?;
            path = builder.push(path, symbol).map_err(refused)?;
        }
        let weight = entry.weight.checked_mul(scale).ok_or_else(|| {
            let line = line(entry.at);
            format!("the time on line {line} is longer than 64 bits of nanoseconds")
        })?;
        builder.add(track, weight, path).map_err(refused)?;
    }
    if !known {
        notes.push(format!(
            "Map {}: the keys do not show which stack is the kernel's. The first is read as called \
             by the second.",
            map.name
        ));
    }
    if nameless > 0 {
        notes.push(format!(
            "Map {}: {nameless} stacks have addresses and no names. bpftrace looks names up \
             when it prints, and the process must still run then.",
            map.name
        ));
    }
    if map.negative > 0 {
        notes.push(format!(
            "Map {}: {} negative values are left out.",
            map.name, map.negative
        ));
    }
    Ok(None)
}
