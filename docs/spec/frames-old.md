# The old frame log

The old profiler measured its own frames and saved them as a frame log.
The charter replaces this log with an app-agnostic frame recording. This
file records what the old log contained, how it was validated, how its
statistics were computed and what was reported from it, so that the new
recording can cover the same questions. Nothing here is a format the new
tool must write. The new tool must still be able to read it, because the
charter says every recording the old tool opens still opens.

Sources: `src/record.rs`, `src/trace.rs`, `src/stats.rs`,
`src/evidence/frames.rs`, `src/bench.rs`, `src/explore/workload.rs`,
`src/main.rs` and their tests in the old crate. The toolkit values a
sample is built from are described in `frames-toolkit.md`.

Words used below:

| Word | Meaning |
| --- | --- |
| callback | One delivery of a frame event to the toolkit driver, from start to return. The old reports call a measured frame a "callback". |
| scope | A named part of a callback whose time is measured. |
| inclusive time | Time of a scope including its child scopes. |
| self time, exclusive time | Inclusive time minus the inclusive time of the direct children. |
| viewer benchmark | The benchmark that replays scripted input on the stack profile viewer ("explorer" in the old code). |

## 1. Producers

**FRAMELOG-1** A frame log is written by exactly three producers. Each
uses its own backend names (section 4).

| Producer | What ran | Backends |
| --- | --- | --- |
| live inspector | The frame view in a real window, drawing its own history, driven by the display. | `AppKit` |
| self benchmark | The same frame view driven by a scripted host for a fixed number of frames. | `Null`, `Metal` |
| viewer benchmark | The stack profile viewer driven by a scripted host with one scripted input per frame. | `ExplorerNull`, `ExplorerMetal` |

In all three the measured application is the profiler itself. No other
application can produce a frame log.

## 2. How one sample is measured

**FRAMELOG-2** A sample describes one completed driver frame of the
profiler's window. Only the delivery of a frame event can produce a
sample. Input, timers, wakes and commands are forwarded without one.

**FRAMELOG-3** A frame event that does not advance the driver's frame
counter produces no sample. The last sample is never duplicated.

**FRAMELOG-4** Before each measured frame the recorder forces the driver
to make a real presentation attempt, even when the frame's content equals
the previous one. A recorded frame is therefore never a reused
submission. This changes the workload: an unmeasured run may skip those
presentations.

**FRAMELOG-5** The measurement window is the dispatch of the frame event
to the driver, nothing else. The wall time, the heap counters and the
instruction counter are read immediately before and after it. Reading the
instruction counter is outside the timed span, and its own calibrated
cost is subtracted from the instruction count.

**FRAMELOG-6** Recording is active only while the frame view follows the
live tail, no screenshot is pending, and either no stack viewer is shown
or a scripted interaction tag is set for this frame. While it is not
active, events are forwarded and no sample is taken.

**FRAMELOG-7** Pinned by tests of the live inspector:

- Each frame tick appends exactly one sample whose `number` equals the
  tick count. Its `Paint` time equals the driver's paint phase. Its
  `Frame` time is at least the sum of `Build`, `Layout`, `Hash`, `Paint`
  and `Present`.
- With a history capacity of 16, after 24 ticks the history holds 16
  samples.
- Pausing (Space) draws one more frame and then requests none. No sample
  is appended while paused, including when the selection is stepped with
  the arrow keys. Resuming requests frames continuously and samples are
  appended again.
- While a recording is replayed, no key (Space, Left, Escape, Right)
  appends a sample. Each key causes exactly one redraw and then none.

## 3. Sample fields

**FRAMELOG-8** A sample has these fields. "Opt" marks fields that may be
absent.

| Field | Type | Unit | Opt | Meaning |
| --- | --- | --- | --- | --- |
| `number` | unsigned 64-bit | count | no | The driver's frame counter after this frame. The first frame of a process is 1. Strictly increasing in a log. Gaps are allowed. |
| `ns` | 13 unsigned 64-bit | nanoseconds | no | Inclusive time of each scope, in the fixed order of section 3.1. |
| `allocs` | unsigned 64-bit | count | no | Heap requests made by the UI thread during the callback. `alloc`, zeroed `alloc` and `realloc` count one each. Frees are not counted. |
| `bytes` | unsigned 64-bit | bytes | no | Bytes requested by those heap requests. A `realloc` counts its new size. |
| `presentation` | name | - | no | Outcome of the on-screen attempt (section 3.2). |
| `viewport` | 3 single-precision floats | logical pixels, logical pixels, ratio | no | Window width, window height and display scale as the frame's build saw them. |
| `interval_ns` | unsigned 64-bit | nanoseconds | no | The display refresh interval delivered with the frame event. 0 means unknown. |
| `instructions` | unsigned 64-bit | count | no | Instructions retired by the UI thread during the callback. 0 when the system does not provide the counter (anything but macOS, or a refusal). |
| `instances` | unsigned 32-bit | count | no | Logical drawing instances the renderer reported for this frame. |
| `draws` | unsigned 32-bit | count | no | Draw calls the renderer reported for this frame. |
| `input_ns` | unsigned 64-bit | nanoseconds | no | Time the driver spent routing pointer, scroll, magnify and key input since the previous frame. This time is outside the callback and is not part of `ns`. |
| `interaction` | name | - | yes | Viewer benchmark only: the scripted input sent before this frame (section 3.3). |
| `input_heap` | object | - | yes | Viewer benchmark only: `requests` (count) and `bytes` of heap requests on the UI thread while that one input was dispatched. |
| `gpu_ns` | unsigned 64-bit or null | nanoseconds | yes | GPU time. Its meaning depends on the producer (FRAMELOG-9). |

**FRAMELOG-9** `gpu_ns` has three meanings under one name.

