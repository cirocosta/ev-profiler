//! The command line as a value. Nothing here reads a file.

use evp_analysis::Sort;
use evp_analysis::spans::Choice;
use evp_import::{Format, LabelPredicate, NumericLabelPredicate};
use evp_query::{Anchor, AskedRange, DiffCost, DiffSort, GroupBy, RowLimit, Skip, Tracks};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Summary,
    Presentation,
    Top,
    Tree,
    Callers,
    Stacks,
    Spans,
    Marks,
    PprofNumLabels,
    Diff,
    Report,
    Folded,
    Formats,
    Help,
}

impl Command {
    const ALL: [Self; 14] = [
        Self::Summary,
        Self::Presentation,
        Self::Top,
        Self::Tree,
        Self::Callers,
        Self::Stacks,
        Self::Spans,
        Self::Marks,
        Self::PprofNumLabels,
        Self::Diff,
        Self::Report,
        Self::Folded,
        Self::Formats,
        Self::Help,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Presentation => "presentation",
            Self::Top => "top",
            Self::Tree => "tree",
            Self::Callers => "callers",
            Self::Stacks => "stacks",
            Self::Spans => "spans",
            Self::Marks => "marks",
            Self::PprofNumLabels => "pprof-num-labels",
            Self::Diff => "diff",
            Self::Report => "report",
            Self::Folded => "folded",
            Self::Formats => "formats",
            Self::Help => "help",
        }
    }

    /// the rows listed when `--limit` is not given.
    fn default_limit(self) -> usize {
        match self {
            Self::Tree | Self::Callers => 60,
            Self::Spans => 40,
            Self::Stacks | Self::Report => 10,
            _ => 20,
        }
    }

    /// the levels shown when `--depth` is not given.
    fn default_depth(self) -> usize {
        match self {
            Self::Callers => 8,
            Self::Stacks => 12,
            _ => 64,
        }
    }

    /// how many files the command takes, at least and at most.
    fn files(self) -> (usize, usize) {
        match self {
            Self::Diff => (2, 2),
            Self::Report => (1, 2),
            Self::Formats => (0, 0),
            Self::Help => (0, 1),
            _ => (1, 1),
        }
    }
}

/// one option. the name, the commands that take it
/// and what it sets are each one exhaustive match on this, so an
/// option cannot be in one and missing from another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Format,
    PprofKeepLabel,
    BeforePprofKeepLabel,
    PprofKeepNumLabel,
    BeforePprofKeepNumLabel,
    LabelKey,
    SampleType,
    Run,
    BeforeRun,
    HitchesRun,
    Track,
    BeforeTrack,
    Range,
    BeforeRange,
    During,
    Longer,
    Slowest,
    Nth,
    Labelled,
    BeforeLonger,
    BeforeSlowest,
    BeforeNth,
    BeforeLabelled,
    Each,
    Spans,
    Anchor,
    Focus,
    Ignore,
    Skip,
    Function,
    Json,
    Limit,
    Sort,
    Cost,
    By,
    Min,
    Depth,
    Alias,
    GoTask,
}

impl Opt {
    const ALL: [Self; 39] = [
        Self::Format,
        Self::PprofKeepLabel,
        Self::BeforePprofKeepLabel,
        Self::PprofKeepNumLabel,
        Self::BeforePprofKeepNumLabel,
        Self::LabelKey,
        Self::SampleType,
        Self::Run,
        Self::BeforeRun,
        Self::HitchesRun,
        Self::Track,
        Self::BeforeTrack,
        Self::Range,
        Self::BeforeRange,
        Self::During,
        Self::Longer,
        Self::Slowest,
        Self::Nth,
        Self::Labelled,
        Self::BeforeLonger,
        Self::BeforeSlowest,
        Self::BeforeNth,
        Self::BeforeLabelled,
        Self::Each,
        Self::Spans,
        Self::Anchor,
        Self::Focus,
        Self::Ignore,
        Self::Skip,
        Self::Function,
        Self::Json,
        Self::Limit,
        Self::Sort,
        Self::Cost,
        Self::By,
        Self::Min,
        Self::Depth,
        Self::Alias,
        Self::GoTask,
    ];

    /// The name as it is written after `--`.
    fn name(self) -> &'static str {
        match self {
            Self::Format => "format",
            Self::PprofKeepLabel => "pprof-keep-label",
            Self::BeforePprofKeepLabel => "before-pprof-keep-label",
            Self::PprofKeepNumLabel => "pprof-keep-num-label",
            Self::BeforePprofKeepNumLabel => "before-pprof-keep-num-label",
            Self::LabelKey => "label-key",
            Self::SampleType => "sample-type",
            Self::Run => "run",
            Self::BeforeRun => "before-run",
            Self::HitchesRun => "hitches-run",
            Self::Track => "track",
            Self::BeforeTrack => "before-track",
            Self::Range => "range",
            Self::BeforeRange => "before-range",
            Self::During => "during",
            Self::Longer => "longer",
            Self::Slowest => "slowest",
            Self::Nth => "nth",
            Self::Labelled => "labelled",
            Self::BeforeLonger => "before-longer",
            Self::BeforeSlowest => "before-slowest",
            Self::BeforeNth => "before-nth",
            Self::BeforeLabelled => "before-labelled",
            Self::Each => "each",
            Self::Spans => "spans",
            Self::Anchor => "anchor",
            Self::Focus => "focus",
            Self::Ignore => "ignore",
            Self::Skip => "skip",
            Self::Function => "function",
            Self::Json => "json",
            Self::Limit => "limit",
            Self::Sort => "sort",
            Self::Cost => "cost",
            Self::By => "by",
            Self::Min => "min",
            Self::Depth => "depth",
            Self::Alias => "alias",
            Self::GoTask => "go-task",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|opt| opt.name() == name)
    }

    /// Whether `command` takes the option, whatever its files.
    fn goes_with(self, command: Command) -> bool {
        use Command::{Callers, Diff, Folded, Formats, Help, Report, Stacks, Top, Tree};
        if command == Command::PprofNumLabels {
            return matches!(
                self,
                Self::LabelKey | Self::SampleType | Self::Limit | Self::Json
            );
        }
        if command == Command::Presentation {
            return matches!(self, Self::Format | Self::Run | Self::Json);
        }
        if command == Command::Marks {
            return matches!(
                self,
                Self::Format
                    | Self::Run
                    | Self::Json
                    | Self::Track
                    | Self::Range
                    | Self::Limit
                    | Self::GoTask
            );
        }
        let reads = !matches!(command, Formats | Help);
        match self {
            Self::Format
            | Self::PprofKeepLabel
            | Self::PprofKeepNumLabel
            | Self::Run
            | Self::Track
            | Self::Range
            | Self::Focus
            | Self::Ignore
            | Self::Skip
            | Self::During
            | Self::Longer
            | Self::Slowest
            | Self::Nth
            | Self::Labelled => reads,
            // an anchor ties one recording to the spans.
            Self::Spans | Self::Anchor | Self::HitchesRun => reads && command != Diff,
            Self::Json => !matches!(command, Folded | Report | Help),
            Self::Limit => reads && command != Folded,
            Self::Sort | Self::By => matches!(command, Top | Diff | Report),
            Self::Min => matches!(command, Tree | Callers),
            Self::Depth => matches!(command, Tree | Callers | Stacks),
            Self::Function => matches!(command, Top | Callers),
            Self::GoTask | Self::LabelKey | Self::SampleType => false,
            Self::Cost => matches!(command, Callers | Diff | Report),
            Self::BeforePprofKeepLabel
            | Self::BeforePprofKeepNumLabel
            | Self::BeforeRun
            | Self::BeforeTrack
            | Self::BeforeRange
            | Self::BeforeLonger
            | Self::BeforeSlowest
            | Self::BeforeNth
            | Self::BeforeLabelled
            | Self::Each
            | Self::Alias => {
                matches!(command, Diff | Report)
            }
        }
    }

    /// `report` reads one recording or compares
    /// two, and some options are for one of the two only. `None` when
    /// the option goes with any number of files.
    fn files_of_report(self) -> Option<usize> {
        match self {
            Self::BeforePprofKeepLabel
            | Self::BeforePprofKeepNumLabel
            | Self::BeforeRun
            | Self::BeforeTrack
            | Self::BeforeRange
            | Self::BeforeLonger
            | Self::BeforeSlowest
            | Self::BeforeNth
            | Self::BeforeLabelled
            | Self::Each
            | Self::Alias
            | Self::Sort
            | Self::By
            | Self::Cost => Some(2),
            Self::Spans | Self::Anchor | Self::HitchesRun => Some(1),
            _ => None,
        }
    }
}

