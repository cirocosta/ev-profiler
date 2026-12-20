//! The command line. It reads recordings, asks the model one question
//! and prints the answer as text or JSON. Rules are in docs/spec/cli.md.

mod args;
mod markdown;
mod text;

use args::{Args, Bounds, Command, Parsed, Usage};
use ev_profile::query::{
    CallerRows, Cut, Diff, Elsewhere, Functions, Pick, Recording, SCHEMA, Selected, Side,
    SpanNames, SpanRows, Stacks, Tracks, Tree,
};
use ev_profile::{Costs, Profile, query};
use ev_profile_import::{Format, MAX_BYTES, Options};
use ev_profile_record::xctrace::{self, Signposts};
use serde::Serialize;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

/// CMD-6: what went wrong, as the one line that is printed.
struct Failure(String);

fn at(path: &Path, error: impl std::fmt::Display) -> Failure {
    let path = if path.as_os_str() == "-" {
        "stdin".into()
    } else {
        path.to_string_lossy()
    };
    Failure(format!("{}: {error}", text::safe(&path)))
}

/// CMD-4, CMD-13
fn load(path: &Path, format: Option<Format>, run: Option<u32>) -> Result<Profile, Failure> {
    let options = Options {
        format,
        ..Options::default()
    };
    if path.as_os_str() == "-" {
        let mut bytes = Vec::new();
        // one byte past the limit, so that too much is seen as too much.
        io::stdin()
            .lock()
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| at(path, error))?;
        ev_profile_import::decode("", &bytes, &options)
    } else if path.is_dir() {
        // BUNDLE-1: a directory is a bundle or nothing. xcode turns it
        // into the export that the decoder reads.
        let exported = xctrace::export(path, run).map_err(|error| at(path, error))?;
        // CMD-13: the time profile is still worth reading, and a
        // question about spans must not find none without a word.
        if let Signposts::Failed(error) = &exported.signposts {
            let Failure(message) = at(
                path,
                format!("the signposts of the run were not read: xctrace export {error}"),
            );
            eprintln!("ev-profiler: warning: {}", text::safe(&message));
        }
        // the export is the content itself, and each half of it was
        // bounded when it was captured.
        ev_profile_import::decode_as(Format::Instruments, &exported.xml, options.limits)
    } else if let Some(run) = run {
        return Err(at(
            path,
            format!("run {run} was asked for, but only a .trace bundle has runs"),
        ));
    } else {
        ev_profile_import::open(path, &options)
    }
    .map_err(|error| at(path, error))
}

/// One recording with its selection and costs.
struct Loaded {
    path: String,
    profile: Profile,
}

struct Asked<'a> {
    loaded: &'a Loaded,
    pick: Pick<'a>,
    picked: query::Picked<'a>,
    costs: Costs,
}

impl<'a> Asked<'a> {
    fn new(
        loaded: &'a Loaded,
        args: &'a Args,
        tracks: &Tracks,
        range: Option<Bounds>,
        spans: Option<Elsewhere<'a>>,
    ) -> Result<Self, Failure> {
        let pick = Pick {
            tracks: tracks.clone(),
            range,
            focus: args.focus.as_deref(),
            ignore: args.ignore.as_deref(),
            during: args.during.as_deref(),
            choice: args.choice.clone(),
            spans,
        };
        let picked = query::pick(&loaded.profile, &pick)
            .map_err(|error| at(Path::new(&loaded.path), error))?;
        let costs = Costs::of(&picked.selection);
        Ok(Self {
            loaded,
            pick,
            picked,
            costs,
        })
    }

    fn recording(&self) -> Recording<'a> {
        Recording::of(&self.loaded.profile, &self.loaded.path)
    }

    fn selected(&self) -> Selected<'a> {
        Selected::of(&self.picked, &self.pick, &self.costs)
    }

    fn side(&'a self) -> Side<'a> {
        Side {
            profile: &self.loaded.profile,
            selection: &self.picked.selection,
            costs: &self.costs,
        }
    }

    /// MD-5, MD-6: what a report says of one recording.
    fn part(&'a self, args: &Args) -> markdown::Part<'a> {
        let profile = &self.loaded.profile;
        let limit = args.limit.unwrap_or(10);
        markdown::Part {
            recording: self.recording(),
            selected: self.selected(),
            functions: query::functions(profile, &self.costs, ev_profile::Sort::Own, true, limit),
            stacks: query::stacks(profile, &self.costs, 5, 6),
        }
    }

    /// CMD-9: `--min`, `--depth` and `--limit` for a tree.
    fn cut(&self, args: &Args, depth: usize) -> Cut {
        let millionths = u128::from(args.min.unwrap_or(10_000));
        let min = (u128::from(self.costs.total()) * millionths).div_ceil(1_000_000);
        Cut {
            min_weight: u64::try_from(min).expect("a share of a 64-bit weight"),
            depth: args.depth.unwrap_or(depth),
            limit: args.limit.unwrap_or(60),
        }
    }

    /// TEXT-6, TEXT-7: what every text output starts with.
    fn head(&self, out: &mut String, all: bool) -> Selected<'a> {
        let selected = self.selected();
        text::recording(out, &self.recording(), &selected.tracks, all);
        out.push('\n');
        text::selection(out, &selected);
        selected
    }
}