| Producer | Value |
| --- | --- |
| live inspector | The GPU time of the newest frame the GPU had completed when the callback ended. It belongs to an earlier frame. Null when none is known. |
| self benchmark, `Metal` | The benchmark waits for the GPU to finish after each callback, outside the measured span, then stores the GPU time of this frame. Null when the GPU reported no valid interval. |
| viewer benchmark, `ExplorerMetal` | As above, and a missing or zero value aborts the benchmark. |
| any CPU-only backend | Null. |

### 3.1 Scope tree

**FRAMELOG-10** There are 13 scopes. The index is the position in `ns`.

| Index | Scope | Direct children | What it times |
| --- | --- | --- | --- |
| 0 | `Frame` | `Build`, `Layout`, `Hash`, `Paint`, `Present` | The whole callback (FRAMELOG-5). |
| 1 | `Build` | `Analyze` | The driver's build phase: the application declares its interface. |
| 2 | `Layout` | none | The driver's layout phase. |
| 3 | `Hash` | none | The driver's hashing of paint units. |
| 4 | `Paint` | `Header`, `Timeline`, `Flame`, `Table`, `Footer` | The driver's paint phase, including the application's paint callback. |
| 5 | `Present` | none | The driver's render phase: the presenter call. |
| 6 | `Analyze` | none | The frame view updating its statistics for the visible window. |
| 7 | `Header` | none | The frame view drawing its metrics header. |
| 8 | `Timeline` | `Bars` | The frame view drawing its timeline panel. |
| 9 | `Bars` | none | Drawing the bars inside the timeline. |
| 10 | `Flame` | none | The frame view drawing its scope flame graph. |
| 11 | `Table` | none | The frame view drawing its scope table. |
| 12 | `Footer` | none | The frame view drawing its status line. |

Scopes 0 to 5 come from the toolkit driver and exist for any toolkit
application. Scopes 6 to 12 are panels of the old profiler's own frame
view.

**FRAMELOG-11** Invariant: for every scope, the sum of the inclusive
times of its direct children is at most its own inclusive time. A sample
that breaks it is invalid. The part of a parent not covered by children
is its self time: uninstrumented work.

**FRAMELOG-12** In a viewer benchmark the frame view is not drawn, so
scopes 6 to 12 are 0 and only scopes 0 to 5 are reported.

### 3.2 Presentation outcomes

**FRAMELOG-13** The outcome names and how the statistics count them:

| Name | Meaning | Counted as |
| --- | --- | --- |
| `Submitted` | Accepted for drawing. The display time is unknown. | shown |
| `Covered` | The window was confirmed hidden. | skipped |
| `Unavailable` | No drawable was available for now. | skipped |
| `Deferred` | Required texture uploads advanced; drawing was put off. | skipped |
| `Failed` | The attempt failed for good. | failed |
| `Unreported` | The driver reported no attempt. | skipped |

The log stores its own copy of these names so that the file format does
not depend on the toolkit's type.

### 3.3 Interaction tags

**FRAMELOG-14** The tags, in their fixed order: `Hover`, `Zoom`, `Pan`,
`Scroll`, `Fit`, `Chart`, `Range`, `Track`. They name actions of the old
stack viewer (section 11.3).

## 4. Backends

**FRAMELOG-15** The backend name is stored once per log and fixes which
samples are valid.

| Backend | Renderer | Warm-up | Constraints on every sample |
| --- | --- | --- | --- |
| `Null` | Validates and counts. No GPU. Text measured with fixed metrics. | 360 | `Submitted`; same viewport as the previous sample; no `interaction`; no `input_heap`. |
| `Metal` | GPU, offscreen target of 2640 by 1640 pixels. | 360 | as `Null`. |
| `AppKit` | GPU, real window on the display. | 0 | no `interaction`; no `input_heap`. Any outcome. The viewport may change. |
| `ExplorerNull` | as `Null` | 360 | `Submitted`; same viewport; `interaction` present; `gpu_ns` absent or null; scopes 6 to 12 equal 0. |
| `ExplorerMetal` | as `Metal` | 360 | `Submitted`; same viewport; `interaction` present; `gpu_ns` present and not 0; scopes 6 to 12 equal 0. |

`input_heap` is optional in both viewer backends.

## 5. History

**FRAMELOG-16** Samples are kept in a ring of fixed capacity. When the
ring is full, adding a sample drops the oldest one. Adding never
allocates memory. Pinned by a test: capacity 3, samples numbered 1 to 16
added, the ring holds 14, 15, 16, and no heap request was made.

**FRAMELOG-17** The live inspector's ring holds 16384 samples. A saved
live log therefore holds at most the last 16384 frames, and its first
`number` can be greater than 1.

## 6. File format

**FRAMELOG-18** A frame log is UTF-8 text in JSON Lines form: one JSON
value per line, each line ended by one line feed (byte 0x0A). The first
line is the header. Every following line is one sample, oldest first.

**FRAMELOG-19** The header is a JSON object with exactly these members:

| Member | Value |
| --- | --- |
| `format` | The string `ev-ui/self-profiler/v1`. |
| `backend` | One of the five backend names. |
| `frames` | The number of sample lines that follow, 1 to 131072. |
| `warmup` | 0 for `AppKit`, 360 for every other backend. A constant, not a measurement. |
| `scopes` | The scope tree: an array of 13 pairs `[name, [child names]]` in the order of FRAMELOG-10. |

**FRAMELOG-20** A sample line is a JSON object with the members of
FRAMELOG-8, written in that order. `ns` is an array of exactly 13
numbers. `viewport` is an array of exactly 3 numbers. `presentation` and
`interaction` are strings. `interaction` and `input_heap` are left out
when absent. `gpu_ns` is always written, as a number or `null`.

**FRAMELOG-21** Nothing follows the last sample line. There is no
trailer and no blank line.

### 6.1 A complete small example

