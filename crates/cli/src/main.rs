//! The command line. It reads recordings, asks the model one question
//! and prints the answer as text or JSON.

mod args;
mod markdown;
mod num_labels;
mod text;

use args::{Args, Command, Parsed, PprofLabelArg, RecordTarget, UsageError};
use evp_analysis::spans::Choice;
use evp_analysis::{Costs, Sort};
use evp_import::{Format, Options};
use evp_model::Profile;
use evp_query as query;
use evp_query::{
    AskedRange, CallerRows, Cut, Diff, Functions, Pick, Recording, RowLimit, SCHEMA,
    SelectionSummary, Side, SpanNames, SpanRows, SpanSource, Stacks, Tracks, Tree,
};
#[cfg(unix)]
use evp_record::record::Export;
use evp_record::xctrace::{self, Signposts};
use serde::Serialize;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// what went wrong, as the one line that is printed. the
/// message may quote the recording, so it is made safe where it is
/// printed and nowhere else.
struct Failure(String);

fn at(path: &Path, error: impl std::fmt::Display) -> Failure {
    let path = if path.as_os_str() == "-" {
        "stdin".into()
    } else {
        path.to_string_lossy()
    };
    Failure(format!("{path}: {error}"))
}

/// The export in a directory that `record` made, when `dir` is one.
fn export_of(dir: &Path) -> Option<PathBuf> {
    [evp_record::PERF_EXPORT, evp_record::XCTRACE_EXPORT]
        .iter()
        .map(|name| dir.join(name))
        .find(|export| export.is_file())
}

/// Whether a path is read through Xcode: a directory that is not one
/// that `record` made.
fn is_bundle(path: &Path) -> bool {
    path.is_dir() && export_of(path).is_none()
}

/// Why a directory that `record` began and did not finish cannot be
/// read, and what can be: it holds a capture and no export of it.
fn unexported(dir: &Path) -> Option<String> {
    let name = dir.to_string_lossy();
    let name = name.trim_end_matches('/');
    if dir.join(xctrace::RAW).is_dir() {
        let raw = xctrace::RAW;
        return Some(format!(
            "the recording was not exported. Its capture can be read: {name}/{raw}"
        ));
    }
    let raw = evp_record::PERF_RAW;
    dir.join(raw).is_file().then(|| {
        format!(
            "the recording was not exported. Export its capture, {name}/{raw}, with: {}",
            evp_import::PERF_EXPORT
        )
    })
}

/// Read one recording: standard input for `-`, the export in it for a
/// directory that `record` made, an Instruments `.trace` bundle for
/// another directory, and else a file. `run` is the run of a bundle,
/// and a mistake for anything else.
fn load(
    path: &Path,
    format: Option<Format>,
    run: Option<u32>,
    label: Option<&PprofLabelArg>,
) -> Result<Profile, Failure> {
    let pprof_label = label.and_then(PprofLabelArg::string_predicate);
    let pprof_numeric_label = label.and_then(PprofLabelArg::numeric_predicate);
    let options = Options {
        format,
        pprof_label,
        pprof_numeric_label,
        ..Options::default()
    };
    let export = if path.is_dir() { export_of(path) } else { None };
    if path.as_os_str() == "-" {
        evp_import::read_from("", io::stdin().lock(), &options)
    } else if path.is_dir() && export.is_none() {
        if label.is_some() {
            return Err(at(path, "pprof label filter requires pprof input"));
        }
        if let Some(why) = unexported(path) {
            return Err(at(path, why));
        }
        // what xcode exports has one format, and a name for another
        // would be passed over without a word.
        if let Some(format) = format.filter(|&format| format != Format::Instruments) {
            return Err(at(
                path,
                format!(
                    "a directory is read as an Instruments .trace bundle, not as {}",
                    format.name()
                ),
            ));
        }
        // a directory is a bundle or nothing. xcode turns it
        // into the export that the decoder reads.
        let exported = xctrace::export(path, run).map_err(|error| at(path, error))?;
        // the time profile is still worth reading, and a
        // question about spans must not find none without a word.
        if let Signposts::Failed(error) = &exported.signposts {
            let Failure(message) = at(
                path,
                format!("the signposts of the run were not read: xctrace export {error}"),
            );
            eprintln!("ev-profiler: warning: {}", text::sanitize(&message));
        }
        // the export is the content itself, and each half of it was
        // bounded when it was captured.
        evp_import::decode_as(Format::Instruments, &exported.xml, options.limits)
    } else if let Some(run) = run {
        return Err(at(
            path,
            format!("run {run} was asked for, but only a .trace bundle has runs"),
        ));
    } else {
        evp_import::open(export.as_deref().unwrap_or(path), &options)
    }
    .map_err(|error| at(path, error))
}

/// Explicit offline hitch source: no format detection or signpost fallback.
fn load_hitches(path: &Path, run: u32) -> Result<Profile, Failure> {
    let xml = xctrace::export_hitches(path, run).map_err(|error| at(path, error))?;
    evp_import::decode_hitches(&xml, Options::default().limits, run)
        .map_err(|error| at(path, error))
}