/// JSON-OUT-2
#[derive(Serialize)]
struct Single<'a, T: Serialize> {
    schema: u32,
    command: &'static str,
    recording: Recording<'a>,
    selection: Selected<'a>,
    #[serde(flatten)]
    answer: T,
}

#[derive(Serialize)]
struct OccurrencesAnswer {
    occurrences: SpanRows,
}

/// TEXT-17
#[derive(Serialize)]
struct SpansOut<'a> {
    schema: u32,
    command: &'static str,
    recording: Recording<'a>,
    spans: SpanNames<'a>,
}

#[derive(Serialize)]
struct FunctionsAnswer<'a> {
    functions: Functions<'a>,
}

#[derive(Serialize)]
struct GroupsAnswer<'a> {
    groups: query::Groups<'a>,
}

#[derive(Serialize)]
struct TreeAnswer<'a> {
    tree: Tree<'a>,
}

#[derive(Serialize)]
struct CallersAnswer<'a> {
    callers: CallerRows<'a>,
}

#[derive(Serialize)]
struct StacksAnswer<'a> {
    stacks: Stacks<'a>,
}

#[derive(Serialize)]
struct SideOut<'a> {
    recording: Recording<'a>,
    selection: Selected<'a>,
}

#[derive(Serialize)]
struct DiffOut<'a> {
    schema: u32,
    command: &'static str,
    before: SideOut<'a>,
    after: SideOut<'a>,
    diff: Diff<'a>,
}

#[derive(Serialize)]
struct FormatsOut {
    schema: u32,
    command: &'static str,
    formats: Vec<&'static str>,
}

/// JSON-OUT-1
fn json(value: &impl Serialize) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("plain values serialize");
    text.push('\n');
    text
}

fn single<T: Serialize>(args: &Args, asked: &Asked<'_>, answer: T) -> String {
    json(&Single {
        schema: SCHEMA,
        command: args.command.name(),
        recording: asked.recording(),
        selection: asked.selected(),
        answer,
    })
}

fn run(args: &Args) -> Result<Vec<u8>, Failure> {
    if args.command == Command::Formats {
        let formats: Vec<_> = Format::ALL.into_iter().map(Format::name).collect();
        return Ok(if args.json {
            json(&FormatsOut {
                schema: SCHEMA,
                command: args.command.name(),
                formats,
            })
        } else {
            formats.join("\n") + "\n"
        }
        .into_bytes());
    }
    let mut loaded = Vec::new();
    for (i, path) in args.files.iter().enumerate() {
        // CMD-13: the first of two files is the one before.
        let before = i == 0 && args.files.len() == 2;
        let run = if before {
            args.before_run.or(args.run)
        } else {
            args.run
        };
        loaded.push(Loaded {
            path: path.to_string_lossy().into_owned(),
            profile: load(path, args.format, run)?,
        });
    }
    // CMD-15: the recording that has the spans, and the instant that
    // lines it up with the one that is asked.
    let elsewhere = match &args.spans {
        Some(path) => Some(Loaded {
            path: path.to_string_lossy().into_owned(),
            profile: load(path, None, None)?,
        }),
        None => None,
    };
    let spans = elsewhere
        .as_ref()
        .zip(args.anchor)
        .map(|(other, anchor)| Elsewhere {
            profile: &other.profile,
            path: &other.path,
            anchor,
        });
    // TEXT-17: the names of the spans are a fact of the recording, and
    // no selection is made for them.
    if args.command == Command::Spans && args.during.is_none() {
        let one = &loaded[0];
        let recording = Recording::of(&one.profile, &one.path);
        let spans = query::span_names(&one.profile, args.limit.unwrap_or(40));
        if args.json {
            return Ok(json(&SpansOut {
                schema: SCHEMA,
                command: args.command.name(),
                recording,
                spans,
            })
            .into_bytes());
        }
        let mut out = String::new();
        text::recording(&mut out, &recording, &[], true);
        text::span_names(&mut out, &spans);
        return Ok(out.into_bytes());
    }
    match (args.command, &loaded[..]) {
        (Command::Diff | Command::Report, [before, after]) => {
            return diff(args, before, after).map(String::into_bytes);
        }
        (Command::Report, [one]) => {
            let asked = Asked::new(one, args, &args.track, args.range, spans)?;
            return Ok(markdown::report(&asked.part(args)).into_bytes());
        }
        _ => {}
    }
    let asked = Asked::new(&loaded[0], args, &args.track, args.range, spans)?;
    Ok(answer(args, &asked))
}