/// What was asked for on the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub command: Command,
    pub files: Vec<PathBuf>,
    pub format: Option<Format>,
    pub pprof_keep_label: Option<PprofLabelArg>,
    pub before_pprof_keep_label: Option<PprofLabelArg>,
    pub numeric_labels: Option<Box<NumericLabelsArgs>>,
    /// the run of a `.trace` bundle.
    pub run: Option<u32>,
    pub before_run: Option<u32>,
    pub hitches_run: Option<u32>,
    pub track: Tracks,
    pub before_track: Option<Tracks>,
    pub range: Option<AskedRange>,
    pub before_range: Option<AskedRange>,
    pub go_task: Option<u64>,
    /// only while a span of this name was open.
    pub during: Option<String>,
    /// which occurrences of the span.
    pub choice: Choice,
    /// which of them on BEFORE, in place of `choice` as a whole.
    pub before_choice: Option<Choice>,
    /// the recording that has the spans, when it is another.
    pub spans: Option<PathBuf>,
    /// one instant on the clock of the spans and on the clock
    /// of the recording, in nanoseconds.
    pub anchor: Option<Anchor>,
    pub focus: Option<String>,
    pub ignore: Option<String>,
    pub skip: Vec<Skip>,
    pub function: Option<String>,
    pub json: bool,
    pub limit: Option<usize>,
    pub sort: Sort,
    /// `--by`: none is by function.
    pub by: Option<GroupBy>,
    pub diff_sort: DiffSort,
    /// compare the weights per occurrence.
    pub each: bool,
    /// the cost that a comparison is about.
    pub diff_cost: DiffCost,
    /// `--min`, in millionths of the selection.
    pub min: Option<u32>,
    pub depth: Option<usize>,
    pub aliases: Vec<(String, String)>,
}

/// Opt-in inventory arguments: do not widen the ordinary Args by two strings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NumericLabelsArgs {
    pub key: String,
    pub sample_type: Option<String>,
}

/// `--min` when it is not given, 1% in millionths.
const DEFAULT_MIN_MILLIONTHS: u32 = 10_000;

impl Args {
    /// `--limit`, or what the command lists without it.
    pub fn row_limit(&self) -> RowLimit {
        RowLimit::new(self.limit.unwrap_or(self.command.default_limit()))
    }

    /// `--depth`, or what the command shows without it.
    pub fn max_depth(&self) -> usize {
        self.depth.unwrap_or(self.command.default_depth())
    }

    /// `--min` in millionths of the selection.
    pub fn min_millionths(&self) -> u32 {
        self.min.unwrap_or(DEFAULT_MIN_MILLIONTHS)
    }

    /// What `command` does when no option is given.
    fn new(command: Command) -> Self {
        Self {
            command,
            files: Vec::new(),
            format: None,
            pprof_keep_label: None,
            before_pprof_keep_label: None,
            numeric_labels: None,
            run: None,
            before_run: None,
            hitches_run: None,
            track: Tracks::Default,
            before_track: None,
            range: None,
            before_range: None,
            go_task: None,
            during: None,
            choice: Choice::default(),
            before_choice: None,
            spans: None,
            anchor: None,
            focus: None,
            ignore: None,
            skip: Vec::new(),
            function: None,
            json: false,
            limit: None,
            sort: Sort::Own,
            by: None,
            diff_sort: DiffSort::Share,
            each: false,
            diff_cost: DiffCost::Own,
            min: None,
            depth: None,
            aliases: Vec::new(),
        }
    }
}

/// What `record` records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordTarget {
    /// a program to start, with its arguments as they were given.
    Launch {
        program: OsString,
        args: Vec<OsString>,
    },
    /// a process that runs already.
    Attach { pid: u32, device: Option<OsString> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Box<Args>),
    Record {
        /// the directory to make for the recording.
        dir: PathBuf,
        target: RecordTarget,
        /// when to stop, if the target has not ended by then.
        time_limit: Option<Duration>,
        /// Explicit macOS xctrace template name or path.
        template: Option<OsString>,
        /// Explicit additional macOS xctrace instrument, if any.
        instrument: Option<OsString>,
    },
    /// `-h` or `--help` stood somewhere among the arguments.
    Help,
    Version,
}

/// a mistake in how the program was called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

fn usage<T>(message: impl Into<String>) -> Result<T, UsageError> {
    Err(UsageError(message.into()))
}

pub const HELP: &str = "\
ev-profiler: read, query and compare profiles

Usage: ev-profiler [COMMAND] [OPTIONS] FILE...
       ev-profiler record DIR [--time-limit TIME] [--template NAME] [--instrument NAME] -- PROGRAM [ARG...]
       ev-profiler record DIR [--time-limit TIME] [--template NAME] [--instrument NAME] [--device ID] --attach PID

Commands:
  summary FILE        the recording, the selection and the hottest functions
                      (the default when no command is named)
  presentation FILE   whole-recording toolkit presentation feedback
  top FILE            functions by cost
  tree FILE           the call tree, heaviest first
  callers FILE        hot functions and the chains of callers that lead to them
  stacks FILE         the call stacks with the largest own cost
  spans FILE          the names of the spans; with --during, its occurrences
  marks FILE          retained instant marks, by time, across clocked tracks
  pprof-num-labels FILE   exact unitless numeric label inventory for one sample type
  diff BEFORE AFTER   what changed between two recordings
  report FILE         a Markdown document about one recording,
  report BEFORE AFTER   or about what changed between two
  folded FILE         the selection as folded stacks
  record DIR          record a program into the new directory DIR, with
                      xctrace on macOS and perf on Linux. DIR is then a FILE
  formats             the names of the input formats
  help                this text

A FILE of - is standard input. Gzip is read as is. A FILE may be the
directory of a recording or an Instruments .trace bundle.

Reading:
  --format NAME          read the files as this format instead of detecting it
  --pprof-keep-label KEY=VALUE
                         import only pprof samples with this exact string label
  --pprof-keep-num-label KEY=INTEGER
                         import only pprof samples with this exact unitless signed label
  --run N                the run of an Instruments .trace bundle to read
  --label-key KEY        pprof-num-labels: required exact numeric label key
  --sample-type NAME     pprof-num-labels: exact raw sample type (default from capture)

