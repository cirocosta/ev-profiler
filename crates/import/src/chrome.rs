//! Trace Event JSON: an array of events, or an object that holds one
//! under `traceEvents`.
//!
//! Events are read one at a time and sorted into threads and CPU
//! profiles. Nothing but symbols reaches the profile before the array
//! ends: metadata names a thread wherever it stands, begin and end
//! events pair up by time, and the chunks of a profile apply by time.

use crate::budget::Budget;
use crate::cpuprofile::{CpuProfile, Stats, micros_to_nanos};
use crate::demangle::demangle;
use crate::error::Flaw;
use crate::json::{Json, ValueKind, scaled_sum};
use evp_model::{
    BuildError, Builder, Kind, Limits, Mark, Profile, SymbolId, SymbolRef, TrackId, TrackSpec, Unit,
};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::mem::take;

mod multi;
mod presentation;

pub(crate) const FORMAT: &str = "chrome-trace";

/// the part that positional errors name.
const EVENTS: &str = "Chrome trace events";

/// The limits of the decoder itself. Those of the model come from the
/// caller.
const MAX_EVENTS: u32 = 4_000_000;
const MAX_NAMES: usize = 16_384;
const MAX_LANES: usize = 16_384;
const MAX_NAME_BYTES: usize = 4096;
const MAX_ID_BYTES: usize = 256;

/// A member of an event. Its type is judged only where the member is
/// used, so an event may hold anything in a member that its phase does
/// not read. `null` is absent.
#[derive(Default)]
enum Field<T> {
    #[default]
    Absent,
    Wrong,
    Is(T),
}

/// Read a member that must be of one kind. `read` gives `None` for a
/// value of the right kind that still does not fit.
fn member_of_kind<'a, T>(
    json: &mut Json<'a>,
    kind: ValueKind,
    read: impl FnOnce(&mut Json<'a>) -> Result<Option<T>, Flaw>,
) -> Result<Field<T>, Flaw> {
    let found = json.peek()?;
    if found == kind {
        return Ok(read(json)?.map_or(Field::Wrong, Field::Is));
    }
    json.skip()?;
    Ok(if found == ValueKind::Null {
        Field::Absent
    } else {
        Field::Wrong
    })
}

fn string<'a>(json: &mut Json<'a>) -> Result<Field<Cow<'a, str>>, Flaw> {
    member_of_kind(json, ValueKind::String, |json| json.string().map(Some))
}

/// A time as written. It is converted where it is used.
fn number<'a>(json: &mut Json<'a>) -> Result<Field<&'a str>, Flaw> {
    member_of_kind(json, ValueKind::Number, |json| json.number().map(Some))
}

/// a process or thread id is a signed integer of 64 bits. Some
/// writers put it in quotes, and one that went through a float is
/// written as a float: `"7"`, `7.0` and `7e0` are the id 7.
fn integer(json: &mut Json<'_>) -> Result<Field<i64>, Flaw> {
    if let Some(id) = json.few() {
        return Ok(Field::Is(id.cast_signed()));
    }
    if json.peek()? == ValueKind::String {
        return Ok(json.string()?.parse().map_or(Field::Wrong, Field::Is));
    }
    member_of_kind(json, ValueKind::Number, |json| {
        let number = json.number()?;
        Ok(number.parse().ok().or_else(|| whole(number)))
    })
}

/// The integer that a float is, when it is one that a float holds
/// exactly.
fn whole(number: &str) -> Option<i64> {
    const EXACT: f64 = 9_007_199_254_740_992.0;
    let value: f64 = number.parse().ok()?;
    let fits = value.fract() == 0.0 && (-EXACT..=EXACT).contains(&value);
    // the check above is what makes the conversion exact.
    #[allow(clippy::cast_possible_truncation)]
    fits.then_some(value as i64)
}

/// the id of a CPU profile as its raw text, which
/// is what tells two profiles apart.
fn raw_id<'a>(json: &mut Json<'a>) -> Result<Field<&'a str>, Flaw> {
    let kind = json.peek()?;
    let start = json.offset();
    let fits = if kind == ValueKind::Number {
        json.number()?.parse::<u64>().is_ok()
    } else {
        json.skip()?;
        kind == ValueKind::String
    };
    let raw = json.since(start);
    Ok(match kind {
        ValueKind::Null => Field::Absent,
        _ if fits && raw.len() <= MAX_ID_BYTES => Field::Is(raw),
        _ => Field::Wrong,
    })
}

/// Why one event is left out, or why the import ends.
enum Skip {
    /// not an object, or a member that its phase reads has the wrong type.
    Shape,
    /// a member that its phase needs is absent.
    Missing,
    /// a time that is negative, not a number or too large.
    Time,
    Fatal(Flaw),
}

