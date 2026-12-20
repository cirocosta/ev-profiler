# ev-profiler

Open any profile and ask it precise questions. It reads what the
recorders you already use write, puts every format into one model, and
answers as text for a person, JSON for a program or an agent, and
Markdown for a pull request.

```mermaid
flowchart LR
    subgraph inputs["Recordings"]
        direction TB
        i1["Instruments .trace, xctrace XML"]
        i2["Go pprof"]
        i3["perf script, macOS sample, folded"]
        i4["Chrome trace, V8 .cpuprofile"]
        i5["Firefox Profiler, Samply, speedscope"]
    end
    model["One model<br/>tracks, samples,<br/>spans, marks"]
    pick["Selection<br/>--track --range<br/>--during<br/>--focus --ignore"]
    subgraph answers["Answers"]
        direction TB
        a1["top, tree, callers, stacks"]
        a2["spans"]
        a3["diff, report"]
    end
    out["text, --json, Markdown"]
    inputs --> model --> pick --> answers --> out
```

## What you can ask

| Question | Command |
| --- | --- |
| What was recorded, and what is hot? | `ev-profiler FILE` |
| Which functions cost the most? | `top FILE`, with `--by module`, `--by file`, `--sort total` |
| Where does the time go, from `main` down? | `tree FILE` |
| Who calls the hot functions? | `callers FILE`, with `--function TEXT` |
| Which whole stacks are the heaviest? | `stacks FILE` |
| What named things ran, how often, how long? | `spans FILE` |
| What ran during the slow frames only? | any command with `--during NAME --longer 4ms` |
| What changed between two runs? | `diff BEFORE AFTER` |
| The same, to paste into a pull request | `report FILE` or `report BEFORE AFTER` |
| The selection for another tool | `folded FILE`, or `--json` on any command |

```
$ ev-profiler tree cpu.pprof
cpu.pprof: pprof, 2 tracks, 47 functions

     #  kind       unit     samples  weight  name
     1  aggregate  samples      108     175  samples
  >  2  aggregate  time         108  1.75 s  cpu

Selection: track 2, all of it: 108 stacks, 1.75 s

Call tree (60 of 91 paths, down to 1% of the selection)
      total   total%        own  function
     1.75 s  100.00%          -  (all)
     1.71 s   97.71%          -    runtime.main  workload
     1.71 s   97.71%          -      main.main  workload
     1.01 s   57.71%   30.00 ms        main.hash  workload
  980.00 ms   56.00%          -          crypto/sha256.Sum256  workload
  770.00 ms   44.00%   50.00 ms            crypto/internal/fips140/sha256.(*Digest).Sum  workload
```

Every answer starts with what was read and what was selected, so a
number is never without its denominator. The outputs below are cut
short.

## What ran during the slow frames

A sampler takes one stack a millisecond, so one paint of a few
milliseconds says little and a hundred paints say a lot. When the
recording knows when each one ran, their samples are added up:

```
samples   . . . . . . . . . . . . . . . . . . . . . . . . . . . .
frame     [=========]   [===============]   [=========]   [======
paint          [====]        [==========]        [====]
                             ^^^^^^^^^^^^
--during paint --longer 4ms: only these windows are counted
```

```
$ ev-profiler spans run.trace
Spans by time (3 of 3)
  occurrences       time  shortest   longest  tracks  name
          120  390.34 ms   2.50 ms  10.01 ms       2  frame
          120  270.13 ms   1.50 ms   9.00 ms       2  paint
          120  120.13 ms   1.00 ms   1.01 ms       2  build

$ ev-profiler top run.trace --during paint --longer 4ms
Selection: track 1, 12 windows (108.01 ms): 108 samples, 108.00 ms
During: 12 of 120 occurrences of "paint" on track 2: at least 4.00 ms
Coverage: 12 of 12 windows hold samples; the samples weigh 99.99% of the windows' time

Functions by own cost (6 of 6)
        own    own%      total   total%  function
  100.00 ms  92.59%  108.00 ms  100.00%  spin  frames
    7.00 ms   6.48%    7.00 ms    6.48%  mach_absolute_time  libsystem_kernel.dylib
```

Choose the occurrences with `--longer 4ms`, `--slowest 20`,
`--nth 50,80` or `--labelled serial=412`, and list them one per row
(start, length, samples) with `spans FILE --during paint`.

Spans come from the recording itself: `os_signpost` intervals in an
Instruments trace (same clock, process and thread as the samples),
events in a Chrome trace, timed frames in a speedscope file. Spans in
another file are lined up with `--spans FILE --anchor THERE=HERE`, one
instant that both recorded. The `Coverage` line says how many windows
hold a sample and how many lie where nothing was recorded.

