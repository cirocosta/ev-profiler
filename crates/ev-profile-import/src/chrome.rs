//! Trace Event JSON. Rules are TRACE-n and SPANS-n in
//! docs/spec/import-chrome.md.
//!
//! Events are read one at a time and sorted into threads and CPU
//! profiles. Nothing but symbols reaches the profile before the array
//! ends: metadata names a thread wherever it stands, begin and end
//! events pair up by time, and the chunks of a profile apply by time.

use crate::cpuprofile::{Cpu, Stats, aside, micros};
use crate::demangle::demangle;
use crate::error::Flaw;
use crate::json::{Json, Kind as Value, scaled_sum};
use ev_profile::{
    BuildError, Builder, Kind, Limits, PathId, Profile, SymbolId, SymbolRef, TrackId, TrackSpec,
    Unit,
};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::mem::take;

pub(crate) const FORMAT: &str = "chrome-trace";

/// JSON-27: the part that positional errors name.
const EVENTS: &str = "Chrome trace events";

/// TRACE-39
const MAX_EVENTS: u32 = 4_000_000;
const MAX_NAMES: usize = 16_384;
const MAX_LANES: usize = 16_384;
const MAX_NAME_BYTES: usize = 4096;
const MAX_ID_BYTES: usize = 256;

/// A member of an event. TRACE-42: its type is judged only by a rule
/// that uses it, and `null` is absent.
#[derive(Default)]
enum Field<T> {
    #[default]
    Absent,
    Wrong,
    Is(T),
}

/// Read a member that must be of one kind. `read` gives `None` for a
/// value of the right kind that still does not fit.
fn member<'a, T>(
    json: &mut Json<'a>,
    kind: Value,
    read: impl FnOnce(&mut Json<'a>) -> Result<Option<T>, Flaw>,
) -> Result<Field<T>, Flaw> {
    let found = json.peek()?;
    if found == kind {
        return Ok(read(json)?.map_or(Field::Wrong, Field::Is));
    }
    json.skip()?;
    Ok(if found == Value::Null {
        Field::Absent
    } else {
        Field::Wrong
    })
}

fn string<'a>(json: &mut Json<'a>) -> Result<Field<Cow<'a, str>>, Flaw> {
    member(json, Value::String, |json| json.string().map(Some))
}

/// A time as written. It is converted when a rule needs it (TRACE-7).
fn number<'a>(json: &mut Json<'a>) -> Result<Field<&'a str>, Flaw> {
    member(json, Value::Number, |json| json.number().map(Some))
}

/// TRACE-6: a process or thread id is a signed integer of 64 bits.
fn integer(json: &mut Json<'_>) -> Result<Field<i64>, Flaw> {
    member(json, Value::Number, |json| Ok(json.number()?.parse().ok()))
}

/// TRACE-30, TRACE-31: the id of a CPU profile as its raw text, which
/// is what tells two profiles apart.
fn id<'a>(json: &mut Json<'a>, text: &'a str) -> Result<Field<&'a str>, Flaw> {
    let kind = json.peek()?;
    let start = json.offset();
    let fits = if kind == Value::Number {
        json.number()?.parse::<u64>().is_ok()
    } else {
        json.skip()?;
        kind == Value::String
    };
    let raw = &text[start..json.offset()];
    Ok(match kind {
        Value::Null => Field::Absent,
        _ if fits && raw.len() <= MAX_ID_BYTES => Field::Is(raw),
        _ => Field::Wrong,
    })
}

/// Why one event is left out (TRACE-41), or why the import ends.
enum Skip {
    /// not an object, or a member that a rule uses has the wrong type.
    Shape,
    /// a member that a rule needs is absent.
    Missing,
    /// a time that is negative, not a number or too large (TRACE-16).
    Time,
    Fatal(Flaw),
}

impl From<Flaw> for Skip {
    fn from(flaw: Flaw) -> Self {
        Self::Fatal(flaw)
    }
}

impl From<BuildError> for Skip {
    fn from(error: BuildError) -> Self {
        Self::Fatal(error.into())
    }
}

/// How many events were left out for one reason, and where the first
/// one starts in the document.
#[derive(Default)]
struct Skipped {
    count: u64,
    first: usize,
}

