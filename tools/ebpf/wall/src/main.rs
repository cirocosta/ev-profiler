//! Records where the time of a program goes, on a CPU and off it, with
//! eBPF. Writes a profile that `ev-profiler` and the Firefox Profiler read.

mod causes;
mod event;
mod firefox;
mod hash;
mod symbols;
mod sys;
mod timeline;

use causes::Room;
use event::{Event, Kind, State};
use libbpf_rs::{
    Link, MapCore as _, MapFlags, Object, ObjectBuilder, RingBufferBuilder, UprobeOpts,
};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufWriter, Write as _};
use std::os::fd::IntoRawFd as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use symbols::Symbols;
use timeline::Timeline;

static PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wall.bpf.o"));

/// roles in the `processes` map, as in `wall.bpf.c`.
const PARENT: u32 = 1;
const RECORDED: u32 = 3;

/// how often events are read when nothing is urgent.
const PACE: Duration = Duration::from_millis(20);

/// what ev-profiler reads from one recording.
const MAX_RECORDS: usize = 3_999_000;

/// how many events are read before anything else is looked at.
const BATCH: u32 = 50_000;

/// what the reader of the events returns to stop the reading.
const PAUSE: i32 = -1;

/// the number of the first pid namespace, the same in every kernel.
const FIRST_PID_NAMESPACE: u64 = 0xEFFF_FFFC;

const HELP: &str = "\
evp-wall - record where the time of a program goes, on a CPU and off it

Usage: evp-wall [options] -o FILE -- PROGRAM [ARGUMENT...]
       evp-wall [options] -o FILE --pid PID [--pid PID...]

It needs root. With sudo, the program runs as the user who called sudo.

  -o FILE                  the recording to write. It must not exist.
  --pid PID                record a running process, until Ctrl-C. Can be
                           given more than once, and with a PROGRAM.
  --follow                 record any process from when it wakes one that
                           is recorded, or is woken by one.
  --span [NAME=]FILE:FUNCTION
                           record each call of a function as a span.
  --time-limit DURATION    stop after a while, such as 5s or 300ms.
  -F FREQUENCY             CPU samples each second, 999 unless given.
  -h, --help               show this text.
";

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Span {
    name: String,
    file: PathBuf,
    offset: usize,
}

struct Options {
    out: PathBuf,
    pids: Vec<u32>,
    program: Vec<OsString>,
    follow: bool,
    spans: Vec<Span>,
    limit: Option<Duration>,
    frequency: u64,
}

fn duration(text: &str) -> Option<Duration> {
    let (digits, unit) = text.split_at(text.find(|c: char| !c.is_ascii_digit())?);
    let count = digits.parse().ok().filter(|&count| count > 0)?;
    match unit {
        "ms" => Some(Duration::from_millis(count)),
        "s" => Some(Duration::from_secs(count)),
        _ => None,
    }
}

fn span(text: &str) -> Result<Span> {
    let bad = || format!("--span takes [NAME=]FILE:FUNCTION, not {text}");
    let (name, place) = match text.split_once('=') {
        Some((name, place)) => (Some(name), place),
        None => (None, text),
    };
    let (file, function) = place.split_once(':').ok_or_else(bad)?;
    if file.is_empty() || function.is_empty() {
        return Err(bad().into());
    }
    let file = fs::canonicalize(file).map_err(|error| format!("{file}: {error}"))?;
    Ok(Span {
        name: name.unwrap_or(function).to_owned(),
        offset: symbols::function(&file, function)?,
        file,
    })
}

