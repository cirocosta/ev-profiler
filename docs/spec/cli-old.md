# The old command line: an inventory

This file records what the old `profiler` binary could do from the command
line, which values each option accepted, which combinations it refused, and
which rules protected the user. The charter says the command line will be
redesigned. Flag names and spellings here are a record, not a requirement.
The tasks, the refusals and the safety rules are the part a redesign has to
account for.

Sources: `src/cli.rs`, `src/open.rs`, `src/main.rs` and their tests in the
old crate. Recorder details are in `record.md`. Frame log details are in
`frames-old.md`.

Terms used below:

| Term | Meaning |
| --- | --- |
| recording | Any input file: a stack profile in one of the imported formats, or a frame log. |
| stack profile | A recording with call stacks and one or more tracks. |
| frame log | The old profiler's own per-frame recording (JSON Lines, see `frames-old.md`). |
| track | A thread or event lane of a stack profile. Numbered from 1 in the order the summary lists them. |
| baseline | The earlier recording in a comparison, given with `--compare`. |
| macOS only | The check is made at build time. On other systems the feature is refused or replaced as stated. |

## 1. Tasks the old command line can perform

| Id | Task | Old invocation shape | Where |
| --- | --- | --- | --- |
| T1 | Print the help text. | `--help` or `-h` | all |
| T2 | Open the live inspector: a window that draws the profiler's own frame measurements. Optionally save the last frames on close. | no arguments, or `--live [--save FILE]` | macOS |
| T3 | Run the self benchmark: draw the frame view for N frames without a display, print statistics, optionally save a frame log, compare with a saved log, or take a screenshot. | `--benchmark [--frames N \| --stress] [--null \| --screenshot FILE.png] [--save FILE] [--compare BASE]` | CPU-only everywhere, GPU on macOS |
| T4 | Open a recording in the interactive viewer. | `FILE`, `load FILE` or `--open FILE` | macOS |
| T5 | Print a text summary of a recording without a window. | `FILE --summary` | all |
| T6 | Render one screenshot of the viewer for a recording. | `FILE --screenshot FILE.png` | macOS |
| T7 | Write a Markdown report (and screenshots on macOS) into a new directory. | `FILE --report DIR` | all |
| T8 | Compare two stack profiles in a report. | `FILE --compare BEFORE --report DIR [--track ..] [--baseline-track ..] [--image-alias OLD=NEW]` | all |
| T9 | Compare two frame logs: text deltas, a report with both runs, or a viewer with the baseline pinned. | `LOG --compare BASE [--summary \| --report DIR \| --screenshot FILE.png]` | all (window and screenshot on macOS) |
| T10 | Run the viewer benchmark: replay scripted interactions on a stack profile and measure input routing and frame callbacks. | `FILE --benchmark [--timeline] [--frames N] [--null] [--save FILE]` | CPU-only everywhere, GPU on macOS |
| T11 | Record a command with the system recorder, save the recording, then do T4, T5, T6, T7 or T8 on the result. | `record [--output FILE] [--duration SECONDS] [view options] [--] COMMAND [ARGS...]` | macOS, Linux |
| T12 | Narrow any stack profile task to one track, a combination of tracks, or a time range, and start in the time view. | `--track`, `--range-ms`, `--timeline` | all |

There is no task for attaching to a running process, for listing tracks
without also printing a hot-spot table, or for converting between formats.

## 2. Reading the arguments

**CLI-1** The arguments are the process arguments after the program name,
taken as native operating system strings. Nothing is converted to UTF-8
unless a rule below says so.

**CLI-2** The first argument alone decides the source when it is one of the
following. Otherwise no source is chosen yet and CLI-5 applies.

| First argument | Source |
| --- | --- |
| `record` | Record a command (section 3). |
| `load` | Open a file. The next argument is its path. |
| any argument that does not start with `-` | Open a file. The argument is its path. |