/// TRACE-6: the members of one event that some rule reads.
#[derive(Default)]
struct Event<'a> {
    ph: Field<char>,
    pid: Field<i64>,
    tid: Field<i64>,
    name: Field<Cow<'a, str>>,
    cat: Field<Cow<'a, str>>,
    ts: Field<&'a str>,
    dur: Field<&'a str>,
    id: Field<&'a str>,
    args: Option<Json<'a>>,
}

/// A name or category for a symbol.
fn text<'e>(field: &'e Field<Cow<'_, str>>) -> Result<&'e str, Skip> {
    match field {
        Field::Is(text) => Ok(text),
        Field::Absent => Ok(""),
        Field::Wrong => Err(Skip::Shape),
    }
}

/// TRACE-18: an event without an id belongs to process or thread 0.
fn or_zero(field: &Field<i64>) -> Result<i64, Skip> {
    match *field {
        Field::Is(id) => Ok(id),
        Field::Absent => Ok(0),
        Field::Wrong => Err(Skip::Shape),
    }
}

impl<'a> Event<'a> {
    /// `text` is the document that `json` reads.
    fn read(json: &mut Json<'a>, text: &'a str) -> Result<Self, Flaw> {
        let mut event = Self::default();
        json.object()?;
        // JSON-37: a member that comes twice is replaced.
        while let Some(key) = json.key()? {
            match &*key {
                // TRACE-8: exactly one character.
                "ph" => {
                    event.ph = member(json, Value::String, |json| {
                        let ph = json.string()?;
                        let mut chars = ph.chars();
                        Ok(chars.next().filter(|_| chars.next().is_none()))
                    })?;
                }
                "pid" => event.pid = integer(json)?,
                "tid" => event.tid = integer(json)?,
                "name" => event.name = string(json)?,
                "cat" => event.cat = string(json)?,
                "ts" => event.ts = number(json)?,
                "dur" => event.dur = number(json)?,
                "id" => event.id = id(json, text)?,
                "args" => event.args = aside(json)?,
                _ => json.skip()?,
            }
        }
        Ok(event)
    }

    fn thread(&self) -> Result<(i64, i64), Skip> {
        Ok((or_zero(&self.pid)?, or_zero(&self.tid)?))
    }

    /// TRACE-14: `ts` in nanoseconds.
    fn at(&self) -> Result<u64, Skip> {
        match self.ts {
            Field::Is(ts) => micros(ts).ok_or(Skip::Time),
            Field::Absent => Err(Skip::Missing),
            Field::Wrong => Err(Skip::Time),
        }
    }

    /// TRACE-15: the end of a complete event is the exact sum of `ts`
    /// and `dur`, rounded once.
    fn end(&self) -> Result<u64, Skip> {
        match (&self.ts, &self.dur) {
            (Field::Is(ts), Field::Is(dur)) => scaled_sum(ts, dur, 3).ok_or(Skip::Time),
            (_, Field::Absent) => Err(Skip::Missing),
            _ => Err(Skip::Time),
        }
    }

    fn id(&self) -> Result<&'a str, Skip> {
        match self.id {
            Field::Is(id) => Ok(id),
            Field::Absent => Err(Skip::Missing),
            Field::Wrong => Err(Skip::Shape),
        }
    }

    fn args(&self) -> Result<Json<'a>, Skip> {
        self.args.clone().ok_or(Skip::Missing)
    }
}

/// A duration with both ends known. `order` grows with the place of its
/// event in the file (TRACE-12).
struct Span {
    start: u64,
    end: u64,
    order: u32,
    symbol: SymbolId,
}

/// A `B` event, or an `E` event, which has no symbol (TRACE-23).
#[derive(Clone, Copy)]
struct Edge {
    at: u64,
    order: u32,
    begin: Option<SymbolId>,
}

/// What one thread holds until the array ends.
struct Lane {
    pid: i64,
    tid: i64,
    spans: Vec<Span>,
    edges: Vec<Edge>,
    marks: Vec<(u64, SymbolId)>,
}

/// TRACE-30: a CPU profile that arrives as a header and chunks.
struct Chunked<'a> {
    pid: i64,
    /// the raw text of the id.
    id: &'a str,
    /// the thread and the time of the header (TRACE-32).
    header: Option<(i64, u64)>,
    /// a second header came.
    twice: bool,
    /// the time of each chunk and its `args`, in file order.
    chunks: Vec<(u64, Json<'a>)>,
}