fn options() -> Result<Option<Options>> {
    let mut arguments = std::env::args_os().skip(1);
    let (mut out, mut pids, mut limit) = (None, Vec::new(), None);
    let (mut spans, mut program) = (Vec::new(), Vec::new());
    let (mut follow, mut frequency) = (false, 999);
    while let Some(argument) = arguments.next() {
        let name = argument.to_string_lossy().into_owned();
        if name == "--" {
            program = arguments.collect();
            break;
        }
        if name == "-h" || name == "--help" {
            return Ok(None);
        }
        if name == "--follow" {
            follow = true;
            continue;
        }
        if !["-o", "--pid", "--span", "--time-limit", "-F"].contains(&&*name) {
            return Err(format!("unknown option {name}. See evp-wall --help").into());
        }
        let value = arguments
            .next()
            .ok_or_else(|| format!("{name} needs a value"))?;
        if name == "-o" {
            out = Some(PathBuf::from(value));
            continue;
        }
        let value = value.to_str().ok_or_else(|| format!("{name}: not UTF-8"))?;
        let bad = || format!("{name} does not take {value}");
        match &*name {
            "--pid" => pids.push(value.parse().ok().filter(|&pid| pid > 0).ok_or_else(bad)?),
            "--span" => spans.push(span(value)?),
            "--time-limit" => limit = Some(duration(value).ok_or_else(bad)?),
            _ => {
                let range = 1..=10_000;
                frequency = value
                    .parse()
                    .ok()
                    .filter(|f| range.contains(f))
                    .ok_or_else(bad)?;
            }
        }
    }
    if pids.is_empty() && program.is_empty() {
        return Err("give --pid PID or -- PROGRAM. See evp-wall --help".into());
    }
    Ok(Some(Options {
        out: out.ok_or("-o FILE is missing")?,
        pids,
        program,
        follow,
        spans,
        limit,
        frequency,
    }))
}

/// The CPUs in a list such as `0-3,6`.
fn cpus(list: &str) -> Option<Vec<u32>> {
    let mut cpus = Vec::new();
    for range in list.trim().split(',') {
        let (from, to) = range.split_once('-').unwrap_or((range, range));
        cpus.extend(from.parse::<u32>().ok()?..=to.parse().ok()?);
    }
    Some(cpus)
}

/// Starts the probes. They end when the links are dropped. Says too
/// whether the one on new mappings could be started.
fn attach(object: &Object, options: &Options) -> Result<(Vec<Link>, bool)> {
    let mut links = Vec::new();
    let mut told = false;
    let online = fs::read_to_string("/sys/devices/system/cpu/online")?;
    for program in object.progs_mut() {
        match program.name().to_str() {
            Some("on_sample") => {
                for cpu in cpus(&online).ok_or("no list of the online CPUs")? {
                    let clock = sys::cpu_clock(cpu, options.frequency)?;
                    // the link closes the clock when it is dropped.
                    links.push(program.attach_perf_event(clock.into_raw_fd())?);
                }
            }
            Some(name @ ("on_begin" | "on_end")) => {
                for (number, span) in options.spans.iter().enumerate() {
                    let probe = UprobeOpts {
                        cookie: number as u64,
                        retprobe: name == "on_end",
                        ..UprobeOpts::default()
                    };
                    links.push(program.attach_uprobe_with_opts(
                        -1,
                        &span.file,
                        span.offset,
                        probe,
                    )?);
                }
            }
            // not a stable name in the kernel, and the rest is as good
            // for most programs.
            Some("on_map") => {
                let link = program.attach().ok();
                told = link.is_some();
                links.extend(link);
            }
            _ => links.push(program.attach()?),
        }
    }
    Ok((links, told))
}

/// the user who called sudo.
fn caller() -> Option<(u32, u32)> {
    let id = |name| std::env::var(name).ok()?.parse().ok();
    Some((id("SUDO_UID")?, id("SUDO_GID")?))
}

fn launch(program: &[OsString], open_files: libc::rlimit) -> Result<Child> {
    let mut command = Command::new(&program[0]);
    command.args(&program[1..]);
    sys::limit_open_files(&mut command, open_files);
    if let Some((user, group)) = caller() {
        sys::run_as(&mut command, user, group)?;
    }
    let failed = |error| format!("{}: {error}", Path::new(&program[0]).display());
    Ok(command.spawn().map_err(failed)?)
}

fn map<'a>(object: &'a Object, name: &str) -> Result<libbpf_rs::Map<'a>> {
    object
        .maps()
        .find(|map| map.name() == name)
        .ok_or_else(|| format!("the eBPF program has no map {name}").into())
}

/// Whether a process runs. One that ended stays until its parent asks.
fn alive(pid: u32) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => {
            // the state is after the name, which can have anything in it.
            let state = stat.rsplit(')').next().unwrap_or("").trim_start();
            !state.starts_with(['Z', 'X'])
        }
        // it is not gone because it cannot be looked at.
        Err(_) => Path::new(&format!("/proc/{pid}")).exists(),
    }
}