**CLI-3** `load` and `record` are recognized only as the first argument.
Example: `--live load two` fails with `unknown argument load`.

**CLI-4** A path argument, for the source or for any option that takes a
path, must be present, must not be empty and must not start with `--`.
Otherwise the error is `NAME needs a file path`, where NAME is `load`,
`open` (bare first argument) or the option name. A path that starts with a
single `-` is accepted as an option value. Example: `--open --summary`
fails with `--open needs a file path`.

**CLI-5** `--open FILE` selects a file source and `--live` selects the live
inspector. Either may appear anywhere among the options. Each is accepted
only while no source is chosen. A second source fails with
`choose --live or --open once`. Examples that fail: `--open a --open b`,
`--open a --live`, `one --open two`, `record --live x`, `record --open x`.

**CLI-6** `load FILE`, bare `FILE` and `--open FILE` are equivalent. Pinned
by a test: `load run.xml --track 3 --summary`, `run.xml --track 3 --summary`
and `--open run.xml --track 3 --summary` all produce the same request.

**CLI-7** A path keeps its native bytes. Pinned by a test: on Unix a first
argument with the bytes `my \xff.trace` (not valid UTF-8) opens that file.

**CLI-8** Outside record mode, options may come before or after the source.
Example: `--range-ms 0..1 --open trace --summary` is accepted.

**CLI-9** Every argument that is read as an option name must be valid
UTF-8. Otherwise the error is `expected a profiler option`.

**CLI-10** A positional argument after the source is not accepted. It fails
with `unknown argument X`. Example: `load one two`.

**CLI-11** Any unrecognized option fails with `unknown argument X`.
Examples: `--unknown`; `--output x` and `--duration 1` outside record mode.

**CLI-12** `--help` or `-h` ends parsing at once and selects T1. Arguments
before it are still validated in order, so an earlier error wins. Arguments
after it are never looked at.

**CLI-13** Every option is accepted at most once. A repeat fails with
`repeated OPTION`, except `--output` (`choose --output once`), `--duration`
(`choose --duration once`), `--frames` and `--stress`
(`repeated --frames or --stress`) and the sources (CLI-5).

## 3. Record mode and option ownership

**CLI-14** After a first argument `record`, arguments are read one at a
time under these rules, in this order of precedence, until the command
starts:

| Argument | Effect |
| --- | --- |
| `--output` | The next argument is the recording path (CLI-4 applies). |
| `--duration` | The next argument is a number of seconds (CLI-15). |
| `--` | The command starts with the next argument. The `--` itself is dropped. |
| any argument that does not start with `-` | The command starts with this argument. |
| anything else | A profiler option of section 4. Its value, if it takes one, is consumed with it. |

**CLI-15** `--duration` takes a decimal integer from 1 to 4294967295.
Anything else, including `0`, a missing value and non-UTF-8 bytes, fails
with `--duration needs a positive number of seconds`. A leading `+` is
accepted because the standard integer parser accepts it. That is
incidental, not designed.

**CLI-16** Once the command starts, every remaining argument belongs to
the target program. The profiler does not interpret, reorder, split, join
or expand any of them. Empty arguments, arguments with spaces, arguments
that look like profiler options, a second `--`, shell metacharacters and
non-UTF-8 bytes are all forwarded as they are.

Example pinned by a test. The argument list

```text
record --summary --duration 2 -- ./run --track 0 "a b" "" --help "a;b"
```

yields a 2 second limit, summary output, no track selection, and the
command `./run`, `--track`, `0`, `a b`, the empty string, `--help`, `a;b`.

Second example pinned by a test: `record echo --open --help --` is
accepted and the command is `echo`, `--open`, `--help`, `--`.

**CLI-17** A consequence of CLI-14: an option value never starts the
command. `record --report run x` reads `run` as the report directory and
`x` as the command.

**CLI-18** A consequence of CLI-14: a target whose name starts with `-`
must be introduced by `--`. Without it the name is read as a profiler
option.

