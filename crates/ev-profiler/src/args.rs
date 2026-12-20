//! The command line as a value. Rules are CMD-n and PICK-6 in
//! docs/spec/cli.md. Nothing here reads a file.

use ev_profile::Sort;
use ev_profile::query::{DiffSort, GroupBy, Tracks};
use ev_profile::spans::Choice;
use ev_profile_import::Format;
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Summary,
    Top,
    Tree,
    Callers,
    Stacks,
    Spans,
    Diff,
    Report,
    Folded,
    Formats,
    Help,
}

impl Command {
    const ALL: [Self; 11] = [
        Self::Summary,
        Self::Top,
        Self::Tree,
        Self::Callers,
        Self::Stacks,
        Self::Spans,
        Self::Diff,
        Self::Report,
        Self::Folded,
        Self::Formats,
        Self::Help,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Top => "top",
            Self::Tree => "tree",
            Self::Callers => "callers",
            Self::Stacks => "stacks",
            Self::Spans => "spans",
            Self::Diff => "diff",
            Self::Report => "report",
            Self::Folded => "folded",
            Self::Formats => "formats",
            Self::Help => "help",
        }
    }

    /// CMD-1: how many files the command takes, at least and at most.
    fn files(self) -> (usize, usize) {
        match self {
            Self::Diff => (2, 2),
            Self::Report => (1, 2),
            Self::Formats => (0, 0),
            Self::Help => (0, 1),
            _ => (1, 1),
        }
    }

    /// CMD-7 to CMD-11: which options the command takes.
    fn takes(self, option: &str) -> bool {
        let reads = !matches!(self, Self::Formats | Self::Help);
        match option {
            "format" | "run" | "track" | "range" | "focus" | "ignore" | "during" | "longer"
            | "slowest" | "nth" | "labelled" => reads,
            // CMD-15: an anchor ties one recording to the spans.
            "spans" | "anchor" => reads && !matches!(self, Self::Diff),
            "json" => !matches!(self, Self::Folded | Self::Report | Self::Help),
            "limit" => reads && self != Self::Folded,
            "sort" => matches!(self, Self::Top | Self::Diff | Self::Report),
            "by" => self == Self::Top,
            "min" => matches!(self, Self::Tree | Self::Callers),
            "depth" => matches!(self, Self::Tree | Self::Callers | Self::Stacks),
            "function" => self == Self::Callers,
            "before-track" | "before-range" | "before-run" | "alias" => {
                matches!(self, Self::Diff | Self::Report)
            }
            _ => false,
        }
    }
}

/// PICK-6: bounds on the recording clock in nanoseconds.
pub type Bounds = (Option<u64>, Option<u64>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub command: Command,
    pub files: Vec<PathBuf>,
    pub format: Option<Format>,
    /// CMD-13: the run of a `.trace` bundle.
    pub run: Option<u32>,
    pub before_run: Option<u32>,
    pub track: Tracks,
    pub before_track: Option<Tracks>,
    pub range: Option<Bounds>,
    pub before_range: Option<Bounds>,
    /// CMD-14: only while a span of this name was open.
    pub during: Option<String>,
    /// CMD-14: which occurrences of the span.
    pub choice: Choice,
    /// CMD-15: the recording that has the spans, when it is another.
    pub spans: Option<PathBuf>,
    /// CMD-15: one instant on the clock of the spans and on the clock
    /// of the recording, in nanoseconds.
    pub anchor: Option<(u64, u64)>,
    pub focus: Option<String>,
    pub ignore: Option<String>,
    pub function: Option<String>,
    pub json: bool,
    pub limit: Option<usize>,
    pub sort: Sort,
    /// `--by`: none is by function.
    pub by: Option<GroupBy>,
    pub diff_sort: DiffSort,
    /// `--min`, in millionths of the selection.
    pub min: Option<u32>,
    pub depth: Option<usize>,
    pub aliases: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Box<Args>),
    /// CMD-3
    Help,
    Version,
}

/// CMD-5: a mistake in how the program was called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage(pub String);

fn usage<T>(message: impl Into<String>) -> Result<T, Usage> {
    Err(Usage(message.into()))
}

pub const HELP: &str = "\
ev-profiler: read, query and compare profiles

