//! Writes the processed profile format of the Firefox Profiler.

use crate::symbols::{Frame, Resolved};
use crate::timeline::{Doing, StackId, Thread, Timeline};
use std::collections::HashMap;
use std::io::{Result, Write};

#[derive(Default)]
struct Tables {
    strings: Vec<String>,
    string_numbers: HashMap<String, u32>,
    /// name, module, file.
    functions: Numbers<(u32, u32, u32)>,
    /// function, line.
    frames: Numbers<(u32, u32)>,
    /// caller, frame.
    stacks: Numbers<(Option<u32>, u32)>,
    modules: Numbers<u32>,
    done: HashMap<(Option<Doing>, StackId), Option<u32>>,
}

struct Numbers<T> {
    rows: Vec<T>,
    numbers: HashMap<T, u32>,
}

impl<T> Default for Numbers<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            numbers: HashMap::new(),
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
        let file = self.string(&frame.file);
        let function = self.functions.number((name, module, file));
        let frame = self.frames.number((function, frame.line));
        self.stacks.number((caller, frame))
    }

    /// The row of a stack, below a frame that says what the thread was
    /// doing. `None` is a stack without frames.
    fn stack(&mut self, doing: Option<Doing>, id: StackId, names: &Resolved) -> Option<u32> {
        if let Some(&known) = self.done.get(&(doing, id)) {
            return known;
        }
        let root = doing.map(|doing| Frame {
            name: match doing {
                Doing::Running => "[on cpu]",
                Doing::Blocked => "[blocked]",
                Doing::Waiting => "[waiting for a cpu]",
            }
            .to_owned(),
            ..Frame::default()
        });
        let row = root
            .iter()
            .chain(names.stack(id))
            .fold(None, |caller, frame| Some(self.push(caller, frame)));
        self.done.insert((doing, id), row);
        row
    }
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

/// Writes one thread as it was for the whole of its time, and one with
/// its samples if it has any. `spans` are the names of the spans.
pub fn write(
    out: &mut impl Write,
    timeline: &Timeline,
    names: &Resolved,
    spans: &[String],
    frequency: u64,
) -> Result<()> {
    let mut tables = Tables::default();
    let span_names: Vec<u32> = spans.iter().map(|name| tables.string(name)).collect();
    write!(
        out,
        "{{\"meta\":{{\"preprocessedProfileVersion\":58,\"version\":32,\"symbolicated\":true,\
         \"product\":\"evp-wall\",\"interval\":{},\"startTime\":0,\"initialSelectedThreads\":[0],\"processType\":0,\"stackwalk\":1,\
         \"debug\":false,\"categories\":[{{\"name\":\"Other\",\"color\":\"grey\",\
         \"subcategories\":[\"Other\"]}}],\"markerSchema\":[]}},\"libs\":[],\"threads\":[",
        millis(1_000_000_000 / frequency)
    )?;
    let mut first = true;
    for thread in &timeline.threads {
        if !thread.stretches.is_empty() {
            separate(out, &mut first)?;
            let rows: Vec<Option<u32>> = thread
                .stretches
                .iter()
                .map(|stretch| tables.stack(Some(stretch.doing), stretch.stack, names))
                .collect();
            head(out, thread, "wall")?;
            write!(
                out,
                "\"length\":{},\"weightType\":\"tracing-ms\"",
                rows.len()
            )?;
            column(out, "stack", &rows, |&row| or_null(row))?;
            column(out, "time", &thread.stretches, |s| millis(s.from))?;
            column(out, "weight", &thread.stretches, |s| millis(s.to - s.from))?;
            write!(out, "}},\"markers\":{{\"length\":{}", thread.spans.len())?;
            column(out, "name", &thread.spans, |s| {
                span_names[s.name as usize].to_string()
            })?;
            column(out, "startTime", &thread.spans, |s| millis(s.from))?;
            column(out, "endTime", &thread.spans, |s| millis(s.to))?;
            column(out, "phase", &thread.spans, |_| "1".to_owned())?;
            column(out, "category", &thread.spans, |_| "0".to_owned())?;
            column(out, "data", &thread.spans, |_| "null".to_owned())?;
            write!(out, "}}}}")?;
        }
        if !thread.samples.is_empty() {
            separate(out, &mut first)?;
            let rows: Vec<Option<u32>> = thread
                .samples
                .iter()
                .map(|&(_, stack)| tables.stack(None, stack, names))
                .collect();
            head(out, thread, "cpu samples")?;
            write!(out, "\"length\":{},\"weightType\":\"samples\"", rows.len())?;
            column(out, "stack", &rows, |&row| or_null(row))?;
            column(out, "time", &thread.samples, |&(time, _)| millis(time))?;
            write!(
                out,
                "}},\"markers\":{{\"length\":0,\"name\":[],\"startTime\":[],"
            )?;
            write!(
                out,
                "\"endTime\":[],\"phase\":[],\"category\":[],\"data\":[]}}}}"
            )?;
        }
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
    column(out, "fileName", functions, |f| {
        or_null(Some(f.2).filter(|&file| !tables.strings[file as usize].is_empty()))
    })?;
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
    writeln!(out, "}}}}}}")
}

fn separate(out: &mut impl Write, first: &mut bool) -> Result<()> {
    if !std::mem::take(first) {
        write!(out, ",")?;
    }
    Ok(())
}

fn head(out: &mut impl Write, thread: &Thread, what: &str) -> Result<()> {
    let comm = thread.comm.split(|&byte| byte == 0).next().unwrap_or(&[]);
    let comm = String::from_utf8_lossy(comm);
    write!(
        out,
        "{{\"name\":{},\"processName\":{},\"processType\":\"default\",\"isMainThread\":{},\
         \"pid\":\"{}\",\"tid\":{},\"samples\":{{",
        quote(&format!("{comm} {what}")),
        quote(&comm),
        thread.tgid == thread.tid,
        thread.tgid,
        thread.tid
    )
}
