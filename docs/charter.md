# Charter

Decided on 2026-12-20. Change this file when a decision changes; do not
let the code drift from it.

## Goal

A general-purpose profiler for developers who are deep into performance
work. It records with the system's recorder, reads the common profile
formats, answers precise questions as text and JSON, and lets you explore
a recording in a window that never misses a refresh.

Applications built on [ev-ui] get one more thing: a frame recording that
says where each frame's time went and whether it reached the display.

## Where it comes from

The first profiler was an example inside the ev-ui repository
(`crates/ev-profiler`, about 18k lines). This repository is a rewrite of
it, not a move. The old source is a reference for behavior. No code is
copied from it. Each area gets a written behavior spec in `docs/spec/`
first, derived from the old code and its tests, and the implementation
follows the spec.

## Principles

1. **Say only what was measured.** A sample is a weight at an instant.
   It is never drawn or reported as an interval that lasted until the
   next sample. Missing data stays visibly missing.
2. **One selection, one answer.** The window, the text output and the
   JSON output compute from the same selection with the same code. Their
   numbers agree exactly.
3. **Integers on the axes.** Time and weight are integer ticks. Only
   differences become floating point, so precision does not depend on
   position in the recording.
4. **Bounded input.** Every decoder has explicit limits on bytes, depth,
   symbols and records. Hostile input produces an error, never a panic,
   a hang or unbounded memory.
5. **Idle costs nothing.** The window draws no frame without a reason.
6. **Minimal surface.** Fewer views and flags, each one sharp. A feature
   that does not help find or verify a performance problem stays out.

## Decisions

| Question | Decision |
| --- | --- |
| What it is | A general profiler. ev-ui applications are one workload among others. |
| Shape | A workspace of library crates and one thin binary. |
| Rewrite method | Spec first. Old tests carry over as behavior, old source as reference only. |
| Recording | A front end over `xctrace` (macOS) and `perf` (Linux). No sampler or symbolicator of our own. |
| Frame data | An app-agnostic frame recording any ev-ui application can emit. It replaces the old self-only frame log. |
| Readers | Agents and people equally. Text is the human form, JSON the stable machine form. |
| Viewer | ev-ui widgets for chrome, tables and text. Flame graph and timeline are custom-drawn components that other applications can embed. Gaps in ev-ui are fixed in ev-ui. |
| Inputs | Everything the old tool reads, plus Go pprof with all its sample types. |
| Command line | Redesigned. Every recording the old tool opens still opens. |
| Platforms | macOS in full. Linux for the headless core, the CLI and `perf`. |
| Frame budget | 120 Hz as a hard gate: every pan, zoom, scroll and hover frame inside 8.3 ms on the largest supported recording, with CPU p99 under 4 ms. |
| Scale | Targets set from measurement of real recordings, before the storage layout is fixed. |

## Crates

```mermaid
flowchart TD
    cli["evp-cli (the ev-profiler binary)"] --> query["evp-query"]
    cli --> import["evp-import"]
    cli --> record["evp-record"]
    cli -.-> view["evp-view (M4)"]
    cli -.-> frames["evp-frames (M3)"]
    query --> analysis["evp-analysis"]
    chart["evp-chart"] --> analysis
    analysis --> model["evp-model"]
    import --> model
    view -.-> chart
    view -.-> ui["ev-ui"]
    frames -.-> model
```

| Crate | Holds | Depends on |
| --- | --- | --- |
| `evp-model` | The recording in memory, its builder and limits. | Nothing. |
| `evp-analysis` | Selections, costs, callers, occurrences of spans. | `evp-model`. |
| `evp-chart` | Flame graph layout and the axis: what a viewer draws from. | `evp-model`, `evp-analysis`. |
| `evp-query` | The answers of the commands as values that text and JSON render, comparison. | `evp-model`, `evp-analysis`, `serde`. |
| `evp-import` | One decoder per format, format detection, gzip. | `evp-model` and the parsers each format needs. |
| `evp-record` | The system recorders as bounded subprocesses: `xctrace` (export of a `.trace` bundle today, recording next), then `perf`. It decodes nothing. | The standard library. |
| `evp-cli` | The binary `ev-profiler`: argument parsing and output. | All of the above. |
| `evp-frames` (M3) | The frame recording format: writer, reader, validation, presentation verdicts. | `evp-model`. No toolkit types, so any application can link it. |
| `evp-view` (M4) | Flame graph, timeline, tables as ev-ui components. | `evp-model`, `evp-analysis`, `evp-chart`, `ev-ui`. |

Why the workspace is cut this way, the rules between crates and what
the cut costs to build: [architecture.md](architecture.md).

The toolkit crates are pinned by git revision, all at the same revision,
as the other ev applications pin them.

## Quality gates

A milestone is done when its gates hold in `make check`, not before.

1. **Real recordings as fixtures.** Each format has checked-in recordings
   made by the real tool, with the tool and version noted, and expected
   results. Fixtures hold no private paths or symbols.
2. **Fuzzed, bounded parsers.** Every decoder survives mutated and
   truncated input without a panic, and within stated time and memory.
3. **Large recordings stay fast.** Load time and memory at the target
   size have budgets and a check that fails on regression.
4. **Stable, documented schema.** JSON output and the public library API
   are versioned and documented. A test fails on accidental change.
5. **Frame budget** (viewer milestones). Measured with the profiler's own
   frame recording on the scripted interaction workload.

## Milestones

1. **Headless core.** Model, all importers including pprof, analysis,
   comparison, text and JSON output, the four gates above.
2. **Recorders.** `record` over `xctrace` and `perf`: launch, attach,
   duration, failures that keep the saved recording.
3. **Frame recording.** The app-agnostic format, an emitter for ev-ui
   applications, presentation verdicts, the draw trace the toolkit
   already writes.
4. **Viewer.** Components first, then the application, under the frame
   budget.
5. **Retire the old crate** in ev-ui once the new tool covers its uses.

## Out of scope

A sampler or symbolicator of our own. A viewer on Linux. Remote or
continuous profiling. Editing or merging recordings.

[ev-ui]: https://github.com/cirocosta/ev-ui