/// Where the kernel functions are that `state` of the kernel side asks
/// for, in its order, each up to where the next function begins.
fn sent_to_itself() -> Option<[[u64; 2]; 2]> {
    let symbols = fs::read_to_string("/proc/kallsyms").ok()?;
    let address = |line: &str| u64::from_str_radix(line.split(' ').next()?, 16).ok();
    let range = |name: &str| {
        let line = symbols.lines().find(|line| line.ends_with(name))?;
        let from = address(line).filter(|&from| from > 0)?;
        let later = symbols.lines().filter_map(address).filter(|&at| at > from);
        Some([from, later.min()?])
    };
    Some([range(" __local_bh_enable_ip")?, range(" process_backlog")?])
}

/// Writes what the kernel side is told to `state`, after two counts.
fn tell(object: &Object, ranges: [[u64; 2]; 2], follow: bool) -> Result<()> {
    let globals = object
        .maps()
        .find(|map| map.name().to_string_lossy().ends_with(".bss"))
        .ok_or("the eBPF program has no state")?;
    let key = 0u32.to_ne_bytes();
    let mut state = globals
        .lookup(&key, MapFlags::ANY)?
        .ok_or("the eBPF program has no state")?;
    let [own, backlog] = ranges;
    let told = [own[0], own[1], backlog[0], backlog[1], u64::from(follow)];
    let bytes = told.iter().flat_map(|told| told.to_ne_bytes());
    for (to, from) in state[16..56].iter_mut().zip(bytes) {
        *to = from;
    }
    Ok(globals.update(&key, &state, MapFlags::ANY)?)
}

/// how many events found the ring buffer full, and how many processes
/// found no place in the map.
fn counters(object: &Object) -> Result<[u64; 2]> {
    let globals = object
        .maps()
        .find(|map| map.name().to_string_lossy().ends_with(".bss"))
        .ok_or("the eBPF program has no counters")?;
    let bytes = globals
        .lookup(&0u32.to_ne_bytes(), MapFlags::ANY)?
        .unwrap_or_default();
    let count = |at: usize| Some(u64::from_ne_bytes(*bytes.get(at..)?.first_chunk()?));
    let counts = count(0)
        .zip(count(8))
        .map(|(lost, left_out)| [lost, left_out]);
    Ok(counts.ok_or("the eBPF program has no counters")?)
}