/// TRACE-36: a CPU profile in one event.
struct Single<'a> {
    pid: i64,
    tid: i64,
    at: u64,
    args: Json<'a>,
}

/// One track of a thread while its spans are placed.
struct Row {
    track: TrackId,
    /// the open spans, outermost first: where each ends, and its path.
    open: Vec<(u64, PathId)>,
    /// samples cover this row up to here.
    written: u64,
}

/// SPANS-12: the tracks of one thread, kept so that the track for a
/// span is found without looking at every track.
struct Placement {
    rows: Vec<Row>,
    /// rows with an open span, by the end of the innermost one.
    busy: BTreeSet<(u64, usize)>,
    /// rows with nothing open.
    idle: BTreeSet<usize>,
}

impl Placement {
    fn new(main: TrackId) -> Self {
        Self {
            rows: vec![Row {
                track: main,
                open: Vec::new(),
                written: 0,
            }],
            busy: BTreeSet::new(),
            idle: BTreeSet::from([0]),
        }
    }

    /// SPANS-9: close every span that ends at or before `until`. The
    /// innermost span of a row ends first, so the earliest end of all
    /// rows is always the next to close. SPANS-5: a span that closes
    /// owned the time since its row was last written.
    fn close(&mut self, builder: &mut Builder, until: u64) -> Result<(), BuildError> {
        while let Some(&(end, at)) = self.busy.first()
            && end <= until
        {
            self.busy.pop_first();
            let row = &mut self.rows[at];
            let Some((_, path)) = row.open.pop() else {
                continue;
            };
            if row.written < end {
                builder.span(row.track, row.written..end, path)?;
            }
            row.written = end;
            match row.open.last() {
                Some(&(end, _)) => self.busy.insert((end, at)),
                None => self.idle.insert(at),
            };
        }
        Ok(())
    }

    /// SPANS-9: the row for a span, once [`Placement::close`] ran for its
    /// start. `None` when every row holds a span that it would cross.
    fn find(&mut self, builder: &mut Builder, span: &Span) -> Result<Option<usize>, BuildError> {
        // the innermost span that ends earliest among those that end
        // late enough, and the lowest row among equals.
        if let Some(&(end, at)) = self.busy.range((span.end, 0)..).next() {
            self.busy.remove(&(end, at));
            let row = &self.rows[at];
            // SPANS-5: the parent owned the time until its child starts.
            if let Some(&(_, parent)) = row.open.last()
                && row.written < span.start
            {
                builder.span(row.track, row.written..span.start, parent)?;
            }
            return Ok(Some(at));
        }
        Ok(self.idle.pop_first())
    }

    /// SPANS-3: open a span on a row, under the span that is open there.
    fn open(&mut self, builder: &mut Builder, at: usize, span: &Span) -> Result<(), BuildError> {
        let row = &mut self.rows[at];
        let parent = row.open.last().map_or(PathId::ROOT, |&(_, path)| path);
        row.open
            .push((span.end, builder.push(parent, span.symbol)?));
        row.written = span.start;
        self.busy.insert((span.end, at));
        Ok(())
    }
}

/// TRACE-45: a track says which thread it belongs to, as far as the
/// model can hold the ids.
fn spec<'s>(
    names: &'s Names<'_>,
    name: &'s str,
    (pid, tid): (i64, i64),
    kind: Kind,
    unit: Unit,
) -> TrackSpec<'s> {
    let process = names.get(&(pid, None)).map_or("", |name| &**name);
    TrackSpec::new(name, kind, unit)
        .thread(u64::try_from(pid).ok(), u64::try_from(tid).ok())
        .process(process)
}

/// TRACE-19: the names of threads, and of processes under no thread.
type Names<'a> = HashMap<(i64, Option<i64>), Cow<'a, str>>;

struct Trace<'a> {
    text: &'a str,
    builder: Builder,
    max_events: u32,
    /// TRACE-51: the events that were kept so far.
    kept: u32,
    names: Names<'a>,
    lanes: Vec<Lane>,
    lane_of: HashMap<(i64, i64), usize>,
    chunked: Vec<Chunked<'a>>,
    chunked_of: HashMap<(i64, &'a str), usize>,
    singles: Vec<Single<'a>>,
    /// JSON-40: the array stopped without its bracket.
    cut: bool,
    shape: Skipped,
    missing: Skipped,
    time: Skipped,
    unsupported: u64,
    unpaired: u64,
    overlaps: u64,
    incomplete: u64,
    broken: u64,
    /// why the first broken CPU profile could not be read.
    why: Option<Cow<'static, str>>,
    stats: Stats,
}