/// What a command says of one recording, in the form asked for.
fn answer(args: &Args, asked: &Asked<'_>) -> Vec<u8> {
    let profile = &asked.loaded.profile;
    let mut out = String::new();
    match args.command {
        Command::Top if args.by.is_some() => {
            let by = args.by.expect("checked by the guard");
            let limit = args.limit.unwrap_or(20);
            let groups = query::groups(profile, &asked.costs, by, args.sort, limit);
            if args.json {
                return single(args, asked, GroupsAnswer { groups }).into_bytes();
            }
            let selected = asked.head(&mut out, false);
            text::groups(&mut out, &groups, &selected);
        }
        Command::Summary | Command::Top => {
            let summary = args.command == Command::Summary;
            let limit = args.limit.unwrap_or(20);
            let functions = query::functions(profile, &asked.costs, args.sort, summary, limit);
            if args.json {
                return single(args, asked, FunctionsAnswer { functions }).into_bytes();
            }
            let selected = asked.head(&mut out, summary);
            text::functions(&mut out, &functions, &selected);
            if summary && !profile.notes().is_empty() {
                out.push('\n');
                for note in profile.notes() {
                    out.push_str("Note: ");
                    out.push_str(&text::safe(note));
                    out.push('\n');
                }
            }
        }
        Command::Tree => {
            let tree = query::tree(profile, &asked.costs, asked.cut(args, 64));
            if args.json {
                return single(args, asked, TreeAnswer { tree }).into_bytes();
            }
            let selected = asked.head(&mut out, false);
            text::tree(&mut out, &tree, &selected, args.min.unwrap_or(10_000));
        }
        Command::Callers => {
            let wanted = args.function.as_deref().unwrap_or("");
            let callers = query::callers(
                profile,
                &asked.costs,
                |symbol| symbol.name.contains(wanted),
                asked.cut(args, 8),
            );
            if args.json {
                return single(args, asked, CallersAnswer { callers }).into_bytes();
            }
            let selected = asked.head(&mut out, false);
            text::callers(&mut out, &callers, &selected, args.min.unwrap_or(10_000));
        }
        Command::Stacks => {
            let limit = args.limit.unwrap_or(10);
            let stacks = query::stacks(profile, &asked.costs, limit, args.depth.unwrap_or(12));
            if args.json {
                return single(args, asked, StacksAnswer { stacks }).into_bytes();
            }
            let selected = asked.head(&mut out, false);
            text::stacks(&mut out, &stacks, &selected);
        }
        Command::Spans if args.during.is_some() => {
            let limit = args.limit.unwrap_or(40);
            let occurrences = query::span_rows(&asked.picked, limit);
            if args.json {
                return single(args, asked, OccurrencesAnswer { occurrences }).into_bytes();
            }
            let selected = asked.head(&mut out, false);
            text::occurrences(&mut out, &occurrences, &selected);
        }
        Command::Spans => unreachable!("handled above"),
        Command::Folded => {
            let mut bytes = Vec::new();
            query::folded(profile, &asked.costs, &mut bytes).expect("writing to memory");
            return bytes;
        }
        Command::Diff | Command::Report | Command::Formats | Command::Help => {
            unreachable!("handled above")
        }
    }
    out.into_bytes()
}

/// DIFF-1 to DIFF-9
fn diff(args: &Args, before: &Loaded, after: &Loaded) -> Result<String, Failure> {
    let before = Asked::new(
        before,
        args,
        args.before_track.as_ref().unwrap_or(&args.track),
        args.before_range.or(args.range),
        None,
    )?;
    let after = Asked::new(after, args, &args.track, args.range, None)?;
    let diff = query::diff(
        before.side(),
        after.side(),
        &args.aliases,
        args.diff_sort,
        args.limit.unwrap_or(if args.command == Command::Report {
            10
        } else {
            20
        }),
    )
    .map_err(|error| Failure(error.to_string()))?;
    if args.command == Command::Report {
        return Ok(markdown::comparison(
            &before.part(args),
            &after.part(args),
            &diff,
        ));
    }
    if args.json {
        fn side<'a>(asked: &Asked<'a>) -> SideOut<'a> {
            SideOut {
                recording: asked.recording(),
                selection: asked.selected(),
            }
        }
        return Ok(json(&DiffOut {
            schema: SCHEMA,
            command: args.command.name(),
            before: side(&before),
            after: side(&after),
            diff,
        }));
    }
    let mut out = String::from("Before\n");
    let selected_before = before.head(&mut out, false);
    out.push_str("\nAfter\n");
    let selected_after = after.head(&mut out, false);
    text::diff(&mut out, &diff, &selected_before, &selected_after);
    Ok(out)
}

fn main() -> ExitCode {
    let parsed = match args::parse(std::env::args_os().skip(1)) {
        Ok(parsed) => parsed,
        Err(Usage(message)) => {
            eprintln!("ev-profiler: {message}\nTry: ev-profiler help");
            return ExitCode::from(2);
        }
    };
    let out = match parsed {
        Parsed::Help => Ok(args::HELP.as_bytes().to_vec()),
        Parsed::Version => Ok(format!("ev-profiler {}\n", env!("CARGO_PKG_VERSION")).into_bytes()),
        Parsed::Run(args) => run(&args),
    };
    match out {
        Ok(bytes) => {
            // a reader that went away, such as `head`, is not a failure.
            let _ = io::stdout().lock().write_all(&bytes);
            ExitCode::SUCCESS
        }
        Err(Failure(message)) => {
            eprintln!("ev-profiler: {message}");
            ExitCode::from(1)
        }
    }
}
