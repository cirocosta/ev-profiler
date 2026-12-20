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
cargo run -p ev-profiler -- diff before after    # what changed between two recordings
cargo run -p ev-profiler -- report before after  # the same as a Markdown document
cargo run -p ev-profiler -- help
```

Every command prints text for a person, or with `--json` exact integers
for a program. Both come from the same selection: `--track`, `--range`,
`--focus`, `--ignore`. The rules are in
[docs/spec/cli.md](docs/spec/cli.md).

Formats that are read: Go pprof, folded stacks, macOS `sample`, Linux
`perf script`, speedscope, Chrome traces, V8 CPU profiles, Firefox
Profiler and Samply profiles, and Instruments traces: a `.trace`
bundle directly on a Mac with Xcode (`--run N` picks a run), or the
time-profile table that `xctrace export` writes. Gzip is read as is.
The format is found from the content; `--format` names it when that
fails. Each decoder is specified in [docs/spec](docs/spec) and checked
against a real recording where one could be made.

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