impl<'a> Trace<'a> {
    fn new(text: &'a str, limits: Limits, max_events: u32) -> Self {
        Self {
            text,
            builder: Builder::with_limits(FORMAT, limits),
            max_events,
            kept: 0,
            names: HashMap::new(),
            lanes: Vec::new(),
            lane_of: HashMap::new(),
            chunked: Vec::new(),
            chunked_of: HashMap::new(),
            singles: Vec::new(),
            cut: false,
            shape: Skipped::default(),
            missing: Skipped::default(),
            time: Skipped::default(),
            unsupported: 0,
            unpaired: 0,
            overlaps: 0,
            incomplete: 0,
            broken: 0,
            why: None,
            stats: Stats::default(),
        }
    }

    /// TRACE-1: every element of the array is an event. The array may
    /// stop without its bracket unless it must be `complete` (JSON-40).
    fn events(&mut self, json: &mut Json<'a>, complete: bool) -> Result<(), Flaw> {
        json.array()?;
        loop {
            if !complete && json.ended() {
                break;
            }
            if !json.element()? {
                return Ok(());
            }
            if !complete && json.ended() {
                break;
            }
            self.event(json)?;
        }
        self.cut = true;
        Ok(())
    }

    /// TRACE-12: one element, whatever it is.
    fn event(&mut self, json: &mut Json<'a>) -> Result<(), Flaw> {
        let kind = json.peek()?;
        let at = json.offset();
        let outcome = if kind == Value::Object {
            let event = Event::read(json, self.text)?;
            self.apply(&event)
        } else {
            // JSON-38
            json.skip()?;
            Err(Skip::Shape)
        };
        // TRACE-41: an event that cannot be used is counted, not fatal.
        let skipped = match outcome {
            Ok(()) => return Ok(()),
            Err(Skip::Fatal(flaw)) => return Err(flaw),
            Err(Skip::Shape) => &mut self.shape,
            Err(Skip::Missing) => &mut self.missing,
            Err(Skip::Time) => &mut self.time,
        };
        if skipped.count == 0 {
            skipped.first = at;
        }
        skipped.count += 1;
        Ok(())
    }

    /// TRACE-9: the first row that matches.
    fn apply(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let Field::Is(ph) = event.ph else {
            return Err(Skip::Shape);
        };
        let name = match &event.name {
            Field::Is(name) => &**name,
            _ => "",
        };
        match (ph, name) {
            ('M', "thread_name") => self.naming(event, true),
            ('M', "process_name") => self.naming(event, false),
            ('M', _) => Ok(()),
            ('P', "Profile") => self.header(event),
            ('P', "ProfileChunk") => self.chunk(event),
            ('P' | 'X' | 'I', "CpuProfile") => self.single(event),
            ('X', _) => self.complete(event),
            ('B' | 'E', _) => self.edge(event, ph == 'B'),
            ('i' | 'I' | 'R', _) => self.instant(event),
            // TRACE-10
            _ => {
                self.unsupported += 1;
                Ok(())
            }
        }
    }

    /// TRACE-19, TRACE-44: an event that names a thread or a process.
    fn naming(&mut self, event: &Event<'a>, thread: bool) -> Result<(), Skip> {
        let pid = or_zero(&event.pid)?;
        let tid = if thread {
            Some(or_zero(&event.tid)?)
        } else {
            None
        };
        let Some(args) = &event.args else {
            return Ok(());
        };
        // TRACE-44: nothing here can fail, since `args` is known to be
        // well formed from when it was set aside.
        let mut args = args.clone();
        if args.peek()? != Value::Object {
            return Err(Skip::Shape);
        }
        let mut name = Field::Absent;
        args.object()?;
        while let Some(key) = args.key()? {
            if key == "name" {
                name = string(&mut args)?;
            } else {
                args.skip()?;
            }
        }
        let name = match name {
            Field::Is(name) if !name.trim().is_empty() => name,
            Field::Wrong => return Err(Skip::Shape),
            _ => return Ok(()),
        };
        // TRACE-39
        if name.len() > MAX_NAME_BYTES {
            let limit = format!("a thread or process name is longer than {MAX_NAME_BYTES} bytes");
            return Err(Skip::Fatal(limit.into()));
        }
        if self.names.len() == MAX_NAMES && !self.names.contains_key(&(pid, tid)) {
            let limit = format!("more than {MAX_NAMES} named threads and processes");
            return Err(Skip::Fatal(limit.into()));
        }
        // a later name replaces an earlier one.
        self.names.insert((pid, tid), name);
        Ok(())
    }