impl Skip {
    /// a budget of the decoder ran out.
    fn limit(message: String) -> Self {
        Self::Fatal(message.into())
    }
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

/// Only intentionally tagged Go log instants may supply this provenance.
fn go_log_task(event: &Event<'_>) -> Option<u64> {
    if !matches!(&event.cat, Field::Is(name) if name == "go.log") {
        return None;
    }
    let mut args = event.args.clone()?;
    // The Go converter emits this canonical single-member object. It was
    // already validated when the event args were set aside; reuse the
    // integer reader rather than walking its key again.
    if let Some(task) = args.compact_unsigned_object(br#"{"task_id":"#) {
        return Some(task);
    }
    args.object().ok()?;
    let mut task = None;
    while let Some(key) = args.key().ok()? {
        if key == "task_id" {
            if task.is_some() {
                return None;
            }
            task = Some(args.unsigned().ok()?);
        } else {
            args.skip().ok()?;
        }
    }
    task
}

/// the members of one event that some phase reads.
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
fn text_or_empty<'e>(field: &'e Field<Cow<'_, str>>) -> Result<&'e str, Skip> {
    match field {
        Field::Is(text) => Ok(text),
        Field::Absent => Ok(""),
        Field::Wrong => Err(Skip::Shape),
    }
}

/// an event without an id belongs to process or thread 0.
fn or_zero(field: &Field<i64>) -> Result<i64, Skip> {
    match *field {
        Field::Is(id) => Ok(id),
        Field::Absent => Ok(0),
        Field::Wrong => Err(Skip::Shape),
    }
}

impl<'a> Event<'a> {
    fn read(json: &mut Json<'a>) -> Result<Self, Flaw> {
        let mut event = Self::default();
        json.object()?;
        // a member that comes twice is replaced.
        while let Some(key) = json.compact_event_key()? {
            match &*key {
                // exactly one character.
                "ph" => {
                    event.ph = member_of_kind(json, ValueKind::String, |json| {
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
                "id" => event.id = raw_id(json)?,
                "args" => event.args = json.nullable_raw()?,
                _ => json.skip()?,
            }
        }
        Ok(event)
    }

    fn thread(&self) -> Result<(i64, i64), Skip> {
        Ok((or_zero(&self.pid)?, or_zero(&self.tid)?))
    }

    /// `ts` in nanoseconds.
    fn timestamp(&self) -> Result<u64, Skip> {
        match self.ts {
            Field::Is(ts) => micros_to_nanos(ts).ok_or(Skip::Time),
            Field::Absent => Err(Skip::Missing),
            Field::Wrong => Err(Skip::Time),
        }
    }

    /// the end of a complete event is the exact sum of `ts`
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

/// Source metadata explicitly recorded by the optional Go converter.
fn source_site<'a>(event: &Event<'a>) -> Result<Option<(Cow<'a, str>, u32)>, Flaw> {
    if !matches!(&event.cat, Field::Is(cat) if matches!(&**cat, "go.syscall" | "go.wake" | "go.block"))
    {
        return Ok(None);
    }
    let Some(mut args) = event.args.clone() else {
        return Ok(None);
    };
    if args.peek()? != ValueKind::Object {
        return Ok(None);
    }
    args.object()?;
    let (mut file, mut line) = (None, None);
    while let Some(key) = args.key()? {
        match &*key {
            "ev_profiler_source_file" => {
                if file.is_some() {
                    return Ok(None);
                }
                file = Some(string(&mut args)?);
            }
            "ev_profiler_source_line" => {
                if line.is_some() {
                    return Ok(None);
                }
                line = Some(number(&mut args)?);
            }
            _ => args.skip()?,
        }
    }
    match (file, line) {
        (Some(Field::Is(file)), Some(Field::Is(line)))
            if !file.is_empty() && file.len() <= 16 << 10 =>
        {
            Ok(line
                .parse::<u32>()
                .ok()
                .filter(|&line| line != 0)
                .map(|line| (file, line)))
        }
        _ => Ok(None),
    }
}

/// A duration with both ends known. `order` grows with the place of its
/// event in the file. It breaks ties between equal times.
struct Span {
    start: u64,
    end: u64,
    order: u32,
    symbol: SymbolId,
}

/// A `B` event, or an `E` event, which has no symbol.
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
    marks: Vec<Mark>,
}

/// a CPU profile that arrives as a header and chunks.
struct Chunked<'a> {
    pid: i64,
    /// the raw text of the id.
    id: &'a str,
    /// the thread and the time of the header. the profile runs on that
    /// thread, and its deltas count from that time.
    header: Option<(i64, u64)>,
    /// a second header came.
    twice: bool,
    /// the time of each chunk and its `args`, in file order.
    chunks: Vec<(u64, Json<'a>)>,
}

/// a CPU profile in one event.
struct Single<'a> {
    pid: i64,
    tid: i64,
    at: u64,
    args: Json<'a>,
}

/// One track of a thread while its spans are placed.
struct TrackRow {
    track: TrackId,
    /// where the open spans end, outermost first.
    open_ends: Vec<u64>,
}

/// the tracks of one thread, kept so that the track for a
/// span is found without looking at every track.
struct Placement {
    rows: Vec<TrackRow>,
    /// rows keyed by their innermost open end, indexed only after the first crossing.
    busy: BTreeSet<(u64, usize)>,
    /// rows with nothing open, indexed only after the first crossing.
    idle: BTreeSet<usize>,
}

impl Placement {
    fn new(main: TrackId) -> Self {
        Self {
            rows: vec![TrackRow {
                track: main,
                open_ends: Vec::new(),
            }],
            busy: BTreeSet::new(),
            idle: BTreeSet::new(),
        }
    }