/// One recording and the path it was read from, as given.
struct Loaded {
    path: String,
    profile: Profile,
}

/// the stacks a report lists of one recording, and their depth.
const REPORT_STACKS: usize = 5;
const REPORT_STACK_DEPTH: usize = 6;

/// What a command says of one selection. It is one value with two
/// renderings: the member of this name in the JSON form,
/// and the text that `text::answer` writes.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Answer<'a> {
    Functions(Functions<'a>),
    Groups(query::Groups<'a>),
    Tree(Tree<'a>),
    Callers(CallerRows<'a>),
    Stacks(Stacks<'a>),
    Occurrences(SpanRows),
}

/// One recording with the selection that was asked of it, and the
/// costs of that selection.
struct Question<'a> {
    loaded: &'a Loaded,
    pick: Pick<'a>,
    picked: query::Picked<'a>,
    costs: Costs,
}

impl<'a> Question<'a> {
    fn new(
        loaded: &'a Loaded,
        args: &'a Args,
        tracks: &Tracks,
        range: Option<AskedRange>,
        choice: &Choice,
        spans: Option<SpanSource<'a>>,
    ) -> Result<Self, Failure> {
        let pick = Pick {
            tracks: tracks.clone(),
            range,
            focus: args.focus.as_deref(),
            ignore: args.ignore.as_deref(),
            skip: &args.skip,
            during: args.during.as_deref(),
            choice: choice.clone(),
            spans,
        };
        let picked = query::pick(&loaded.profile, &pick).map_err(|error| {
            // a failure is said of the file it is about.
            let path = match spans {
                Some(source) if error.about_spans() => source.path,
                _ => &loaded.path,
            };
            at(Path::new(path), error)
        })?;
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

    fn selected(&self) -> SelectionSummary<'a> {
        SelectionSummary::of(&self.picked, &self.pick, &self.costs)
    }

    fn side(&'a self, each: bool) -> Side<'a> {
        let occurrences = || query::Occurrences::of(&self.picked);
        Side {
            selection: &self.picked.selection,
            costs: &self.costs,
            occurrences: each.then(occurrences).flatten(),
        }
    }

    /// what a report says of one recording.
    fn part(&'a self, args: &Args) -> markdown::Part<'a> {
        let profile = self.picked.selection.table();
        let costs = &self.costs;
        markdown::Part {
            recording: self.recording(),
            selected: self.selected(),
            functions: query::functions(profile, costs, Sort::Own, true, args.row_limit()),
            stacks: query::stacks(
                profile,
                costs,
                RowLimit::new(REPORT_STACKS),
                REPORT_STACK_DEPTH,
            ),
        }
    }

    /// `--min`, `--depth` and `--limit` for a tree.
    fn cut(&self, args: &Args) -> Cut {
        let millionths = u128::from(args.min_millionths());
        let min = (u128::from(self.costs.total()) * millionths).div_ceil(1_000_000);
        Cut {
            min_weight: u64::try_from(min).expect("a share of a 64-bit weight"),
            depth: args.max_depth(),
            limit: args.row_limit(),
        }
    }

    /// What the command says of the selection.
    fn answer(&'a self, args: &'a Args, command: View) -> Answer<'a> {
        let (profile, costs) = (self.picked.selection.table(), &self.costs);
        match command {
            View::Summary => Answer::Functions(query::functions(
                profile,
                costs,
                args.sort,
                true,
                args.row_limit(),
            )),
            View::Top => match args.by {
                Some(by) => Answer::Groups(query::groups(
                    profile,
                    costs,
                    by,
                    args.sort,
                    args.row_limit(),
                )),
                None => Answer::Functions(match &args.function {
                    Some(text) => {
                        query::functions_named(profile, costs, args.sort, text, args.row_limit())
                    }
                    None => query::functions(profile, costs, args.sort, false, args.row_limit()),
                }),
            },
            View::Tree => Answer::Tree(query::tree(profile, costs, self.cut(args))),
            View::Callers => {
                let wanted = args.function.as_deref();
                let starts = |symbol: &evp_model::Symbol| {
                    wanted.is_none_or(|text| query::named(symbol, text))
                };
                Answer::Callers(query::callers_with_cost(
                    profile,
                    costs,
                    starts,
                    self.cut(args),
                    args.diff_cost,
                ))
            }
            View::Stacks => Answer::Stacks(query::stacks(
                profile,
                costs,
                args.row_limit(),
                args.max_depth(),
            )),
            View::Occurrences => {
                Answer::Occurrences(query::span_rows(&self.picked, args.row_limit()))
            }
        }
    }

    /// The answer of a command in the form that was asked for.
    fn reply(&'a self, args: &'a Args, view: View) -> String {
        let answer = self.answer(args, view);
        let summary = view == View::Summary;
        let presentation = summary
            .then(|| query::presentation(&self.loaded.profile))
            .flatten();
        let multi_window_presentation = summary
            .then(|| query::multi_window_presentation(&self.loaded.profile))
            .flatten();
        if args.json {
            return json(&Single {
                schema: SCHEMA,
                command: args.command.name(),
                recording: self.recording(),
                selection: self.selected(),
                answer,
                presentation,
                multi_window_presentation,
            });
        }
        let mut out = String::new();
        let selected = self.head(&mut out, summary);
        text::answer(&mut out, &answer, &selected, args.min_millionths());
        if let Some(presentation) = &presentation {
            out.push('\n');
            out.push_str(&query::presentation_text(presentation));
        }
        if let Some(multi) = &multi_window_presentation {
            out.push('\n');
            out.push_str(&query::multi_window_presentation_text(multi));
        }
        // what the import left out is said once, by `summary`.
        let notes = self.loaded.profile.notes();
        if summary && !notes.is_empty() {
            out.push('\n');
            for note in notes {
                out.push_str("Note: ");
                out.push_str(&text::sanitize(note));
                out.push('\n');
            }
        }
        out
    }

    /// what every text output starts with.
    fn head(&self, out: &mut String, all: bool) -> SelectionSummary<'a> {
        let selected = self.selected();
        text::recording(out, &self.recording(), &selected.tracks, all);
        out.push('\n');
        text::selection(out, &selected);
        selected
    }
}

/// The commands that answer with an [`Answer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Summary,
    Top,
    Tree,
    Callers,
    Stacks,
    Occurrences,
}

/// The JSON form of a command about one selection: the members that
/// every command has, then the answer under its own name.
#[derive(Serialize)]
struct Single<'a> {
    schema: u32,
    command: &'static str,
    recording: Recording<'a>,
    selection: SelectionSummary<'a>,
    #[serde(flatten)]
    answer: Answer<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    presentation: Option<query::Presentation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    multi_window_presentation: Option<query::MultiWindowReport>,
}

/// The JSON form of `spans` without `--during`. It makes no selection,
/// so it has none.
#[derive(Serialize)]
struct SpansOut<'a> {
    schema: u32,
    command: &'static str,
    recording: Recording<'a>,
    spans: SpanNames<'a>,
}