A `Null` log with two samples. Each of the three lines is one physical
line in the file. They are wrapped here only where a backslash ends a
line.

```text
{"format":"ev-ui/self-profiler/v1","backend":"Null","frames":2,"warmup":360,"scopes":[["Frame",["Build","Layout","Hash","Paint","Present"]],\
["Build",["Analyze"]],["Layout",[]],["Hash",[]],["Paint",["Header","Timeline","Flame","Table","Footer"]],["Present",[]],["Analyze",[]],\
["Header",[]],["Timeline",["Bars"]],["Bars",[]],["Flame",[]],["Table",[]],["Footer",[]]]}
{"number":361,"ns":[52000,9000,3000,1000,30000,6000,4000,5000,12000,8000,6000,4000,1000],"allocs":2,"bytes":96,"presentation":"Submitted",\
"viewport":[1320.0,820.0,2.0],"interval_ns":8333333,"instructions":410000,"instances":1890,"draws":4,"input_ns":0,"gpu_ns":null}
{"number":362,"ns":[61000,10000,3000,1000,38000,7000,5000,5000,20000,15000,6000,4000,1000],"allocs":0,"bytes":0,"presentation":"Submitted",\
"viewport":[1320.0,820.0,2.0],"interval_ns":8333333,"instructions":430000,"instances":1890,"draws":4,"input_ns":0,"gpu_ns":null}
```

Check of FRAMELOG-11 on the first sample: `Frame` 52000 covers
9000 + 3000 + 1000 + 30000 + 6000 = 49000. `Build` 9000 covers `Analyze`
4000. `Paint` 30000 covers 5000 + 12000 + 6000 + 4000 + 1000 = 28000.
`Timeline` 12000 covers `Bars` 8000.

A sample line of a viewer benchmark log (`ExplorerNull`):

```text
{"number":361,"ns":[41000,6000,2000,1000,25000,5000,0,0,0,0,0,0,0],"allocs":0,"bytes":0,"presentation":"Submitted",\
"viewport":[1320.0,820.0,2.0],"interval_ns":8333333,"instructions":0,"instances":950,"draws":3,"input_ns":12000,\
"interaction":"Hover","input_heap":{"requests":0,"bytes":0},"gpu_ns":null}
```

Benchmark logs start at `number` 361 because 360 warm-up frames ran
first. Their viewport is 1320 by 820 at scale 2 and their interval is
8333333 ns, because the scripted host reports those values.

## 7. Recognizing a frame log

**FRAMELOG-22** A file is a frame log when its first line (looking at no
more than the first 2048 bytes), after leading ASCII white space, starts
with `{` and parses as a JSON object whose `format` member is a string
that starts with `ev-ui/self-profiler/`. Only the `format` member counts.
Pinned by a test: `{"name":"ev-ui/self-profiler/v1"}` is not a frame log;
`{ "format": "ev-ui/self-profiler/v1" }` followed by another line is.

**FRAMELOG-23** The check is made on the raw file first and again after
the generic import steps: gzip decompression and removal of a UTF-8 byte
order mark. A gzip-compressed frame log and one with a byte order mark
are therefore accepted, although the writer produces neither.

**FRAMELOG-24** A file recognized as a frame log is never tried as any
other format. If it fails the rules of section 8 the open fails.

## 8. Reading and validation

Errors are reported as `PATH: REASON`.

**FRAMELOG-25** Every line, the header included, is at most 2048 bytes
with its line feed. A longer line, or a last line without a line feed,
fails with `truncated or oversized record`. Pinned: a line of 2048 spaces
and a line feed is refused; a log with its final byte removed is refused.

**FRAMELOG-26** The header must have exactly the members of FRAMELOG-19.
Unknown members are refused. `frames` must be 1 to 131072. `format` must
equal `ev-ui/self-profiler/v1` exactly. `warmup` and `scopes` must equal
the values FRAMELOG-19 gives for the backend. Any difference fails with
`invalid frame count, format or scope tree`. Pinned: frame counts 0 and
131073, another format string, and a header in which the first `Paint`
is replaced by `Build` are all refused.

**FRAMELOG-27** Exactly `frames` sample lines are read. A missing line
fails as in FRAMELOG-25.

**FRAMELOG-28** Any byte after the last sample line fails with
`unexpected records after last sample`. Pinned: one extra line feed at
the end is refused.

**FRAMELOG-29** A sample object must have every member not marked
optional in FRAMELOG-8. Unknown members are refused, also inside
`input_heap`. A reader accepts a missing `gpu_ns` as null. A line that
is not valid JSON, a missing member or a value of the wrong type or
range (for example a negative number, or an `ns` array that does not
have 13 entries) fails with the JSON parser's own message. The same
holds for the header line.

Each sample is then checked in this order. The first failing group gives
the reason.

**FRAMELOG-30** Reason `invalid explorer interaction or scope`: the
backend constraints of FRAMELOG-15 on `interaction`, `input_heap`,
`gpu_ns` and scopes 6 to 12. Pinned by tests:

- A sample with `input_heap` is refused under `Metal`.
- A sample without `interaction` is refused under `ExplorerMetal`; one
  with `interaction` is refused under `Metal`.
- With `interaction` and a `gpu_ns` value: accepted under
  `ExplorerMetal`, refused under `ExplorerNull`. With `gpu_ns` null: the
  reverse.
- `Analyze` of 1 ns is refused under `ExplorerNull`.

**FRAMELOG-31** Reason `invalid frame order, size or presentation`:

- `number` must be greater than the previous sample's `number`, and
  greater than 0 for the first sample. Pinned: two samples numbered 3 are
  refused.
- Each `viewport` value must be finite and greater than 0. Pinned: a
  not-a-number width is refused under `AppKit`.