    /// close every span that ends at or before `until`. The
    /// innermost span of a row ends first, so the earliest end of all
    /// rows is always the next to close.
    fn close(&mut self, until: u64) {
        if self.rows.len() == 1 {
            let ends = &mut self.rows[0].open_ends;
            while ends.last().is_some_and(|&end| end <= until) {
                ends.pop();
            }
            return;
        }
        while let Some(&(end, at)) = self.busy.first()
            && end <= until
        {
            self.busy.pop_first();
            let row = &mut self.rows[at];
            row.open_ends.pop();
            match row.open_ends.last() {
                Some(&end) => self.busy.insert((end, at)),
                None => self.idle.insert(at),
            };
        }
    }

    /// the row for a span, once [`Placement::close`] ran for its
    /// start. `None` when every row holds a span that it would cross.
    fn find(&mut self, span: &Span) -> Option<usize> {
        // a thread that has not crossed yet only needs its stack.
        if self.rows.len() == 1 {
            let Some(&end) = self.rows[0].open_ends.last() else {
                return Some(0);
            };
            if end >= span.end {
                return Some(0);
            }
            return None;
        }
        // the innermost span that ends earliest among those that end
        // late enough, and the lowest row among equals.
        if let Some(&(end, at)) = self.busy.range((span.end, 0)..).next() {
            self.busy.remove(&(end, at));
            return Some(at);
        }
        self.idle.pop_first()
    }

    /// add an overlap row; the caller opens the crossing span on it next.
    fn add_row(&mut self, track: TrackId) -> usize {
        if self.rows.len() == 1 {
            // a first crossing has a live innermost span on the main row.
            let end = *self.rows[0]
                .open_ends
                .last()
                .expect("crossing an open span");
            self.busy.insert((end, 0));
        }
        let at = self.rows.len();
        self.rows.push(TrackRow {
            track,
            open_ends: Vec::new(),
        });
        at
    }