#[derive(Serialize)]
struct SideOut<'a> {
    recording: Recording<'a>,
    selection: SelectionSummary<'a>,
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

/// One JSON object and a line feed. Members keep the order of the
/// fields, and every number is an integer: a share is for the reader
/// to compute.
fn json(value: &impl Serialize) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("plain values serialize");
    text.push('\n');
    text
}

/// `formats`
fn formats(args: &Args) -> String {
    let formats: Vec<_> = Format::ALL.into_iter().map(Format::name).collect();
    if args.json {
        json(&FormatsOut {
            schema: SCHEMA,
            command: args.command.name(),
            formats,
        })
    } else {
        formats.join("\n") + "\n"
    }
}

/// the names of the spans are a fact of the recording, and no
/// selection is made for them.
fn span_names(args: &Args, loaded: &Loaded) -> String {
    let recording = Recording::of(&loaded.profile, &loaded.path);
    let spans = query::span_names(&loaded.profile, args.row_limit());
    if args.json {
        return json(&SpansOut {
            schema: SCHEMA,
            command: args.command.name(),
            recording,
            spans,
        });
    }
    let mut out = String::new();
    text::recording(&mut out, &recording, &[], true);
    text::span_names(&mut out, &spans);
    out
}

/// the recordings of the command, in the order given.
fn load_all(args: &Args) -> Result<Vec<Loaded>, Failure> {
    let mut loaded = Vec::new();
    let two = args.files.len() == 2;
    // `--run` is for the files that are bundles. with no bundle
    // among them the last file is asked, and says that it has no runs.
    let any_bundle = args.files.iter().any(|path| is_bundle(path));
    for (i, path) in args.files.iter().enumerate() {
        let last = i + 1 == args.files.len();
        let run = args
            .run
            .filter(|_| is_bundle(path) || (last && !any_bundle));
        // the first of two files is the one before.
        let run = if two && i == 0 {
            args.before_run.or(run)
        } else {
            run
        };
        let label = if two && i == 0 {
            args.before_pprof_keep_label
                .as_ref()
                .or(args.pprof_keep_label.as_ref())
        } else {
            args.pprof_keep_label.as_ref()
        };
        loaded.push(Loaded {
            path: path.to_string_lossy().into_owned(),
            profile: match args.hitches_run.filter(|_| args.spans.is_none()) {
                Some(run) => load_hitches(path, run)?,
                None => load(path, args.format, run, label)?,
            },
        });
    }
    Ok(loaded)
}

/// Only an exactly repeated saved regular file with the same import options
/// can share one immutable profile. Do not merge aliases, streams or bundles.
#[inline(never)]
fn same_saved_file(args: &Args) -> Option<&Path> {
    let [before, after] = args.files.as_slice() else {
        return None;
    };
    if before.as_os_str() != after.as_os_str()
        || before.as_os_str() == "-"
        || args.run.is_some()
        || args.before_run.is_some()
        || args.hitches_run.is_some()
        || args.spans.is_some()
        || args
            .before_pprof_keep_label
            .as_ref()
            .or(args.pprof_keep_label.as_ref())
            != args.pprof_keep_label.as_ref()
    {
        return None;
    }
    before
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file())
        .then_some(before.as_path())
}