Selecting:
  --track SELECTOR       track numbers joined by commas; all: every track
                         that measures what the first one does; or prefix:TEXT
                         for names starting with the literal nonempty TEXT
                         (except marks, tracks must measure the same thing;
                         marks defaults to all clocked tracks)
  --go-task ID          marks: retain only an exact recorded Go task ID
  --range START..END     part of the recording clock: 1.5s..2s, 250ms.., ..40
                         (a bound without a unit is milliseconds)
  --during NAME          only while a span named NAME was open: a frame, a
                         phase, a signpost interval. costs add up over all
                         of its occurrences
  --longer TIME          of its occurrences, the ones at least this long
  --nth LIST             and with these numbers, as the spans command counts them
  --labelled TEXT        and whose label is TEXT
  --slowest N            of what those three leave, the N longest
  --spans FILE           take the spans of --during from another recording
  --hitches-run N        read hitch updates from an existing .trace run,
                         as --spans FILE or in summary/spans FILE
  --anchor THERE=HERE    with --spans: one instant, as a time on the clock of
                         the spans and on the clock of FILE, each as its
                         file writes it
  --focus TEXT           keep stacks with a function whose name contains TEXT
  --ignore TEXT          drop stacks with a function whose name contains TEXT
  --skip TEXT            leave the frames of modules whose name contains TEXT
                         out of every stack and charge what called them, or
                         with function:TEXT those of such functions; may be
                         repeated. --focus and --ignore still see the frames

Output:
  --json                 exact integers and raw names, for programs
  --limit N              at most N rows; 0 is no limit (20; tree, callers 60;
                         spans 40; stacks, report 10)
  --sort KEY             top: own, total, name (own).
                         diff, report of two files: share, weight (share;
                         weight with --each)
  --cost KEY             callers, diff, report of two files: own cost or
                         total with what the function calls (own)
  --by KEY               top, diff, report of two files: group by function,
                         module, file, origin or observed-line (function);
                         top also takes line or inline; observed-line diff is own-only
  --min PERCENT          tree, callers: leave out rows below this share (1)
  --depth N              tree, callers, stacks: at most N levels (64, 8, 12)
  --function TEXT        top: list only functions whose name contains TEXT;
                         callers: start at them

Comparing:
  --before-pprof-keep-label KEY=VALUE
                         override the pprof label predicate on BEFORE
  --before-pprof-keep-num-label KEY=INTEGER
                         override with an exact unitless signed label on BEFORE
  --before-track SEL     tracks of BEFORE, where they differ from --track
  --before-run N         the run of BEFORE, where it differs from --run
  --before-range A..B    range of BEFORE, where it differs from --range
  --before-longer TIME, --before-nth LIST, --before-labelled TEXT,
  --before-slowest N     occurrences of --during on BEFORE. With one of these
                         BEFORE takes none of --longer, --nth, --labelled and
                         --slowest; --before-longer 0 is every occurrence
  --each                 divide the weights of each side by its occurrences of
                         --during, to compare one with one
  --alias OLD=NEW        read module OLD of BEFORE as NEW; may be repeated;
                         not with --by file, origin or observed-line

Recording:
  --time-limit TIME      record: stop after this long, as 5s or 250ms, and
                         keep what was recorded
  --attach PID           record: a process that runs already, until it ends,
                         the time limit or Ctrl-C
  --device ID            record --attach (macOS): xctrace device name or UDID,
                         for example a booted iOS Simulator (default: host)
  --template NAME        record (macOS): xctrace template name or path;
                         the default is Time Profiler
  --instrument NAME      record (macOS): one additional xctrace instrument

  -h, --help             this text
  --version              the version

An option is --name VALUE or --name=VALUE. After -- every argument is a file,
and for record the program and its arguments.

Exit status: 0 an answer was printed, or a recording was made. 1 a recording
could not be read or made, or a selection could not be made. 2 the command
line was not understood.
";

/// One bound of a range: a decimal number and a unit, as nanoseconds.
/// A number without a unit is milliseconds. "ms" stands before "s" in
/// the list because both end in "s".
fn parse_time(text: &str) -> Option<u64> {
    let (number, digits_below) = [("ns", 0), ("us", 3), ("ms", 6), ("s", 9)]
        .into_iter()
        .find_map(|(unit, below)| Some((text.strip_suffix(unit)?, below)))
        .unwrap_or((text, 6));
    parse_decimal(number, digits_below)
}

/// A time on the clock of a file, which can start below zero.
fn parse_instant(text: &str) -> Option<i128> {
    match text.strip_prefix('-') {
        Some(below) => parse_time(below).map(|ns| -i128::from(ns)),
        None => parse_time(text).map(i128::from),
    }
}

/// A decimal number as an integer of its `below`th decimal place.
/// Digits, and at most one point with digits on both sides. A fraction
/// finer than `below` places is refused.
fn parse_decimal(text: &str, below: u32) -> Option<u64> {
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

fn parse_range(option: &str, text: &str) -> Result<AskedRange, UsageError> {
    let bound = |part: &str| match part {
        "" => Some(None),
        part => parse_time(part).map(Some),
    };
    let range = text
        .split_once("..")
        .and_then(|(start, end)| {
            Some(AskedRange {
                start: bound(start)?,
                end: bound(end)?,
            })
        })
        .ok_or_else(|| {
            UsageError(format!(
                "--{option} takes START..END with units ns, us, ms or s, such as 1.5s..2s: {text}"
            ))
        })?;
    // a range that is turned around is a slip of the hand, whatever the
    // recording holds.
    if let (Some(start), Some(end)) = (range.start, range.end)
        && start >= end
    {
        return usage(format!("--{option}: START must be below END: {text}"));
    }
    Ok(range)
}

fn parse_tracks(option: &str, text: &str) -> Result<Tracks, UsageError> {
    if text == "all" {
        return Ok(Tracks::All);
    }
    if let Some(prefix) = text.strip_prefix("prefix:") {
        if prefix.is_empty() {
            return usage(format!("--{option} needs a nonempty track-name prefix"));
        }
        return Ok(Tracks::Prefix(prefix.into()));
    }
    parse_numbers(text).map(Tracks::Numbers).ok_or_else(|| {
        UsageError(format!(
            "--{option} takes numbers from 1 joined by commas, all, or prefix:TEXT: {text}"
        ))
    })
}

/// The optional predicate is kept out of the common command argument
/// layout. Only an explicitly supplied label allocates this small wrapper;
/// its validated key/value pair retains the original string allocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PprofLabelArg(Box<PprofLabelArgData>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct PprofLabelArgData {
    pair: String,
    number: Option<i64>,
}

impl PprofLabelArg {
    fn predicate(&self) -> LabelPredicate<'_> {
        let (key, value) = self.0.pair.split_once('=').expect("validated label pair");
        LabelPredicate { key, value }
    }

    pub fn string_predicate(&self) -> Option<LabelPredicate<'_>> {
        self.0.number.is_none().then(|| self.predicate())
    }

    pub fn numeric_predicate(&self) -> Option<NumericLabelPredicate<'_>> {
        let value = self.0.number?;
        let (key, _) = self.0.pair.split_once('=').expect("validated label pair");
        Some(NumericLabelPredicate { key, value })
    }

    fn option(&self, before: bool) -> Opt {
        match (before, self.0.number.is_some()) {
            (false, false) => Opt::PprofKeepLabel,
            (true, false) => Opt::BeforePprofKeepLabel,
            (false, true) => Opt::PprofKeepNumLabel,
            (true, true) => Opt::BeforePprofKeepNumLabel,
        }
    }
}