- For every backend except `AppKit`: `presentation` must be `Submitted`,
  and the three `viewport` values must be bit-for-bit equal to the
  previous sample's. Pinned: `Failed` in a `Null` log is refused. A live
  log with a `Covered` sample and a changed scale reads back unchanged.

**FRAMELOG-32** Reason `sample counters out of range`: each of `ns[0]`,
`allocs`, `bytes`, `instructions`, `input_ns`, `input_heap.requests` and
`input_heap.bytes` must be at most 140737488355327. That is the largest
64-bit value divided by 131072, so that a sum over the largest log cannot
overflow. Pinned: `bytes` of 18446744073709551615 is refused; so is that
value in either `input_heap` member. `interval_ns` and `gpu_ns` are not
checked.

**FRAMELOG-33** Reason `child scopes exceed parent time`: FRAMELOG-11.
Pinned: with `Build` 3, `Analyze` 4 is refused and `Analyze` 3 is
accepted.

**FRAMELOG-34** A log that passes holds its samples in file order with
their gaps. Pinned by a round-trip test: samples numbered 3 and 7 are
written and read back equal.

## 9. Writing

**FRAMELOG-35** The writer refuses an empty history and one with more
than 131072 samples: `empty or oversized recording`.

**FRAMELOG-36** The header's `frames` is the number of samples written.
The whole history is written at once, at the end of the run. Nothing is
appended while frames are measured, and no file is touched during a
measured callback.

**FRAMELOG-37** Every sample is checked with the rules FRAMELOG-30 to
FRAMELOG-33 as it is written. A failing sample stops the write with that
reason.

**FRAMELOG-38** The output file is created with "create new" semantics.
An existing path fails with `PATH: SYSTEM ERROR`. Pinned: creating the
same path twice fails the second time, before and after the log is
written.

**FRAMELOG-39** The live inspector creates the file, empty, before the
window opens, and writes it once when the window is closed or the
application is asked to quit, whichever comes first. The system may end
the process without returning from the event loop, so the write cannot
wait for that. A failed write prints
`could not save profiler recording: REASON` to standard error and makes
the run fail.

**FRAMELOG-40** Errors when flushing the file are reported, not ignored.
Pinned by a test with a writer that fails on flush.

## 10. Statistics

A summary is computed over a set of samples: a whole log, the visible
window of the live view, or a group. All of it is integer arithmetic on
nanoseconds until a mean or a display value is formed.

**FRAMELOG-41** `count` is the number of samples. A summary of no samples
has every value 0.

**FRAMELOG-42** Percentiles use the nearest-rank definition on the
`Frame` time (`ns[0]`) of all samples in the set. Sort the values in
ascending order. For percentile P of N values the rank is
`ceil(N * P / 100)`, counted from 1, and the percentile is the value at
that rank. There is no interpolation. Skipped and failed frames are
included. The summary keeps P50, P95 and P99.

**FRAMELOG-43** `peak` is the largest `Frame` time. `worst` is the
`number` of the sample that has it. Among equal largest values the sample
that comes last in the set wins.

**FRAMELOG-44** `over` counts samples whose refresh interval is known
and whose callback took longer than it: `interval_ns > 0` and
`ns[0] > interval_ns`. Equal is not over. Samples with interval 0 are
never over.

**FRAMELOG-45** `failed` counts samples with outcome `Failed`. `skipped`
counts samples whose outcome is neither `Submitted` nor `Failed`.

**FRAMELOG-46** The summary sums, over the set: each of the 13 scope
times, `allocs`, `bytes`, `instructions`, `instances`, `draws` and
`input_ns`.

**FRAMELOG-47** The inclusive total of a scope is the sum of its
`ns` entry. The exclusive total is the inclusive total minus the
inclusive totals of its direct children, and never less than 0. For a
valid set the exclusive totals of all 13 scopes add up to the inclusive
total of `Frame`.

**FRAMELOG-48** A mean is a total divided by `count` as a floating-point
number. For an empty set the divisor is 1.

**FRAMELOG-49** Computing a summary makes no heap request when the
caller's scratch buffer has room for the set. The live view computes one
inside a measured frame. Pinned by a test.

Worked example, pinned by a test. 100 samples numbered 100 down to 1, in
that order. Sample n has `Frame` = 10n, `Build` = n, `Paint` = 6n,
`Present` = n, `Timeline` = 4n, and `interval_ns` = 950.

| Value | Result | Why |
| --- | --- | --- |
| P50 | 500 | rank ceil(100 * 50 / 100) = 50; 50th smallest of 10..1000 |
| P95 | 950 | rank 95 |
| P99 | 990 | rank 99 |
| peak, worst | 1000, 100 | |
| over | 5 | 10n > 950 for n = 96..100 |
| exclusive `Paint` | 10100 | 6 * 5050 - 4 * 5050 |
| exclusive `Frame` | 10100 | 10 * 5050 - (1 + 6 + 1) * 5050 |
| sum of all exclusive totals | 50500 | equals inclusive `Frame` |

With one sample of `Frame` 1010, P95 is 1010. For the two-sample file of
section 6.1: P50 = 52000 (rank 1), P95 = P99 = 61000 (rank 2), peak
61000, worst 362, over 0, exclusive `Frame` = 113000 - 108000 = 5000,
exclusive `Paint` = 68000 - 64000 = 4000, exclusive `Timeline` =
32000 - 23000 = 9000.

### 10.1 Interaction groups

**FRAMELOG-50** Samples that carry an `interaction` are grouped by tag.
Groups are listed in the tag order of FRAMELOG-14. Tags with no sample
have no group.

**FRAMELOG-51** Each group reports: the number of samples; P50 and P95 of
`input_ns`; P50 and P95 of the `Frame` time. Both use the rank rule of
FRAMELOG-42 within the group and are shown in microseconds.

