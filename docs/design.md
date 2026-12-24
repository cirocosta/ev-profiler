# Design

What the tool is for, the rules it is built by, and how a change to it
is checked.

## Goal

A general-purpose profiler for developers who are deep into performance
work. It reads the profile formats that recorders already write, answers
precise questions as text and as JSON, and compares two recordings.
People and agents read it equally: text is the form for a person, JSON
the stable form for a program.

Applications built on [ev-ui] are one workload among others. For them a
recording can also say what ran while a frame, or one phase of it, was
being made.

## Principles

1. **Say only what was measured.** A sample is a weight at an instant.
   It is never reported as an interval that lasted until the next
   sample. Missing data stays visibly missing: a selection says how
   many of its windows hold samples.
2. **One selection, one answer.** Text, JSON and Markdown are computed
   from the same selection by the same code. Their numbers agree
   exactly.
3. **Integers.** Time and weight are integer ticks, and shares are
   compared in integers. Precision does not depend on where in a
   recording a value is, or on how large it is.
4. **Bounded input.** A recording comes from another tool and often from
   another person. Every decoder has limits on bytes, depth, functions
   and records. Hostile input gives an error that names the place,
   never a panic, a hang or unbounded memory. There is no unsafe code.
5. **A number is never without its denominator.** Every answer starts
   with what was read and what was selected.
6. **Minimal surface.** Few commands and options, each one sharp. A
   feature that does not help find or verify a performance problem
   stays out.

## Decisions

| Question | Decision |
| --- | --- |
| Recording | The system's recorders do it: `xctrace` on macOS, `perf` on Linux. `record` starts one, stops it, and keeps its capture and an export. There is no sampler or symbolicator here. |
| Formats | Nine, found from the content ([formats.md](formats.md)). All go into one model ([model.md](model.md)). |
| Machine form | JSON, schema 2: members are added, never renamed or removed ([json.md](json.md)). |
| Platforms | macOS in full. Linux for everything that does not need Xcode. |
| Dependencies | `serde` and `serde_json` for output, `flate2` for gzip, `rustc-demangle` for names. Nothing else. |
| Layout | Library crates and one thin binary ([architecture.md](architecture.md)). |

## How a change is checked

There is no CI, on purpose: the checks are local and fast, and a change
goes in when they pass.

- `make check`: format, clippy with pedantic lints as errors, rustdoc
  with warnings as errors, every test.
- `make scale`: recordings near the limits, in a release build, against
  the budgets in [scale.md](scale.md). Compare the numbers it prints
  with the ones recorded there, not only whether it passes.

What the tests are made of:

- **Real recordings.** Each format has fixtures written by the real
  tool, with a note of the tool, its version and the command. A fixture
  holds no private path or symbol.
- **An independent count.** Where a fixture is large enough to matter,
  its expected costs come from a script that shares no code with the
  decoder.
- **Hostile input.** Truncated, mutated and oversized input for every
  decoder: an error, in bounded time.
- **Exact output.** The text, JSON and Markdown of every command are
  golden files. A change in output is a change in a golden file, seen in
  review.
- **Documents that run.** Every `$ ev-profiler ...` in the README and
  in these documents is run by a test, and the lines under it are
  compared with what the tool prints.
- **A bug gets a test first.** The test fails, then the fix makes it
  pass.

## Planned

- **Frame recording.** A format any ev-ui application can emit that says
  where each frame's time went and whether it reached the display.
- **A viewer** on [ev-ui]: flame graph and timeline as components that
  other applications can embed. Its gate is 120 Hz: every pan, zoom,
  scroll and hover frame inside 8.3 ms on the largest supported
  recording, CPU p99 under 4 ms, and no frame drawn while idle. What it
  draws from is here already and is held to that gate without a window
  by `make scale`: the flame graph's drawing lists, and the worker that
  computes a new selection off the frame path ([scale.md](scale.md)).

## Out of scope

A sampler or symbolicator of our own. Remote or continuous profiling.
Editing or merging recordings.

[ev-ui]: https://github.com/cirocosta/ev-ui