    /// open a span on a row, inside the span that is open there.
    fn open(&mut self, at: usize, span: &Span) {
        self.rows[at].open_ends.push(span.end);
        if self.rows.len() > 1 {
            self.busy.insert((span.end, at));
        }
    }
}

/// a track says which thread it belongs to, as far as the
/// model can hold the ids.
fn track_spec<'s>(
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

/// the names of threads, and of processes under no thread.
type Names<'a> = HashMap<(i64, Option<i64>), Cow<'a, str>>;

struct Trace<'a> {
    builder: Builder,
    // Borrowed raw name/category of the last cached event symbol. The builder
    // only appends symbol IDs during event decoding, with fixed limits and no
    // discriminator for these symbols.
    last_symbol: Option<(&'a str, &'a str, SymbolId)>,
    // Optional Go converter metadata, appended in strictly increasing
    // begin event order. Pairing preserves that key even if events sort
    // differently by time. Do not enlarge ordinary Edge or Span records
    // or intern unpaired frames.
    span_sites: Vec<(u32, Cow<'a, str>, u32)>,
    /// the events that are kept.
    event_budget: Budget,
    /// threads and CPU profiles share one budget.
    lane_budget: Budget,
    name_budget: Budget,
    names: Names<'a>,
    lanes: Vec<Lane>,
    lane_of: HashMap<(i64, i64), usize>,
    /// the place of the lane that was asked for last.
    last_lane: usize,
    chunked: Vec<Chunked<'a>>,
    chunked_of: HashMap<(i64, &'a str), usize>,
    singles: Vec<Single<'a>>,
    /// the array stopped without its bracket.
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
    presentation: presentation::Table,
    multi: multi::Table,
    legacy_dispatch: bool,
}

impl<'a> Trace<'a> {
    fn new(limits: Limits, max_events: u32) -> Self {
        Self {
            builder: Builder::with_limits(FORMAT, limits),
            last_symbol: None,
            span_sites: Vec::new(),
            event_budget: Budget::new(max_events as usize, "trace events to keep"),
            lane_budget: Budget::new(MAX_LANES, "threads and CPU profiles"),
            name_budget: Budget::new(MAX_NAMES, "named threads and processes"),
            names: HashMap::new(),
            lanes: Vec::new(),
            lane_of: HashMap::new(),
            last_lane: 0,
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
            presentation: presentation::Table::default(),
            multi: multi::Table::default(),
            legacy_dispatch: false,
        }
    }

    /// every element of the array is an event. The array may
    /// stop without its bracket, as a producer that crashed leaves it,
    /// unless it must be `complete`.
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

    /// one element, whatever it is.
    fn event(&mut self, json: &mut Json<'a>) -> Result<(), Flaw> {
        let kind = json.peek()?;
        let at = json.offset();
        let outcome = if kind == ValueKind::Object {
            let event = Event::read(json)?;
            self.apply(&event)
        } else {
            // an element that is not an object is left out like an
            // event that cannot be used.
            json.skip()?;
            Err(Skip::Shape)
        };
        // an event that cannot be used is counted, not fatal.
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

    /// what an event is, by its phase and name. The first arm that
    /// matches decides.
    fn apply(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let name = match &event.name {
            Field::Is(name) => &**name,
            _ => "",
        };
        let Field::Is(ph) = event.ph else {
            if multi::Table::relevant(name) {
                self.multi.reject();
            }
            return Err(Skip::Shape);
        };
        if multi::Table::relevant(name) {
            self.multi
                .event(event, ph, name, self.builder.limits().records)?;
        }
        match (ph, name) {
            ('M', "thread_name") => self.name_thread_or_process(event, true),
            ('M', "process_name") => self.name_thread_or_process(event, false),
            ('M', _) => Ok(()),
            ('P', "Profile") => self.profile_header(event),
            ('P', "ProfileChunk") => self.profile_chunk(event),
            ('P' | 'X' | 'I', "CpuProfile") => self.single_profile(event),
            ('X', _) => self.complete(event),
            ('B' | 'E', _) => self.edge(event, ph == 'B'),
            // The Go converter's selected log messages are ordinary marks;
            // their display names can coincidentally end with this suffix.
            ('i' | 'I', name)
                if name.ends_with(" dispatch")
                    && !matches!(&event.cat, Field::Is(category) if category == "go.log") =>
            {
                self.legacy_dispatch = true;
                match self.instant(event) {
                    Ok((thread, at)) => {
                        self.presentation.dispatch(
                            event,
                            thread,
                            at,
                            self.builder.limits().records,
                        )?;
                        Ok(())
                    }
                    Err(why) => {
                        self.presentation.invalid();
                        Err(why)
                    }
                }
            }
            ('i' | 'I' | 'R', _) => self.instant(event).map(|_| ()),
            // async, flow, counter and object events, and whatever else
            // there is. nothing more of them is read.
            _ => {
                self.unsupported += 1;
                Ok(())
            }
        }
    }

    /// an event that names a thread or a process.
    fn name_thread_or_process(&mut self, event: &Event<'a>, thread: bool) -> Result<(), Skip> {
        let pid = or_zero(&event.pid)?;
        let tid = if thread {
            Some(or_zero(&event.tid)?)
        } else {
            None
        };
        let Some(args) = &event.args else {
            return Ok(());
        };
        // nothing here can fail, since `args` is known to be
        // well formed from when it was set aside.
        let mut args = args.clone();
        if args.peek()? != ValueKind::Object {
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
        if name.len() > MAX_NAME_BYTES {
            let limit = format!("a thread or process name is longer than {MAX_NAME_BYTES} bytes");
            return Err(Skip::Fatal(limit.into()));
        }
        if !self.names.contains_key(&(pid, tid)) {
            self.name_budget.take(1).map_err(Skip::limit)?;
        }
        // a later name replaces an earlier one.
        self.names.insert((pid, tid), name);
        Ok(())
    }

    /// take room for one event that is kept. Gives its place
    /// among the kept events, which follows the order of the file.
    fn keep(&mut self) -> Result<u32, Skip> {
        self.event_budget.take(1).map_err(Skip::limit)?;
        Ok(u32::try_from(self.event_budget.taken()).expect("the event budget fits u32"))
    }

    /// take room for one more thread or CPU profile.
    fn take_lane(&mut self) -> Result<(), Skip> {
        self.lane_budget.take(1).map_err(Skip::limit)
    }

    fn lane(&mut self, (pid, tid): (i64, i64)) -> Result<&mut Lane, Skip> {
        // a thread mostly writes many events in a row.
        if let Some(lane) = self.lanes.get(self.last_lane)
            && (lane.pid, lane.tid) == (pid, tid)
        {
            return Ok(&mut self.lanes[self.last_lane]);
        }
        let at = if let Some(&at) = self.lane_of.get(&(pid, tid)) {
            at
        } else {
            self.take_lane()?;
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
        self.last_lane = at;
        Ok(&mut self.lanes[at])
    }

    /// the name is the symbol, the category its
    /// module.
    fn symbol(&mut self, event: &Event<'a>) -> Result<SymbolId, Skip> {
        let (name, module) = (text_or_empty(&event.name)?, text_or_empty(&event.cat)?);
        if let Some((previous, category, id)) = self.last_symbol
            && previous == name
            && category == module
        {
            return Ok(id);
        }
        let name = if name.trim().is_empty() {
            "(unnamed)".into()
        } else {
            demangle(name)
        };
        let id = self.builder.symbol(SymbolRef::new(&name).module(module))?;
        // Only keep names borrowed from the document, never decoder-owned text.
        let borrowed = |field: &Field<Cow<'a, str>>| match field {
            Field::Absent => Some(""),
            Field::Is(Cow::Borrowed(s)) => Some(*s),
            _ => None,
        };
        if let (Some(name), Some(category)) = (borrowed(&event.name), borrowed(&event.cat)) {
            self.last_symbol = Some((name, category, id));
        }
        Ok(id)
    }

    /// an `X` event: a span from `ts` to `ts + dur`, or a mark when
    /// both round to the same time.
    fn complete(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let thread = event.thread()?;
        let (start, end) = (event.timestamp()?, event.end()?);
        let symbol = self.symbol(event)?;
        let order = self.keep()?;
        let lane = self.lane(thread)?;
        if start == end {
            lane.marks.push(Mark::new(start, symbol));
        } else {
            lane.spans.push(Span {
                start,
                end,
                order,
                symbol,
            });
        }
        if matches!(&event.name, Field::Is(name) if name == "render") {
            self.presentation.render(event, thread, start, end);
        }
        Ok(())
    }

    /// the name and category of an `E` are not read.
    fn edge(&mut self, event: &Event<'a>, begin: bool) -> Result<(), Skip> {
        let thread = event.thread()?;
        let at = event.timestamp()?;
        let begin = if begin {
            Some(self.symbol(event)?)
        } else {
            None
        };
        let order = self.keep()?;
        if begin.is_some()
            && event.args.is_some()
            && let Some(site) = source_site(event)?
        {
            self.span_sites.push((order, site.0, site.1));
        }
        self.lane(thread)?.edges.push(Edge { at, order, begin });
        Ok(())
    }

    /// `i`, `I` and `R` are marks on the thread that their `pid` and
    /// `tid` name, whatever their scope.
    fn instant(&mut self, event: &Event<'a>) -> Result<((i64, i64), u64), Skip> {
        let thread = event.thread()?;
        let at = event.timestamp()?;
        let symbol = self.symbol(event)?;
        self.keep()?;
        let mark = match go_log_task(event) {
            Some(task_id) => self.builder.go_task_mark(at, symbol, task_id)?,
            None => Mark::new(at, symbol),
        };
        self.lane(thread)?.marks.push(mark);
        Ok((thread, at))
    }

    /// the profile that a header or chunk belongs to. `tid` is
    /// not part of the key.
    fn chunked_profile(&mut self, pid: i64, id: &'a str) -> Result<&mut Chunked<'a>, Skip> {
        let at = if let Some(&at) = self.chunked_of.get(&(pid, id)) {
            at
        } else {
            self.take_lane()?;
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

    /// the header owns the thread and the start.
    fn profile_header(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let (pid, tid) = event.thread()?;
        let (id, at) = (event.id()?, event.timestamp()?);
        let profile = self.chunked_profile(pid, id)?;
        profile.twice |= profile.header.replace((tid, at)).is_some();
        Ok(())
    }

    /// the `tid` of a chunk is not read.
    fn profile_chunk(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let pid = or_zero(&event.pid)?;
        let (id, at, args) = (event.id()?, event.timestamp()?, event.args()?);
        self.keep()?;
        self.chunked_profile(pid, id)?.chunks.push((at, args));
        Ok(())
    }

    /// a whole profile in one `CpuProfile` event. The event itself is
    /// not a span, even with phase `X` and a `dur`.
    fn single_profile(&mut self, event: &Event<'a>) -> Result<(), Skip> {
        let (pid, tid) = event.thread()?;
        let (at, args) = (event.timestamp()?, event.args()?);
        self.take_lane()?;
        self.singles.push(Single { pid, tid, at, args });
        Ok(())
    }

    /// the name and id of the thread, then those of its process.
    /// `Thread` and `Process` stand in for a name that is not known.
    fn thread_label(&self, pid: i64, tid: i64) -> String {
        let thread = self.names.get(&(pid, Some(tid)));
        let thread = thread.map_or("Thread", |name| &**name);
        let process = self.names.get(&(pid, None));
        let process = process.map_or("Process", |name| &**name);
        format!("{thread} {tid} · {process} {pid}")
    }

    /// one group of tracks per thread, by process and thread.
    fn write_threads(&mut self) -> Result<(), Flaw> {
        let mut lanes = take(&mut self.lanes);
        lanes.sort_unstable_by_key(|lane| (lane.pid, lane.tid));
        // reused by every thread.
        let (mut open, mut zero) = (Vec::new(), Vec::new());
        // consume each lane so its source marks and spans are freed as
        // soon as the corresponding model tracks have been written.
        for mut lane in lanes {
            zero.clear();
            self.unpaired += pair(&mut lane, &mut open, &mut zero);
            // Pairing consumed the edges; do not retain them while writing spans.
            lane.edges = Vec::new();
            // a thread with nothing to show has no track.
            if lane.spans.is_empty() && lane.marks.is_empty() && zero.is_empty() {
                continue;
            }
            let thread = (lane.pid, lane.tid);
            let label = self.thread_label(lane.pid, lane.tid);
            let main = track_spec(&self.names, &label, thread, Kind::Intervals, Unit::Time);
            let main = self.builder.track(main)?;
            // marks stay on the main track, those of zero-length
            // pairs last.
            for mark in lane.marks {
                self.builder.mark_value(main, mark)?;
            }
            for &(at, symbol) in &zero {
                self.builder.mark(main, at, symbol)?;
            }
            // by start, the longer span first, then by place in the file:
            // of two spans with one start the longer is the parent, and of
            // two equal spans the earlier one.
            lane.spans
                .sort_unstable_by_key(|span| (span.start, Reverse(span.end), span.order));
            let mut rows = Placement::new(main);
            for span in &lane.spans {
                rows.close(span.start);
                let at = if let Some(at) = rows.find(span) {
                    at
                } else {
                    // the span crosses what is open on every row.
                    let name = format!("{label} · overlap {}", rows.rows.len());
                    let track = track_spec(&self.names, &name, thread, Kind::Intervals, Unit::Time);
                    let at = rows.add_row(self.builder.track(track)?);
                    self.overlaps += 1;
                    at
                };
                rows.open(at, span);
                // the model bills each stretch of the span to
                // the innermost span that is open on its track.
                let track = rows.rows[at].track;
                if let Ok(at) = self
                    .span_sites
                    .binary_search_by_key(&span.order, |(order, _, _)| *order)
                {
                    let (_, file, line) = &self.span_sites[at];
                    let frame = self.builder.frame_id(span.symbol, file, *line)?;
                    self.builder
                        .span_frame(track, span.start..span.end, frame, None)?;
                } else {
                    self.builder
                        .span(track, span.start..span.end, span.symbol, None)?;
                }
            }
        }
        drop(take(&mut self.span_sites));
        Ok(())
    }

    /// the CPU profiles follow the threads. Chunked ones come
    /// first, by process and by the raw bytes of the id.
    fn write_profiles(&mut self) -> Result<(), Flaw> {
        let mut chunked = take(&mut self.chunked);
        chunked.sort_unstable_by_key(|profile| (profile.pid, profile.id));
        for mut profile in chunked {
            // without a header the chunks are not read.
            let Some((tid, start)) = profile.header else {
                self.incomplete += 1;
                continue;
            };
            let outcome = if profile.twice {
                Err("two Profile events have the same pid and id".into())
            } else {
                self.write_chunked(&mut profile, tid, start)
            };
            self.count_embedded(outcome)?;
        }
        for single in take(&mut self.singles) {
            let outcome = self.write_single(&single);
            self.count_embedded(outcome)?;
        }
        Ok(())
    }

    /// one chunked profile, on the clock of its
    /// header. Gives whether it made a track.
    fn write_chunked(
        &mut self,
        profile: &mut Chunked<'a>,
        tid: i64,
        start: u64,
    ) -> Result<bool, Flaw> {
        // by time. the sort keeps file order where times are equal.
        profile.chunks.sort_by_key(|&(at, _)| at);
        let mut cpu = CpuProfile::default();
        for (_, args) in &profile.chunks {
            cpu.add_chunk(&mut self.builder, args)?;
        }
        // a string id is shown as the text it stands for.
        let id = match Json::new(profile.id).string() {
            Ok(id) => id,
            Err(_) => profile.id.into(),
        };
        let name = format!("{} · CPU {id}", self.thread_label(profile.pid, tid));
        let thread = (profile.pid, tid);
        let track = track_spec(&self.names, &name, thread, Kind::Points, Unit::Samples);
        cpu.finish(&mut self.builder, track, start, None, &mut self.stats)
    }

    /// a profile in one event. Its own `startTime` comes
    /// before the time of the event.
    fn write_single(&mut self, single: &Single<'a>) -> Result<bool, Flaw> {
        let mut cpu = CpuProfile::default();
        let members = cpu.add_chunk(&mut self.builder, &single.args)?;
        let (start, end) = members.time_range()?;
        let start = start.unwrap_or(single.at);
        let name = format!("{} · CPU", self.thread_label(single.pid, single.tid));
        let thread = (single.pid, single.tid);
        let track = track_spec(&self.names, &name, thread, Kind::Points, Unit::Samples);
        cpu.finish(&mut self.builder, track, start, end, &mut self.stats)
    }

    /// a profile inside a trace that holds nothing,
    /// or that cannot be read, is left out and counted. What the model
    /// refuses still ends the import.
    fn count_embedded(&mut self, outcome: Result<bool, Flaw>) -> Result<(), Flaw> {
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

    /// what the reader should know, in a fixed order.
    fn notes(&self, json: &Json<'_>) -> Vec<String> {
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
                // a place in the whole document.
                let first = json.position(skipped.first);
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
        self.write_threads()?;
        self.write_profiles()?;
        let mut notes = self.notes(json);
        let is_multi = self.multi.present();
        let (multi, multi_note) = self.multi.finish(self.cut, self.legacy_dispatch);
        notes.extend(multi_note);
        let (draws, source, note) = self.presentation.finish(self.cut);
        notes.extend(note);
        let mut builder = self.builder;
        if !is_multi {
            builder.presentation(draws, source)?;
        }
        if let Some(multi) = multi {
            builder.multi_presentation(multi)?;
        }
        for note in &notes {
            builder.note(note.as_str());
        }
        match builder.finish() {
            // say what was there instead of only "nothing".
            Err(BuildError::Empty) if !notes.is_empty() => {
                Err(format!("nothing in the trace can be used. {}", notes.join(". ")).into())
            }
            done => Ok(done?),
        }
    }
}

/// pair the begin and end events of one thread by time. Pairs
/// become spans, pairs of no length go to `zero` as marks. Gives how
/// many events found no partner. Those produce nothing.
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

pub(crate) fn read(json: Json<'_>, limits: Limits) -> Result<Profile, Flaw> {
    decode(json, limits, MAX_EVENTS)
}

fn decode(json: Json<'_>, limits: Limits, max_events: u32) -> Result<Profile, Flaw> {
    let mut json = json.named(EVENTS);
    // the document is the array of events itself.
    if json.peek()? == ValueKind::Array {
        let mut trace = Trace::new(limits, max_events);
        trace.events(&mut json, false)?;
        // after the array only whitespace may follow. a cut array has
        // no end to check.
        if !trace.cut {
            json.end()?;
        }
        return trace.finish(&json);
    }
    // or an object that holds the array under `traceEvents`. the decoder
    // finds the member itself, since a caller may name the format, and
    // the document is checked to its end.
    let mut found = None;
    json.object()?;
    while let Some(key) = json.key()? {
        if key != "traceEvents" {
            json.skip()?;
            continue;
        }
        // null is absent, also after an array: the last member counts.
        if json.null()? {
            found = None;
            continue;
        }
        // the array is read where it stands, in one pass. when it cannot
        // be read the document is still checked, and a later
        // `traceEvents` replaces this one and its error.
        let start = json.clone();
        let mut trace = Trace::new(limits, max_events);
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
    fn event_single_digit_ids_keep_delimiters_and_whitespace() {
        // Exercise both positions for every one-digit ID, and all JSON
        // whitespace before/after it. Both the comma and closing object
        // brace belong to the next event-member step, not the ID.
        for id in 0..=9 {
            for space in ["", " ", "\t", "\r", "\n"] {
                for (pid, tid) in [(id, 9 - id), (9 - id, id)] {
                    let input = format!(
                        r#"{{"pid":{space}{pid}{space},"ph":"X","ts":1,"dur":2,"tid":{space}{tid}{space}}}"#
                    );
                    for known in [false, true] {
                        let json = Json::new(&input);
                        let mut json = if known { json.known() } else { json };
                        let event = Event::read(&mut json).unwrap();
                        json.end().unwrap();
                        assert_eq!(event.thread().ok(), Some((pid, tid)), "{input}");
                        assert_eq!(event.timestamp().ok(), Some(1_000));
                        assert_eq!(event.end().ok(), Some(3_000));
                    }
                }
            }
        }
    }

    #[test]
    fn event_ids_keep_other_spellings_and_late_member_replacement() {
        // The integration suite covers whole-profile ID grouping.
        // At the member boundary, distinguish absent from wrong types and
        // retain exact i64 extremes, not floating-point approximations.
        for (raw, expected) in [
            ("null", Some(0)),
            ("0", Some(0)),
            ("-0", Some(0)),
            ("-9", Some(-9)),
            ("70", Some(70)),
            ("7.0", Some(7)),
            ("7e0", Some(7)),
            ("7E+1", Some(70)),
            (r#""7""#, Some(7)),
            ("9223372036854775807", Some(i64::MAX)),
            ("-9223372036854775808", Some(i64::MIN)),
            ("9223372036854775808", None),
            ("-9223372036854775809", None),
            ("7.5", None),
            ("9007199254740994.0", None),
            (r#""7.0""#, None),
            (r#""七""#, None),
            ("true", None),
            ("[]", None),
            ("{}", None),
        ] {
            let input = format!(r#"{{"pid":9,"pid":{raw},"tid":1,"tid":7}}"#);
            let mut json = Json::new(&input);
            let event = Event::read(&mut json).unwrap();
            json.end().unwrap();
            assert_eq!(event.thread().ok(), expected.map(|id| (id, 7)), "{input}");
            match (&event.pid, expected) {
                (Field::Absent, Some(0)) if raw == "null" => (),
                (Field::Is(id), Some(expected)) => assert_eq!(*id, expected),
                (Field::Wrong, None) => (),
                _ => panic!("unexpected ID kind for {raw}"),
            }
            // A later valid occurrence replaces an earlier wrong type.
            let input = format!(r#"{{"tid":{raw},"tid":9}}"#);
            let mut json = Json::new(&input);
            let event = Event::read(&mut json).unwrap();
            json.end().unwrap();
            assert_eq!(event.thread().ok(), Some((0, 9)), "{input}");
        }
    }

    #[test]
    fn event_id_number_tokens_still_require_a_complete_value() {
        for input in [
            r#"{"pid":01}"#,
            r#"{"pid":1x}"#,
            r#"{"tid":1.}"#,
            r#"{"tid":1e}"#,
            r#"{"pid":-}"#,
            r#"{"pid":1"#,
            r#"{"pid":1 "tid":2}"#,
        ] {
            let mut json = Json::new(input).named(EVENTS);
            assert!(Event::read(&mut json).is_err(), "{input}");
        }
    }

    #[test]
    fn event_timestamps_match_exact_microsecond_conversion() {
        let timestamp = |ts| {
            let event = Event {
                ts: Field::Is(ts),
                ..Event::default()
            };
            event.timestamp().ok()
        };
        // The native Go converter uses integer microseconds followed by
        // exactly three fractional digits, including trailing zeros.
        for digits in 1..=16 {
            let whole = "9".repeat(digits);
            let integer = whole.parse::<u64>().unwrap();
            for fraction in [0, 1, 999] {
                let text = format!("{whole}.{fraction:03}");
                let expected = Some(integer * 1_000 + fraction);
                assert_eq!(micros_to_nanos(&text), expected, "{text}");
                let event = Event {
                    ts: Field::Is(&text),
                    ..Event::default()
                };
                assert_eq!(event.timestamp().ok(), expected, "{text}");
            }
        }
        // Preserve the existing number conversion for other spellings,
        // including rounding once, unsigned magnitude limits, and rejects.
        for (text, expected) in [
            ("0.000", Some(0)),
            ("0.999", Some(999)),
            ("0012.300", Some(12_300)),
            ("1", Some(1_000)),
            ("1.2", Some(1_200)),
            ("0.0004", Some(0)),
            ("0.0005", Some(1)),
            ("1.0000000000000000001", Some(1_000)),
            ("1e3", Some(1_000_000)),
            ("1.234E+2", Some(123_400)),
            ("18446744073709551.615", Some(u64::MAX)),
            ("18446744073709551.616", None),
            ("-0.000", None),
            ("-1.001", None),
            ("+1.001", None),
            ("1.٢٣٤", None),
            ("12.34x", None),
            ("1e100", None),
        ] {
            assert_eq!(micros_to_nanos(text), expected, "{text}");
            assert_eq!(timestamp(text), expected, "{text}");
        }
    }

    #[test]
    fn complete_event_end_keeps_one_exact_rounding_step() {
        for (ts, dur, expected_start, expected_end) in [
            (
                "11430696440915.264",
                "0.001",
                11_430_696_440_915_264,
                11_430_696_440_915_265,
            ),
            ("1.0004", "0.0004", 1_000, 1_001),
            ("0.0005", "0.0005", 1, 1),
        ] {
            let event = Event {
                ts: Field::Is(ts),
                dur: Field::Is(dur),
                ..Event::default()
            };
            assert_eq!(event.timestamp().ok(), Some(expected_start));
            assert_eq!(event.end().ok(), Some(expected_end));
            assert_eq!(scaled_sum(ts, dur, 3), Some(expected_end));
        }
    }

    #[test]
    fn event_keys_preserve_spelling_rules_and_exact_weights() {
        // Compact keys are common in generated traces. The other inputs
        // exercise whitespace, escaped keys, and unknown key spellings.
        let compact = r#"[{"ph":"X","pid":7,"tid":9,"ts":1.125,"dur":2.375,"name":"work","cat":"go.syscall","id":42,"args":{}},
            {"ph":"B","pid":7,"tid":9,"ts":4,"name":"next"},{"ph":"E","pid":7,"tid":9,"ts":5.5}]"#;
        let pretty = r#"[
            { "ph" : "X", "pid" : 7, "tid" : 9, "ts" : 1.125, "dur" : 2.375,
              "name" : "work", "cat" : "go.syscall", "id" : 42, "args" : {} },
            { "ph" : "B", "pid" : 7, "tid" : 9, "ts" : 4, "name" : "next" },
            { "ph" : "E", "pid" : 7, "tid" : 9, "ts" : 5.5 }
        ]"#;
        let escaped = r#"[{"p\u0068":"X","pid":7,"t\u0069d":9,"ts":1.125,"du\u0072":2.375,
             "name":"discarded","na\u006de":"work","cat":"go.syscall","id":42,"args":{},
             "PH":"E","unknown-long":[1,{"other":true}],"名":"not a key alias","x":null},
            {"ph":"B","pid":7,"tid":9,"ts":4,"name":"next"},{"ph":"E","pid":7,"tid":9,"ts":5.5}]"#;
        for input in [compact, pretty, escaped] {
            for known in [false, true] {
                let json = Json::new(input);
                let json = if known { json.known() } else { json };
                let profile = read(json, Limits::default()).unwrap();
                assert_eq!(profile.tracks().len(), 1);
                let track = &profile.tracks()[0];
                assert_eq!((track.thread().pid, track.thread().tid), (Some(7), Some(9)));
                assert_eq!(track.total(), 3_875);
                let actual: Vec<_> = track
                    .samples()
                    .iter()
                    .map(|sample| {
                        let symbol = profile.symbol(profile.leaf(sample.path).unwrap());
                        (&*symbol.name, sample.weight)
                    })
                    .collect();
                assert_eq!(actual, [("work", 2_375), ("next", 1_500)]);
            }
        }
    }

    #[test]
    fn event_key_errors_match_the_ordinary_key_parser() {
        // An unvalidated reader must keep the ordinary diagnostics at
        // the first incomplete or incorrect key boundary.
        for input in [r#"{"ph" "X"}"#, r#"{"pid" 7}"#, r#"{"name"}"#, r#"{"ph"#] {
            let mut ordinary = Json::new(input).named(EVENTS);
            ordinary.object().unwrap();
            let expected = ordinary.key().unwrap_err();
            let mut event = Json::new(input).named(EVENTS);
            let Err(actual) = Event::read(&mut event) else {
                panic!("an incomplete member was accepted");
            };
            assert_eq!(
                actual.in_format(FORMAT).to_string(),
                expected.in_format(FORMAT).to_string(),
                "{input}"
            );
        }
    }

    #[test]
    fn trace_the_event_budget_counts_the_events_that_are_kept() {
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
            assert!(
                decode(Json::new(&doc(kept)), Limits::default(), 3).is_ok(),
                "{kept}"
            );
            let more = format!(r#"{kept},{{"ph":"R","ts":1}}"#);
            match decode(Json::new(&doc(&more)), Limits::default(), 3) {
                Err(Flaw::Malformed(what)) => assert_eq!(what, "more than 3 trace events to keep"),
                other => panic!("{other:?}"),
            }
        }
    }
}