    /// TRACE-51: take room for one event that is kept. Gives its place
    /// among the kept events, which follows the order of the file.
    fn keep(&mut self) -> Result<u32, Skip> {
        if self.kept == self.max_events {
            let limit = format!("more than {} trace events to keep", self.max_events);
            return Err(Skip::Fatal(limit.into()));
        }
        self.kept += 1;
        Ok(self.kept)
    }

    /// TRACE-39: threads and CPU profiles share one budget.
    fn room(&self) -> Result<(), Skip> {
        if self.lanes.len() + self.chunked.len() + self.singles.len() < MAX_LANES {
            return Ok(());
        }
        let limit = format!("more than {MAX_LANES} threads and CPU profiles");
        Err(Skip::Fatal(limit.into()))
    }

    fn lane(&mut self, (pid, tid): (i64, i64)) -> Result<&mut Lane, Skip> {
        let at = if let Some(&at) = self.lane_of.get(&(pid, tid)) {
            at
        } else {
            self.room()?;
            self.lane_of.insert((pid, tid), self.lanes.len());
            self.lanes.push(Lane {
                pid,
                tid,
                spans: Vec::new(),
                edges: Vec::new(),
                marks: Vec::new(),
            });
            self.lanes.len() - 1
        };
        Ok(&mut self.lanes[at])
    }

    /// TRACE-26, TRACE-43: the name is the symbol, the category its
    /// module.
    fn symbol(&mut self, event: &Event<'_>) -> Result<SymbolId, Skip> {
        let (name, module) = (text(&event.name)?, text(&event.cat)?);
        let name = if name.trim().is_empty() {
            "(unnamed)".into()
        } else {
            demangle(name)
        };
        Ok(self.builder.symbol(SymbolRef::new(&name).module(module))?)
    }

    /// TRACE-22
    fn complete(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let thread = event.thread()?;
        let (start, end) = (event.at()?, event.end()?);
        let symbol = self.symbol(event)?;
        let order = self.keep()?;
        let lane = self.lane(thread)?;
        if start == end {
            lane.marks.push((start, symbol));
        } else {
            lane.spans.push(Span {
                start,
                end,
                order,
                symbol,
            });
        }
        Ok(())
    }

    /// TRACE-23: the name and category of an `E` are not read.
    fn edge(&mut self, event: &Event<'a>, begin: bool) -> Result<(), Skip> {
        let thread = event.thread()?;
        let at = event.at()?;
        let begin = if begin {
            Some(self.symbol(event)?)
        } else {
            None
        };
        let order = self.keep()?;
        self.lane(thread)?.edges.push(Edge { at, order, begin });
        Ok(())
    }

    /// TRACE-25
    fn instant(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let thread = event.thread()?;
        let at = event.at()?;
        let symbol = self.symbol(event)?;
        self.keep()?;
        self.lane(thread)?.marks.push((at, symbol));
        Ok(())
    }