**CLI-19** A recording needs a command whose first argument is not empty.
`record`, `record --` and `record --output file.trace` fail with
`record needs a command. Try profiler record ./my-program`.

**CLI-20** `--output` and `--duration` exist only in record mode and only
before the command.

## 4. Options

Summary. "Needs" names the context in which the option is accepted.

| Option | Value | Meaning | Needs |
| --- | --- | --- | --- |
| `--output` | path | Where `record` saves the recording. Must be new, with the platform's extension (`record.md`). Default: a new name in the current directory. | record |
| `--duration` | seconds | Recording time limit. macOS only; refused on Linux when recording starts. Does not limit the target's run time, according to the help text. | record |
| `--track` | track list | Select one track, or combine several, of the opened or recorded stack profile. | a stack profile |
| `--baseline-track` | track list | The same selection in the baseline. | `--compare` and `--report` |
| `--range-ms` | `START..END` | Half-open time window on the recording clock. | a timestamped track |
| `--timeline` | none | Start in the time view (stack chart) instead of the flame graph. | a timestamped track and a viewer, report, screenshot or viewer benchmark |
| `--summary` | none | Print text, open no window. | a recording |
| `--screenshot` | path | Write one PNG of the viewer. Must be a new path. | macOS, GPU |
| `--report` | path | Write a report into a new directory. | a recording |
| `--compare` | path | The baseline recording. | see CLI-41, CLI-44, CLI-47 |
| `--image-alias` | `OLD=NEW` | In a stack comparison, treat binary image OLD of the baseline as image NEW of the current recording, without merging any other modules. | `--compare` and `--report` |
| `--benchmark` | none | Measure instead of view: the self benchmark without a file, the viewer benchmark with a stack profile. | not with record |
| `--frames` | count | Number of measured frames. Default 1000. | a benchmark |
| `--stress` | none | The same as `--frames 81920`. | the self benchmark |
| `--null` | none | Use the CPU-only backend: no GPU, no presentation. | a benchmark |
| `--save` | path | Write the frame log of a benchmark or of the live inspector. Must be a new path. | a benchmark or `--live` |
| `--live` | none | Open the live inspector. | macOS |
| `--open` | path | Open a recording. | - |
| `--help`, `-h` | none | Print the help text. | - |

### 4.1 `--range-ms START..END`

**CLI-21** The value is split at the first `..`. Each side is a decimal
number of milliseconds: one or more ASCII digits, optionally followed by
`.` and one to six ASCII digits. No sign, no exponent, no spaces, no
empty whole part, no empty fraction.

**CLI-22** Each side converts to integer nanoseconds without floating
point: whole part times 1000000, plus the fraction padded on the right
with zeros to six digits. A value above 18446744073709.551615 (the
largest 64-bit nanosecond count) is refused.

**CLI-23** START must be strictly less than END.

**CLI-24** Any violation of CLI-21 to CLI-23, or a missing or non-UTF-8
value, fails with
`--range-ms needs increasing START..END in decimal milliseconds`.

Worked examples, all pinned by a test:

| Value | Result |
| --- | --- |
| `0..1` | 0 ns to 1000000 ns |
| `12.1..12.100001` | 12100000 ns to 12100001 ns: a window of one nanosecond |
| `18446744073709.551614..18446744073709.551615` | the last representable nanosecond |
| `0..0`, `2..1` | refused: not increasing |
| `..1`, `0..` | refused: empty side |
| `1...2` | refused: the second side is `.2`, with an empty whole part |
| `0..1.2.3` | refused: two decimal points |
| `0..1.0000001` | refused: seven fraction digits |
| `1e9..2e9` | refused: exponent |
| `-1..1` | refused: sign |
| `0..18446744073709.551616` | refused: overflow |

**CLI-25** The window is measured from the first timestamp across all
tracks of the recording (the clock origin), not from the first sample of
the selected track. END is exclusive.

