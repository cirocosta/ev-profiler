//! Writes the processed profile format of the Firefox Profiler.

use crate::causes::{self, Causes, ChainId, Chains, Room};
use crate::hash::Map;
use crate::symbols::{Frame, Resolved};
use crate::timeline::{By, Doing, Span, StackId, Thread, Timeline};
use std::collections::{HashMap, HashSet};
use std::io::{Result, Write};

#[derive(Default)]
struct Tables {
    strings: Vec<String>,
    string_numbers: HashMap<String, u32>,
    /// name, module, source.
    functions: Numbers<(u32, u32, Option<u32>)>,
    /// function, line.
    frames: Numbers<(u32, u32)>,
    /// caller, frame.
    stacks: Numbers<(Option<u32>, u32)>,
    modules: Numbers<u32>,
    /// the files that functions are in.
    sources: Numbers<u32>,
    done: Map<(ChainId, Option<Doing>, StackId), Option<u32>>,
}

struct Numbers<T> {
    rows: Vec<T>,
    numbers: Map<T, u32>,
}

impl<T> Default for Numbers<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            numbers: Map::default(),
        }
    }
}

impl<T: Copy + Eq + std::hash::Hash> Numbers<T> {
    fn number(&mut self, row: T) -> u32 {
        *self.numbers.entry(row).or_insert_with(|| {
            self.rows.push(row);
            self.rows.len() as u32 - 1
        })
    }
}

impl Tables {
    fn string(&mut self, text: &str) -> u32 {
        if let Some(&known) = self.string_numbers.get(text) {
            return known;
        }
        self.strings.push(text.to_owned());
        let number = self.strings.len() as u32 - 1;
        self.string_numbers.insert(text.to_owned(), number);
        number
    }

    fn push(&mut self, caller: Option<u32>, frame: &Frame) -> u32 {
        let name = self.string(&frame.name);
        let module = self.string(&frame.module);
        let module = self.modules.number(module);
        let source = (!frame.file.is_empty()).then(|| {
            let file = self.string(&frame.file);
            self.sources.number(file)
        });
        let function = self.functions.number((name, module, source));
        let frame = self.frames.number((function, frame.line));
        self.stacks.number((caller, frame))
    }

    /// The row of a stack, below a frame that says what the thread was
    /// doing, and below the waits that led to it. `None` is a stack
    /// without frames.
    fn stack(
        &mut self,
        names: &Names,
        chain: ChainId,
        doing: Option<Doing>,
        id: StackId,
    ) -> Option<u32> {
        if let Some(&known) = self.done.get(&(chain, doing, id)) {
            return known;
        }
        let mut row = names.chains.get(chain).map(|link| {
            let wait = self.stack(names, link.before, Some(Doing::Blocked), link.stack);
            let when = if link.retried { "later " } else { "" };
            let (by, more) = match link.by {
                By::Thread(by) => (comm(&names.threads[by].comm), ""),
                By::Stranger(by) => (comm(&names.strangers[by]), ", not recorded"),
            };
            let waker = Frame::named(&format!("[{when}woken by {by}{more}]"));
            self.push(wait, &waker)
        });
        if let Some(doing) = doing {
            let doing = Frame::named(match doing {
                Doing::Running => "[on cpu]",
                Doing::Blocked => "[blocked]",
                Doing::Waiting => "[waiting for a cpu]",
            });
            row = Some(self.push(row, &doing));
        }
        for frame in names.resolved.stack(id) {
            row = Some(self.push(row, frame));
        }
        self.done.insert((chain, doing, id), row);
        row
    }
}

/// what the numbers in a timeline stand for.
struct Names<'a> {
    resolved: &'a Resolved,
    chains: &'a Chains,
    threads: &'a [Thread],
    strangers: &'a [[u8; 16]],
}

/// the name that a thread has.
/// the name of a thread, as far as it is text.
pub fn comm(name: &[u8; 16]) -> String {
    let name = name.split(|&byte| byte == 0).next().unwrap_or(&[]);
    String::from_utf8_lossy(name).into_owned()
}