/// Sets `started` once a program runs that the file may not be deleted
/// under: it can have put something else in its place.
fn record(options: &Options, file: File, started: &Cell<bool>) -> Result<()> {
    if fs::metadata("/proc/self/ns/pid")?.ino() != FIRST_PID_NAMESPACE {
        return Err("it cannot know its processes in a pid namespace. Run it outside of it".into());
    }
    let object = ObjectBuilder::default()
        .open_memory(PROGRAM)?
        .load()
        .map_err(|error| format!("cannot load the eBPF program, which needs root: {error}"))?;
    let processes = map(&object, "processes")?;
    let record = |pid: u32, role: u32| {
        // `struct process`: the role, and no time when it began.
        let value = [role, 0, 0, 0].map(u32::to_ne_bytes).concat();
        processes.update(&pid.to_ne_bytes(), &value, MapFlags::ANY)
    };
    let mut found = false;
    for &pid in &options.pids {
        // one of several can end before this looks.
        let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) else {
            eprintln!("evp-wall: there is no process {pid}");
            continue;
        };
        let process = status.lines().find_map(|line| line.strip_prefix("Tgid:"));
        let process = process.map_or("", str::trim);
        if process != pid.to_string() {
            return Err(format!("{pid} is a thread. Its process is {process}").into());
        }
        record(pid, RECORDED)?;
        found = true;
    }
    if !found && options.program.is_empty() {
        return Err("there is nothing to record".into());
    }
    record(std::process::id(), PARENT)?;
    let ranges = sent_to_itself();
    if ranges.is_none() {
        eprintln!(
            "evp-wall: the kernel does not say where its functions are, so a wait for data \
             over the network of this machine is not followed"
        );
    }
    tell(&object, ranges.unwrap_or_default(), options.follow)?;

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGINT, libc::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let deadline = Cell::new(u64::MAX);
    let open_files = sys::raise_open_files()?;
    let mut symbols = Symbols::default();
    // some are left for what else is opened.
    symbols.spare = (open_files.rlim_max as usize).saturating_sub(256);
    let state = RefCell::new((Timeline::default(), symbols));
    // events can come as fast as they are read. the loop below looks at
    // whether to stop only when this pauses the reading.
    let (batch, draining, last) = (Cell::new(0), Cell::new(false), Cell::new(0));
    let events = map(&object, "events")?;
    let mut room = Vec::new();
    let followed = RefCell::new(Vec::new());
    let mut ring = RingBufferBuilder::new();
    ring.add(&events, |bytes| {
        let (timeline, symbols) = &mut *state.borrow_mut();
        if timeline.records >= MAX_RECORDS {
            return PAUSE;
        }
        let Some(event) = Event::read(bytes, &mut room) else {
            return 0;
        };
        if event.seq == 1
            && event.tid == event.tgid
            && matches!(event.kind, Kind::In(_) | Kind::Out(_))
        {
            // the id can have been another process before.
            symbols.forget(event.tgid);
        }
        let stack = match event.kind {
            Kind::Out(_) | Kind::Sample => symbols.stack(event.tgid, event.stack, event.kernel),
            Kind::Exec(_) => {
                symbols.forget(event.tgid);
                0
            }
            Kind::Map => {
                symbols.change(event.tgid);
                return 0;
            }
            Kind::Follow => {
                symbols.forget(event.tgid);
                followed.borrow_mut().push((event.comm, event.tgid));
                return 0;
            }
            _ => 0,
        };
        if event.kind == Kind::Out(State::Dead) && event.tid == event.tgid {
            symbols.end(event.tgid);
        }
        timeline.add(&event, stack);
        last.set(last.get().max(event.time));
        batch.set(batch.get() + 1);
        let pause =
            batch.get() >= BATCH || event.time >= deadline.get() || stop.load(Ordering::Relaxed);
        if pause && !draining.get() { PAUSE } else { 0 }
    })?;
    let ring = ring.build()?;
    let bells = map(&object, "bells")?;
    let mut bell = RingBufferBuilder::new();
    bell.add(&bells, |_| 0)?;
    let bell = bell.build()?;
    let (probes, told) = attach(&object, options)?;
    state.borrow_mut().1.told = told;
    // it takes a while to start the probes.
    if let Some(limit) = options.limit {
        let limit = limit.as_nanos().try_into().unwrap_or(u64::MAX);
        deadline.set(sys::monotonic().saturating_add(limit));
    }
    let mut child = match options.program.is_empty() {
        true => None,
        false => Some(launch(&options.program, open_files)?),
    };
    started.set(true);
    let mut exit = None;
    let mut doubted = 0;
    let full = loop {
        if batch.replace(0) < BATCH {
            bell.poll(PACE).or_else(|error| {
                // a signal ends the wait.
                match error.kind() {
                    libbpf_rs::ErrorKind::Interrupted => Ok(()),
                    _ => Err(error),
                }
            })?;
        }
        // the only error is the pause.
        ring.consume_raw();
        let [lost, _] = counters(&object)?;
        if lost > doubted {
            state.borrow_mut().1.doubt();
            doubted = lost;
        }
        let ended = match &mut child {
            Some(child) => {
                exit = child.try_wait()?;
                exit.is_some()
            }
            None => !options.pids.iter().any(|&pid| alive(pid)),
        };
        let full = state.borrow().0.records >= MAX_RECORDS;
        if ended || full || stop.load(Ordering::Relaxed) || sys::monotonic() >= deadline.get() {
            break full;
        }
    };
    let mut end = sys::monotonic().min(deadline.get());
    drop(probes);
    let [lost, left_out] = counters(&object)?;
    if !full {
        draining.set(true);
        ring.consume_raw();
    }
    drop(ring);
    let full = state.borrow().0.records >= MAX_RECORDS;
    if full {
        // the rest was not read, so the recording ends with what was.
        end = end.min(last.get());
    }
    if let Some(mut child) = child
        && child.try_wait()?.is_none()
    {
        sys::terminate(child.id());
    }

    let (mut timeline, symbols) = state.into_inner();
    let threads = map(&object, "threads")?;
    timeline.finish(end, |tid, count| {
        let counted = || {
            let thread = threads
                .lookup(&tid.to_ne_bytes(), MapFlags::ANY)
                .ok()
                .flatten()?;
            // the third member of `struct thread`, after two of 8 bytes.
            Some(u32::from_ne_bytes(*thread.get(16..)?.first_chunk()?))
        };
        (full && lost == 0) || counted() == Some(count)
    });
    if symbols.not_held > 0 {
        eprintln!(
            "evp-wall: {} files of the program could not be held open, and have no names if \
             something else has their path now.",
            symbols.not_held
        );
    }
    let names = symbols.resolve();
    timeline.join_retries(|stack| names.at_futex(stack));
    let spans: Vec<String> = options.spans.iter().map(|span| span.name.clone()).collect();
    let mut file = BufWriter::new(file);
    let room = Room {
        records: MAX_RECORDS.saturating_sub(timeline.records),
        steps: 2 * MAX_RECORDS,
    };
    let left = firefox::write(
        &mut file,
        &timeline,
        &names,
        &spans,
        options.frequency,
        room,
    )?;
    if left.threads > 0 {
        eprintln!(
            "evp-wall: the {} threads that did the least are left out, as ev-profiler does not \
             read so many tracks.",
            left.threads
        );
    }
    if left.causes {
        eprintln!(
            "evp-wall: the causes of waits are left out for some threads, as they are too many."
        );
    }
    file.flush()?;
    if let Some((user, group)) = caller() {
        // not by the path, where the program can have put a link.
        std::os::unix::fs::fchown(file.get_ref(), Some(user), Some(group))?;
    }
    report(&timeline, [lost, left_out], full, exit, &options.out);
    tell_followed(&followed.borrow());
    Ok(())
}