**CLI-26** END is clipped to the end of the recording. If the clipped
window is empty the error is `--range-ms is outside the recording`.

**CLI-27** On a track without timestamps (folded stacks and other
aggregate tracks) the error is
`--range-ms requires timestamps. This track has only aggregate weights.`

**CLI-28** In a comparison with `--range-ms`, the same window is applied
to the baseline. If clipping gives a different window in the two
recordings the error is
`--range-ms clips to different windows in the two recordings`.

### 4.2 `--track LIST` and `--baseline-track LIST`

**CLI-29** LIST is one or more track numbers separated by commas, with no
spaces. Each number is a decimal integer starting at 1, as printed by the
summary.

**CLI-30** A single number may be 1 to 8192. When the value contains a
comma, each number may be 1 to 8191, because the combination takes one
more track slot. Violations fail with
`OPTION needs track numbers in 1..=MAX`, where MAX is 8192 or 8191. The
same message covers a missing value, an empty item and a non-number.

**CLI-31** A number may appear only once in a list. A repeat fails with
`OPTION repeats track N`. Numbers are compared by value, so `1,01` is a
repeat.

Examples pinned by a test. Accepted: `7,2,10`, `8192`, `4,7`. Refused:
`0,1`, `1,01`, `1,`, `,1`, `1,,2`, `2,x`, `1,18446744073709551616`,
`2,8193`, `8192,1`.

**CLI-32** These checks run when arguments are parsed, so a `record`
request with a bad list fails before anything is launched.

**CLI-33** After the recording is loaded, every number must name an
existing track. Otherwise the error is `OPTION must be in 1..=COUNT`.

**CLI-34** A list of two or more numbers adds one temporary track to the
loaded profile and selects it. The original track numbers do not change.
The temporary track is named `Combined tracks A,B,C` with the numbers as
given, followed by ` · EVENT` (U+00B7 between spaces) when the members
carry a Linux perf event. It holds the members' samples in list order on
the original clock, and its weight is the sum of the members' weights.

**CLI-35** Every member of a list must be a sampled track with at least
one sample, no markers and no per-thread CPU deltas. Otherwise:
`OPTION lists need sampled tracks without markers or CPU deltas (track N)`.

**CLI-36** All members must have the same weight unit and the same perf
event as the first. Otherwise:
`OPTION lists need the same weight unit and perf event`.

**CLI-37** Members must be given in time order and must not overlap: each
member's first sample is at or after the previous member's last sample
plus one tick. Otherwise:
`OPTION lists need disjoint sample times in chronological order (track N)`.

**CLI-38** The profiler never groups tracks by name. It uses exactly the
numbers given.

**CLI-39** Without `--track`, the selected track is the one with the most
samples, then the most markers, then the lowest number. When `--timeline`
or `--range-ms` is given, tracks without timestamps are not candidates.

**CLI-40** Without `--baseline-track`, the baseline track is chosen among
the baseline's tracks that are compatible with the selected track (same
track kind, same weight unit, same perf event). One candidate: it is used.
Several candidates: the one whose name equals the selected track's name is
used if exactly one has that name. Otherwise the error is
`multiple compatible tracks, select --baseline-track N`. No candidate:
`comparison needs the same track kind and weight unit, and the same event for perf`.

### 4.3 `--image-alias OLD=NEW`

**CLI-41** The value is split at the first `=`. OLD and NEW must each
contain a character other than white space, and NEW must not contain
another `=`. Otherwise the error is `--image-alias needs OLD=NEW`.
Example refused by a test: `=empty`. The check ignores surrounding white
space but the stored names keep it. That is an ambiguity in the old code.

### 4.4 Counts

**CLI-42** `--frames` takes a decimal integer from 1 to 131072. Anything
else fails with `--frames needs a count between 1 and 131072`. Pinned:
`0`, `131073` and `foo` are refused, `131072` is accepted.