fn run(args: &Args) -> Result<io::Result<()>, Failure> {
    if args.command == Command::PprofNumLabels {
        return num_labels::reply(args).map(|reply| write_answer(reply.as_bytes()));
    }
    // For a shared bundle, don't let an implicit or different CPU run be
    // joined to these explicitly selected hitch intervals. Separate XML
    // inputs still need the caller to verify capture provenance and clocks.
    if let (Some(hitch_run), Some(spans), [cpu]) =
        (args.hitches_run, &args.spans, args.files.as_slice())
        && let (Ok(cpu_path), Ok(span_path)) = (cpu.canonicalize(), spans.canonicalize())
        && cpu_path == span_path
        && args.run != Some(hitch_run)
    {
        return Err(at(
            cpu,
            "the same bundle needs matching --run and --hitches-run",
        ));
    }
    if matches!(args.command, Command::Diff | Command::Report)
        && let Some(path) = same_saved_file(args)
    {
        let text = {
            let loaded = Loaded {
                path: path.to_string_lossy().into_owned(),
                profile: load(path, args.format, None, args.pprof_keep_label.as_ref())?,
            };
            compare(args, &loaded, &loaded)?
        };
        return Ok(write_answer(text.as_bytes()));
    }
    let loaded = load_all(args)?;
    // the recording that has the spans, and the instant that
    // lines it up with the one that is asked.
    let source = match &args.spans {
        Some(path) => Some(Loaded {
            path: path.to_string_lossy().into_owned(),
            profile: match args.hitches_run {
                Some(run) => load_hitches(path, run)?,
                None => load(path, None, None, None)?,
            },
        }),
        None => None,
    };
    let span_source = source
        .as_ref()
        .zip(args.anchor)
        .map(|(other, anchor)| SpanSource {
            profile: &other.profile,
            path: &other.path,
            anchor,
        });
    // one recording, asked as the options say.
    let one = || {
        Question::new(
            &loaded[0],
            args,
            &args.track,
            args.range,
            &args.choice,
            span_source,
        )
    };
    let text = match (args.command, &loaded[..]) {
        (Command::Formats, _) => formats(args),
        (Command::Presentation, [recording]) => presentation_reply(args, recording),
        (Command::Marks, [recording]) => mark_reply(args, recording)?,
        (Command::Diff | Command::Report, [before, after]) => compare(args, before, after)?,
        (Command::Report, _) => markdown::report(&one()?.part(args)),
        (Command::Folded, _) => {
            let asked = one()?;
            // all input and selection validation has finished. Keep only a
            // bounded output buffer, even for an unbounded stack listing.
            // what a pipe holds: standard output splits every buffer at its
            // last line feed, so a small one is two small writes.
            let mut out = io::BufWriter::with_capacity(64 * 1024, io::stdout().lock());
            let result = query::folded(asked.picked.selection.table(), &asked.costs, &mut out)
                .and_then(|()| out.flush());
            // on error, do not retry buffered bytes when dropping the writer.
            let _ = out.into_parts();
            return Ok(result);
        }
        (Command::Spans, [recording, ..]) if args.during.is_none() => span_names(args, recording),
        (Command::Spans, _) => one()?.reply(args, View::Occurrences),
        (Command::Summary, _) => one()?.reply(args, View::Summary),
        (Command::Top, _) => one()?.reply(args, View::Top),
        (Command::Tree, _) => one()?.reply(args, View::Tree),
        (Command::Callers, _) => one()?.reply(args, View::Callers),
        (Command::Stacks, _) => one()?.reply(args, View::Stacks),
        // `help` is answered before anything is read.
        (
            Command::Diff
            | Command::Help
            | Command::Presentation
            | Command::Marks
            | Command::PprofNumLabels,
            _,
        ) => {
            unreachable!("the parser counts the files")
        }
    };
    // buffered commands release their inputs before writing, as before.
    drop(source);
    drop(loaded);
    Ok(write_answer(text.as_bytes()))
}

fn write_answer(bytes: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes).and_then(|()| stdout.flush())
}

/// Marks are observed points, not sample paths or elapsed spans.
// Keep the marks-specific dispatch out of the shared command hot path.
#[inline(never)]
fn mark_reply(args: &Args, loaded: &Loaded) -> Result<String, Failure> {
    #[derive(Serialize)]
    struct Out<'a> {
        schema: u32,
        command: &'static str,
        recording: Recording<'a>,
        marks: query::MarkRows<'a>,
    }
    let marks = match args.go_task {
        Some(task) => query::mark_rows_for_task(
            &loaded.profile,
            &args.track,
            args.range,
            args.row_limit(),
            task,
        ),
        None => query::mark_rows(&loaded.profile, &args.track, args.range, args.row_limit()),
    }
    .map_err(|error| at(Path::new(&loaded.path), error))?;
    let recording = Recording::of(&loaded.profile, &loaded.path);
    if args.json {
        return Ok(json(&Out {
            schema: SCHEMA,
            command: "marks",
            recording,
            marks,
        }));
    }
    let mut out = String::new();
    text::recording(&mut out, &recording, &marks.tracks, false);
    text::mark_rows(&mut out, &marks, &recording.origin_ns);
    Ok(out)
}