fn parse_pprof_label(name: &str, value: String) -> Result<PprofLabelArg, UsageError> {
    if !value.split_once('=').is_some_and(|(key, value)| {
        !key.is_empty() && !value.is_empty() && key.len().saturating_add(value.len()) <= 4096
    }) {
        return usage(format!(
            "--{name} takes a nonempty KEY=VALUE pair (at most 4096 bytes)"
        ));
    }
    Ok(PprofLabelArg(Box::new(PprofLabelArgData {
        pair: value,
        number: None,
    })))
}

fn parse_pprof_num_label(name: &str, value: String) -> Result<PprofLabelArg, UsageError> {
    let parsed = value.split_once('=').and_then(|(key, number)| {
        if key.is_empty() || key.len().saturating_add(number.len()) > 4096 {
            return None;
        }
        let digits = number.strip_prefix(['-', '+']).unwrap_or(number);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        number.parse::<i64>().ok()
    });
    match parsed {
        Some(n) => Ok(PprofLabelArg(Box::new(PprofLabelArgData {
            pair: value,
            number: Some(n),
        }))),
        None => usage(format!(
            "--{name} takes a nonempty KEY=INTEGER pair with a signed 64-bit decimal (at most 4096 bytes)"
        )),
    }
}

fn parse_group(value: &str) -> Result<Option<GroupBy>, UsageError> {
    Ok(match value {
        "function" => None,
        "module" => Some(GroupBy::Module),
        "file" => Some(GroupBy::File),
        "line" => Some(GroupBy::Line),
        "observed-line" => Some(GroupBy::ObservedLine),
        "origin" => Some(GroupBy::Origin),
        "inline" => Some(GroupBy::Inline),
        _ => {
            return usage(format!(
                "--by takes function, module, file, line, observed-line, origin or inline: {value}"
            ));
        }
    })
}

fn parse_alias(text: &str) -> Result<(String, String), UsageError> {
    match text.split_once('=') {
        Some((old, new)) if !old.is_empty() && !new.is_empty() => Ok((old.into(), new.into())),
        _ => usage(format!("--alias takes OLD=NEW: {text}")),
    }
}

fn parse_count(option: &str, text: &str, least: usize) -> Result<usize, UsageError> {
    match text.parse() {
        Ok(n) if n >= least => Ok(n),
        _ => usage(format!(
            "--{option} takes a whole number from {least}: {text}"
        )),
    }
}

/// Take one of the options that choose occurrences, of AFTER or BEFORE.
fn set_choice(choice: &mut Choice, opt: Opt, name: &str, value: String) -> Result<(), UsageError> {
    match opt {
        Opt::Longer | Opt::BeforeLonger => {
            choice.longer = Some(parse_time(&value).ok_or_else(|| {
                UsageError(format!(
                    "--{name} takes a time with unit ns, us, ms or s, such as 4ms: {value}"
                ))
            })?);
        }
        Opt::Slowest | Opt::BeforeSlowest => {
            choice.slowest = Some(parse_count(name, &value, 1)?);
        }
        Opt::Nth | Opt::BeforeNth => {
            choice.numbers = Some(parse_numbers(&value).ok_or_else(|| {
                UsageError(format!(
                    "--{name} takes numbers from 1 joined by commas: {value}"
                ))
            })?);
        }
        _ => choice.label = Some(value),
    }
    Ok(())
}

/// runs are numbered from 1.
fn parse_run(option: &str, text: &str) -> Result<u32, UsageError> {
    match text.parse() {
        Ok(n) if n >= 1 => Ok(n),
        _ => usage(format!("--{option} takes a run number from 1: {text}")),
    }
}

/// `--nth`: numbers from 1 joined by commas.
fn parse_numbers(text: &str) -> Option<Vec<usize>> {
    text.split(',')
        .map(|number| number.parse::<usize>().ok().filter(|&n| n != 0))
        .collect()
}

fn parse_go_task(text: &str) -> Result<u64, UsageError> {
    if !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && let Ok(id) = text.parse::<u64>()
    {
        return Ok(id);
    }
    usage("--go-task takes an unsigned decimal task ID from 0 to 18446744073709551615")
}

/// The text is looked for anywhere in a name; empty text would match all.
fn needle(name: &str, value: String) -> Result<Option<String>, UsageError> {
    if value.is_empty() {
        usage(format!("--{name} needs text to look for"))
    } else {
        Ok(Some(value))
    }
}

/// `--skip`: a part of the name of a module or, after the prefix, of a
/// function.
fn parse_skip(name: &str, value: String) -> Result<Skip, UsageError> {
    let skip = match value.strip_prefix("function:") {
        Some(text) => Skip::Function(text.into()),
        None => Skip::Module(value),
    };
    match &skip {
        Skip::Function(text) | Skip::Module(text) if text.is_empty() => {
            usage(format!("--{name} needs text to look for"))
        }
        _ => Ok(skip),
    }
}

impl Args {
    fn set_pprof_label(&mut self, opt: Opt, value: String) -> Result<(), UsageError> {
        let name = opt.name();
        let before = matches!(
            opt,
            Opt::BeforePprofKeepLabel | Opt::BeforePprofKeepNumLabel
        );
        let slot = if before {
            &mut self.before_pprof_keep_label
        } else {
            &mut self.pprof_keep_label
        };
        if slot.is_some() {
            return usage(
                "pprof string and numeric label predicates are mutually exclusive on each side",
            );
        }
        *slot = Some(
            if matches!(opt, Opt::PprofKeepNumLabel | Opt::BeforePprofKeepNumLabel) {
                parse_pprof_num_label(name, value)?
            } else {
                parse_pprof_label(name, value)?
            },
        );
        Ok(())
    }

    fn set_numeric_inventory(&mut self, opt: Opt, value: String) -> Result<(), UsageError> {
        let limit = if opt == Opt::LabelKey {
            4096
        } else {
            evp_import::Limits::default().label_bytes
        };
        if value.is_empty() || value.len() > limit {
            return usage(format!(
                "--{} needs nonempty text (at most {limit} bytes)",
                opt.name()
            ));
        }
        let args = self.numeric_labels.get_or_insert_with(Box::default);
        if opt == Opt::LabelKey {
            args.key = value;
        } else {
            args.sample_type = Some(value);
        }
        Ok(())
    }