    /// TRACE-30: the profile that a header or chunk belongs to. `tid` is
    /// not part of the key.
    fn profile(&mut self, pid: i64, id: &'a str) -> Result<&mut Chunked<'a>, Skip> {
        let at = if let Some(&at) = self.chunked_of.get(&(pid, id)) {
            at
        } else {
            self.room()?;
            self.chunked_of.insert((pid, id), self.chunked.len());
            self.chunked.push(Chunked {
                pid,
                id,
                header: None,
                twice: false,
                chunks: Vec::new(),
            });
            self.chunked.len() - 1
        };
        Ok(&mut self.chunked[at])
    }

    /// TRACE-32: the header owns the thread and the start.
    fn header(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let (pid, tid) = event.thread()?;
        let (id, at) = (event.id()?, event.at()?);
        let profile = self.profile(pid, id)?;
        profile.twice |= profile.header.replace((tid, at)).is_some();
        Ok(())
    }

    /// TRACE-33: the `tid` of a chunk is not read.
    fn chunk(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let pid = or_zero(&event.pid)?;
        let (id, at, args) = (event.id()?, event.at()?, event.args()?);
        self.keep()?;
        self.profile(pid, id)?.chunks.push((at, args));
        Ok(())
    }

    /// TRACE-36
    fn single(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let (pid, tid) = event.thread()?;
        let (at, args) = (event.at()?, event.args()?);
        self.room()?;
        self.singles.push(Single { pid, tid, at, args });
        Ok(())
    }

    /// TRACE-20
    fn label(&self, pid: i64, tid: i64) -> String {
        let thread = self.names.get(&(pid, Some(tid)));
        let thread = thread.map_or("Thread", |name| &**name);
        let process = self.names.get(&(pid, None));
        let process = process.map_or("Process", |name| &**name);
        format!("{thread} {tid} · {process} {pid}")
    }

    /// TRACE-28: one group of tracks per thread, by process and thread.
    fn threads(&mut self) -> Result<(), Flaw> {
        let mut lanes = take(&mut self.lanes);
        lanes.sort_unstable_by_key(|lane| (lane.pid, lane.tid));
        // reused by every thread.
        let (mut open, mut zero) = (Vec::new(), Vec::new());
        for lane in &mut lanes {
            zero.clear();
            self.unpaired += pair(lane, &mut open, &mut zero);
            // TRACE-21, TRACE-28: a thread with nothing to show has no track.
            if lane.spans.is_empty() && lane.marks.is_empty() && zero.is_empty() {
                continue;
            }
            let thread = (lane.pid, lane.tid);
            let label = self.label(lane.pid, lane.tid);
            let main = spec(&self.names, &label, thread, Kind::Intervals, Unit::Time);
            let main = self.builder.track(main)?;
            // TRACE-27: marks stay on the main track, those of zero-length
            // pairs last.
            for &(at, symbol) in lane.marks.iter().chain(&zero) {
                self.builder.mark(main, at, symbol)?;
            }
            // SPANS-2
            lane.spans
                .sort_unstable_by_key(|span| (span.start, Reverse(span.end), span.order));
            let mut rows = Placement::new(main);
            for span in &lane.spans {
                rows.close(&mut self.builder, span.start)?;
                let at = if let Some(at) = rows.find(&mut self.builder, span)? {
                    at
                } else {
                    // SPANS-8: the span crosses what is open on every row.
                    let name = format!("{label} · overlap {}", rows.rows.len());
                    let track = spec(&self.names, &name, thread, Kind::Intervals, Unit::Time);
                    rows.rows.push(Row {
                        track: self.builder.track(track)?,
                        open: Vec::new(),
                        written: 0,
                    });
                    self.overlaps += 1;
                    rows.rows.len() - 1
                };
                rows.open(&mut self.builder, at, span)?;
            }
            rows.close(&mut self.builder, u64::MAX)?;
        }
        Ok(())
    }

    /// TRACE-28: the CPU profiles follow the threads. Chunked ones come
    /// first, by process and by the raw bytes of the id.
    fn profiles(&mut self) -> Result<(), Flaw> {
        let mut chunked = take(&mut self.chunked);
        chunked.sort_unstable_by_key(|profile| (profile.pid, profile.id));
        for mut profile in chunked {
            // TRACE-35: without a header the chunks are not read.
            let Some((tid, start)) = profile.header else {
                self.incomplete += 1;
                continue;
            };
            let outcome = if profile.twice {
                Err("two Profile events have the same pid and id".into())
            } else {
                self.chunks(&mut profile, tid, start)
            };
            self.embedded(outcome)?;
        }
        for single in take(&mut self.singles) {
            let outcome = self.whole(&single);
            self.embedded(outcome)?;
        }
        Ok(())
    }

    /// TRACE-33, TRACE-34: one chunked profile, on the clock of its
    /// header. Gives whether it made a track.
    fn chunks(&mut self, profile: &mut Chunked<'a>, tid: i64, start: u64) -> Result<bool, Flaw> {
        // by time. the sort keeps file order where times are equal.
        profile.chunks.sort_by_key(|&(at, _)| at);
        let mut cpu = Cpu::default();
        for (_, args) in &profile.chunks {
            cpu.chunk(&mut self.builder, args)?;
        }
        // a string id is shown as the text it stands for.
        let id = match Json::new(profile.id, EVENTS).string() {
            Ok(id) => id,
            Err(_) => profile.id.into(),
        };
        let name = format!("{} · CPU {id}", self.label(profile.pid, tid));
        let thread = (profile.pid, tid);
        let track = spec(&self.names, &name, thread, Kind::Points, Unit::Samples);
        cpu.finish(&mut self.builder, track, start, None, &mut self.stats)
    }

    /// TRACE-36: a profile in one event. Its own `startTime` comes
    /// before the time of the event.
    fn whole(&mut self, single: &Single<'a>) -> Result<bool, Flaw> {
        let mut cpu = Cpu::default();
        let members = cpu.chunk(&mut self.builder, &single.args)?;
        let (start, end) = members.range()?;
        let start = start.unwrap_or(single.at);
        let name = format!("{} · CPU", self.label(single.pid, single.tid));
        let thread = (single.pid, single.tid);
        let track = spec(&self.names, &name, thread, Kind::Points, Unit::Samples);
        cpu.finish(&mut self.builder, track, start, end, &mut self.stats)
    }

    /// TRACE-35, TRACE-46: a profile inside a trace that holds nothing,
    /// or that cannot be read, is left out and counted. What the model
    /// refuses still ends the import.
    fn embedded(&mut self, outcome: Result<bool, Flaw>) -> Result<(), Flaw> {
        match outcome {
            Ok(true) => {}
            Ok(false) => self.incomplete += 1,
            Err(Flaw::Malformed(why)) => {
                self.broken += 1;
                self.why.get_or_insert(why);
            }
            Err(refused) => return Err(refused),
        }
        Ok(())
    }

    /// TRACE-38, TRACE-48: what the reader should know, in a fixed order.
    fn notes(&self, json: &Json<'_>) -> Vec<String> {
        // JSON-34: a place in the whole document.
        let place = |at| match json.invalid_at(at) {
            Flaw::Malformed(what) => what.rsplit_once(" at ").map(|(_, place)| place.to_owned()),
            Flaw::Build(..) => None,
        };
        let mut notes = Vec::new();
        if self.cut {
            notes.push("The event array has no closing bracket: the trace may be cut short".into());
        }
        for (skipped, what) in [
            (
                &self.shape,
                "that are not objects or have a member of the wrong type",
            ),
            (
                &self.missing,
                "without a ts, dur, id or args that they need",
            ),
            (
                &self.time,
                "with a ts or dur that is negative, not a number or too large",
            ),
        ] {
            if skipped.count > 0 {
                let first = place(skipped.first).unwrap_or_default();
                let count = skipped.count;
                notes.push(format!(
                    "Skipped events {what} ({count}), the first at {first}"
                ));
            }
        }
        let why = self.why.as_deref().unwrap_or_default();
        let why = format!(", the first because: {why}");
        for (count, what, more) in [
            (
                self.unsupported,
                "Skipped events with unsupported phases",
                "",
            ),
            (self.unpaired, "Skipped unpaired B/E events", ""),
            // SPANS-14
            (
                self.overlaps,
                "Additional tracks for crossing durations",
                ". A crossing duration is billed on its own track while the thread's other \
                 tracks bill the same time to the durations open there, so the tracks of one \
                 thread can add up to more than its time",
            ),
            (
                self.incomplete,
                "Skipped incomplete or empty CPU profiles",
                "",
            ),
            (
                self.broken,
                "Skipped CPU profiles that cannot be read",
                &why,
            ),
        ] {
            if count > 0 {
                notes.push(format!("{what} ({count}){more}"));
            }
        }
        self.stats.notes(&mut notes);
        notes
    }

    fn finish(mut self, json: &Json<'_>) -> Result<Profile, Flaw> {
        self.threads()?;
        self.profiles()?;
        let notes = self.notes(json);
        let mut builder = self.builder;
        for note in &notes {
            builder.note(note.as_str());
        }
        match builder.finish() {
            // TRACE-47: say what was there instead of only "nothing".
            Err(BuildError::Empty) if !notes.is_empty() => {
                Err(format!("nothing in the trace can be used. {}", notes.join(". ")).into())
            }
            done => Ok(done?),
        }
    }
}

/// TRACE-23: pair the begin and end events of one thread by time. Pairs
/// become spans, pairs of no length go to `zero` as marks. Gives how
/// many events found no partner (TRACE-24).
fn pair(lane: &mut Lane, open: &mut Vec<Edge>, zero: &mut Vec<(u64, SymbolId)>) -> u64 {
    lane.edges
        .sort_unstable_by_key(|edge| (edge.at, edge.order));
    let mut unpaired = 0;
    open.clear();
    for &edge in &lane.edges {
        if edge.begin.is_some() {
            open.push(edge);
            continue;
        }
        // an end closes the begin that opened last, whatever its name.
        let begin = open.pop();
        let Some((begin, symbol)) = begin.and_then(|begin| Some((begin, begin.begin?))) else {
            unpaired += 1;
            continue;
        };
        if begin.at == edge.at {
            zero.push((edge.at, symbol));
        } else {
            lane.spans.push(Span {
                start: begin.at,
                end: edge.at,
                order: begin.order,
                symbol,
            });
        }
    }
    unpaired + open.len() as u64
}

pub(crate) fn read(text: &str, limits: Limits) -> Result<Profile, Flaw> {
    decode(text, limits, MAX_EVENTS)
}

fn decode(text: &str, limits: Limits, max_events: u32) -> Result<Profile, Flaw> {
    let mut json = Json::new(text, EVENTS);
    // TRACE-1
    if json.peek()? == Value::Array {
        let mut trace = Trace::new(text, limits, max_events);
        trace.events(&mut json, false)?;
        // JSON-14
        if !trace.cut {
            json.end()?;
        }
        return trace.finish(&json);
    }
    // TRACE-2. a forced decoder finds the member itself (JSON-39), and
    // the document is checked to its end (JSON-15).
    let mut found = None;
    json.object()?;
    while let Some(key) = json.key()? {
        if key != "traceEvents" {
            json.skip()?;
            continue;
        }
        // JSON-6
        if json.null()? {
            found = None;
            continue;
        }
        // the array is read where it stands, in one pass. when it cannot
        // be read the document is still checked, and JSON-37 holds: a
        // later `traceEvents` replaces this one and its error.
        let start = json.clone();
        let mut trace = Trace::new(text, limits, max_events);
        found = Some(match trace.events(&mut json, true) {
            Ok(()) => trace.finish(&json),
            Err(flaw) => {
                json = start;
                json.skip()?;
                Err(flaw)
            }
        });
    }
    json.end()?;
    found.unwrap_or_else(|| {
        Err("expected an array of trace events, or an object with traceEvents".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_39_51_the_event_budget_counts_the_events_that_are_kept() {
        assert_eq!(MAX_EVENTS, 4_000_000);
        // what is not kept takes no room: other phases, other metadata,
        // events that cannot be used.
        let free = r#"{"ph":"C"},{"ph":"M","name":"x"},7,{"ph":"I"},{"ph":"X","ts":-1},"#;
        let doc = |kept: &str| format!("[{}{kept}]", free.repeat(20));
        let fits = [
            r#"{"ph":"I","ts":1},{"ph":"X","ts":1,"dur":1},{"ph":"X","ts":1,"dur":0}"#,
            r#"{"ph":"B","ts":1},{"ph":"E","ts":1},{"ph":"E","ts":1}"#,
            r#"{"ph":"I","ts":1},{"ph":"P","name":"ProfileChunk","id":1,"ts":1,"args":{}},
               {"ph":"P","name":"ProfileChunk","id":1,"ts":1,"args":{}},
               {"ph":"P","name":"Profile","id":1,"ts":1},
               {"ph":"P","name":"CpuProfile","ts":1,"args":{}}"#,
        ];
        for kept in fits {
            assert!(decode(&doc(kept), Limits::default(), 3).is_ok(), "{kept}");
            let more = format!(r#"{kept},{{"ph":"R","ts":1}}"#);
            match decode(&doc(&more), Limits::default(), 3) {
                Err(Flaw::Malformed(what)) => assert_eq!(what, "more than 3 trace events to keep"),
                other => panic!("{other:?}"),
            }
        }
    }
}