/// Names the processes that nobody asked for by name.
fn tell_followed(followed: &[([u8; 16], u32)]) {
    const SHOWN: usize = 20;
    if followed.is_empty() {
        return;
    }
    let named = |(comm, pid): &([u8; 16], u32)| format!("{} ({pid})", firefox::comm(comm));
    let names: Vec<String> = followed.iter().take(SHOWN).map(named).collect();
    let more = match followed.len().saturating_sub(SHOWN) {
        0 => String::new(),
        more => format!(", and {more} more"),
    };
    eprintln!(
        "evp-wall: it followed waits into {}{more}",
        names.join(", ")
    );
}

fn report(
    timeline: &Timeline,
    [lost, left_out]: [u64; 2],
    full: bool,
    exit: Option<ExitStatus>,
    out: &Path,
) {
    let threads = timeline.threads.len();
    let stretches: usize = timeline.threads.iter().map(|t| t.stretches.len()).sum();
    let samples: usize = timeline.threads.iter().map(|t| t.samples.len()).sum();
    let spans: usize = timeline.threads.iter().map(|t| t.spans.len()).sum();
    eprintln!(
        "evp-wall: {threads} threads, {stretches} stretches, {samples} CPU samples, {spans} spans. \
         Read them with: ev-profiler summary {}",
        out.display()
    );
    if let Some(exit) = exit.filter(|exit| !exit.success()) {
        eprintln!("evp-wall: the program failed ({exit}).");
    }
    if full {
        eprintln!(
            "evp-wall: it stopped early, at the most that ev-profiler reads from one recording."
        );
    }
    if left_out > 0 {
        eprintln!("evp-wall: {left_out} processes were not recorded, as there were too many.");
    }
    if lost > 0 || timeline.gaps > 0 {
        eprintln!(
            "evp-wall: {lost} events were lost, which left {} gaps in the time of the threads.",
            timeline.gaps
        );
    }
    if timeline.halves > 0 {
        eprintln!(
            "evp-wall: {} calls of a span function were not seen from begin to end and are left out.",
            timeline.halves
        );
    }
}

fn main() -> ExitCode {
    let started = Cell::new(false);
    let done = match options() {
        Ok(None) => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Some(options)) => match File::create_new(&options.out) {
            // nothing is left behind when there is no recording.
            Ok(file) => record(&options, file, &started).inspect_err(|_| {
                if !started.get() {
                    let _ = fs::remove_file(&options.out);
                }
            }),
            Err(error) => Err(format!("{}: {error}", options.out.display()).into()),
        },
        Err(error) => Err(error),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("evp-wall: {error}");
            ExitCode::FAILURE
        }
    }
}