**FRAMELOG-52** Each group reports the total `input_heap.requests` and
`input_heap.bytes`, but only when every sample of the group has
`input_heap`. If one sample lacks it, both totals are unknown and are
shown as one em dash (U+2014) each. A measured zero is shown as `0`.
Pinned by a test: three `Hover` samples with 0, 1 and 3 requests of 16
bytes each give `4` and `64`; a fourth without `input_heap` makes both
unknown.

### 10.2 Signed differences

**FRAMELOG-53** A difference in microseconds is shown with two decimals
and an explicit sign, for example `+0.01` or `-0.01`. A difference whose
magnitude is below 0.005 is shown as `0.00` with no sign. Pinned: 0,
0.0049 and -0.0049 give `0.00`; 0.005 gives `+0.01`; -0.005 gives
`-0.01`. The text `+0.00` or `-0.00` never appears.

## 11. Reports

### 11.1 Text statistics

**FRAMELOG-54** The text statistics go to standard output. They are
printed for every benchmark and whenever a frame log is opened, in every
output mode. The lines, in order:

| # | Line | When |
| --- | --- | --- |
| 1 | `BACKEND  \|  N callbacks  \|  M scopes  \|  W warm-up  \|  S skipped  \|  F failed  \|  O over interval` | always |
| 2 | `callback (us)  p50 A  p95 B  p99 C  max D  worst #K` | always |
| 3 | `vs N frames   delta us  p50 X  p95 Y  p99 Z` | with a baseline |
| 4 | `mean (us)      total       self` or `mean (us)      total       self    delta self` | always; second form with a baseline |
| 5 | one line per scope | always |
| 6 | `per callback   A draws   B instances   C us input routing (outside callback)` | always |
| 7 | `instructions   N per callback` | when the instruction total is not 0 |
| 8 | the interaction table | viewer backends |
| 9 | a GPU line | see FRAMELOG-57 |
| 10 | `Rust heap      A requests, B bytes across all callbacks` | always |

**FRAMELOG-55** Details of those lines:

- Line 1: `callback` is singular when N is 1. M is N times the number of
  reported scopes: 13, or 6 for a viewer benchmark log. W is 0 for
  `AppKit` and 360 otherwise.
- Line 2: microseconds with two decimals. K is `worst`.
- Line 3: N is the baseline's sample count (`frame` when 1). X, Y, Z are
  this run minus the baseline, by the rule of FRAMELOG-53.
- Line 5: scope name left-aligned in 11 columns, a space, the mean
  inclusive time right-aligned in 9 columns, a space, the mean exclusive
  time right-aligned in 10 columns, both in microseconds with two
  decimals. With a baseline: two spaces and the difference of the mean
  exclusive times, right-aligned in 12 columns, by FRAMELOG-53. Scopes
  appear in the order of FRAMELOG-10; a viewer benchmark log lists the
  first 6 only.
- Line 6: means with one decimal for draws and instances, two for the
  input time in microseconds.
- Line 7: the mean, with no decimals.

**FRAMELOG-56** The interaction table is the line
`input includes selection and track rebuilds outside the frame callback`,
then the heading
`action (us)   count   input p50   input p95   frame p50   frame p95   input requests   input bytes`,
then one line per group: tag left-aligned in 11 columns, then, each after
one space and right-aligned, the count in 7 columns, the four percentiles
in 11 columns each with two decimals, the heap requests in 16 columns and
the heap bytes in 13 columns.

**FRAMELOG-57** The GPU line. For `Metal` and `ExplorerMetal`, when at
least one sample has `gpu_ns`:
`GPU (us)       p50 A  p95 B  p99 C  (K/N completed samples)`, with the
rank rule applied to the K samples that have a value. For every other
backend, when the last sample has `gpu_ns`:
`GPU            A us (last known completion)`. Otherwise no line.

The text statistics for the file of section 6.1:

```text
Null  |  2 callbacks  |  26 scopes  |  360 warm-up  |  0 skipped  |  0 failed  |  0 over interval
callback (us)  p50 52.00  p95 61.00  p99 61.00  max 61.00  worst #362
mean (us)      total       self
Frame           56.50       2.50
Build            9.50       5.00
Layout           3.00       3.00
Hash             1.00       1.00
Paint           34.00       2.00
Present          6.50       6.50
Analyze          4.50       4.50
Header           5.00       5.00
Timeline        16.00       4.50
Bars            11.50      11.50
Flame            6.00       6.00
Table            4.00       4.00
Footer           1.00       1.00
per callback   4.0 draws   1890.0 instances   0.00 us input routing (outside callback)
instructions   420000 per callback
Rust heap      2 requests, 96 bytes across all callbacks
```

(Line 1 has two spaces on each side of every `|`.)

### 11.2 Comparing two frame logs

**FRAMELOG-58** A comparison needs all of the following. The check runs
before anything is printed.

| Condition | Error |
| --- | --- |
| Neither log comes from a viewer benchmark. | `cannot compare explorer logs without a profile identity` |
| Both logs have the same backend. | `comparison needs the same backend, fixed size and display scale` |
| Every sample of both logs has the viewport of the baseline's first sample, bit for bit. | the same message |

Pinned by tests: `Metal` against `Null` is refused; equal logs compare;
one sample with scale 1.5 in the current log is refused; a viewer
benchmark log is refused even against itself.

**FRAMELOG-59** The baseline must itself be a frame log. A stack profile
fails with `cannot compare a frame log with a stack profile`.

**FRAMELOG-60** In the live and replay views a baseline is a pinned
summary. It can also be taken from the current selection with the B key.
This is viewer behavior and is noted here only because it is the third
place a frame baseline exists.

### 11.3 Markdown frame report

**FRAMELOG-61** `--report DIR` on a frame log writes `README.md` with the
content below, after printing the text statistics. On macOS it also
writes `profile.png`, a screenshot of the frame view in replay. `After`
and `Before` replace `Profile` when a baseline is given.