Usage: ev-profiler [COMMAND] [OPTIONS] FILE...

Commands:
  summary FILE        the recording, the selection and the hottest functions
                      (the default when no command is named)
  top FILE            functions by cost
  tree FILE           the call tree, heaviest first
  callers FILE        hot functions and the chains of callers that lead to them
  stacks FILE         the call stacks with the largest own cost
  spans FILE          the names of the spans; with --during, its occurrences
  diff BEFORE AFTER   what changed between two recordings
  report FILE         a Markdown document about one recording,
  report BEFORE AFTER   or about what changed between two
  folded FILE         the selection as folded stacks
  formats             the names of the input formats
  help                this text

A FILE of - is standard input. Gzip is read as is.

Reading:
  --format NAME          read the files as this format instead of detecting it
  --run N                the run of an Instruments .trace bundle to read

Selecting:
  --track LIST           track numbers joined by commas, or all
  --range START..END     part of the recording clock: 1.5s..2s, 250ms.., ..40
                         (a bound without a unit is milliseconds)
  --during NAME          only while a span named NAME was open: a frame, a
                         phase, a signpost interval. costs add up over all
                         of its occurrences
  --longer TIME          of those occurrences, the ones at least this long
  --slowest N            of those, the N longest
  --nth LIST             of those, by number as the spans command counts them
  --labelled TEXT        of those, the ones whose label is TEXT
  --spans FILE           take the spans of --during from another recording
  --anchor THERE=HERE    with --spans: one instant, as a time on the clock of
                         the spans and on the clock of FILE, each as its
                         file writes it
  --focus TEXT           keep stacks with a function whose name contains TEXT
  --ignore TEXT          drop stacks with a function whose name contains TEXT

Output:
  --json                 exact integers and raw names, for programs
  --limit N              at most N rows; 0 is no limit
  --sort KEY             top: own, total, name. diff, report: share, weight
  --by KEY               top: add up by function, module or file (function)
  --min PERCENT          tree, callers: leave out rows below this share (1)
  --depth N              tree, callers, stacks: at most N levels
  --function TEXT        callers: start at functions whose name contains TEXT

Comparing:
  --before-track LIST    tracks of BEFORE, where they differ from --track
  --before-run N         the run of BEFORE, where it differs from --run
  --before-range A..B    range of BEFORE, where it differs from --range
  --alias OLD=NEW        read module OLD of BEFORE as NEW; may be repeated

  -h, --help             this text
  --version              the version
";

/// One bound of a range: a decimal number and a unit, as nanoseconds.
fn time(text: &str) -> Option<u64> {
    let (number, digits_below) = [("ns", 0), ("us", 3), ("ms", 6), ("s", 9)]
        .into_iter()
        .find_map(|(unit, below)| Some((text.strip_suffix(unit)?, below)))
        .unwrap_or((text, 6));
    decimal(number, digits_below)
}

/// A decimal number as an integer of its `below`th decimal place.
/// Digits, and at most one point with digits on both sides. A fraction
/// finer than `below` places is refused.
fn decimal(text: &str, below: u32) -> Option<u64> {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) if digits(fraction) => (whole, fraction),
        Some(_) => return None,
        None => (text, ""),
    };
    if !digits(whole) {
        return None;
    }
    let places = u32::try_from(fraction.len()).ok().filter(|&n| n <= below)?;
    let fraction = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()?
    };
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(10u64.pow(below))?
        .checked_add(fraction * 10u64.pow(below - places))
}

fn range(text: &str) -> Result<Bounds, Usage> {
    let bound = |part: &str| match part {
        "" => Some(None),
        part => time(part).map(Some),
    };
    text.split_once("..")
        .and_then(|(start, end)| Some((bound(start)?, bound(end)?)))
        .ok_or_else(|| {
            Usage(format!(
                "--range takes START..END with units ns, us, ms or s, such as 1.5s..2s: {text}"
            ))
        })
}

fn tracks(text: &str) -> Result<Tracks, Usage> {
    if text == "all" {
        return Ok(Tracks::All);
    }
    text.split(',')
        .map(|number| number.parse::<usize>().ok().filter(|&n| n != 0))
        .collect::<Option<Vec<_>>>()
        .map(Tracks::Numbers)
        .ok_or_else(|| {
            Usage(format!(
                "--track takes numbers from 1 joined by commas, or all: {text}"
            ))
        })
}