**CLI-43** `--stress` sets the count to 81920. `--frames` and `--stress`
together fail (CLI-13).

## 5. Which task runs

The checks run after all arguments are read. The first failing check
gives the error. The order is: CLI-44, CLI-45; then, with a file or a
recording, CLI-19, CLI-57, CLI-58, CLI-59 (record only), CLI-53, CLI-56,
CLI-52, CLI-54, CLI-55; without one, CLI-46, CLI-47. The rules of
section 5.3 apply later, when the recording has been read.

**CLI-44** `--screenshot` is refused with `--screenshot requires Metal`
when `--null` is also given, and always on systems other than macOS. This
check comes first, before any file is read.

**CLI-45** `--baseline-track` or `--image-alias` without both `--compare`
and `--report` fails with
`--baseline-track and --image-alias need --compare with --report`.

### 5.1 Without a file or a recording

**CLI-46** `--timeline`, `--track`, `--range-ms`, `--summary` or
`--report` without a file or `record` fails with
`view options require a recording`. Examples: `--summary`, `--track 1`,
`--report out`, `--benchmark --timeline`, `--range-ms 0..1 --live`.

**CLI-47** `--live` accepts only `--save`. With `--benchmark`, `--null`,
`--frames`, `--stress`, `--screenshot` or `--compare` it fails with
`--live accepts only --save`.

**CLI-48** With no source, the live inspector (T2) runs when the system is
macOS and none of `--benchmark`, `--null`, `--frames`, `--stress`,
`--screenshot`, `--compare`, `--save` is given. This is what a bare
`profiler` does on macOS.

**CLI-49** With no source, in every other case the self benchmark (T3)
runs. Any one of `--null`, `--frames`, `--stress`, `--screenshot`,
`--compare` or `--save` implies it. `--benchmark` itself is optional. A
bare `profiler` on Linux runs 1000 CPU-only frames.

**CLI-50** On systems other than macOS every benchmark uses the CPU-only
backend whether or not `--null` is given.

**CLI-51** `--live` on a system other than macOS is accepted by the
parser and fails when it runs: `the live profiler requires macOS`.

### 5.2 With a file or a recording

**CLI-52** Exactly one output mode applies. More than one of `--summary`,
`--benchmark`, `--report`, `--screenshot` fails with
`choose one of --summary, --benchmark, --report or --screenshot`. With
none of them the mode is the interactive window.

**CLI-53** `--frames`, `--stress`, `--null` or `--save` without
`--benchmark` fails with `use --frames, --null and --save with --benchmark`.
Examples: `--open a --save b`, `--open a --frames 1`, `--open a --null`,
`record --save file x`.

**CLI-54** `--summary` with `--timeline` fails with
`--summary cannot show a stack chart`.

**CLI-55** `--benchmark` with `--compare` fails with
`explorer benchmarks cannot compare profiles`.

**CLI-56** With `--compare`, when either `--track` or `--baseline-track`
is a list of two or more, both options must be given. Otherwise:
`comparing track lists requires both --track and --baseline-track`. One
side may be a single track. Accepted:
`after --track 1 --compare before --baseline-track 2,3 --report out`.

**CLI-57** `record` with `--benchmark` fails with
`--benchmark needs an existing recording`.

**CLI-58** `record` with `--compare` and without `--report` fails with
`compare stack profiles with --report DIR --compare BEFORE`.

**CLI-59** `record --timeline` on a system other than macOS, without
`--report`, fails with `--timeline requires a viewer or report`.

### 5.3 After the recording is loaded

**CLI-60** The window mode on a system other than macOS prints the text
summary instead of opening a window. For a frame log it prints the frame
statistics only.

**CLI-61** For a stack profile, `--summary`, or the fallback of CLI-60,
with `--timeline` fails with `--timeline requires a viewer or benchmark`.

**CLI-62** For a stack profile, `--compare` in any mode other than
`--report` fails with
`compare stack profiles with --report DIR --compare BEFORE`.