## What changed

```
$ ev-profiler diff mutex.pprof block.pprof
Change in own cost, by share (4 of 5 changed; 25 unchanged)
    before     after     change     share  function
  38.32 ms         -  -38.32 ms  -99.96pp  sync.(*Mutex).Unlock  workload  (gone)
         -  88.11 ms  +88.11 ms  +59.47pp  runtime.chanrecv1  workload  (new)
         -  38.25 ms  +38.25 ms  +25.82pp  sync.(*Mutex).Lock  workload  (new)
         -  21.79 ms  +21.79 ms  +14.71pp  sync.(*WaitGroup).Wait  workload  (new)
```

Each side takes its own selection (`--before-track`, `--before-range`,
`--before-run`). `--alias OLD=NEW` matches a module that was renamed.
`report` writes the comparison as Markdown, with names escaped.

## What it reads

| Format | Written by | Gives |
| --- | --- | --- |
| `instruments` | Instruments, `xctrace`: a `.trace` bundle (macOS with Xcode) or its XML export | samples per thread, signposts as spans and marks |
| `pprof` | Go, and anything that writes pprof | every sample type as a track: cpu, allocations, mutex, block |
| `perf-script` | Linux `perf script` | samples per thread |
| `sample` | macOS `sample` | call trees per thread |
| `folded` | FlameGraph tools, many others | stacks with weights |
| `chrome-trace` | Chrome, Node, ev-ui draw traces | spans per thread, CPU profile samples |
| `cpuprofile` | V8: `node --cpu-prof`, DevTools | samples |
| `firefox` | Firefox Profiler, Samply | samples per thread, markers |
| `speedscope` | speedscope | samples, or spans when the profile is timed |

The format is found from the content, gzip is read as it is, `-` is
standard input, and `--format NAME` overrides detection.

## For programs and agents

`--json` on any command gives the same answer with exact integers
(nanoseconds, bytes, counts) and raw names. Abridged:

```json
{
  "schema": 1,
  "command": "top",
  "recording": { "path": "cpu.pprof", "format": "pprof", "functions": 47, "tracks": [] },
  "selection": { "tracks": [2], "kind": "aggregate", "unit": "time", "samples": 108 },
  "functions": { "sort": "own", "rows": [
    { "name": "main.fib", "module": "workload", "own": 100000000, "total": 100000000 }
  ] }
}
```

Schema 1 only grows: members are added, never renamed or removed. The
exit status is 0 for an answer, 1 when a recording cannot be read or a
selection cannot be made, 2 for a usage error
([docs/spec/cli.md](docs/spec/cli.md)).

## Why the numbers can be trusted

- **Specified.** Each decoder and each answer is a list of numbered
  rules in [docs/spec](docs/spec). Tests are named after their rule.
- **Checked against real recordings.** Fixtures were written by the
  real tools (Instruments, Go, `sample`, Node) and each is compared
  with a count made by a script that shares no code with the decoder.
- **Bounded.** Input size, samples, call paths, functions and spans
  have limits. Malformed or truncated input is an error that names the
  place, never a panic. No unsafe code; the dependencies are `serde`,
  `flate2` and `rustc-demangle`.
- **Fast.** `make scale` gates it ([docs/scale.md](docs/scale.md)):

| What | Measured |
| --- | --- |
| Open 137 MiB of folded stacks | 0.2 s, about 600 MiB/s, 15 MiB of memory |
| Function table and call tree over 3.9 million samples | under 1 ms |
| Costs and flame graph of a narrow range of those samples | 0.09 ms |

## Status

| | |
| --- | --- |
| Done | The headless core: model, nine formats, selections, spans, comparison, text, JSON and Markdown. `.trace` bundles open directly. |
| Next | `record`, a front end over `xctrace` and `perf`. A frame recording any ev-ui application can emit. |
| Then | A viewer on [ev-ui]: flame graph and timeline, with every pan, zoom and hover frame inside 8.3 ms as a hard gate. |

Goal, decisions and milestones: the [charter](docs/charter.md).

## Build

```sh
cargo install --path crates/ev-profiler   # the ev-profiler binary
make check                                # format, lints, rustdoc, tests
make scale                                # large recordings against their budgets
```

| Crate | Holds |
| --- | --- |
| `ev-profile` | the model, selections, costs, flame layout, and the answers that are printed |
| `ev-profile-import` | one decoder per format, detection, gzip |
| `ev-profile-record` | the system recorders as bounded subprocesses: `xctrace` today |
| `ev-profiler` | the command line |

[ev-ui]: https://github.com/cirocosta/ev-ui