````text
# Frame profile · BACKEND

The p95 callback took **DURATION**[ (unchanged)][ (+DURATION vs before)][ (-DURATION vs before)].
[**SCOPE** had the highest mean self time in the slowest 5% (X us per callback vs Y us overall).]

## Callback duration (us)

| Run | Callbacks | p50 | p95 | p99 | Max | >8.33 ms | >16.67 ms | Skipped | Failed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
[| Before | ... |]
| Profile | N | p50 | p95 | p99 | max | n8 | n16 | skipped | failed |

Percentiles use nearest ranks across all callbacks, including skipped and failed presentations. Threshold columns count callbacks strictly over each duration. Callback time alone cannot establish display FPS or GPU time.

[## Explorer interactions (us) ... viewer benchmark logs only]

## Self time per callback (us)

Each run uses its slowest 5% of callbacks, rounded up. Ties favor the earlier frame number. The current slow group includes **K of N** callbacks. Self time excludes measured children.

| Scope | All | Slow | Slow minus all |
| --- | ---: | ---: | ---: |
| SCOPE | a | s | d |

## Rust heap per callback

| Run | Set | Callbacks | Mean requests | Max requests | Mean bytes | Max bytes |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Profile | All | N | mean | max | mean | max |
| Profile | Slow | K | mean | max | mean | max |

[[![Frame replay](profile.png)](profile.png)]

Review labels, notes and screenshots for sensitive information before sharing.
````

The title has a middle dot (U+00B7) between spaces.

**FRAMELOG-62** DURATION is the value in the largest unit that keeps it
at 1 or more: `N ns` below 1000 ns, microseconds with three decimals
below 1 ms, milliseconds with three decimals from 1 ms. With a baseline
the first sentence adds ` (unchanged)` when the two P95 values are equal,
otherwise the signed difference as a DURATION followed by ` vs before`.
Sub-microsecond changes are kept. Pinned: P95 of 15167 ns against 15375
ns gives `**15.167 us** (-208 ns vs before)`; the reverse gives
`+208 ns vs before`; equal logs give `unchanged`; 999 ns gives
`**999 ns**`; 1000000 ns against 999999 ns gives
`**1.000 ms** (+1 ns vs before)`.

**FRAMELOG-63** The duration table uses one unit for all its rows:
microseconds when the P50 of the current log, or of the baseline, is
below 1 ms; otherwise milliseconds. Values have three decimals. Pinned:
with P50 values of 1000000 ns and 999999 ns the heading says `(us)` and
the cells are `1000.000` and `999.999`.

**FRAMELOG-64** The threshold columns count samples whose `Frame` time is
strictly greater than 8330000 ns and 16670000 ns. The two thresholds are
fixed. They do not use `interval_ns`.

**FRAMELOG-65** The slow group of a log is its `ceil(N / 20)` samples
with the largest `Frame` time. Among equal times the lower `number` is
taken first.

**FRAMELOG-66** The scope table lists the scopes ordered by the exclusive
total of the current log's slow group, largest first; equal totals keep
the order of FRAMELOG-10. A viewer benchmark log omits scopes 6 to 12.
Cells are mean exclusive times in microseconds with two decimals. The
last column follows FRAMELOG-53. With a baseline the columns are
`Before all`, `Before slow`, `After all`, `After slow`, `Slow change`,
and the last is the current slow mean minus the baseline slow mean.

**FRAMELOG-67** The second sentence of the report names the first scope
of that order. It is left out when that scope's slow exclusive total is
0.

**FRAMELOG-68** The heap table gives, for all samples and for the slow
group, the mean and the largest `allocs` and `bytes` of one sample. Means
have two decimals. With a baseline its two rows come first.

**FRAMELOG-69** The interaction section, for viewer benchmark logs with
at least one group, is

```text
## Explorer interactions (us)

**TAG** had the highest input p95 at X us across N events. Input runs before the frame callback. Heap columns total Rust requests and bytes while dispatching each action. A dash means coverage is incomplete.

| Action | Events | Input p50 | Input p95 | Frame p50 | Frame p95 | Input requests | Input bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| TAG | N | a | b | c | d | requests | bytes |
```

with one row per group (FRAMELOG-50 to FRAMELOG-52). TAG in the sentence
is the group with the largest input P95; among equals, the later tag.

**FRAMELOG-70** The image link is written only when a screenshot was
made. A report never links a missing image.

Example pinned by a test. An `AppKit` log of 21 samples numbered 1 to 21:
`Frame` is 1 ms for samples 1 to 15, 8330000 ns for 16, 8330001 ns for
17, 16670000 ns for 18 and 17 ms for 19 to 21. `Layout` is 12 ms in
samples 19 and 20. `allocs` equals the number and `bytes` is 100 times
the number. Sample 1 is `Covered`, sample 2 is `Failed`.

```text
| Profile | 21 | 1.000 | 17.000 | 17.000 | 17.000 | 5 | 3 | 1 | 1 |
| Layout | 1142.86 | 12000.00 | +10857.14 |
| Profile | All | 21 | 11.00 | 21 | 1100.00 | 2100 |
| Profile | Slow | 2 | 19.50 | 20 | 1950.00 | 2000 |
```

The unit is milliseconds because P50 is exactly 1 ms. P95 has rank
ceil(21 * 95 / 100) = 20. Samples 16 and 18 sit exactly on a threshold
and are not counted. The slow group is ceil(21 / 20) = 2 samples: 19 and
20, not 21, by the tie rule. With a baseline of one sample (`Frame` 2 ms,
`Layout` 1 ms) the first sentence ends `(+15.000 ms vs before)` and the
`Layout` row is
`| Layout | 1000.00 | 1000.00 | 1142.86 | 12000.00 | +11000.00 |`.

Second example pinned by a test. An `ExplorerNull` log with three
samples, `Frame` 7000 ns each: `Range` with `input_ns` 217000, `Hover`
with 0, `Range` with 39000, none with `input_heap`. The rows are
`| Hover | 1 | 0.00 | 0.00 | 7.00 | 7.00 | — | — |` and
`| Range | 2 | 39.00 | 217.00 | 7.00 | 7.00 | — | — |`, the sentence
names `**Range**`, and the scope table has no `Analyze` row.

## 12. Benchmarks

### 12.1 Common procedure

**FRAMELOG-71** A benchmark runs `360 + N` steps on a scripted host,
where N is the requested frame count (default 1000, 1 to 131072). The
first 360 steps are warm-up: the same work as the rest, not kept. 360 is
the number of bars the frame view shows, so every measured frame draws a
full view. The saved log holds exactly the last N samples.

**FRAMELOG-72** The scripted host opens one window of 1320 by 820
logical pixels at scale 2, and delivers each frame with a refresh
interval of 8333333 ns. Its clock is synthetic. Measured durations use
the real clock.

**FRAMELOG-73** Each step delivers one frame and then requires, in this
order. A failure ends the benchmark with the message and nothing is
saved.

| Requirement | Message |
| --- | --- |
| The application had requested a frame. | `profiler stopped requesting frames` |
| A sample with `number` equal to the step exists. | `missing driver frame` |
| Its outcome is `Submitted`. | `frame N was not submitted (OUTCOME)` |
| The GPU finished the frame (GPU backends wait here, outside the measured span). | `GPU failed to finish the frame` |

Pinned by a test: a presenter that fails every frame ends the benchmark
with a message that contains `Failed`. A failed submission can never
appear as a fast sample.

**FRAMELOG-74** After the last step the benchmark, in this order: reads
the baseline if one was given and checks FRAMELOG-58; prints the text
statistics; writes the log if a path was given; takes the screenshot if
one was asked for.

**FRAMELOG-75** The CPU-only backend is used when asked for and always on
systems other than macOS. The GPU backend needs a Metal device:
`no Metal device, use --null for CPU only`.

### 12.2 Self benchmark

**FRAMELOG-76** The workload is the frame view following its own live
history: every frame it summarizes and draws the last 360 samples, which
are the measurements of its own previous frames. There is no input. The
backend is `Null` or `Metal`.

**FRAMELOG-77** A screenshot after the benchmark shows the frame view
switched to replay of the measured samples, with the baseline pinned when
one was given. It needs the GPU backend.

### 12.3 Viewer benchmark

**FRAMELOG-78** The workload is the stack profile viewer showing a loaded
profile with the selected track, time range and chart. The backend is
`ExplorerNull` or `ExplorerMetal`. Comparison and screenshot are refused:
`explorer benchmarks do not support --compare or --screenshot`.

**FRAMELOG-79** Before the frame of each step, warm-up included, one
scripted input event is sent to the window. The heap requests of the UI
thread while that event is dispatched become the sample's `input_heap`.
The event's tag becomes the sample's `interaction`. The time the driver
spends routing it appears as the sample's `input_ns`.

**FRAMELOG-80** With `ExplorerMetal`, after the GPU finished, the frame's
GPU time must be known and not zero (`missing GPU time for frame N`), and
the presenter's submission count must equal the step number
(`stale GPU submission for frame N`). Pinned by a test for the first
message.

**FRAMELOG-81** The scripted input repeats in cycles of 20 steps. Step s
is the step index modulo 20, counted from 0 at the first warm-up step.
Because 360 is a multiple of 20, the first measured frame is step 0. Each
step sends the event of the first matching row. A row whose condition
does not hold falls through to the last row.

| Step | Condition on the current view | Tag | Event |
| --- | --- | --- | --- |
| 4, 11 | the shown axis range is wider than 1 unit | `Zoom` | key `+` |
| 5, 12 | the view is zoomed in and the shown range is at least 4 units | `Pan` | horizontal scroll by -20% of the chart width, in pixels, at the chart's center |
| 6, 7 | the table has more rows than fit | `Scroll` | vertical scroll at the table's center by one row height: down at step 6, back at step 7 |
| 8, 15 | the view is zoomed in | `Fit` | key `0` |
| 9 | the flame graph is shown and the track has timestamps | `Chart` | key `g` (switch to the time view) |
| 13 | the benchmark started on the full range, the time view is shown and zoomed in | `Range` | key Enter (select the shown range) |
| 14 | the benchmark started on the full range and the selection is narrower than it | `Range` | key Escape (restore the full range) |
| 16, 18 | a neighboring track can be visited | `Track` | step 16: key to the neighbor; step 18: key back |
| 19 | the chart differs from the one the benchmark started with | `Chart` | key `g` |
| any other | - | `Hover` | pointer move to the chart, at the fraction (s + 0.5) / 20 of its width, in the first band of the flame graph or the second band of the time view |

"The shown axis" is the flame graph's weight axis or the time view's
time axis, whichever chart is shown.

**FRAMELOG-82** A neighboring track can be visited when it exists and,
if the benchmark started on a narrowed time range, has timestamps. The
next track is preferred (keys `]` then `[`); otherwise the previous one
(keys `[` then `]`).

**FRAMELOG-83** Every event uses the layout of the last painted frame for
its positions. At the end of each cycle the viewer is back on its
starting track, chart and selection. A time range given on the command
line is never replaced: steps 13 and 14 are skipped for it.

Pinned by tests:

- A profile with two timed tracks of 100 samples, starting on track 1
  with the full range 0 to 100: step 4 shows 25 to 75; step 5 shows 35 to
  85; steps 6 and 7 scroll the table by one row and back; step 8 shows 0
  to 100; step 9 switches to the time view; step 13 selects 35 to 85
  (half the weight); step 14 restores 0 to 100; steps 16 and 17 are on
  track 2; step 18 returns; step 19 returns to the flame graph.
- A profile whose neighbor track holds only markers: no `Scroll` step
  occurs, and the visit at steps 16 and 17 shows the neighbor's events.
- Starting on the last track with the range 7 to 83 in the time view: no
  `Range` step occurs, the range stays 7 to 83, the previous track is
  visited at steps 16 and 17, and the chart never changes.
- A folded-stacks profile of two stacks, N = 21, CPU-only: the log has
  backend `ExplorerNull`, 21 samples numbered 361 to 381, all
  `Submitted`, `gpu_ns` null, 6 reported scopes, and tags `Zoom` at
  measured positions 4 and 11, `Pan` at 5 and 12, `Fit` at 8 and 15 and
  `Hover` everywhere else. Replaying that log in the frame view appends
  nothing to it.

**FRAMELOG-84** The viewer itself takes no samples outside the
benchmark. Interacting with an opened stack profile records nothing.

## Weaknesses and open questions

What ties the frame log to the old profiler's own UI:

1. Seven of the thirteen scopes are panels of the old frame view
   (FRAMELOG-10). The scope tree is fixed in the reader: a header with
   any other tree is refused (FRAMELOG-26). Another application cannot
   name its own scopes, and a scope cannot be added without breaking
   every existing file.
2. The backend names describe the old profiler's harness, and two of them
   mean "the old stack viewer was the workload" (FRAMELOG-15). There is
   no field for which application, which build, which machine or when.
   The refusal `cannot compare explorer logs without a profile identity`
   exists because the log cannot say what it measured.
3. The interaction tags are the old viewer's actions (FRAMELOG-14).
4. The format name is `ev-ui/self-profiler/v1`.
5. The measurement needs the profiler's counting allocator to be the
   process allocator, and wraps the driver from outside. An application
   would have to be built around the recorder.
6. The recorder forces a presentation for every frame (FRAMELOG-4). The
   recorded workload is not the one a user runs, and the cost of the
   toolkit's frame reuse cannot be seen.
7. In the live and self-benchmark cases the measured work is drawing the
   measurements. The numbers describe the tool, not a subject.

What the log cannot say:

8. No time axis. A sample has a counter and durations, but no start
   time. Frames cannot be placed on a clock, idle time and gaps cannot be
   seen, and a frame cannot be matched with stack samples or with a draw
   trace. This conflicts with the charter's principle that a sample is a
   weight at an instant.
9. No presentation result beyond "accepted". There is no submission
   serial, no target time, no display time and no drop report. The old
   report says so itself: callback time cannot establish display rate.
10. No cause for a frame and no record of what it asked for next.
11. `over` compares the callback time with the refresh interval
    (FRAMELOG-44). That is a budget rule of thumb, not a missed refresh.
    The Markdown report uses two fixed thresholds instead (FRAMELOG-64),
    so the two reports can disagree about the same log.
12. `input_ns` is the input routed since the previous frame, attributed
    to the next frame by adjacency. It is outside `Frame`, so no scope
    tree shows it.
13. `gpu_ns` means "this frame" in benchmarks and "some earlier frame" in
    live logs (FRAMELOG-9). The live value cannot be joined to a frame.
14. `instructions` uses 0 for both "none" and "not available".
15. Heap counters cover the UI thread and the Rust allocator only.
16. A benchmark log cannot contain a frame that was not submitted, and a
    benchmark stops at the first one (FRAMELOG-73). Failure rates under
    load cannot be recorded.
17. Non-live logs cannot contain a resize (FRAMELOG-31).

Format problems:

18. The header carries the frame count, and the file is written once at
    exit (FRAMELOG-36). A crash loses everything. A log cannot be
    streamed, appended to or tailed.
19. A sample that fails validation during writing leaves a partial file
    (FRAMELOG-37). The live inspector leaves an empty file when nothing
    was recorded (FRAMELOG-39).
20. Unknown members are refused everywhere and arrays have fixed length.
    The format cannot grow in a compatible way. The header must equal
    fixed constants, so `warmup` and `scopes` carry no information.
21. The 2048-byte line limit bounds every future sample: more scopes,
    scope names or annotations would not fit.
22. Viewport equality is tested on the bits of floating-point numbers.
23. Only some counters are range-checked (FRAMELOG-32).
24. Recognition accepts gzip and a byte order mark that the writer never
    produces (FRAMELOG-23). Whether the new reader must accept them is
    open.

Statistics and reports:

25. Percentiles include skipped and failed frames (FRAMELOG-42), which
    are often the fastest. The report says so but offers no other view.
26. The exclusive total is clamped at 0 (FRAMELOG-47), which would hide
    an inconsistent set. Validation prevents it per sample today.
27. Ties are broken differently in different places: `worst` takes the
    last (FRAMELOG-43), the slow group takes the lowest number
    (FRAMELOG-65), the interaction sentence takes the later tag
    (FRAMELOG-69).
28. All text output is in microseconds with two decimals. Integer
    nanoseconds are lost in the text form, and there is no JSON form.
29. Line 1 of the text statistics prints "frames times scopes" as a count
    of scopes. Its purpose is unclear.
30. The text statistics always go to standard output, also when a report
    or screenshot was the only thing asked for.
31. The self benchmark reads its baseline and creates its output only
    after measuring (FRAMELOG-74). A bad path wastes the run.

Open questions for the new frame recording:

32. Which of the three producers survive. The charter's quality gate 5
    needs "the scripted interaction workload" measured "with the
    profiler's own frame recording"; that is the viewer benchmark of
    section 12.3 on the new format.
33. Whether the 20-step cycle of FRAMELOG-81 is kept as is. It was
    written against the old viewer's keys and layout.
34. Whether old `v1` logs are converted on read into the new model or
    kept as a separate read-only kind.