**CLI-63** A stack profile cannot be compared with a frame log, in either
order. The error is `cannot compare a stack profile with a frame log`
(from the self benchmark's `--compare`:
`cannot compare a frame log with a stack profile`).

**CLI-64** For a frame log, `--timeline`, `--track`, `--range-ms` and
`--benchmark` fail with
`--timeline, --track, --range-ms and viewer benchmarks need a stack profile`.

**CLI-65** For a frame log, `--report` with `--baseline-track` or
`--image-alias` fails with
`--baseline-track and --image-alias need stack profiles`.

**CLI-66** `--timeline` on a track without timestamps fails with
`this profile contains weights without timestamps`.

**CLI-67** Frame log comparisons have their own preconditions: same
backend, same fixed size and display scale, and no viewer benchmark logs.
See `frames-old.md`.

### 5.4 What each mode does

| Mode | Stack profile | Frame log |
| --- | --- | --- |
| window | macOS: interactive viewer on the selected track and range, in the time view with `--timeline`. Elsewhere: CLI-60. | Prints the frame statistics, then on macOS opens the frame view in replay, with the baseline pinned when `--compare` is given. |
| `--summary` | Prints the track list and the hot-spot table of the selection. | Prints the frame statistics, with deltas when `--compare` is given. |
| `--screenshot` | macOS: one PNG of the viewer. | Prints the frame statistics, then one PNG of the frame view in replay. |
| `--report` | New directory with `README.md`; on macOS also `profile.png`, and `before.png` for a comparison. | Prints the frame statistics, then a new directory with `README.md`; on macOS also `profile.png`. |
| `--benchmark` | The viewer benchmark (T10). | Refused (CLI-64). |

**CLI-68** For a frame log the text statistics are printed in every mode,
before the mode's own output.

## 6. Safety rules

**CLI-69** No output path is ever overwritten. Every file or directory the
profiler creates (`--output`, `--save`, `--screenshot`, `--report`, the
default recording name) must not exist. An existing path is an error.

**CLI-70** For `--report` and `--screenshot` with a file or `record`, the
destination is checked before anything else happens: before the baseline
is read, before the input is read and before a recorder is launched. The
path is made absolute. Anything at that path, including a dangling
symbolic link, fails with `PATH already exists`. The parent directory must
exist and be a directory.

**CLI-71** The baseline is read completely before a recording starts, so
that the workload cannot create or replace it. A missing or unreadable
baseline fails before launch, and the error names the baseline path.

**CLI-72** `--baseline-track` is resolved against the baseline before a
recording starts (CLI-33 to CLI-37 with `--baseline-track` as OPTION).

**CLI-73** Before `record` launches anything with a baseline, the baseline
is checked for a track the recorder's output can be compared with, and
`--range-ms` is checked against the baseline's clock. The rules are in
`record.md`. Pinned by a test: with a folded-stacks baseline or a perf
baseline of another event, the request fails with the `same track kind`
message, the command is not run and the report directory is not created.

**CLI-74** Before `record` launches anything, the choice of thread in the
baseline is not forced. Several compatible baseline tracks are accepted at
this point, because the recorded thread's name can pick one later
(CLI-40).

**CLI-75** `record --output` must differ from the report directory or the
screenshot path. Equal paths fail with
`choose separate recording and report or screenshot paths`.

**CLI-76** The report directory is created only when the report is ready
to be written. A comparison that fails its checks leaves no directory.
Pinned by two tests.

**CLI-77** The report directory is created with permissions 0700 on Unix.
Creation fails if the directory exists, and nothing inside an existing
directory is touched.

**CLI-78** In a report, screenshots are written before `README.md`. If a
screenshot fails, `README.md` is not written, so a report never links to
an image that is missing. Pinned by a test, which also shows that the
empty directory is left behind.

**CLI-79** `README.md` and PNG files are created with "create new"
semantics and fail if the name exists.