    /// Take the value of one option. `Opt::Json` and `Opt::Each` have
    /// none.
    fn set(&mut self, opt: Opt, value: String) -> Result<(), UsageError> {
        let name = opt.name();
        match opt {
            Opt::Json => self.json = true,
            Opt::Each => self.each = true,
            Opt::Format => {
                self.format = Some(Format::from_name(&value).ok_or_else(|| {
                    UsageError(format!(
                        "no format is named {value}. ev-profiler formats lists the names"
                    ))
                })?);
            }
            Opt::PprofKeepLabel
            | Opt::PprofKeepNumLabel
            | Opt::BeforePprofKeepLabel
            | Opt::BeforePprofKeepNumLabel => self.set_pprof_label(opt, value)?,
            Opt::LabelKey | Opt::SampleType => self.set_numeric_inventory(opt, value)?,
            Opt::Run => self.run = Some(parse_run(name, &value)?),
            Opt::BeforeRun => self.before_run = Some(parse_run(name, &value)?),
            Opt::HitchesRun => self.hitches_run = Some(parse_run(name, &value)?),
            Opt::Track => self.track = parse_tracks(opt.name(), &value)?,
            Opt::BeforeTrack => self.before_track = Some(parse_tracks(opt.name(), &value)?),
            Opt::Range => self.range = Some(parse_range(opt.name(), &value)?),
            Opt::BeforeRange => self.before_range = Some(parse_range(opt.name(), &value)?),
            Opt::GoTask => self.go_task = Some(parse_go_task(&value)?),
            Opt::During => self.during = Some(value),
            Opt::Longer | Opt::Slowest | Opt::Nth | Opt::Labelled => {
                set_choice(&mut self.choice, opt, name, value)?;
            }
            Opt::BeforeLonger | Opt::BeforeSlowest | Opt::BeforeNth | Opt::BeforeLabelled => {
                let choice = self.before_choice.get_or_insert_default();
                set_choice(choice, opt, name, value)?;
            }
            Opt::Spans => self.spans = Some(value.into()),
            Opt::Anchor => {
                let anchor = value.split_once('=').and_then(|(there, here)| {
                    Some(Anchor {
                        there_ns: parse_instant(there)?,
                        here_ns: parse_instant(here)?,
                    })
                });
                self.anchor = Some(anchor.ok_or_else(|| {
                    UsageError(format!(
                        "--anchor takes THERE=HERE, two times with units ns, us, ms or s, \
                         such as 94977036182750ns=702.864ms: {value}"
                    ))
                })?);
            }
            Opt::Focus => self.focus = needle(name, value)?,
            Opt::Ignore => self.ignore = needle(name, value)?,
            Opt::Skip => self.skip.push(parse_skip(name, value)?),
            Opt::Function => self.function = needle(name, value)?,
            Opt::Limit => self.limit = Some(parse_count(name, &value, 0)?),
            Opt::Depth => self.depth = Some(parse_count(name, &value, 1)?),
            Opt::Min => {
                let number = value.strip_suffix('%').unwrap_or(&value);
                let millionths = parse_decimal(number, 4).filter(|&m| m <= 1_000_000);
                let millionths = millionths.and_then(|m| u32::try_from(m).ok());
                self.min = Some(millionths.ok_or_else(|| {
                    UsageError(format!(
                        "--min takes a percentage from 0 to 100 with at most 4 decimals: {value}"
                    ))
                })?);
            }
            Opt::Sort => self.set_sort(&value)?,
            Opt::Cost => {
                self.diff_cost = match value.as_str() {
                    "own" => DiffCost::Own,
                    "total" => DiffCost::Total,
                    _ => return usage(format!("--cost takes own or total: {value}")),
                };
            }
            Opt::By => self.by = parse_group(&value)?,
            Opt::Alias => {
                let (old, new) = parse_alias(&value)?;
                if self.aliases.iter().any(|(seen, _)| *seen == old) {
                    return usage(format!("--alias names {old} twice"));
                }
                self.aliases.push((old, new));
            }
        }
        Ok(())
    }

    /// `top` sorts functions, and a comparison sorts changes.
    fn set_sort(&mut self, value: &str) -> Result<(), UsageError> {
        let command = self.command;
        match (command, value) {
            (Command::Top, "own") => self.sort = Sort::Own,
            (Command::Top, "total") => self.sort = Sort::Total,
            (Command::Top, "name") => self.sort = Sort::Name,
            (Command::Top, _) => return usage(format!("top sorts by own, total or name: {value}")),
            (_, "share") => self.diff_sort = DiffSort::Share,
            (_, "weight") => self.diff_sort = DiffSort::Weight,
            (_, _) => {
                return usage(format!(
                    "{} sorts by share or weight: {value}",
                    command.name()
                ));
            }
        }
        Ok(())
    }

    fn validate_pprof_scope(&self) -> Result<(), UsageError> {
        if let Some(before) = &self.before_pprof_keep_label
            && self.pprof_keep_label.is_none()
        {
            return usage(format!(
                "--{} needs --{} for AFTER (or the other label type)",
                before.option(true).name(),
                before.option(false).name()
            ));
        }
        if let Some(label) = &self.pprof_keep_label {
            let name = label.option(false).name();
            if self.format.is_some_and(|format| format != Format::Pprof) {
                return usage(format!("--{name} requires pprof input"));
            }
            if self.hitches_run.is_some() || self.run.is_some() || self.before_run.is_some() {
                return usage(format!("--{name} cannot select trace bundle runs"));
            }
        }
        Ok(())
    }