/// Presentation feedback belongs to the whole recording, not a track
/// or CPU cost selection. Let the absence of a complete table be explicit.
fn presentation_reply(args: &Args, loaded: &Loaded) -> String {
    #[derive(Serialize)]
    struct Out<'a> {
        schema: u32,
        command: &'static str,
        recording: Recording<'a>,
        presentation: Option<query::Presentation>,
        #[serde(skip_serializing_if = "Option::is_none")]
        multi_window_presentation: Option<query::MultiWindowReport>,
    }
    let presentation = query::presentation(&loaded.profile);
    let multi_window_presentation = query::multi_window_presentation(&loaded.profile);
    if args.json {
        return json(&Out {
            schema: SCHEMA,
            command: "presentation",
            recording: Recording::of(&loaded.profile, &loaded.path),
            presentation,
            multi_window_presentation,
        });
    }
    let mut out = if let Some(multi) = &multi_window_presentation {
        query::multi_window_presentation_text(multi)
    } else {
        presentation.as_ref().map_or_else(
            || "No complete toolkit presentation table in this recording.\n".to_owned(),
            query::presentation_text,
        )
    };
    for note in loaded.profile.notes() {
        out.push_str("Note: ");
        out.push_str(&text::sanitize(note));
        out.push('\n');
    }
    out
}

/// two recordings, as a comparison or as a
/// report of one.
fn compare(args: &Args, before: &Loaded, after: &Loaded) -> Result<String, Failure> {
    // where each side has a choice of its own, the option that failed is
    // not known by the name of the file, which can be on both.
    let of = |side: &str, Failure(message): Failure| match args.before_choice {
        Some(_) => Failure(format!("{side}: {message}")),
        None => Failure(message),
    };
    let before = Question::new(
        before,
        args,
        args.before_track.as_ref().unwrap_or(&args.track),
        args.before_range.or(args.range),
        args.before_choice.as_ref().unwrap_or(&args.choice),
        None,
    )
    .map_err(|failure| of("BEFORE", failure))?;
    let after = Question::new(after, args, &args.track, args.range, &args.choice, None)
        .map_err(|failure| of("AFTER", failure))?;
    let diff = query::diff_by(
        before.side(args.each),
        after.side(args.each),
        &args.aliases,
        args.diff_sort,
        args.diff_cost,
        args.row_limit(),
        args.by,
    )
    .map_err(|error| Failure(error.to_string()))?;
    if args.command == Command::Report {
        let mut out = markdown::comparison(&before.part(args), &after.part(args), &diff);
        if let (Some(b), Some(a)) = (before.loaded.profile.pprof(), after.loaded.profile.pprof()) {
            text::append_pprof_period_note(&mut out, b, a);
        }
        return Ok(out);
    }
    if args.json {
        fn side<'a>(asked: &Question<'a>) -> SideOut<'a> {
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
    if let (Some(b), Some(a)) = (before.loaded.profile.pprof(), after.loaded.profile.pprof()) {
        text::append_pprof_period_note(&mut out, b, a);
    }
    Ok(out)
}

/// The system's recorder, what its export is read as, and the names
/// of its capture and of its export in the directory of a recording.
#[cfg(target_os = "macos")]
fn recorder(
    request: &evp_record::record::Request<'_>,
    template: Option<&std::ffi::OsStr>,
    instrument: Option<&std::ffi::OsStr>,
    device: Option<&std::ffi::OsStr>,
) -> Result<evp_record::record::Recorded, Failure> {
    use evp_record::record::RecordError::{Bundle, Empty};
    let xctrace = xctrace::Xctrace::locate().map_err(|error| at(request.dir, error))?;
    xctrace
        .record_with_device(request, template, instrument, device)
        .map_err(|error| {
            if matches!(error, Bundle(_) | Empty) {
                record_import_failure(
                    request.dir,
                    &error,
                    template.is_some() || instrument.is_some(),
                )
            } else {
                failed(request.dir, &error)
            }
        })
}
#[cfg(target_os = "macos")]
const RECORDER: (Format, &str, &str) = (
    Format::Instruments,
    xctrace::RAW,
    evp_record::XCTRACE_EXPORT,
);

#[cfg(all(unix, not(target_os = "macos")))]
fn recorder(
    request: &evp_record::record::Request<'_>,
    _template: Option<&std::ffi::OsStr>,
    _instrument: Option<&std::ffi::OsStr>,
    _device: Option<&std::ffi::OsStr>,
) -> Result<evp_record::record::Recorded, Failure> {
    let perf = evp_record::perf::Perf::default();
    perf.record(request)
        .map_err(|error| failed(request.dir, &error))
}
#[cfg(all(unix, not(target_os = "macos")))]
const RECORDER: (Format, &str, &str) = (
    Format::PerfScript,
    evp_record::perf::RAW,
    evp_record::PERF_EXPORT,
);