**CLI-80** After a report is written, a line on the error stream reminds
the user to check for private data:
`Wrote PATH/README.md. Check symbols and screenshots for private information before sharing.`
The report body ends with
`Review labels, notes and screenshots for sensitive information before sharing.`
The report is never uploaded or sent anywhere.

**CLI-81** `--live --save FILE` reserves FILE as a new empty file before
the window opens, so a path that exists fails before any work is done.
The log is written once, when the window is closed or the application is
asked to quit.

**CLI-82** `--screenshot` is checked for GPU availability at parse time
(CLI-44), before a recording is read or made.

**CLI-83** Symbol names, file paths and thread names are printed to the
terminal with control characters replaced by spaces.

**CLI-84** Input files are limited to 256 MiB, before and after gzip
decompression. A larger input is refused.

## 7. Output streams and exit status

**CLI-85** Standard output carries: the help text; the text summary of a
stack profile; the frame statistics of a frame log or a benchmark.

**CLI-86** Standard error carries: `recording to PATH` before a recorder
starts; the report notice of CLI-80;
`could not save profiler recording: ERROR` when the live log cannot be
written; the final error message.

**CLI-87** During `record`, the recorder and the target program inherit
the profiler's standard input, output and error. Their output is mixed
with the profiler's own on both streams.

**CLI-88** On success the exit status is 0.

**CLI-89** On any error, parsing or run time, one line is written to
standard error in the form `Error: "MESSAGE"`, with the message quoted and
escaped as a Rust debug string, and the exit status is 1. The help text is
not printed on a usage error. There is no separate status for usage
errors.

**CLI-90** The target program's exit status is never passed on. A
recording whose recorder reported a failure exits with 1 even when a
usable recording was saved (`record.md`).

**CLI-91** `--help` prints the help text of the appendix to standard
output and exits with 0.

Ambiguity: on macOS the window host may end the process without returning
to the profiler's main function when the application quits. The exit
status in that case is whatever the host uses. The old code does not pin
it.

## Appendix: the help text

This is the complete text printed by `--help`. It is the only user
documentation of the option rules inside the binary.

```text
profiler record [--output FILE] [--duration SECONDS] [view options] [--] COMMAND [ARGS...]
profiler [load] FILE [view options]
profiler [load] FILE --benchmark [--timeline] [--frames N] [--null] [--save FILE]
profiler [--live [--save FILE]]
profiler --benchmark [--frames N | --stress] [--null | --screenshot FILE.png] [--save FILE] [--compare BASE]

record runs a program once, saves its profile and opens it. Put all profiler
options before COMMAND. Defaults to a new profile in the current directory.
macOS uses Xcode Time Profiler (.trace), Linux uses perf (.perf) and prints a summary.
--duration limits recording on macOS. It does not limit the program's runtime.

View options
  [--track N[,N...]] [--range-ms START..END] [--timeline]
  [--summary | --screenshot FILE.png | --report DIR] [--compare BEFORE]
  [--baseline-track N[,N...]] [--image-alias OLD=NEW]

With no arguments, open the live inspector on macOS or run the CPU benchmark elsewhere.
--live saves up to the last 16384 frames on close. Use new paths for all outputs.
--stress collects 81920 measured callbacks. --frames accepts 1 through 131072.
load, --open or a filename opens a recording on macOS. --summary prints it without a window.
--timeline opens the time view of a timestamped stack profile.
--track selects a thread or event lane by its 1-based number in the stack report.
List non-overlapping sample tracks in time order to combine their weights.
When comparing a list, specify both --track and --baseline-track.
--range-ms starts at the first timestamp across all tracks. END is exclusive.
Use decimal milliseconds with up to six fractional digits. The end clips to the recording.
Stack reports accept Instruments .trace or Time Profiler XML, macOS sample,
perf script, folded stacks, speedscope, Firefox or Samply processed JSON,
V8 .cpuprofile and Chrome Trace Event JSON, including gzip.
--report creates a local README.md and on macOS includes screenshots. Check for private data.
For stack comparisons use --report and compatible tracks. Use --baseline-track to disambiguate
the baseline. --image-alias pairs renamed binaries without merging other modules.
Frame comparisons require the same backend, size and scale. Screenshots require Metal.
With a stack file, --benchmark replays viewer interactions and measures input and frame callbacks.
```