    /// What `--by` cannot be combined with.
    fn validate_grouping(&self) -> Result<(), UsageError> {
        let command = self.command;
        if command != Command::Top {
            match self.by {
                Some(GroupBy::Line) => {
                    return usage(evp_query::DiffError::LineGrouping.to_string());
                }
                Some(GroupBy::Inline) => {
                    return usage(evp_query::DiffError::InlineGrouping.to_string());
                }
                Some(GroupBy::ObservedLine) if self.diff_cost != DiffCost::Own => {
                    return usage(evp_query::DiffError::ObservedLineCost.to_string());
                }
                _ => {}
            }
        }
        if command == Command::Top && self.by.is_some() && self.function.is_some() {
            return usage("--function lists functions: it cannot be used with --by");
        }
        if !self.aliases.is_empty() {
            match self.by {
                Some(GroupBy::File) => return usage(evp_query::DiffError::FileAlias.to_string()),
                Some(GroupBy::Origin) => {
                    return usage(evp_query::DiffError::OriginAlias.to_string());
                }
                Some(GroupBy::ObservedLine) => {
                    return usage(evp_query::DiffError::ObservedLineAlias.to_string());
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// What can be said only when every argument was read: how many
    /// files the command takes, that at most one of them is standard
    /// input, and the options that depend on the files or on each
    /// other. `given` are the options in the order they were written.
    fn validate(&self, given: &[Opt]) -> Result<(), UsageError> {
        let command = self.command;
        let (least, most) = command.files();
        if !(least..=most).contains(&self.files.len()) {
            return usage(match (command, self.files.len()) {
                (Command::Diff, _) => "diff takes two files: BEFORE AFTER".to_owned(),
                (Command::Report, _) => "report takes one file, or two: BEFORE AFTER".to_owned(),
                (Command::Formats, _) => "formats takes no file".to_owned(),
                (Command::Help, _) => "help takes at most a command name".to_owned(),
                (_, 0) => format!("{} needs a file", command.name()),
                // the other argument is most often a function to look for.
                (Command::Top | Command::Callers, _) => format!(
                    "{} takes one file; --function TEXT names a function",
                    command.name()
                ),
                (_, _) => format!("{} takes one file", command.name()),
            });
        }
        if command == Command::PprofNumLabels {
            if self
                .numeric_labels
                .as_ref()
                .is_none_or(|args| args.key.is_empty())
            {
                return usage("pprof-num-labels requires --label-key KEY");
            }
            return Ok(());
        }
        self.validate_pprof_scope()?;
        self.validate_grouping()?;
        // the file of the spans is a file too.
        let stdin = |file: &&PathBuf| file.as_os_str() == "-";
        if self.files.iter().chain(&self.spans).filter(stdin).count() > 1 {
            return usage("only one file can be standard input");
        }
        // without a span, `spans` lists the names of the whole
        // recording, and an option that selects would do nothing.
        if command == Command::Spans && self.during.is_none() {
            let selects = |opt: &&Opt| {
                matches!(
                    opt,
                    Opt::Track | Opt::Range | Opt::Focus | Opt::Ignore | Opt::Skip
                )
            };
            if let Some(opt) = given.iter().find(selects) {
                return usage(format!(
                    "spans lists the names of every span: --{} needs --during NAME",
                    opt.name()
                ));
            }
        }
        // an option for the other kind of report is not taken.
        if command == Command::Report {
            let files = self.files.len();
            let other = |opt: &&Opt| opt.files_of_report().is_some_and(|needs| needs != files);
            if let Some(opt) = given.iter().find(other) {
                let files = if files == 1 { "one file" } else { "two files" };
                return usage(format!(
                    "report with {files} does not take --{}",
                    opt.name()
                ));
            }
        }
        // a choice is a choice among the occurrences of a span.
        if self.during.is_none() && !self.choice.is_all() {
            return usage("--longer, --slowest, --nth and --labelled need --during NAME");
        }
        let of_spans = |opt: &&Opt| {
            matches!(
                opt,
                Opt::BeforeLonger
                    | Opt::BeforeSlowest
                    | Opt::BeforeNth
                    | Opt::BeforeLabelled
                    | Opt::Each
            )
        };
        if self.during.is_none()
            && let Some(opt) = given.iter().find(of_spans)
        {
            return usage(format!("--{} needs --during NAME", opt.name()));
        }
        if self.hitches_run.is_some() && self.spans.is_none() {
            if !matches!(command, Command::Summary | Command::Spans) {
                return usage("--hitches-run needs --spans FILE, or summary/spans FILE");
            }
            if self.run.is_some() || self.format.is_some() {
                return usage("standalone --hitches-run replaces --run and --format");
            }
        }
        // two clocks are never taken for one without being told.
        match (&self.spans, self.anchor) {
            (Some(_), None) => usage(
                "--spans needs --anchor THERE=HERE: one instant on the clock of the spans \
                 and on the clock of FILE",
            ),
            (None, Some(_)) => usage("--anchor needs --spans FILE"),
            (Some(_), Some(_)) if self.during.is_none() => usage("--spans needs --during NAME"),
            _ => Ok(()),
        }
    }
}

/// help and the version are asked for wherever they stand,
/// before `--`.
fn help_or_version(args: &[OsString]) -> Option<Parsed> {
    args.iter()
        .take_while(|arg| *arg != "--")
        .find_map(|arg| match arg.to_str() {
            Some("-h" | "--help") => Some(Parsed::Help),
            Some("--version") => Some(Parsed::Version),
            _ => None,
        })
}

const RECORD: &str = "expected record DIR [--time-limit TIME] [--template NAME] [--instrument NAME] -- PROGRAM [ARG...] \
     or record DIR [--time-limit TIME] [--template NAME] [--instrument NAME] [--device ID] --attach PID";

// Preserve literal Unix bytes even in inline recorder options.
fn record_option(arg: &OsStr) -> Option<(&str, Option<&OsStr>)> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        for (name, prefix) in [
            ("template", b"--template=".as_slice()),
            ("instrument", b"--instrument=".as_slice()),
            ("device", b"--device=".as_slice()),
        ] {
            if let Some(value) = arg.as_bytes().strip_prefix(prefix) {
                return Some((name, Some(OsStr::from_bytes(value))));
            }
        }
    }
    let option = arg.to_str()?.strip_prefix("--")?;
    Some(match option.split_once('=') {
        Some((name, value)) => (name, Some(OsStr::new(value))),
        None => (option, None),
    })
}

/// Read what follows `record`: the directory, the options of the
/// recording and, after `--`, the program and its arguments. Nothing
/// after the separator is an option of this tool.
fn parse_record(args: &[OsString]) -> Result<Parsed, UsageError> {
    let (ours, command) = match args.iter().position(|arg| arg == "--") {
        Some(at) => (&args[..at], Some(&args[at + 1..])),
        None => (args, None),
    };
    let (mut dir, mut attach, mut time_limit) = (None, None, None);
    let (mut template, mut instrument, mut device) = (None, None, None);
    let mut ours = ours.iter();
    while let Some(arg) = ours.next() {
        let Some((name, value)) = record_option(arg) else {
            // the one argument that is not an option is the directory.
            if arg.is_empty() || arg.as_encoded_bytes().starts_with(b"-") || dir.is_some() {
                return usage(RECORD);
            }
            dir = Some(PathBuf::from(arg));
            continue;
        };
        let literal = match name {
            "template" => Some((&mut template, "template name or path")),
            "instrument" => Some((&mut instrument, "instrument name")),
            "device" => Some((&mut device, "device name or UDID")),
            "time-limit" | "attach" => None,
            _ => return usage(format!("record does not take --{name}. {RECORD}")),
        };
        let value = match value {
            Some(value) => value,
            None => ours
                .next()
                .map(OsString::as_os_str)
                .ok_or_else(|| UsageError(format!("--{name} needs a value")))?,
        };
        if let Some((slot, description)) = literal {
            if !cfg!(target_os = "macos") {
                return usage(format!("record --{name} is supported only on macOS"));
            }
            if slot.is_some() {
                return usage(format!("record takes --{name} only once"));
            }
            if value.is_empty()
                || value.as_encoded_bytes().starts_with(b"-")
                || value.to_str().is_some_and(|s| s.trim().is_empty())
            {
                return usage(format!("--{name} needs an xctrace {description}"));
            }
            *slot = Some(value.to_owned());
            continue;
        }
        let value = value
            .to_str()
            .ok_or_else(|| UsageError(format!("--{name} needs a value")))?;
        if name == "attach" {
            let pid = value.parse::<u32>().ok().filter(|&pid| pid > 0);
            attach = Some(pid.ok_or_else(|| {
                UsageError(format!("--attach takes the id of a process, not {value}"))
            })?);
        } else {
            let limit = parse_time(value).filter(|&ns| ns > 0);
            time_limit = Some(Duration::from_nanos(limit.ok_or_else(|| {
                UsageError(format!(
                    "--time-limit takes a time above zero, such as 5s or 250ms, not {value}"
                ))
            })?));
        }
    }
    let target = match (attach, command) {
        (Some(pid), None) => RecordTarget::Attach { pid, device },
        (None, _) if device.is_some() => return usage("record --device requires --attach PID"),
        (None, Some([program, args @ ..])) if !program.is_empty() => RecordTarget::Launch {
            program: program.clone(),
            args: args.to_vec(),
        },
        (Some(_), Some(_)) => {
            return usage("record takes --attach PID or -- PROGRAM, not both");
        }
        _ => return usage(RECORD),
    };
    match dir {
        Some(dir) => Ok(Parsed::Record {
            dir,
            target,
            time_limit,
            template,
            instrument,
        }),
        None => usage(RECORD),
    }
}

/// Read `COMMAND [OPTIONS] [FILE...]`, with the options before,
/// between or after the files. `args` are the arguments after the
/// program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Parsed, UsageError> {
    let args: Vec<OsString> = args.into_iter().collect();
    if let Some(parsed) = help_or_version(&args) {
        return Ok(parsed);
    }
    if args.first().is_some_and(|s| s == "record") {
        return parse_record(&args[1..]);
    }
    // a first argument that is no command name is the file of
    // `summary`.
    let named = args
        .first()
        .and_then(|first| Command::ALL.into_iter().find(|c| first == c.name()));
    let command = named.unwrap_or(Command::Summary);
    let mut out = Args::new(command);
    let mut given = Vec::<Opt>::new();
    let mut rest = args.into_iter().skip(usize::from(named.is_some()));
    // until `--`.
    let mut options = true;
    while let Some(arg) = rest.next() {
        let option = arg
            .to_str()
            .filter(|_| options)
            .and_then(|arg| arg.strip_prefix("--"));
        let Some(option) = option else {
            // a lone `-` is standard input, not an option.
            let dashed = |arg: &str| arg.len() > 1 && arg.starts_with('-');
            if options && arg.to_str().is_some_and(dashed) {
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
        let Some(opt) = Opt::named(name) else {
            return usage(format!("unknown option --{name}"));
        };
        if !opt.goes_with(command) {
            return usage(format!("{} does not take --{name}", command.name()));
        }
        if !matches!(opt, Opt::Alias | Opt::Skip) && given.contains(&opt) {
            return usage(format!("--{name} is given twice"));
        }
        given.push(opt);
        let value = match (opt, inline) {
            (Opt::Json | Opt::Each, Some(_)) => return usage(format!("--{name} takes no value")),
            (Opt::Json | Opt::Each, None) => String::new(),
            (_, Some(value)) => value,
            (_, None) => rest
                .next()
                .ok_or_else(|| UsageError(format!("--{name} needs a value")))?
                .into_string()
                .map_err(|_| UsageError(format!("--{name} takes text in UTF-8")))?,
        };
        out.set(opt, value)?;
    }
    // without a command there is one file. two are a command that was
    // mistyped or that does not come first.
    if named.is_none() && out.files.len() > 1 {
        let is_command = |file: &PathBuf| {
            Command::ALL
                .into_iter()
                .find(|c| file.as_os_str() == c.name())
        };
        return usage(match out.files.iter().find_map(is_command) {
            Some(command) => format!(
                "the command comes first: ev-profiler {} ...",
                command.name()
            ),
            None => format!(
                "{} is not a command, and without a command there is one file",
                out.files[0].display()
            ),
        });
    }
    out.validate(&given)?;
    // a mean is a weight, and its change is what was asked for.
    if out.each && !given.contains(&Opt::Sort) {
        out.diff_sort = DiffSort::Weight;
    }
    if command == Command::Help {
        // `help top` is the help. `help tpo` is a slip.
        let known = |file: &PathBuf| {
            Command::ALL
                .into_iter()
                .any(|c| file.as_os_str() == c.name())
        };
        if let Some(unknown) = out.files.iter().find(|file| !known(file)) {
            return usage(format!("{} is not a command", unknown.display()));
        }
        return Ok(Parsed::Help);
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
            Err(UsageError(message)) => Err(message),
        }
    }

    #[test]
    fn recording_options_are_explicit_literal_platform_options() {
        let parsed = |words: &[&str]| parse(words.iter().copied().map(OsString::from));
        let result = parsed(&["record", "dir", "--time-limit", "5s", "--attach", "42"]).unwrap();
        assert_eq!(
            result,
            Parsed::Record {
                dir: "dir".into(),
                target: RecordTarget::Attach {
                    pid: 42,
                    device: None
                },
                time_limit: Some(Duration::from_secs(5)),
                template: None,
                instrument: None,
            }
        );
        for (flag, value) in [
            ("--template", "A Custom Template"),
            ("--instrument", "Time Profiler"),
            ("--device", "iPhone Simulator"),
        ] {
            let inline = format!("{flag}={value}");
            for words in [
                vec!["record", "dir", flag, value, "--attach", "42"],
                vec!["record", "dir", &inline, "--attach", "42"],
            ] {
                if cfg!(target_os = "macos") {
                    assert_eq!(
                        parsed(&words).unwrap(),
                        Parsed::Record {
                            dir: "dir".into(),
                            target: RecordTarget::Attach {
                                pid: 42,
                                device: (flag == "--device").then(|| value.into()),
                            },
                            time_limit: None,
                            template: (flag == "--template").then(|| value.into()),
                            instrument: (flag == "--instrument").then(|| value.into()),
                        }
                    );
                } else {
                    assert_eq!(
                        parsed(&words),
                        Err(UsageError(format!(
                            "record {flag} is supported only on macOS"
                        )))
                    );
                }
            }
        }
        if cfg!(target_os = "macos") {
            assert_eq!(
                parsed(&[
                    "record",
                    "dir",
                    "--template",
                    "./-name with spaces.tracetemplate",
                    "--instrument=Time Profiler",
                    "--time-limit",
                    "1200ms",
                    "--",
                    "./child",
                    "--instrument",
                    "target argument",
                    "--template",
                    "another argument",
                    "--device",
                    "child argument",
                ])
                .unwrap(),
                Parsed::Record {
                    dir: "dir".into(),
                    target: RecordTarget::Launch {
                        program: "./child".into(),
                        args: vec![
                            "--instrument".into(),
                            "target argument".into(),
                            "--template".into(),
                            "another argument".into(),
                            "--device".into(),
                            "child argument".into(),
                        ],
                    },
                    time_limit: Some(Duration::from_millis(1200)),
                    template: Some("./-name with spaces.tracetemplate".into()),
                    instrument: Some("Time Profiler".into()),
                }
            );
        }
    }

    #[test]
    fn recording_literal_options_reject_invalid_or_duplicate_values() {
        let parsed = |words: &[&str]| parse(words.iter().copied().map(OsString::from));
        assert!(parsed(&["record", "dir", "--device", "phone", "--", "app"]).is_err());
        for flag in ["--template", "--instrument", "--device"] {
            let blank = format!("{flag}=   ");
            let option_like = format!("{flag}=--all-processes");
            let duplicate = format!("{flag}=two");
            for words in [
                vec!["record", "dir", flag],
                vec!["record", "dir", flag, "", "--attach", "42"],
                vec!["record", "dir", &blank, "--attach", "42"],
                vec!["record", "dir", &option_like, "--attach", "42"],
                vec!["record", "dir", flag, "--all-processes", "--attach", "42"],
                vec!["record", "dir", flag, "one", &duplicate, "--attach", "42"],
            ] {
                assert!(parsed(&words).is_err(), "{words:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn explicit_recording_options_preserve_non_utf8_bytes_in_both_forms() {
        use std::os::unix::ffi::OsStringExt;
        let literal = OsString::from_vec(b"./name-\xff".to_vec());
        for name in ["template", "instrument", "device"] {
            let flag = format!("--{name}");
            let mut inline = format!("{flag}=").into_bytes();
            inline.extend_from_slice(literal.as_encoded_bytes());
            for option in [
                vec![flag.into(), literal.clone()],
                vec![OsString::from_vec(inline)],
            ] {
                let parsed = parse(
                    ["record", "dir"]
                        .map(OsString::from)
                        .into_iter()
                        .chain(option)
                        .chain(["--attach", "42"].map(OsString::from)),
                );
                if cfg!(target_os = "macos") {
                    let Parsed::Record {
                        template,
                        instrument,
                        target: RecordTarget::Attach { device, .. },
                        ..
                    } = parsed.unwrap()
                    else {
                        panic!("expected record")
                    };
                    assert_eq!(template.as_ref(), (name == "template").then_some(&literal));
                    assert_eq!(
                        instrument.as_ref(),
                        (name == "instrument").then_some(&literal)
                    );
                    assert_eq!(device.as_ref(), (name == "device").then_some(&literal));
                } else {
                    assert!(
                        matches!(parsed,Err(UsageError(ref message)) if message.contains("only on macOS"))
                    );
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_utf8_is_named_as_that() {
        use std::os::unix::ffi::OsStringExt;
        let args = ["top", "x", "--focus"].map(OsString::from);
        let bytes = OsString::from_vec(vec![0xff]);
        let Err(UsageError(message)) = parse(args.into_iter().chain([bytes])) else {
            panic!("bytes that are not text were taken");
        };
        assert_eq!(message, "--focus takes text in UTF-8");
        assert_eq!(run("help top"), Err("Help".to_owned()));
    }

    #[test]
    fn the_first_argument_names_the_command_or_is_the_file() {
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
    fn help_and_version_win_wherever_they_stand() {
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
    fn a_slip_is_answered_with_what_was_typed() {
        for (line, message) in [
            // a message names the option that was given.
            (
                "diff a b --before-track 0",
                "--before-track takes numbers from 1 joined by commas, all, or prefix:TEXT: 0",
            ),
            (
                "diff a b --before-range 5",
                "--before-range takes START..END with units ns, us, ms or s, such as \
                 1.5s..2s: 5",
            ),
            (
                "top x --range 2s..1s",
                "--range: START must be below END: 2s..1s",
            ),
            (
                "top x --range 1s..1s",
                "--range: START must be below END: 1s..1s",
            ),
            // a command that is mistyped, or that does not come first.
            (
                "tpo x",
                "tpo is not a command, and without a command there is one file",
            ),
            ("x top", "the command comes first: ev-profiler top ..."),
            ("help tpo", "tpo is not a command"),
        ] {
            assert_eq!(run(line), Err(message.to_owned()), "{line}");
        }
    }

    #[test]
    fn a_function_is_named_by_an_option() {
        for line in ["top x --function parse", "callers x --function parse"] {
            assert_eq!(run(line).unwrap().function.as_deref(), Some("parse"));
        }
        for (line, message) in [
            (
                "top a b",
                "top takes one file; --function TEXT names a function",
            ),
            (
                "callers a memcmp",
                "callers takes one file; --function TEXT names a function",
            ),
            ("tree a b", "tree takes one file"),
            ("tree x --function f", "tree does not take --function"),
            (
                "top x --function f --by module",
                "--function lists functions: it cannot be used with --by",
            ),
        ] {
            assert_eq!(run(line), Err(message.to_owned()), "{line}");
        }
    }

    #[test]
    fn a_choice_for_before_goes_with_a_comparison_of_a_span() {
        for (line, message) in [
            ("diff a b --each", "--each needs --during NAME"),
            ("top x --during p --each", "top does not take --each"),
            (
                "report x --during p --each",
                "report with one file does not take --each",
            ),
            ("diff a b --during p --each=2", "--each takes no value"),
            (
                "diff a b --before-slowest 3",
                "--before-slowest needs --during NAME",
            ),
            (
                "report a b --slowest 2 --before-labelled x",
                "--longer, --slowest, --nth and --labelled need --during NAME",
            ),
            (
                "top x --during p --before-nth 1",
                "top does not take --before-nth",
            ),
            (
                "report x --during p --before-longer 1",
                "report with one file does not take --before-longer",
            ),
            (
                "diff a b --during p --before-longer soon",
                "--before-longer takes a time with unit ns, us, ms or s, such as 4ms: soon",
            ),
            (
                "diff a b --during p --before-nth 0",
                "--before-nth takes numbers from 1 joined by commas: 0",
            ),
            (
                "diff a b --during p --before-slowest 0",
                "--before-slowest takes a whole number from 1: 0",
            ),
        ] {
            assert_eq!(run(line).map(drop), Err(message.to_owned()), "{line}");
        }
        let args = run(
            "diff a b --during p --slowest 2 --before-nth 2,1 --before-longer 0 \
             --before-labelled x --before-slowest 3",
        )
        .unwrap();
        let before = Choice {
            numbers: Some(vec![2, 1]),
            longer: Some(0),
            label: Some("x".into()),
            slowest: Some(3),
        };
        assert_eq!(args.before_choice, Some(before));
        assert_eq!(args.choice.slowest, Some(2));
    }

    #[test]
    fn options_stand_anywhere_in_either_spelling() {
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
                "report with two files does not take --spans",
            ),
            // and what compares is not taken by one file.
            (
                "report a --alias old=new",
                "report with one file does not take --alias",
            ),
            (
                "report a --before-track 2",
                "report with one file does not take --before-track",
            ),
            (
                "report --before-range 1s..2s a",
                "report with one file does not take --before-range",
            ),
            (
                "report a --before-run 2",
                "report with one file does not take --before-run",
            ),
            (
                "report a --sort weight",
                "report with one file does not take --sort",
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
                "--by takes function, module, file, line, observed-line, origin or inline: crate",
            ),
            ("tree x --by module", "tree does not take --by"),
            (
                "report x --by file",
                "report with one file does not take --by",
            ),
            (
                "diff a b --alias a=b --by file",
                "--alias cannot be used with --by file",
            ),
            ("top x --limit 1 --limit=2", "--limit is given twice"),
            ("top x --min 1", "top does not take --min"),
            ("folded x --json", "folded does not take --json"),
            ("summary x --sort own", "summary does not take --sort"),
            ("top x --alias a=b", "top does not take --alias"),
            ("top", "top needs a file"),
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
    fn pprof_label_args_preserve_the_original_string_and_bounds() {
        assert_eq!(
            std::mem::size_of::<Option<PprofLabelArg>>(),
            std::mem::size_of::<usize>()
        );
        let a = run(
            "diff a b --before-pprof-keep-label phase=pre=pare --pprof-keep-label phase=render",
        )
        .unwrap();
        let before = a.before_pprof_keep_label.unwrap();
        let after = a.pprof_keep_label.unwrap();
        assert_eq!(
            (before.predicate().key, before.predicate().value),
            ("phase", "pre=pare")
        );
        assert_eq!(
            (after.predicate().key, after.predicate().value),
            ("phase", "render")
        );
        for name in ["pprof-keep-label", "before-pprof-keep-label"] {
            let valid = format!("k={}", "v".repeat(4095));
            let address = valid.as_ptr();
            let parsed = parse_pprof_label(name, valid).unwrap();
            assert_eq!(parsed.0.pair.as_ptr(), address);
            assert_eq!(parsed.predicate().value.len(), 4095);
            let invalid = format!("k={}", "v".repeat(4096));
            assert!(parse_pprof_label(name, invalid).is_err());
        }
    }

    #[test]
    fn values_are_checked() {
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
        let args = run("top x --skip [kernel] --skip=function:mem --skip [kernel]").unwrap();
        let kernel = Skip::Module("[kernel]".into());
        assert_eq!(
            args.skip,
            [kernel.clone(), Skip::Function("mem".into()), kernel]
        );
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
        // own cost is compared unless total is asked for.
        assert_eq!(args.diff_cost, DiffCost::Own);
        assert_eq!(
            run("diff a b --cost total").unwrap().diff_cost,
            DiffCost::Total
        );
        assert_eq!(
            run("report a b --cost total").unwrap().diff_cost,
            DiffCost::Total
        );
        for line in [
            "top x --format nope",
            "top x --track 0",
            "top x --track 1,,2",
            "top x --track one",
            "top x --focus=",
            "top x --skip=",
            "top x --skip function:",
            "top x --limit -1",
            "top x --sort share",
            "diff a b --sort own",
            "diff a b --cost share",
            "top x --cost total",
            "report x --cost total",
            "tree x --depth 0",
            "tree x --min 100.1",
            "tree x --min 1.00001",
            "tree x --min -1",
            "tree x --min one",
            "tree x --min %",
            "tree x --min 1%%",
            "diff a b --alias =y",
            "diff a b --alias x",
            "diff a b --alias x=y --alias x=z",
        ] {
            assert!(run(line).is_err(), "{line}");
        }
        assert_eq!(
            (
                run("tree x --min 100").unwrap().min,
                run("tree x --min 0").unwrap().min,
                run("tree x --min 2.5%").unwrap().min
            ),
            (Some(1_000_000), Some(0), Some(25_000))
        );
    }

    #[test]
    fn a_range_has_units_and_open_ends() {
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
            let (start, end) = expected;
            assert_eq!(
                parse_range("range", text),
                Ok(AskedRange { start, end }),
                "{text}"
            );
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
            assert!(parse_range("range", bad).is_err(), "{bad}");
        }
    }
}
