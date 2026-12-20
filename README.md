# ev-profiler

A profiler for people who are deep into performance work. Record with the
system's recorder, open any common profile format, ask precise questions
from the command line, and explore the recording in a window.

The project is at its start: the headless core is being built. Read the
[charter](docs/charter.md) for the goal, the decisions behind it and the
milestones. Behavior specs live in [docs/spec](docs/spec).

## Use

```sh
cargo run -p ev-profiler -- cpu.pprof            # what was recorded, and the hottest functions
cargo run -p ev-profiler -- tree cpu.pprof       # the call tree, heaviest first
cargo run -p ev-profiler -- callers cpu.pprof    # who calls the hot functions
cargo run -p ev-profiler -- stacks cpu.pprof     # the heaviest call stacks
cargo run -p ev-profiler -- top run.trace --during paint --longer 4ms   # only while a span was open
cargo run -p ev-profiler -- diff before after    # what changed between two recordings
cargo run -p ev-profiler -- report before after  # the same as a Markdown document
cargo run -p ev-profiler -- help
```

Every command prints text for a person, or with `--json` exact integers
for a program. Both come from the same selection: `--track`, `--range`,
`--during`, `--focus`, `--ignore`. The rules are in
[docs/spec/cli.md](docs/spec/cli.md).

Formats that are read: Go pprof, folded stacks, macOS `sample`, Linux
`perf script`, speedscope, Chrome traces, V8 CPU profiles, Firefox
Profiler and Samply profiles, and Instruments traces: a `.trace`
bundle directly on a Mac with Xcode (`--run N` picks a run), or the
time-profile table that `xctrace export` writes. Gzip is read as is.
The format is found from the content; `--format` names it when that
fails. Each decoder is specified in [docs/spec](docs/spec) and checked
against a real recording where one could be made.

## What ran during the slow frames

A sampler takes one stack a millisecond, so one paint of a few
milliseconds holds a handful of samples and says little. A hundred
paints say a lot. When the recording knows when each one ran, their
samples can be added up:

```sh
ev-profiler spans run.trace                                # the spans: frame, paint, ...
ev-profiler spans run.trace --during paint --slowest 20    # one row per paint: when, how long, how many samples
ev-profiler top run.trace --during paint --longer 4ms      # functions over every paint of 4 ms or more
ev-profiler callers run.trace --during frame --labelled serial=412
```

```
Selection: track 1, 12 windows (108.01 ms): 108 samples, 108.00 ms
During: 12 of 120 occurrences of "paint" on track 2: at least 4.00 ms
Coverage: 12 of 12 windows hold samples; the samples weigh 99.99% of the windows' time
```

The spans come from the recording itself. On macOS they are signposts
(`os_signpost_interval_begin` and `_end` in the category
`PointsOfInterest`): Instruments stamps them with the clock, the
process and the thread of its samples, and a `.trace` bundle is read
with both. Chrome traces and speedscope files have spans of their own.
Spans in a file of their own, such as a draw trace, are lined up with
`--spans FILE --anchor THERE=HERE`: one instant that both recorded.
The `Coverage` line says how many of the windows hold a sample at all,
and how many lie where nothing was recorded. What an application emits
is in [docs/spec/import-instruments.md](docs/spec/import-instruments.md),
"Signposts".

## Work on it

```sh
make check   # format, lints, rustdoc and tests
```

| Crate | Holds |
| --- | --- |
| `ev-profile` | the model, selections, costs, and the answers that are printed |
| `ev-profile-import` | one decoder per format, detection, gzip |
| `ev-profile-record` | the system recorders as bounded subprocesses: `xctrace` today |
| `ev-profiler` | the command line |