## Weaknesses and open questions

Overloaded and confusing options:

1. `--compare` means three things. For stack profiles it needs `--report`
   and produces a diff. For frame logs it works in every mode. For the
   self benchmark it is a frame baseline. The error for the first case
   reads like a usage hint, not like a refusal.
2. `--benchmark` means two unrelated workloads depending on whether a file
   is present, and several flags imply it silently. `--save X` alone on
   macOS runs a 1000-frame GPU benchmark instead of opening the live
   inspector with a save path.
3. `--screenshot` is an output mode for a file, but an extra step after a
   benchmark.
4. `--timeline` is a view state that is also an error in text modes. The
   refusal comes at parse time for `record` and only after loading for a
   file.
5. The source is positional and keyword at once. A file named `record` or
   `load` cannot be opened by its bare name. `--open` exists only to get
   around that and to allow options first.
6. In record mode an option value never starts the command (CLI-17), and a
   mistyped option that takes a value silently consumes the program name.
   `record --report ./my-program` reports a missing command, not a missing
   directory.
7. `--help` after `record` is the profiler's before the command and the
   target's after it. There is no `record --help` text of its own.
8. Track numbers are positions in one file's summary. They are not stable
   across recordings of the same workload, and a combined track gets a
   number that exists only during one run.
9. `--range-ms` is relative to the first timestamp of any track, which the
   user can only learn from the summary. There is no way to give a range
   relative to the selected track, in seconds, or as start plus length.
10. `--image-alias` accepts one pair only, and keeps surrounding white
    space in the names (CLI-41).

Unsafe or surprising behavior:

11. The self benchmark checks its `--save`, `--compare` and `--screenshot`
    paths only after the whole run. An existing `--save` path or a missing
    baseline wastes the measurement. This contradicts the up-front rule
    that `open` and `record` follow (CLI-70, CLI-71).
12. A failed screenshot leaves an empty report directory (CLI-78), which
    then blocks a retry with the same name.
13. `--live --save` leaves an empty file behind when the window never
    produces a frame or the write fails.
14. All errors exit with 1 and print a debug-quoted string. A caller
    cannot tell a usage error from a failed recording, or a failed
    recording that left a usable file from one that left nothing.
15. Standard output mixes the target program's output, the recorder's
    messages and the profiler's summary during `record` (CLI-87). The
    summary cannot be parsed reliably by a caller.
16. The window fallback of CLI-60 means the same command prints text on
    Linux and opens a window on macOS.
17. The help text states that `--duration` does not limit the program's
    run time. The old code does not verify what `xctrace` does with the
    target at the limit.

Missing capabilities:

18. No JSON output of any result. The charter makes JSON the machine form.
19. No way to list tracks alone, to select a track by name, thread id or
    process id, or to select "all threads".
20. No attach to a running process, no sampling rate, no choice of event
    or template, no system-wide recording (see `record.md`).
21. No `--output` for text results. Reports go to a directory, summaries
    only to standard output.
22. No comparison output other than the Markdown report for stacks. A
    stack comparison cannot be printed as text.
23. No quiet or verbose switch, and no version flag.

Open questions for the redesign:

24. Which of the protections must stay as hard errors (never overwrite,
    read the baseline first) and which may get an explicit override.
25. Whether "window on macOS, text elsewhere" stays, or the command line
    names the output form explicitly on every platform.
26. Whether combined tracks stay a command line feature or move into the
    selection model shared by text, JSON and the viewer.