fn quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for letter in text.chars() {
        match letter {
            '"' | '\\' => quoted.extend(['\\', letter]),
            '\0'..='\x1f' => quoted.push_str(&format!("\\u{:04x}", letter as u32)),
            _ => quoted.push(letter),
        }
    }
    quoted.push('"');
    quoted
}

/// Nanoseconds as milliseconds, exact.
fn millis(nanos: u64) -> String {
    format!("{}.{:06}", nanos / 1_000_000, nanos % 1_000_000)
}

fn column<T>(
    out: &mut impl Write,
    name: &str,
    rows: &[T],
    cell: impl Fn(&T) -> String,
) -> Result<()> {
    write!(out, ",{}:[", quote(name))?;
    for (i, row) in rows.iter().enumerate() {
        let comma = if i == 0 { "" } else { "," };
        write!(out, "{comma}{}", cell(row))?;
    }
    write!(out, "]")
}

fn or_null(row: Option<u32>) -> String {
    row.map_or_else(|| "null".to_owned(), |row| row.to_string())
}

/// One track of the file.
struct Track<'a> {
    thread: &'a Thread,
    what: &'a str,
    main: bool,
    /// where a sample is, how long it is if that was measured, and its stack.
    samples: Vec<(u64, Option<u64>, Option<u32>)>,
    spans: &'a [Span],
}

impl Track<'_> {
    fn write(&self, out: &mut impl Write, first: &mut bool, span_names: &[u32]) -> Result<()> {
        let Self {
            thread,
            samples,
            spans,
            ..
        } = self;
        if samples.is_empty() {
            return Ok(());
        }
        let comma = if std::mem::take(first) { "" } else { "," };
        let name = comm(&thread.comm);
        let measured = samples[0].1.is_some();
        write!(
            out,
            "{comma}{{\"name\":{},\"processName\":{},\"processType\":\"default\",\
             \"isMainThread\":{},\"pid\":\"{}\",\"tid\":{},\
             \"processStartupTime\":0,\"processShutdownTime\":null,\
             \"registerTime\":0,\"unregisterTime\":null,\"pausedRanges\":[],\
             \"samples\":{{\"length\":{},\"weightType\":\"{}\"",
            quote(&format!("{name} {}", self.what)),
            quote(&name),
            self.main,
            thread.tgid,
            thread.tid,
            samples.len(),
            if measured { "tracing-ms" } else { "samples" },
        )?;
        column(out, "stack", samples, |s| or_null(s.2))?;
        column(out, "time", samples, |s| millis(s.0))?;
        if measured {
            column(out, "weight", samples, |s| millis(s.1.unwrap_or(0)))?;
        } else {
            write!(out, ",\"weight\":null")?;
        }
        write!(out, "}},\"markers\":{{\"length\":{}", spans.len())?;
        column(out, "name", spans, |s| {
            span_names[s.name as usize].to_string()
        })?;
        column(out, "startTime", spans, |s| millis(s.from))?;
        column(out, "endTime", spans, |s| millis(s.to))?;
        column(out, "phase", spans, |_| "1".to_owned())?;
        column(out, "category", spans, |_| "0".to_owned())?;
        column(out, "data", spans, |_| "null".to_owned())?;
        write!(out, "}}}}")
    }
}

/// When the first thing in the recording began, and the last one ended.
fn range(threads: &[Thread]) -> (u64, u64) {
    let stretches = threads.iter().flat_map(|thread| &thread.stretches);
    let samples = threads.iter().flat_map(|thread| &thread.samples);
    let times = stretches
        .map(|s| (s.from, s.to))
        .chain(samples.map(|&(time, _)| (time, time)));
    times
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        .unwrap_or_default()
}

/// how many tracks ev-profiler reads from one recording.
const MAX_TRACKS: usize = 8192;

/// What is not in the file.
#[derive(Default)]
pub struct LeftOut {
    /// threads, all of their tracks.
    pub threads: usize,
    /// whether a thread is without the causes of its waits.
    pub causes: bool,
}