/// A failure of the recorder. Before there is a capture, the
/// directory is not this recording's to speak of.
#[cfg(unix)]
fn failed(dir: &Path, error: &evp_record::record::RecordError) -> Failure {
    use evp_record::record::RecordError::{Bundle, Empty, Export, Script, Stuck};
    // a recorder that was ended by force may have left part of one.
    let partial = matches!(error, Stuck { .. }) && dir.join(RECORDER.1).exists();
    if partial || matches!(error, Script(_) | Export(_) | Bundle(_) | Empty) {
        lost(dir, error)
    } else {
        at(dir, error)
    }
}

/// A failure after the capture was written, with where the capture is.
#[cfg(unix)]
fn lost(dir: &Path, error: &dyn std::fmt::Display) -> Failure {
    let raw = dir.join(RECORDER.1).display().to_string();
    at(dir, format!("{error}. The capture stays in {raw}"))
}

#[cfg(unix)]
fn record_import_failure(
    dir: &Path,
    error: &dyn std::fmt::Display,
    custom_recording: bool,
) -> Failure {
    if custom_recording {
        lost(
            dir,
            &format!(
                "{error}; the selected template and instrument configuration must contain a readable Time Profiler table with CPU samples"
            ),
        )
    } else {
        lost(dir, error)
    }
}

#[cfg(unix)]
fn record_samples(
    dir: &Path,
    format: Format,
    export: &Export,
    template: Option<&std::ffi::OsStr>,
    instrument: Option<&std::ffi::OsStr>,
) -> Result<usize, Failure> {
    use evp_import::MAX_BYTES;

    let custom_recording = template.is_some() || instrument.is_some();
    // with the bounds of a later command, which reads it as a file.
    let options = Options {
        format: Some(format),
        ..Options::default()
    };
    let profile = match export {
        Export::Bytes(bytes) if bytes.len() as u64 > MAX_BYTES => {
            Err(evp_import::ImportError::TooLarge { limit: MAX_BYTES })
        }
        Export::Bytes(bytes) => evp_import::decode_as(format, bytes, options.limits),
        Export::File(path) => evp_import::open(path, &options),
    }
    .map_err(|error| record_import_failure(dir, &error, custom_recording))?;
    let samples = profile
        .tracks()
        .iter()
        .map(|track| track.samples().len())
        .sum();
    // Instruments imports real Time Profiler samples as timed points;
    // signpost intervals also have derived samples, but cannot stand in
    // for an explicit recorder configuration's missing CPU profile.
    let has_cpu = !custom_recording
        || profile.tracks().iter().any(|track| {
            track.kind() == evp_model::Kind::Points
                && track.unit() == evp_model::Unit::Time
                && !track.samples().is_empty()
        });
    if samples == 0 || !has_cpu {
        return Err(record_import_failure(
            dir,
            &evp_record::record::RecordError::Empty,
            custom_recording,
        ));
    }
    Ok(samples)
}

/// Keeps an export that was read as the new file `to`. A file that is
/// there already stays as it is.
#[cfg(unix)]
fn keep(export: &Export, to: &Path) -> io::Result<()> {
    let mut file = std::fs::File::create_new(to)?;
    match export {
        Export::Bytes(bytes) => file.write_all(bytes).and_then(|()| file.sync_all()),
        // it is on the disk already. a rename replaces what has the name,
        // and that is the empty file that was just made.
        Export::File(path) => std::fs::rename(path, to),
    }
    // half an export would be read as a shorter recording.
    .inspect_err(|_| drop(std::fs::remove_file(to)))
}

/// Record a program into the new directory `dir` and say on standard
/// error what was recorded. Standard output is the program's.
#[cfg(unix)]
fn record(
    dir: &Path,
    target: &RecordTarget,
    time_limit: Option<Duration>,
    template: Option<&std::ffi::OsStr>,
    instrument: Option<&std::ffi::OsStr>,
) -> Result<Vec<u8>, Failure> {
    use evp_record::record::{Request, Target};
    use signal_hook::consts::{SIGINT, SIGTERM};
    use signal_hook::flag;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    // Ctrl-C reaches the recorder too, which stops and writes what it
    // has. this process has to outlive that to export it, so the first
    // signal only sets a flag, and the recorder is interrupted for it:
    // a signal that was sent to this process alone has not reached the
    // recorder. a second one ends this process as it would any other.
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        flag::register_conditional_default(signal, Arc::clone(&stop))
            .and_then(|_| flag::register(signal, Arc::clone(&stop)))
            .map_err(|error| Failure(format!("cannot wait for a signal ({error})")))?;
    }

    let (target, device) = match target {
        RecordTarget::Launch { program, args } => (Target::Launch { program, args }, None),
        RecordTarget::Attach { pid, device } => (Target::Attach(*pid), device.as_deref()),
    };
    let request = Request {
        dir,
        target,
        time_limit,
        stop: &stop,
        notice: |line| eprintln!("ev-profiler: {line}"),
    };
    let (format, _, export) = RECORDER;
    let recorded = recorder(&request, template, instrument, device)?;
    for warning in &recorded.warnings {
        eprintln!("ev-profiler: warning: {}", text::sanitize(warning));
    }
    // an export that does not read, or that holds nothing, is not kept
    // as one: the capture is what there is.
    let samples = record_samples(dir, format, &recorded.export, template, instrument)
        .and_then(|samples| {
            keep(&recorded.export, &dir.join(export))
                .map_err(|error| lost(dir, &format!("cannot write the export ({error})")))?;
            Ok(samples)
        })
        .inspect_err(|_| {
            if let Export::File(path) = &recorded.export {
                let _ = std::fs::remove_file(path);
            }
        })?;
    // the recorder ends as its target does, and with a status of its
    // own when it is stopped. neither is a failure to record.
    if !recorded.status.success() {
        // the status is the same for a time limit and for a failure.
        let limit = time_limit.map_or("", |_| "the time limit was reached, or ");
        eprintln!(
            "ev-profiler: {limit}the program failed or was stopped \
             (the recorder ended with {}). What was recorded until then is kept.",
            recorded.status
        );
    }
    // every thread is a track, and a command that reads picks one.
    eprintln!(
        "ev-profiler: {} on all tracks in {} (the capture is {})",
        text::count(samples, "sample"),
        text::sanitize(&dir.to_string_lossy()),
        text::sanitize(&dir.join(RECORDER.1).to_string_lossy()),
    );
    Ok(Vec::new())
}