fn alias(text: &str) -> Result<(String, String), Usage> {
    match text.split_once('=') {
        Some((old, new)) if !old.is_empty() && !new.is_empty() => Ok((old.into(), new.into())),
        _ => usage(format!("--alias takes OLD=NEW: {text}")),
    }
}

fn number(option: &str, text: &str, least: usize) -> Result<usize, Usage> {
    match text.parse() {
        Ok(n) if n >= least => Ok(n),
        _ => usage(format!(
            "--{option} takes a whole number from {least}: {text}"
        )),
    }
}

/// CMD-13: runs are numbered from 1.
fn run(option: &str, text: &str) -> Result<u32, Usage> {
    match text.parse() {
        Ok(n) if n >= 1 => Ok(n),
        _ => usage(format!("--{option} takes a run number from 1: {text}")),
    }
}

/// CMD-1 to CMD-13. `args` are the arguments after the program name.
#[allow(clippy::too_many_lines)] // one arm per option
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Parsed, Usage> {
    let args: Vec<OsString> = args.into_iter().collect();
    let text = |arg: &OsString| arg.to_str().map(str::to_owned);
    // CMD-3: wherever it stands, before `--`.
    for arg in args.iter().take_while(|arg| *arg != "--") {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Parsed::Help),
            Some("--version") => return Ok(Parsed::Version),
            _ => {}
        }
    }
    // CMD-2
    let named = args
        .first()
        .and_then(|first| Command::ALL.into_iter().find(|c| first == c.name()));
    let command = named.unwrap_or(Command::Summary);
    let mut out = Args {
        command,
        files: Vec::new(),
        format: None,
        run: None,
        before_run: None,
        track: Tracks::Default,
        before_track: None,
        range: None,
        before_range: None,
        during: None,
        choice: Choice::default(),
        spans: None,
        anchor: None,
        focus: None,
        ignore: None,
        function: None,
        json: false,
        limit: None,
        sort: Sort::Own,
        diff_sort: DiffSort::Share,
        min: None,
        depth: None,
        by: None,
        aliases: Vec::new(),
    };
    let mut seen = Vec::<String>::new();
    let mut rest = args.into_iter().skip(usize::from(named.is_some()));
    let mut options = true;
    while let Some(arg) = rest.next() {
        let option = arg
            .to_str()
            .filter(|_| options)
            .and_then(|arg| arg.strip_prefix("--"));
        let Some(option) = option else {
            // a lone `-` is standard input, not an option.
            if options
                && arg
                    .to_str()
                    .is_some_and(|arg| arg.len() > 1 && arg.starts_with('-'))
            {
                return usage(format!("unknown option {}", arg.to_string_lossy()));
            }
            out.files.push(arg.into());
            continue;
        };
        if option.is_empty() {
            options = false;
            continue;
        }
        let (name, inline) = match option.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (option, None),
        };
        if !Command::ALL.iter().any(|c| c.takes(name)) {
            return usage(format!("unknown option --{name}"));
        }
        if !command.takes(name) {
            return usage(format!("{} does not take --{name}", command.name()));
        }
        if name != "alias" && seen.iter().any(|seen| seen == name) {
            return usage(format!("--{name} is given twice"));
        }
        seen.push(name.to_owned());
        if name == "json" {
            if inline.is_some() {
                return usage("--json takes no value");
            }
            out.json = true;
            continue;
        }
        let value = match inline {
            Some(value) => value,
            None => rest
                .next()
                .as_ref()
                .and_then(text)
                .ok_or_else(|| Usage(format!("--{name} needs a value")))?,
        };
        // CMD-12
        let needle = |value: String| {
            if value.is_empty() {
                usage(format!("--{name} needs text to look for"))
            } else {
                Ok(Some(value))
            }
        };
        match name {
            "format" => {
                out.format = Some(Format::from_name(&value).ok_or_else(|| {
                    Usage(format!(
                        "no format is named {value}. ev-profiler formats lists the names"
                    ))
                })?);
            }
            "run" => out.run = Some(run(name, &value)?),
            "before-run" => out.before_run = Some(run(name, &value)?),
            "track" => out.track = tracks(&value)?,
            "before-track" => out.before_track = Some(tracks(&value)?),
            "range" => out.range = Some(range(&value)?),
            "during" => out.during = Some(value),
            "longer" => {
                out.choice.longer = Some(time(&value).ok_or_else(|| {
                    Usage(format!(
                        "--longer takes a time with unit ns, us, ms or s, such as 4ms: {value}"
                    ))
                })?);
            }
            "slowest" => out.choice.slowest = Some(number(name, &value, 1)?),
            "nth" => {
                let numbers = value
                    .split(',')
                    .map(|number| number.parse::<usize>().ok().filter(|&n| n != 0))
                    .collect::<Option<Vec<_>>>();
                out.choice.numbers = Some(numbers.ok_or_else(|| {
                    Usage(format!(
                        "--nth takes numbers from 1 joined by commas: {value}"
                    ))
                })?);
            }
            "labelled" => out.choice.label = Some(value),
            "spans" => out.spans = Some(value.into()),
            "anchor" => {
                let pair = value
                    .split_once('=')
                    .and_then(|(there, here)| Some((time(there)?, time(here)?)));
                out.anchor = Some(pair.ok_or_else(|| {
                    Usage(format!(
                        "--anchor takes THERE=HERE, two times with units ns, us, ms or s, \
                         such as 94977036182750ns=702.864ms: {value}"
                    ))
                })?);
            }
            "before-range" => out.before_range = Some(range(&value)?),
            "focus" => out.focus = needle(value)?,
            "ignore" => out.ignore = needle(value)?,
            "function" => out.function = needle(value)?,
            "limit" => out.limit = Some(number(name, &value, 0)?),
            "depth" => out.depth = Some(number(name, &value, 1)?),
            "min" => {
                let millionths = decimal(&value, 4).filter(|&m| m <= 1_000_000);
                let millionths = millionths.and_then(|m| u32::try_from(m).ok());
                out.min = Some(millionths.ok_or_else(|| {
                    Usage(format!(
                        "--min takes a percentage from 0 to 100 with at most 4 decimals: {value}"
                    ))
                })?);
            }
            "sort" => match (command, value.as_str()) {
                (Command::Top, "own") => out.sort = Sort::Own,
                (Command::Top, "total") => out.sort = Sort::Total,
                (Command::Top, "name") => out.sort = Sort::Name,
                (Command::Diff | Command::Report, "share") => out.diff_sort = DiffSort::Share,
                (Command::Diff | Command::Report, "weight") => out.diff_sort = DiffSort::Weight,
                (Command::Top, _) => {
                    return usage(format!("top sorts by own, total or name: {value}"));
                }
                (_, _) => {
                    return usage(format!(
                        "{} sorts by share or weight: {value}",
                        command.name()
                    ));
                }
            },
            "by" => {
                out.by = match value.as_str() {
                    "function" => None,
                    "module" => Some(GroupBy::Module),
                    "file" => Some(GroupBy::File),
                    _ => return usage(format!("--by takes function, module or file: {value}")),
                };
            }
            "alias" => {
                let (old, new) = alias(&value)?;
                if out.aliases.iter().any(|(seen, _)| *seen == old) {
                    return usage(format!("--alias names {old} twice"));
                }
                out.aliases.push((old, new));
            }
            _ => unreachable!("every option that is taken is handled"),
        }
    }
    let (least, most) = command.files();
    if !(least..=most).contains(&out.files.len()) {
        return usage(match (command, out.files.len()) {
            (Command::Diff, _) => "diff takes two files: BEFORE AFTER".to_owned(),
            (Command::Report, _) => "report takes one file, or two: BEFORE AFTER".to_owned(),
            (Command::Formats, _) => "formats takes no file".to_owned(),
            (Command::Help, _) => "help takes at most a command name".to_owned(),
            (_, 0) => format!("{} needs a file", command.name()),
            (_, _) => format!("{} takes one file", command.name()),
        });
    }
    // CMD-4
    if out
        .files
        .iter()
        .filter(|file| file.as_os_str() == "-")
        .count()
        > 1
    {
        return usage("only one file can be standard input");
    }
    if command == Command::Help {
        return Ok(Parsed::Help);
    }
    // CMD-14: a choice is a choice among the occurrences of a span.
    if out.during.is_none() && !out.choice.is_all() {
        return usage("--longer, --slowest, --nth and --labelled need --during NAME");
    }
    // CMD-15: two clocks are never taken for one without being told.
    match (&out.spans, out.anchor) {
        (Some(_), None) => {
            return usage(
                "--spans needs --anchor THERE=HERE: one instant on the clock of the spans \
                 and on the clock of FILE",
            );
        }
        (None, Some(_)) => return usage("--anchor needs --spans FILE"),
        (Some(_), Some(_)) if out.during.is_none() => {
            return usage("--spans needs --during NAME");
        }
        (Some(_), Some(_)) if out.files.len() == 2 => {
            return usage("--spans goes with one recording, and report has two");
        }
        _ => {}
    }
    Ok(Parsed::Run(Box::new(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> Result<Args, String> {
        match parse(line.split_whitespace().map(OsString::from)) {
            Ok(Parsed::Run(args)) => Ok(*args),
            Ok(other) => Err(format!("{other:?}")),
            Err(Usage(message)) => Err(message),
        }
    }

    #[test]
    fn cmd_1_2_the_first_argument_names_the_command_or_is_the_file() {
        let args = run("cpu.pprof").unwrap();
        assert_eq!(
            (args.command, &args.files),
            (Command::Summary, &vec![PathBuf::from("cpu.pprof")])
        );
        assert_eq!(run("top x").unwrap().command, Command::Top);
        // a file named like a command.
        let args = run("summary top").unwrap();
        assert_eq!(
            (args.command, &args.files),
            (Command::Summary, &vec![PathBuf::from("top")])
        );
        // only the first argument can be the command.
        assert_eq!(run("--json top").unwrap().command, Command::Summary);
        assert_eq!(run("diff a b").unwrap().files.len(), 2);
        assert_eq!(run("formats --json").unwrap().command, Command::Formats);
    }

    #[test]
    fn cmd_3_help_and_version_win_wherever_they_stand() {
        let parsed = |line: &str| parse(line.split_whitespace().map(OsString::from));
        for line in [
            "-h",
            "--help",
            "top x --help",
            "help",
            "help top",
            "nonsense --bad -h",
        ] {
            assert_eq!(parsed(line), Ok(Parsed::Help), "{line}");
        }
        assert_eq!(parsed("top --version x"), Ok(Parsed::Version));
        // after `--` they are files.
        assert_eq!(run("-- --help").unwrap().files, [PathBuf::from("--help")]);
    }

    #[test]
    fn cmd_4_5_options_stand_anywhere_in_either_spelling() {
        let args = run("tree --min=2.5 - --depth 3 --json").unwrap();
        assert_eq!(args.files, [PathBuf::from("-")]);
        assert_eq!(
            (args.min, args.depth, args.json),
            (Some(25_000), Some(3), true)
        );
        for (line, message) in [
            ("top x --wat", "unknown option --wat"),
            ("top x -x", "unknown option -x"),
            ("top x --limit", "--limit needs a value"),
            (
                "top x --during paint --spans s.json",
                "--spans needs --anchor THERE=HERE: one instant on the clock of the spans and on \
                 the clock of FILE",
            ),
            ("top x --anchor 1=2", "--anchor needs --spans FILE"),
            (
                "top x --spans s --anchor 1=2",
                "--spans needs --during NAME",
            ),
            (
                "report a b --during p --spans s --anchor 1=2",
                "--spans goes with one recording, and report has two",
            ),
            ("diff a b --spans s", "diff does not take --spans"),
            (
                "top x --during p --spans s --anchor 1",
                "--anchor takes THERE=HERE, two times with units ns, us, ms or s, such as \
                 94977036182750ns=702.864ms: 1",
            ),
            (
                "top x --slowest 3",
                "--longer, --slowest, --nth and --labelled need --during NAME",
            ),
            (
                "top x --during paint --longer soon",
                "--longer takes a time with unit ns, us, ms or s, such as 4ms: soon",
            ),
            (
                "top x --during paint --nth 1,0",
                "--nth takes numbers from 1 joined by commas: 1,0",
            ),
            (
                "top x --during paint --slowest 0",
                "--slowest takes a whole number from 1: 0",
            ),
            ("top x --run 0", "--run takes a run number from 1: 0"),
            ("top x --before-run 2", "top does not take --before-run"),
            (
                "top x --by crate",
                "--by takes function, module or file: crate",
            ),
            ("tree x --by module", "tree does not take --by"),
            ("top x --limit 1 --limit=2", "--limit is given twice"),
            ("top x --min 1", "top does not take --min"),
            ("folded x --json", "folded does not take --json"),
            ("summary x --sort own", "summary does not take --sort"),
            ("top x --alias a=b", "top does not take --alias"),
            ("top", "top needs a file"),
            ("top a b", "top takes one file"),
            ("", "summary needs a file"),
            ("diff a", "diff takes two files: BEFORE AFTER"),
            ("report", "report takes one file, or two: BEFORE AFTER"),
            ("report a --json", "report does not take --json"),
            ("formats x", "formats takes no file"),
            ("diff - -", "only one file can be standard input"),
            ("top x --json=yes", "--json takes no value"),
        ] {
            assert_eq!(run(line), Err(message.to_owned()), "{line}");
        }
    }

    #[test]
    fn cmd_7_to_12_values_are_checked() {
        let args =
            run("top x --format folded --track 2,1 --focus a --ignore b --limit 0 --sort total")
                .unwrap();
        assert_eq!(args.format, Some(Format::Folded));
        assert_eq!(args.track, Tracks::Numbers(vec![2, 1]));
        assert_eq!(
            (args.focus.as_deref(), args.ignore.as_deref()),
            (Some("a"), Some("b"))
        );
        assert_eq!((args.limit, args.sort), (Some(0), Sort::Total));
        assert_eq!(run("top x --track all").unwrap().track, Tracks::All);
        let args =
            run("diff a b --alias x=y --alias z=w=v --sort weight --before-track 3").unwrap();
        assert_eq!(
            args.aliases,
            [("x".into(), "y".into()), ("z".into(), "w=v".into())]
        );
        assert_eq!(
            (args.diff_sort, args.before_track),
            (DiffSort::Weight, Some(Tracks::Numbers(vec![3])))
        );
        assert_eq!(
            run("callers x --function parse")
                .unwrap()
                .function
                .as_deref(),
            Some("parse")
        );
        for line in [
            "top x --format nope",
            "top x --track 0",
            "top x --track 1,,2",
            "top x --track one",
            "top x --focus=",
            "top x --limit -1",
            "top x --sort share",
            "diff a b --sort own",
            "tree x --depth 0",
            "tree x --min 100.1",
            "tree x --min 1.00001",
            "tree x --min -1",
            "tree x --min one",
            "diff a b --alias =y",
            "diff a b --alias x",
            "diff a b --alias x=y --alias x=z",
        ] {
            assert!(run(line).is_err(), "{line}");
        }
        assert_eq!(
            (
                run("tree x --min 100").unwrap().min,
                run("tree x --min 0").unwrap().min
            ),
            (Some(1_000_000), Some(0))
        );
    }

    #[test]
    fn pick_6_a_range_has_units_and_open_ends() {
        for (text, expected) in [
            ("5..12", (Some(5_000_000), Some(12_000_000))),
            ("1.5s..2s", (Some(1_500_000_000), Some(2_000_000_000))),
            ("250ms..", (Some(250_000_000), None)),
            ("..40", (None, Some(40_000_000))),
            ("..", (None, None)),
            ("7ns..0.008us", (Some(7), Some(8))),
            ("0.000001ms..1us", (Some(1), Some(1000))),
            (
                "0..18446744073s",
                (Some(0), Some(18_446_744_073_000_000_000)),
            ),
        ] {
            assert_eq!(range(text), Ok(expected), "{text}");
        }
        for bad in [
            "",
            "5",
            "5...6",
            "a..b",
            "1.5ns..2",
            "0.0000001ms..1",
            "0.0001us..1",
            "-1..2",
            "1e3..2",
            "1 ms..2",
            "1..2..3",
            "0..18446744074s",
            "...",
            "1m..2m",
            ".5ms..1",
            "0..1.ms",
        ] {
            assert!(range(bad).is_err(), "{bad}");
        }
    }
}