/// Which threads are in the file. If their tracks are too many, those
/// that did the least are not.
fn kept(threads: &[Thread], causes: &[Option<Causes>]) -> Vec<bool> {
    let mut order: Vec<usize> = (0..threads.len()).collect();
    order.sort_by_key(|&at| {
        let thread = &threads[at];
        let records = thread.stretches.len() + thread.samples.len();
        (thread.spans.is_empty(), std::cmp::Reverse(records))
    });
    let mut kept = vec![false; threads.len()];
    let mut tracks = 0;
    for at in order {
        let thread = &threads[at];
        tracks += usize::from(!thread.stretches.is_empty());
        tracks += usize::from(!thread.samples.is_empty());
        tracks += if causes[at].is_some() { 2 } else { 0 };
        // the spans become a track too, or more where they cross.
        tracks += if thread.spans.is_empty() { 0 } else { 8 };
        if tracks > MAX_TRACKS {
            break;
        }
        kept[at] = true;
    }
    kept
}

/// Writes up to four tracks for a thread: what it did at every instant,
/// its CPU samples, and both again with its waits followed to their
/// causes. `spans` are the names of the spans, and `room` is what the
/// causes may take. Says what there was no room for.
pub fn write(
    out: &mut impl Write,
    timeline: &Timeline,
    resolved: &Resolved,
    spans: &[String],
    frequency: u64,
    mut room: Room,
) -> Result<LeftOut> {
    let mut tables = Tables::default();
    let span_names: Vec<u32> = spans.iter().map(|name| tables.string(name)).collect();
    let (from, to) = range(&timeline.threads);
    // the tables are shared by all threads since version 60. without the
    // range, the Firefox Profiler ends it where the last sample starts.
    write!(
        out,
        "{{\"meta\":{{\"preprocessedProfileVersion\":60,\"version\":32,\"symbolicated\":true,\
         \"product\":\"evp-wall\",\"interval\":{},\"startTime\":0,\"profilingStartTime\":{},\
         \"profilingEndTime\":{},\"initialSelectedThreads\":[0],\
         \"processType\":0,\"stackwalk\":1,\
         \"debug\":false,\"categories\":[{{\"name\":\"Other\",\"color\":\"grey\",\
         \"subcategories\":[\"Other\"]}}],\"markerSchema\":[]}},\"libs\":[],\"threads\":[",
        millis(1_000_000_000 / frequency),
        millis(from),
        millis(to)
    )?;
    let mut first = true;
    let mut mains = HashSet::new();
    let mut left_out = LeftOut::default();
    let mut chains = Chains::default();
    // where there is no room for all, it is for the threads that are
    // asked about first: those with a span, and the first of a process.
    let mut order: Vec<usize> = (0..timeline.threads.len()).collect();
    order.sort_by_key(|&at| {
        let thread = &timeline.threads[at];
        (thread.spans.is_empty(), thread.tid != thread.tgid)
    });
    let mut causes: Vec<Option<Causes>> = Vec::new();
    causes.resize_with(timeline.threads.len(), || None);
    for at in order {
        causes[at] = causes::follow(&timeline.threads, at, &mut chains, &mut room);
    }
    let kept = kept(&timeline.threads, &causes);
    left_out.threads = kept.iter().filter(|&&kept| !kept).count();
    for ((thread, followed), kept) in timeline.threads.iter().zip(causes).zip(kept) {
        if !kept {
            continue;
        }
        let waits = |s: &crate::timeline::Stretch| s.doing == Doing::Blocked && s.by.is_some();
        left_out.causes |= followed.is_none() && thread.stretches.iter().any(waits);
        let names = Names {
            resolved,
            chains: &chains,
            threads: &timeline.threads,
            strangers: &timeline.strangers,
        };
        let mut track = |what, samples: Vec<_>, spans| {
            // the Firefox Profiler shows one main thread of a process,
            // and has no place for others. a program that a second thread
            // starts has the id of the first one too.
            let main =
                thread.tid == thread.tgid && !samples.is_empty() && mains.insert(thread.tgid);
            Track {
                thread,
                what,
                main,
                samples,
                spans,
            }
            .write(out, &mut first, &span_names)
        };
        let samples = thread.stretches.iter().map(|s| {
            let stack = tables.stack(&names, 0, Some(s.doing), s.stack);
            (s.from, Some(s.to - s.from), stack)
        });
        track("wall", samples.collect(), &thread.spans)?;
        let samples = thread
            .samples
            .iter()
            .map(|&(time, stack)| (time, None, tables.stack(&names, 0, None, stack)));
        track("cpu samples", samples.collect(), &[])?;
        let Some(followed) = followed else {
            continue;
        };
        let samples = followed.pieces.iter().map(|p| {
            let stack = tables.stack(&names, p.chain, p.doing, p.stack);
            (p.from, Some(p.to - p.from), stack)
        });
        track("causes", samples.collect(), &[])?;
        let samples = followed
            .samples
            .iter()
            .map(|&(time, stack, chain)| (time, None, tables.stack(&names, chain, None, stack)));
        track("causes cpu samples", samples.collect(), &[])?;
    }
    write!(out, "],\"shared\":{{\"stringArray\":[")?;
    for (i, text) in tables.strings.iter().enumerate() {
        let comma = if i == 0 { "" } else { "," };
        write!(out, "{comma}{}", quote(text))?;
    }
    write!(
        out,
        "],\"resourceTable\":{{\"length\":{}",
        tables.modules.rows.len()
    )?;
    column(out, "name", &tables.modules.rows, u32::to_string)?;
    column(out, "lib", &tables.modules.rows, |_| "null".to_owned())?;
    column(out, "host", &tables.modules.rows, |_| "null".to_owned())?;
    column(out, "type", &tables.modules.rows, |_| "0".to_owned())?;
    let functions = &tables.functions.rows;
    write!(out, "}},\"funcTable\":{{\"length\":{}", functions.len())?;
    column(out, "name", functions, |f| f.0.to_string())?;
    column(out, "isJS", functions, |_| "false".to_owned())?;
    column(out, "relevantForJS", functions, |_| "false".to_owned())?;
    column(out, "resource", functions, |f| f.1.to_string())?;
    column(out, "source", functions, |f| or_null(f.2))?;
    column(out, "lineNumber", functions, |_| "null".to_owned())?;
    column(out, "columnNumber", functions, |_| "null".to_owned())?;
    let frames = &tables.frames.rows;
    write!(out, "}},\"frameTable\":{{\"length\":{}", frames.len())?;
    column(out, "address", frames, |_| "-1".to_owned())?;
    column(out, "inlineDepth", frames, |_| "0".to_owned())?;
    column(out, "category", frames, |_| "0".to_owned())?;
    column(out, "subcategory", frames, |_| "0".to_owned())?;
    column(out, "func", frames, |f| f.0.to_string())?;
    column(out, "nativeSymbol", frames, |_| "null".to_owned())?;
    column(out, "innerWindowID", frames, |_| "null".to_owned())?;
    column(out, "line", frames, |f| {
        or_null(Some(f.1).filter(|&line| line > 0))
    })?;
    column(out, "column", frames, |_| "null".to_owned())?;
    let stacks = &tables.stacks.rows;
    write!(out, "}},\"stackTable\":{{\"length\":{}", stacks.len())?;
    column(out, "frame", stacks, |s| s.1.to_string())?;
    column(out, "prefix", stacks, |s| or_null(s.0))?;
    let sources = &tables.sources.rows;
    write!(out, "}},\"sources\":{{\"length\":{}", sources.len())?;
    column(out, "uuid", sources, |_| "null".to_owned())?;
    column(out, "filename", sources, u32::to_string)?;
    writeln!(
        out,
        "}},\"nativeSymbols\":{{\"length\":0,\"libIndex\":[],\"address\":[],\
         \"name\":[],\"functionSize\":[]}}}}}}"
    )?;
    Ok(left_out)
}