#[cfg(not(unix))]
fn record(
    _: &Path,
    _: &RecordTarget,
    _: Option<Duration>,
    _: Option<&std::ffi::OsStr>,
    _: Option<&std::ffi::OsStr>,
) -> Result<Vec<u8>, Failure> {
    Err(Failure(
        "record needs xctrace on macOS or perf on Linux".to_owned(),
    ))
}

fn main() -> ExitCode {
    let parsed = match args::parse(std::env::args_os().skip(1)) {
        Ok(parsed) => parsed,
        Err(UsageError(message)) => {
            eprintln!("ev-profiler: {message}\nTry: ev-profiler help");
            return ExitCode::from(2);
        }
    };
    let out = match parsed {
        Parsed::Help => Ok(write_answer(args::HELP.as_bytes())),
        Parsed::Version => Ok(write_answer(
            format!("ev-profiler {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
        )),
        Parsed::Run(args) => run(&args),
        Parsed::Record {
            dir,
            target,
            time_limit,
            template,
            instrument,
        } => record(
            &dir,
            &target,
            time_limit,
            template.as_deref(),
            instrument.as_deref(),
        )
        .map(|bytes| write_answer(&bytes)),
    };
    match out {
        Ok(result) => {
            match result {
                Ok(()) => ExitCode::SUCCESS,
                // a reader that went away, such as `head`, is not a failure.
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                // a full disk or a closed stream is: what a script would
                // read next is cut short.
                Err(error) => {
                    eprintln!("ev-profiler: cannot write the answer ({error})");
                    ExitCode::from(1)
                }
            }
        }
        Err(Failure(message)) => {
            eprintln!("ev-profiler: {}", text::sanitize(&message));
            ExitCode::from(1)
        }
    }
}

#[cfg(all(test, unix))]
mod recorder_tests {
    use super::*;

    #[test]
    fn an_export_is_kept_under_a_name_that_nothing_has() {
        let dir = std::env::temp_dir().join(format!("ev-keep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (partial, to) = (dir.join("partial"), dir.join("samples"));
        for export in [
            Export::Bytes(b"text".to_vec()),
            Export::File(partial.clone()),
        ] {
            std::fs::write(&partial, "text").unwrap();
            keep(&export, &to).unwrap();
            assert_eq!(std::fs::read(&to).unwrap(), b"text");
            // what has the name stays, and so does the export.
            std::fs::write(&partial, "text").unwrap();
            std::fs::write(&to, "another").unwrap();
            let error = keep(&export, &to).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&to).unwrap(), b"another");
            assert_eq!(std::fs::read(&partial).unwrap(), b"text");
            std::fs::remove_file(&to).unwrap();
        }
        // an export that is gone leaves no empty one.
        std::fs::remove_file(&partial).unwrap();
        assert!(keep(&Export::File(partial), &to).is_err());
        assert!(!to.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn explicit_recording_cannot_count_signpost_intervals_as_cpu_samples() {
        let dir = Path::new("capture");
        let bytes = |text: &str| Export::Bytes(text.into());
        let table = |schema, rows: &str| {
            format!(
                "<trace-query-result><node xpath=\"//trace-toc[1]/run[1]/data[1]/table[1]\"><schema name=\"{schema}\"><col><mnemonic>time</mnemonic><name>Sample Time</name></col></schema>{rows}</node></trace-query-result>"
            )
        };
        let post = |time, kind| {
            format!(
                "<row><event-time>{time}</event-time><thread fmt=\"Main\"><tid>1</tid><process fmt=\"demo (6)\"><pid>6</pid></process></thread><process fmt=\"demo (6)\"/><event-type>{kind}</event-type><string>Process</string><os-signpost-identifier>1</os-signpost-identifier><signpost-name>frame</signpost-name><format-string>f</format-string><sentinel/><subsystem>dev.demo</subsystem><category>PointsOfInterest</category><sentinel/><return-location><uuid>U</uuid></return-location></row>"
            )
        };
        let events = table(
            "os-signpost",
            &format!("{}{}", post(100, "Begin"), post(200, "End")),
        );
        let empty = format!("{}{events}", table("time-profile", ""));
        let existing = record_samples(dir, Format::Instruments, &bytes(&empty), None, None)
            .unwrap_or_else(|f| panic!("{}", f.0));
        assert!(existing > 0); // proves old default accepts derived interval samples
        let template = Some(std::ffi::OsStr::new("Blank"));
        let instrument = Some(std::ffi::OsStr::new("Time Profiler"));
        let explicit = [(template, None), (None, instrument), (template, instrument)];
        for (template, instrument) in explicit {
            for bad in ["<broken>", &empty] {
                let custom =
                    record_samples(dir, Format::Instruments, &bytes(bad), template, instrument)
                        .unwrap_err()
                        .0;
                assert!(custom.contains(
                    "selected template and instrument configuration must contain a readable Time Profiler table with CPU samples"
                ));
                assert!(custom.contains("The capture stays in"));
            }
        }
        let default = record_samples(dir, Format::Instruments, &bytes("<broken>"), None, None)
            .unwrap_err()
            .0;
        assert!(!default.contains("selected template"));
        let cpu = table(
            "time-profile",
            r#"<row><sample-time>150</sample-time><thread fmt="Main"><tid>1</tid><process fmt="demo (6)"><pid>6</pid></process></thread><weight>7</weight><backtrace><frame name="f"/></backtrace></row>"#,
        );
        let complete = format!("{cpu}{events}");
        for (template, instrument) in explicit {
            assert!(
                record_samples(
                    dir,
                    Format::Instruments,
                    &bytes(&complete),
                    template,
                    instrument
                )
                .unwrap_or_else(|f| panic!("{}", f.0))
                    > existing
            );
        }
    }
}

#[cfg(test)]
mod same_file_tests {
    use super::*;

    #[test]
    fn reuse_requires_exact_regular_file_and_import_options() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../import/tests/fixtures/pprof");
        let file = dir.join("cpu.pprof");
        let alternate = dir.join("./cpu.pprof");
        assert_ne!(file.as_os_str(), alternate.as_os_str());
        let make = |before: &Path, after: &Path, options: &[&str]| {
            let words = [
                std::ffi::OsString::from("diff"),
                before.as_os_str().to_owned(),
                after.as_os_str().to_owned(),
            ];
            let Parsed::Run(args) = args::parse(
                words
                    .into_iter()
                    .chain(options.iter().copied().map(std::ffi::OsString::from)),
            )
            .unwrap() else {
                panic!("expected diff")
            };
            args
        };
        for options in [
            &[][..],
            &["--pprof-keep-label", "phase=parse"],
            &[
                "--pprof-keep-label",
                "phase=parse",
                "--before-pprof-keep-label",
                "phase=parse",
            ],
            &["--pprof-keep-num-label", "bytes=64"],
            &[
                "--pprof-keep-num-label",
                "bytes=64",
                "--before-pprof-keep-num-label",
                "bytes=64",
            ],
        ] {
            let args = make(&file, &file, options);
            assert_eq!(same_saved_file(&args), Some(file.as_path()));
        }
        for args in [
            make(&file, &alternate, &[]),
            make(&dir, &dir, &[]),
            make(&file, Path::new("-"), &[]),
            make(&file, &file, &["--run", "1"]),
            make(&file, &file, &["--before-run", "1"]),
            make(
                &file,
                &file,
                &[
                    "--pprof-keep-label",
                    "phase=parse",
                    "--before-pprof-keep-label",
                    "phase=render",
                ],
            ),
            make(
                &file,
                &file,
                &[
                    "--pprof-keep-num-label",
                    "bytes=64",
                    "--before-pprof-keep-num-label",
                    "bytes=32",
                ],
            ),
        ] {
            assert!(same_saved_file(&args).is_none());
        }
        #[cfg(unix)]
        {
            // Test metadata eligibility only, without opening the device.
            let device = Path::new("/dev/null");
            assert!(same_saved_file(&make(device, device, &[])).is_none());

            let temp =
                std::env::temp_dir().join(format!("ev-same-file-symlink-{}", std::process::id()));
            std::fs::create_dir(&temp).unwrap();
            let regular = temp.join("recording");
            let link = temp.join("link");
            std::fs::File::create_new(&regular).unwrap();
            std::os::unix::fs::symlink(&regular, &link).unwrap();
            let eligible = same_saved_file(&make(&regular, &regular, &[])).is_some();
            let link_eligible = same_saved_file(&make(&link, &link, &[])).is_some();
            std::fs::remove_file(link).unwrap();
            std::fs::remove_file(regular).unwrap();
            std::fs::remove_dir(temp).unwrap();
            assert!(eligible);
            assert!(!link_eligible);
        }
    }
}
