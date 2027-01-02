//! Records where the time of a program goes, on a CPU and off it, with
//! eBPF. Writes a profile that `ev-profiler` and the Firefox Profiler read.

mod causes;
mod event;
mod firefox;
mod symbols;
mod sys;
mod timeline;

use event::{Event, Kind};
use libbpf_rs::{
    Link, MapCore as _, MapFlags, Object, ObjectBuilder, RingBufferBuilder, UprobeOpts,
};
use std::cell::RefCell;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufWriter, Write as _};
use std::os::fd::IntoRawFd as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use symbols::Symbols;
use timeline::Timeline;

static PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wall.bpf.o"));

/// roles in the `processes` map, as in `wall.bpf.c`.
const PARENT: u32 = 1;
const RECORDED: u32 = 3;

/// how often events are read when nothing is urgent.
const PACE: Duration = Duration::from_millis(20);

/// what ev-profiler reads from one recording.
const MAX_RECORDS: usize = 4_000_000;

const HELP: &str = "\
evp-wall - record where the time of a program goes, on a CPU and off it

Usage: evp-wall [options] -o FILE -- PROGRAM [ARGUMENT...]
       evp-wall [options] -o FILE --pid PID

It needs root. With sudo, the program runs as the user who called sudo.

  -o FILE                  the recording to write. It must not exist.
  --pid PID                record a running process, until Ctrl-C.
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
    pid: Option<u32>,
    program: Vec<OsString>,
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
    let (mut out, mut pid, mut limit) = (None, None, None);
    let (mut spans, mut program) = (Vec::new(), Vec::new());
    let mut frequency = 999;
    while let Some(argument) = arguments.next() {
        let name = argument.to_string_lossy().into_owned();
        if name == "--" {
            program = arguments.collect();
            break;
        }
        if name == "-h" || name == "--help" {
            return Ok(None);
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
            "--pid" => pid = Some(value.parse().ok().filter(|&pid| pid > 0).ok_or_else(bad)?),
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
    if pid.is_some() != program.is_empty() {
        return Err("give either --pid PID or -- PROGRAM. See evp-wall --help".into());
    }
    Ok(Some(Options {
        out: out.ok_or("-o FILE is missing")?,
        pid,
        program,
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

/// Starts the probes. They end when the links are dropped.
fn attach(object: &Object, options: &Options) -> Result<Vec<Link>> {
    let mut links = Vec::new();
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
            _ => links.push(program.attach()?),
        }
    }
    Ok(links)
}

/// the user who called sudo.
fn caller() -> Option<(u32, u32)> {
    let id = |name| std::env::var(name).ok()?.parse().ok();
    Some((id("SUDO_UID")?, id("SUDO_GID")?))
}

fn launch(program: &[OsString]) -> Result<Child> {
    let mut command = Command::new(&program[0]);
    command.args(&program[1..]);
    if let Some((user, group)) = caller() {
        command.uid(user).gid(group);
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

/// how many events found the ring buffer full.
fn lost(object: &Object) -> Option<u64> {
    let globals = object
        .maps()
        .find(|map| map.name().to_string_lossy().ends_with(".bss"))?;
    let bytes = globals.lookup(&0u32.to_ne_bytes(), MapFlags::ANY).ok()??;
    Some(u64::from_ne_bytes(*bytes.first_chunk()?))
}

fn record(options: &Options, file: File) -> Result<()> {
    let object = ObjectBuilder::default()
        .open_memory(PROGRAM)?
        .load()
        .map_err(|error| format!("cannot load the eBPF program, which needs root: {error}"))?;
    let (root, value) = match options.pid {
        Some(pid) if !Path::new(&format!("/proc/{pid}")).exists() => {
            return Err(format!("there is no process {pid}").into());
        }
        Some(pid) => (pid, RECORDED),
        None => (std::process::id(), PARENT),
    };
    map(&object, "processes")?.update(
        &root.to_ne_bytes(),
        // `struct process`: the role, and no time when it began.
        &[value, 0, 0, 0].map(u32::to_ne_bytes).concat(),
        MapFlags::ANY,
    )?;

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGINT, libc::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let state = RefCell::new((Timeline::default(), Symbols::default()));
    let events = map(&object, "events")?;
    let mut ring = RingBufferBuilder::new();
    ring.add(&events, |bytes| {
        let (timeline, symbols) = &mut *state.borrow_mut();
        if let Some(event) = Event::read(bytes) {
            if event.kind == Kind::Exec {
                symbols.forget(event.tgid);
            }
            let stack = match event.kind {
                Kind::Out(_) | Kind::Sample => {
                    symbols.stack(event.tgid, &event.kernel, &event.user)
                }
                _ => 0,
            };
            timeline.add(&event, stack);
        }
        0
    })?;
    let ring = ring.build()?;
    let bells = map(&object, "bells")?;
    let mut bell = RingBufferBuilder::new();
    bell.add(&bells, |_| 0)?;
    let bell = bell.build()?;
    let probes = attach(&object, options)?;
    let mut child = match options.pid {
        Some(_) => None,
        None => Some(launch(&options.program)?),
    };
    let started = Instant::now();
    let mut why = "";
    loop {
        bell.poll(PACE).or_else(|error| {
            // a signal ends the wait.
            match error.kind() {
                libbpf_rs::ErrorKind::Interrupted => Ok(()),
                _ => Err(error),
            }
        })?;
        ring.consume()?;
        let ended = match &mut child {
            Some(child) => child.try_wait()?.is_some(),
            None => !Path::new(&format!("/proc/{root}")).exists(),
        };
        if ended || stop.load(Ordering::Relaxed) {
            break;
        }
        if options
            .limit
            .is_some_and(|limit| started.elapsed() >= limit)
        {
            break;
        }
        if state.borrow().0.records >= MAX_RECORDS {
            why = "It stopped early, at the most that ev-profiler reads from one recording.";
            break;
        }
    }
    let end = sys::monotonic();
    drop(probes);
    ring.consume()?;
    drop(ring);
    if let Some(mut child) = child
        && child.try_wait()?.is_none()
    {
        sys::terminate(child.id());
    }

    let (mut timeline, symbols) = state.into_inner();
    timeline.finish(end);
    let names = symbols.resolve();
    let spans: Vec<String> = options.spans.iter().map(|span| span.name.clone()).collect();
    let mut file = BufWriter::new(file);
    let room = MAX_RECORDS.saturating_sub(timeline.records);
    let enough = firefox::write(
        &mut file,
        &timeline,
        &names,
        &spans,
        options.frequency,
        room,
    )?;
    if !enough {
        eprintln!(
            "evp-wall: the causes of waits are left out for some threads, as they are too many."
        );
    }
    file.flush()?;
    if let Some((user, group)) = caller() {
        std::os::unix::fs::chown(&options.out, Some(user), Some(group))?;
    }
    report(&timeline, lost(&object), why, &options.out);
    Ok(())
}

fn report(timeline: &Timeline, lost: Option<u64>, why: &str, out: &Path) {
    let threads = timeline.threads.len();
    let stretches: usize = timeline.threads.iter().map(|t| t.stretches.len()).sum();
    let samples: usize = timeline.threads.iter().map(|t| t.samples.len()).sum();
    let spans: usize = timeline.threads.iter().map(|t| t.spans.len()).sum();
    eprintln!(
        "evp-wall: {threads} threads, {stretches} stretches, {samples} CPU samples, {spans} spans. \
         Read them with: ev-profiler summary {}",
        out.display()
    );
    if !why.is_empty() {
        eprintln!("evp-wall: {why}");
    }
    if lost != Some(0) || timeline.gaps > 0 {
        eprintln!(
            "evp-wall: {} events were lost, which left {} gaps in the time of the threads.",
            lost.map_or_else(|| "some".to_owned(), |lost| lost.to_string()),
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
    let done = match options() {
        Ok(None) => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Some(options)) => match File::create_new(&options.out) {
            // nothing is left behind when there is no recording.
            Ok(file) => record(&options, file).inspect_err(|_| {
                let _ = fs::remove_file(&options.out);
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
