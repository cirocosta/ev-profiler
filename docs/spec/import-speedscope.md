# speedscope import

This spec covers the speedscope file format
(`https://www.speedscope.app/file-format-schema.json`). Rules are
`SPEEDSCOPE-n`.

Read `import-json.md` first. It defines how the decoder is selected, how
numbers are converted (JSON-21 to JSON-26), the error forms (JSON-27 to
JSON-31) and the model assumptions (MODEL-n).

## 1. The format

A speedscope file is one JSON object:

```json
{"$schema":"https://www.speedscope.app/file-format-schema.json",
 "shared":{"frames":[{"name":"main","file":"a.c","line":3,"col":1}]},
 "profiles":[
   {"type":"sampled","name":"thread 1","unit":"milliseconds",
    "startValue":0,"endValue":20,
    "samples":[[0],[0]],"weights":[10,10]},
   {"type":"evented","name":"thread 2","unit":"milliseconds",
    "startValue":0,"endValue":20,
    "events":[{"type":"O","frame":0,"at":0},{"type":"C","frame":0,"at":20}]}]}
```

- `shared.frames` is one table of call frames for the whole file.
- A `sampled` profile is a list of stacks, each with a weight. A stack is a
  list of frame indices, outermost caller first.
- An `evented` profile is a list of open (`O`) and close (`C`) events, each
  naming a frame and a position `at`.
- `unit` says what weights and positions measure.

## 2. Recognition and top level

- **SPEEDSCOPE-1** A top-level object that has `profiles` or `shared`, and
  that was not taken by an earlier row of JSON-9, is decoded as speedscope.
  Both members are required (JSON-10).
- **SPEEDSCOPE-2** `$schema` is not required and not checked. `name`,
  `activeProfileIndex`, `exporter` and every other top-level member are
  ignored.
- **SPEEDSCOPE-3** The profile source label is `speedscope`.

## 3. Shared frames

- **SPEEDSCOPE-4** `shared` must be an object with a `frames` array
  (positional error for `speedscope shared.frames` otherwise). Each frame is
  an object:

  | Member | Required | Type |
  | --- | --- | --- |
  | `name` | yes | string |
  | `file` | no | string or `null` |
  | `line` | no | JSON integer (signed 64-bit) or `null` |
  | `col` | no | JSON integer (signed 64-bit) or `null` |

  A wrong type, including a fractional `line`, is a positional error for
  `speedscope frames`.
- **SPEEDSCOPE-5** Symbol name: `name`, or `(anonymous)` when it is empty
  or only whitespace.
- **SPEEDSCOPE-6** Symbol detail, built in this order:
  1. Start with `file`, or empty.
  2. If `line` is present: append `:<line>` when the detail is not empty,
     otherwise the detail is `line <line>`.
  3. If `col` is present: append `:<col>` when `line` is present; otherwise
     ` column <col>` when the detail is not empty; otherwise the detail is
     `column <col>`.
  Line and column are written as they are in the file, with no offset.

  | Frame | Name | Detail |
  | --- | --- | --- |
  | `{"name":"root","file":null,"line":null,"col":null}` | `root` | empty |
  | `{"name":"λ","file":"src/ui.js","line":11,"col":0}` | `λ` | `src/ui.js:11:0` |
  | `{"name":"[idle]"}` | `[idle]` | empty |
  | `{"name":"f","line":5}` | `f` | `line 5` |
  | `{"name":"f","file":"a.js","col":3}` | `f` | `a.js column 3` |
  | `{"name":"f","col":3}` | `f` | `column 3` |
  | `{"name":"  "}` | `(anonymous)` | empty |

- **SPEEDSCOPE-7** A `file` longer than 65,536 bytes rejects the file:
  "speedscope source path exceeds 64 KiB".
- **SPEEDSCOPE-8** Every frame is turned into a symbol when the table is
  read, used or not. Frames with equal name and detail are one symbol
  (MODEL-3) but keep their own index.
- **SPEEDSCOPE-9** A frame index anywhere in the file must be a
  non-negative JSON integer below the number of frames. An index at or
  beyond the number of frames: "speedscope frame index outside
  shared.frames". An index that is negative or not an integer is a
  positional error (for `speedscope frame indices` in a sample, for
  `speedscope events` in an event).

## 4. Profiles

- **SPEEDSCOPE-10** `profiles` must be an array of objects with these
  members:

  | Member | Required | Type | Use |
  | --- | --- | --- | --- |
  | `type` | yes | string | `sampled` or `evented` |
  | `name` | yes | string | track name |
  | `unit` | yes | string | SPEEDSCOPE-13 |
  | `startValue` | yes | number | SPEEDSCOPE-15 |
  | `endValue` | yes | number | SPEEDSCOPE-15 |
  | `samples`, `weights` | for `sampled` | arrays | section 5 |
  | `events` | for `evented` | array | section 6 |

  A missing required member or a wrong type is a positional error for
  `speedscope profiles`. A `type` other than the two: "speedscope profile
  type must be sampled or evented".
- **SPEEDSCOPE-11** Each profile becomes one track, in file order. The
  track name is the profile `name`, or `(unnamed)` when it is empty or only
  whitespace. A track that ends with no record and no mark is removed
  (MODEL-12).
- **SPEEDSCOPE-12** Kind and unit of the track:

  | `type` | `unit` | Kind | Unit |
  | --- | --- | --- | --- |
  | `sampled` | a time unit | `aggregate` | `time` |
  | `sampled` | `bytes` | `aggregate` | `bytes` |
  | `sampled` | `none` | `aggregate` | `count` |
  | `evented` | a time unit | `intervals` | `time` |
  | `evented` | `bytes` | `aggregate` | `bytes` |
  | `evented` | `none` | `aggregate` | `count` |

  Only `evented` profiles with a time unit are on a clock. They are called
  timed below. A `sampled` profile never has a clock, even with a time unit:
  its samples carry weights, not timestamps.
- **SPEEDSCOPE-13** Units and conversion:

  | `unit` | Model unit | Conversion of every value |
  | --- | --- | --- |
  | `seconds` | `time` | times 1,000,000,000 to nanoseconds |
  | `milliseconds` | `time` | times 1,000,000 |
  | `microseconds` | `time` | times 1,000 |
  | `nanoseconds` | `time` | times 1 |
  | `bytes` | `bytes` | whole number required (JSON-23) |
  | `none` | `count` | whole number required (JSON-23) |
  | anything else | | rejected: "expected a speedscope time unit, bytes or none" |

- **SPEEDSCOPE-14** Values (weights, positions, `startValue`, `endValue`):
  - Time values may have fractions and are kept exactly, with 18 more
    decimal places than a nanosecond, until the rounding steps of
    SPEEDSCOPE-19 and SPEEDSCOPE-27. Rounding is always half up and is
    always applied to a non-negative quantity.
  - A time value that is not zero but rounds to zero at that precision
    rejects the file: "speedscope time is too small to represent". Example:
    `1e-80` seconds.
  - A time value that is not a number or is too large: "invalid or
    overflowing speedscope time". Examples: `1e200`, `"12"`.
  - A `bytes` or `none` value that is not whole: "speedscope bytes and
    counts must be whole numbers". Examples: `1.00001`, `1e-200`. `1024.0`
    and `2e3` are accepted.
  - A leading `-` is accepted by the conversion. Each use states whether a
    negative value is allowed.
  - A result that does not fit the model's unsigned 64-bit weights and
    times: "speedscope clock range or weight overflow".
- **SPEEDSCOPE-15** `startValue` and `endValue` are converted in the
  profile's unit. `startValue` greater than `endValue` rejects the file:
  "speedscope endValue precedes startValue". Both may be negative.

## 5. Sampled profiles

- **SPEEDSCOPE-16** `samples` is required ("speedscope sampled profile needs
  samples") and `weights` is required ("speedscope sampled profile needs
  weights"). `samples` is an array of arrays of frame indices. `weights` is
  an array of numbers. They must have the same length: "speedscope samples
  and weights must have equal lengths".
- **SPEEDSCOPE-17** Sample `k` has the call path of its frames, outermost
  first, and weight `weights[k]`. The path depends only on the sample's own
  frame sequence. Equal sequences give the same path and different sequences
  give different paths, whatever the neighbouring samples are. The old test
  uses `[0,1],[0],[0,1],[1,1],[0,1],[0,0]`: samples 0, 2 and 4 share one
  path, and samples 1, 3 and 5 each differ from it. Recursion is kept
  (`[0,1,1]` has three nodes).
- **SPEEDSCOPE-18** A weight must not be negative: "negative speedscope
  sample weight".
- **SPEEDSCOPE-19** Records are produced in file order. A running total of
  the exact weights is kept. After each sample the total is rounded to whole
  units (nanoseconds for time, no rounding needed for `bytes` and `none`).
  The record's weight is the rounded total minus the rounded total before
  the sample. Durations are never rounded one by one, so the rounded weights
  add up to the rounded sum and no drift builds up.

  Example: 3,000 samples of `0.0003333333333333333` seconds each. Total
  exactly 1,000,000,000 ns, 3,000 records, the first with weight 333,333 and
  the second with 333,334. No note.
- **SPEEDSCOPE-20** A sample whose record weight comes out as 0 produces no
  record. If its exact weight was not 0 it is counted, and the count is
  reported in a note (SPEEDSCOPE-34). A weight of exactly 0 is dropped
  silently.

  Example, unit `nanoseconds`, samples `[0],[1],[1],[1]`, weights
  `0.25,0.5,0.25,0`: running totals 0.25, 0.75, 1.0, 1.0 round to 0, 1, 1,
  1. One record of weight 1 for the second sample. The first and third are
  counted as rounded away. Note: `Positive sample weights rounded to zero
  nanoseconds (2)`. This is surprising: the sample of 0.5 ns receives the
  whole nanosecond.
- **SPEEDSCOPE-21** An empty stack `[]` with a record weight above 0 gets a
  synthetic path of one symbol: name `[no stack]`, detail
  `empty speedscope sample`.
- **SPEEDSCOPE-22** Every frame index of every sample is validated, also in
  samples whose weight is 0.
- **SPEEDSCOPE-23** `startValue` and `endValue` of a sampled profile are
  validated (SPEEDSCOPE-15) and otherwise unused. The weights need not add
  up to their difference.
- **SPEEDSCOPE-24** On the `aggregate` track the position of each record is
  the sum of the record weights before it (MODEL-5).

Example, pinned by a test:

```json
{"profiles":[
  {"type":"sampled","name":"main","unit":"seconds","startValue":42.0,"endValue":43,
   "samples":[[0],[0,1,1],[],[2]],"weights":[0.0,0.125,5e-3,0.375]},
  {"type":"sampled","name":"allocations","unit":"bytes","startValue":0,"endValue":3024,
   "weights":[1024.0,2e3],"samples":[[0,1],[0]]}],
 "shared":{"frames":[{"name":"root","file":null,"line":null,"col":null},
   {"name":"λ","file":"src/ui.js","line":11,"col":0},{"name":"[idle]"}]},
 "$schema":"https://www.speedscope.app/file-format-schema.json"}
```

Result: source `speedscope`, no notes, two tracks.

| Track | Kind / unit | Total | Records (weight, path) |
| --- | --- | --- | --- |
| `main` | `aggregate` / `time` | 505,000,000 | 125,000,000 `root > λ > λ`; 5,000,000 `[no stack]`; 375,000,000 `[idle]` |
| `allocations` | `aggregate` / `bytes` | 3,024 | 1,024 `root > λ`; 2,000 `root` |

The first sample of `main` has weight 0 and gives no record. `[idle]` is an
ordinary symbol. `root > λ` in the second track is the same path node as the
first two elements of `root > λ > λ` in the first. The order of members in
the file does not matter.

## 6. Evented profiles

- **SPEEDSCOPE-25** `events` is required ("speedscope evented profile needs
  events"). It is an array of objects:

  | Member | Required | Type |
  | --- | --- | --- |
  | `type` | yes | string of exactly one character |
  | `frame` | yes | frame index |
  | `at` | yes | number in the profile's unit |

  `type` must be `O` or `C`: "speedscope event type must be O or C". A
  missing member or a `type` that is not a one-character string is a
  positional error for `speedscope events`. The frame index is validated on
  every event before anything else.
- **SPEEDSCOPE-26** Order and range. Each `at` must be at least the previous
  event's `at`, at least `startValue`, and at most `endValue`. Otherwise:
  "speedscope events must be ordered between startValue and endValue". The
  comparison uses the exact values, before rounding.
- **SPEEDSCOPE-27** Positions.
  - Timed profiles share one clock. The file origin is the smallest
    `startValue` among all timed profiles of the file, as an exact value. An
    event's tick is (`at` minus file origin), rounded half up to whole
    nanoseconds. The difference is rounded, not the absolute value.
  - `bytes` and `none` profiles have no clock. An event's position is `at`
    minus the profile's own `startValue`.
- **SPEEDSCOPE-28** Nesting. `O` opens a frame as a child of the innermost
  open frame. `C` closes the innermost open frame and must name the same
  frame index: "speedscope close must match the last open frame". The same
  message is used for a `C` with nothing open. The match is by index, not by
  symbol: two table entries with the same name cannot close each other. At
  the end of the events nothing may be open: "speedscope profile ends with
  open frames".
- **SPEEDSCOPE-29** Exclusive billing. Between two consecutive events, the
  innermost open frame owns the stretch between their positions. If a frame
  is open and the stretch is not empty after rounding, it becomes one record
  with the path of the open frames, outermost first.
  - Timed: every call whose open and close fall on different ticks is a
    span of the `intervals` track (model, SPAN-1), given in the order the
    calls opened, and the records follow from the spans (SPAN-4): a
    record (stretch start tick, stretch length in ns, path).
  - `bytes` and `none`: a weight of the stretch length added to the
    `aggregate` track.
  A stretch with nothing open produces nothing. On a timed track it stays an
  empty gap. On an `aggregate` track it disappears, because positions there
  are running sums of weights (MODEL-5).
- **SPEEDSCOPE-30** Zero-width calls. On a timed profile, a call whose open
  and close fall on the same tick after rounding becomes a mark at that tick
  with the frame's symbol. On `bytes` and `none` profiles it produces
  nothing.
- **SPEEDSCOPE-31** Depth. More than 1,024 open frames, or a sampled stack
  longer than 1,024, fails with the model's depth message. The old test
  checks both encodings: exactly 1,024 is accepted and 1,025 is rejected
  with a message containing "depth".

Example 1, two timed profiles with different units on one clock, pinned by a
test:

```json
{"shared":{"frames":[{"name":"visit"}]},
 "profiles":[
  {"type":"evented","name":"A","unit":"microseconds",
   "startValue":1700000000123456.001,"endValue":1700000000123456.011,
   "events":[{"type":"O","frame":0,"at":1700000000123456.001},
             {"type":"O","frame":0,"at":1700000000123456.004},
             {"type":"C","frame":0,"at":1700000000123456.006},
             {"type":"C","frame":0,"at":1700000000123456.008},
             {"type":"O","frame":0,"at":1700000000123456.010},
             {"type":"C","frame":0,"at":1700000000123456.011}]},
  {"type":"evented","name":"B","unit":"nanoseconds",
   "startValue":1700000000123456000,"endValue":1700000000123456010,
   "events":[{"type":"O","frame":0,"at":1700000000123456002},
             {"type":"C","frame":0,"at":1700000000123456010}]}]}
```

Result: no notes. The file origin is B's `startValue`. After the model
subtracts the earliest record (A's first open, 1 ns later) the stored origin
is 1,700,000,000,123,456,001 ns.

| Track | Time (ns) | Weight (ns) | Path depth |
| --- | --- | --- | --- |
| `A` (`intervals` / `time`, total 8) | 0 | 3 | 1 |
| `A` | 3 | 2 | 2 |
| `A` | 5 | 2 | 1 |
| `A` | 9 | 1 | 1 |
| `B` (total 8) | 1 | 8 | 1 |

The gap in `A` between 7 and 9 has no record.

Example 2, signed clocks, rounding and a zero-width call, pinned by a test:

```json
{"shared":{"frames":[{"name":"worker"},{"name":"notify"}]},
 "profiles":[
  {"type":"evented","unit":"milliseconds","name":"first","startValue":0,"endValue":1,
   "events":[{"type":"O","frame":0,"at":1e-6},{"type":"C","frame":0,"at":4e-6}]},
  {"type":"evented","unit":"seconds","name":"second","startValue":-1e-9,"endValue":1,
   "events":[{"type":"O","frame":0,"at":-1e-9},{"type":"C","frame":0,"at":1.5e-9},
             {"type":"O","frame":1,"at":0.3},{"type":"C","frame":1,"at":0.30000000000000004}]}]}
```

Result: the file origin is -1 ns (the `startValue` of `second`). Stored
origin -1.

- `first`: one record at tick 2 with weight 3 (1 ns and 4 ns are 2 and 5
  after the origin).
- `second`: one record at tick 0 with weight 3. The close at 1.5 ns is 2.5
  after the origin and rounds up to 3. Then one mark `notify` at tick
  300,000,001: its open and close round to the same tick.

Example 3, events without a clock, pinned by a test for both `bytes` and
`none`:

```json
{"shared":{"frames":[{"name":"outer"},{"name":"inner"}]},
 "profiles":[{"name":"cost","type":"evented","unit":"bytes",
   "startValue":3,"endValue":80,"events":[
     {"type":"O","frame":0,"at":4},
     {"type":"O","frame":1,"at":6},
     {"type":"C","frame":1,"at":10},
     {"type":"C","frame":0,"at":10},
     {"type":"O","frame":1,"at":50},
     {"type":"C","frame":1,"at":53}]}]}
```

Result: one `aggregate` track with unit `bytes` (or `count` for `none`),
total 9, no marks, no notes.

| Position | Weight | Path |
| --- | --- | --- |
| 0 | 2 | `outer` |
| 2 | 4 | `outer > inner` |
| 6 | 3 | `inner` |

Only exclusive weight is recorded. The idle stretch from 10 to 50 is gone.

Example 4, track kinds side by side, pinned by a test:

```json
{"shared":{"frames":[{"name":"paint"}]},
 "profiles":[
  {"type":"sampled","name":"CPU","unit":"none","startValue":0,"endValue":2,
   "samples":[[0],[0]],"weights":[1,1]},
  {"type":"evented","name":"events","unit":"milliseconds","startValue":0,"endValue":1,
   "events":[{"type":"O","frame":0,"at":0},{"type":"C","frame":0,"at":1}]}]}
```

Result: track 0 `CPU` is `aggregate` / `count` with two records. Track 1
`events` is `intervals` / `time` with one record. The old test then checks
model behavior that depends on these kinds: the default track is 0, the
default track when a clock is required is 1, and a time range cannot be
applied to track 0.

## 7. Clock origin

- **SPEEDSCOPE-32** After the model has made all times relative (MODEL-9),
  the importer adds the file origin of SPEEDSCOPE-27 to the stored origin.
  The file origin is first rounded to whole nanoseconds, half away from
  zero. The stored origin is therefore the absolute position, in
  nanoseconds of the file's own clock, of tick 0, and it can be negative.
  Examples: 1,700,000,000,123,456,001 in example 1, and -1 in example 2.
- **SPEEDSCOPE-33** A file without timed profiles has file origin 0 and
  stored origin 0.

## 8. Notes

- **SPEEDSCOPE-34** One note exists, added when N > 0:
  `Positive sample weights rounded to zero nanoseconds (N)`. N counts the
  samples of SPEEDSCOPE-20 over all sampled profiles. The old test checks
  the exact text with N = 2.

## 9. Limits and rejections

- **SPEEDSCOPE-35**

  | Limit | Value | Old message |
  | --- | --- | --- |
  | frames in `shared.frames` | 500,000 | "too many speedscope frames" |
  | samples plus events, all profiles together | 4,000,000 | "too many speedscope samples or events" |
  | bytes in a frame's `file` | 65,536 | "speedscope source path exceeds 64 KiB" |
  | stack depth and open frames | 1,024 | model depth message |

  The model limits of MODEL-17 also apply. A sampled profile holds one path
  reference per sample in memory until its weights are read.
- **SPEEDSCOPE-36** Sampled inputs that must be rejected. The frame table
  has two frames, the first named `secret`; the profile is named `secret`
  and has `startValue` 0 and `endValue` 1. No message may contain `secret`.

  | `unit` | `samples` | `weights` | Reason |
  | --- | --- | --- | --- |
  | `bytes` | `[0]` | `1.00001` | not whole |
  | `none` | `[0]` | `1e-200` | not whole |
  | `none` | `[0]` | `18446744073709551616` | weight overflow |
  | `bytes` | `[0],[0]` | `18446744073709551615,1` | total overflow |
  | `none` | `[0],[0]` | `1` | fewer weights than samples |
  | `none` | `[0]` | `1,2` | more weights than samples |
  | `none` | `[0]` | `0` | nothing left, MODEL-12 |
  | `none` | `[0]` | `-1` | negative weight |
  | `none` | `[2]` | `1` | frame index outside the table |
  | `none` | `[0],[2]` | `1,0` | frame index outside the table, weight 0 |
  | `none` | `["secret"]` | `1` | frame index is not an integer |
  | `seconds` | `[0]` | `1e200` | time overflow |
  | `seconds` | `[0],[0]` | `1,-1e-80` | too small to represent, and negative |
  | `seconds` | `[0]` | `"secret"` | not a number |
  | `secret` | `[0]` | `1` | unknown unit |

  Accepted: `bytes`, `[0]`, `18446744073709551615` gives a total equal to
  the largest unsigned 64-bit value.
- **SPEEDSCOPE-37** Evented inputs that must be rejected. The profile has
  unit `nanoseconds`, `startValue` 0, `endValue` 10, and two frames both
  named `secret`. Every message must contain the word `speedscope` and must
  not contain `secret`.

  | `events` | Reason |
  | --- | --- |
  | `O` frame 0 at 0 | ends with an open frame |
  | `C` frame 0 at 0 | close with nothing open |
  | `O` frame 0 at 1, `C` frame 1 at 2 | close names another index, although both frames have the same name |
  | `O` frame 0 at 1.2, `C` frame 0 at 1.1 | out of order |
  | `O` frame 0 at -1, `C` frame 0 at 4 | before `startValue` |
  | `O` frame 0 at 0, `C` frame 0 at 11 | after `endValue` |
  | `O` frame 2 at 0, `C` frame 2 at 1 | frame index outside the table |
  | `X` frame 0 at 1 | unknown event type |
  | `O` frame 0 at `"secret"` | position is not a number |

## 10. Old tests covered

| Old test | Rules |
| --- | --- |
| `weights_have_no_clock_and_keep_empty_and_recursive_stacks` | section 5 example, SPEEDSCOPE-6, -12, -17, -19, -21, -23 |
| `ordered_events_preserve_shared_offsets_recursion_and_gaps` | example 1, SPEEDSCOPE-27, -29, -32 |
| `timed_modes_choose_a_clocked_lane_over_a_busier_aggregate` | example 4, SPEEDSCOPE-12 |
| `non_time_events_use_only_exclusive_weight` | example 3, SPEEDSCOPE-27, -29, -30 |
| `round_shared_signed_clocks_and_keep_zero_width_calls_as_marks` | example 2, SPEEDSCOPE-27, -30, -32 |
| `fractional_sample_periods_do_not_accumulate_rounding_drift` | SPEEDSCOPE-19 |
| `report_positive_samples_that_disappear_at_nanosecond_resolution` | SPEEDSCOPE-20, -34 |
| `changing_callers_do_not_reuse_stale_sample_prefixes` | SPEEDSCOPE-17 |
| `reject_unrepresentable_or_unpaired_sample_weights_without_echoing_input` | SPEEDSCOPE-36 |
| `reject_invalid_order_ranges_and_unbalanced_frame_indices` | SPEEDSCOPE-37 |
| `repeated_frames_obey_the_same_depth_limit_for_both_encodings` | SPEEDSCOPE-31 |

## Weaknesses and open questions

1. **Sampled profiles with a time unit lose their time axis.** Most
   speedscope exporters (py-spy, rbspy, perf conversions, Chrome CPU profile
   conversions) write `sampled` profiles whose weights are the gaps between
   consecutive samples. speedscope itself lays them out in file order from
   `startValue` in its time-order view. The old code calls them `aggregate`
   on purpose ("only timed events carry coordinates"), so time ranges cannot
   be selected on the most common kind of speedscope file. This follows the
   charter's "say only what was measured", but it is a real loss. Decide:
   keep `aggregate`, or make them `points` at the running sum from
   `startValue` with a note.

2. **`none` maps to `count`, never to `samples`.** A sampled profile with
   unit `none` is normally a sample count. The model has a `samples` unit.
   Which one is right for `sampled` + `none` is open.

3. **`$schema` is not checked**, and selection takes any object with
   `shared` or `profiles` (`import-json.md`, weakness 1). A wrong file gets
   speedscope errors.

4. **Evented profiles are strict.** One event out of order, one close that
   names the wrong frame, or one frame left open at `endValue` rejects the
   whole file, including its other profiles. Exporters that stop recording
   mid-call leave frames open. Proposal: close open frames at `endValue`
   with a note, and consider dropping only the bad profile.

5. **Profiles are assumed to share a clock.** The file origin is the
   smallest `startValue` of the timed profiles. Exporters that start every
   profile at 0 (one profile per thread, each on its own relative clock) are
   lined up at 0 as if they started together. The format does not say
   whether `startValue` is absolute.

6. **Units cannot be mixed on the origin.** The stored origin is in
   nanoseconds of "the file's clock", but a file may mix `seconds` and
   `nanoseconds` profiles whose zero points are unrelated. The old code
   treats all time units as one clock.

7. **Sub-unit weights are redistributed oddly** (SPEEDSCOPE-20): which
   sample receives a nanosecond depends on where the running total crosses a
   boundary. The total is right; single records are not. This only matters
   for weights below a nanosecond.

8. **`[no stack]` is an invented symbol.** It makes empty samples visible
   but it is not in the file. On a `points` track the model could carry the
   weight as a clock extension instead; on an `aggregate` track there is no
   such option.

9. **Gaps vanish on `bytes` and `none` evented profiles.** Positions are
   compressed, so the track cannot be compared with `startValue` and
   `endValue`. Zero-width calls also vanish there, while timed profiles keep
   them as marks.

10. **Zero-width calls with children** produce one mark per call at the
    same tick, parent and children alike, with no nesting information.

11. **`startValue` and `endValue` of sampled profiles are unused.** A file
    whose weights do not add up to `endValue - startValue` is accepted
    without a note.

12. **Frame strictness.** A fractional `line` (`11.0`) or a `name` of
    `null` is a positional error for the whole file. Negative lines are
    printed as they are. Lines are assumed to be in whatever base the
    exporter used; the format does not say.

13. **All frames count against the symbol limit** even if unused, and the
    500,000 frame limit is separate from, but equal to, the model's symbol
    limit.

14. **Errors in sampled profiles surface before errors in evented
    profiles**, whatever the file order, because evented profiles are
    replayed after all headers are read (they need the file origin first).
    The first error reported is therefore not always the first in the file.

15. **`activeProfileIndex` and the top-level `name` are ignored.** The
    default track is chosen by the model, not by the file.

16. **Time values keep 18 decimals below a nanosecond.** That precision is
    an implementation choice. The pinned facts are the examples: the
    3,000-sample sum, the 0.25/0.5/0.25 case, the 2.5 that rounds to 3, and
    the rejection of `1e-80`. A value such as `1e-30` seconds is rejected as
    "too small" although it is harmless; rounding it to zero would be
    kinder.

## Changes in the rewrite

The rules above record the old behavior. The new decoder keeps them
except where a rule below says otherwise. These rules win. They answer
weaknesses 1, 14 and 16, and parts of 8, 12 and 15. `model.md` wins over
both: a symbol is (name, module, file, line), not (name, detail).

- **SPEEDSCOPE-38** Replaces SPEEDSCOPE-6 and the word "detail" in
  SPEEDSCOPE-8 and SPEEDSCOPE-21. A frame's `file` is the symbol's file
  and its `line` is the symbol's line. The module is empty. `col` is
  checked for its type and then dropped. A `line` below 0 or above
  4,294,967,295 does not fit the model and is stored as 0, "not known";
  the file is not refused over it. Frames with equal name, file and line
  are one symbol, whatever their `col`. The symbol of an empty stack is
  `[no stack]` with nothing else.

  | Frame | Name | File | Line |
  | --- | --- | --- | --- |
  | `{"name":"λ","file":"src/ui.js","line":11,"col":0}` | `λ` | `src/ui.js` | 11 |
  | `{"name":"f","line":5}` | `f` | empty | 5 |
  | `{"name":"f","file":"a.js","col":3}` | `f` | `a.js` | 0 |
  | `{"name":"","file":"b.js","line":-4}` | `(anonymous)` | `b.js` | 0 |

- **SPEEDSCOPE-39** A frame name is demangled before it is interned
  (SYM-5, in place of MODEL-16). Two mangled Rust names that differ only
  in their hash are one symbol. SPEEDSCOPE-5 looks at the name as it is
  written.
- **SPEEDSCOPE-40** The decoder receives the whole document and finds
  `shared`, `profiles` and `activeProfileIndex` itself (JSON-39), so it
  reads the same whether selection chose it or a caller named it. It
  walks the top-level object to its end first. A syntax error anywhere
  in the document, a top level that is not an object, or anything after
  it (JSON-14) is a positional error for `speedscope file`. Then
  JSON-10 applies. A `shared` or `profiles` that is `null` is absent
  (JSON-6). So is a `samples`, `weights` or `events` of a profile. When
  a frame, a profile or an event lacks a required member, the position
  reported is the opening brace of that object.
- **SPEEDSCOPE-41** Replaces the first row of SPEEDSCOPE-12 and the
  paragraph under its table. A `sampled` profile with a time unit is a
  `points` track with unit `time`, on the shared clock.
  - Sample `k` stands at `startValue` plus the exact sum of the weights
    before it. Its tick is that value rounded as SPEEDSCOPE-27 rounds
    the place of an event. Its weight is the weight of SPEEDSCOPE-19.
  - The file origin of SPEEDSCOPE-27 is the smallest `startValue` of
    all profiles with a time unit, sampled or evented.
  - A sample that leaves no record declares its tick (CLOCK-5), so the
    clock still covers it. That is a sample with an empty stack, or one
    whose weight is 0 after SPEEDSCOPE-19. There is no `[no stack]`
    symbol on the clock: the weight of an empty stack moves the samples
    after it and is charged to nothing. SPEEDSCOPE-21 still holds for
    `bytes` and `none`, which have no clock to carry it.
  - When any sample was placed this way, one note is added: `Sampled
    profiles hold no timestamps. Each sample is placed at startValue
    plus the weights before it.`
  - `endValue` is still only validated (weakness 11).

  Why. The file gives an order and a weight per sample and no
  timestamp, so any position is derived. This one is the format's own:
  speedscope lays the samples out in file order from `startValue`, each
  as wide as its weight, and the common exporters write the gap between
  consecutive samples as the weight (weakness 1). A point says less
  than an interval would: the sample was seen at that instant with that
  weight, and nothing is claimed about the time until the next one
  (charter, principle 1). A file whose samples were merged by stack has
  no order in time, and a writer that leaves samples out compresses the
  axis. The decoder cannot tell such a file from one in time order,
  which is why the note is there.

  The example of section 5 now gives, for `main`: `points` / `time`,
  total 500,000,000, records (0, 125,000,000, `root > λ > λ`) and
  (130,000,000, 375,000,000, `[idle]`), origin 42,000,000,000 and
  duration 130,000,001. The empty stack of 5 ms is the gap before
  `[idle]`. `allocations` is unchanged.
- **SPEEDSCOPE-42** Replaces SPEEDSCOPE-32. The model keeps the origin
  itself (CLOCK-2), a decoder cannot move it, and a tick is not
  negative.
  - File origin at or above zero: a tick is the file origin rounded
    half up to whole nanoseconds, plus the rounded difference of
    SPEEDSCOPE-27. The profile's origin is then the absolute position of
    its earliest record, mark or declared tick on the file's clock, as
    before. Example 1 keeps 1,700,000,000,123,456,001.
  - File origin below zero: a tick is the rounded difference alone, so
    tick 0 is the file origin. One note is added: `The file's clock
    starts below zero. Times are counted from its earliest startValue.`
    Example 2 has origin 0 and this note, where the old code stored -1.
  - A tick that does not fit unsigned 64 bits: "speedscope clock range
    or weight overflow".
- **SPEEDSCOPE-43** Replaces the part of SPEEDSCOPE-2 about
  `activeProfileIndex`. When it is a JSON integer, written without
  fraction or exponent, that names a profile by its position from 0,
  that profile's track is the preferred track (TRACK-10). If the track
  is removed for being empty there is no preferred track. Any other
  value, of any type, is ignored: a hint is no reason to refuse a file.
  The top-level `name` is still ignored.
- **SPEEDSCOPE-44** Replaces the "too small" case of SPEEDSCOPE-14.
  A time is rounded half up at the 18th decimal below a nanosecond and
  is never refused for being small. `1e-80` seconds is 0. A weight that
  is written as more than zero and is 0 after this rounding counts for
  the note of SPEEDSCOPE-34. A time is "too large" when its magnitude in
  nanoseconds is above 18,446,744,073,709,551,615; a `bytes` or `none`
  value above that is "speedscope clock range or weight overflow".
- **SPEEDSCOPE-45** Answers weakness 14. Profiles are read in file
  order and the first profile that has a flaw ends the import with that
  flaw. Within one profile the header is checked first, in this order:
  syntax and types of its members, missing members, `type`, `unit`,
  `startValue` and `endValue`, the missing `samples`, `weights` or
  `events`, then what the model refuses about the track. Then its
  samples or events in order. The frame table is read before all
  profiles. The headers of all profiles are read before the first
  sample, because they give the file origin, but a flaw found there
  waits until the profiles before it were read to their end.
- **SPEEDSCOPE-46** Settles SPEEDSCOPE-10, SPEEDSCOPE-14 and
  SPEEDSCOPE-25, which disagree about a value that is not a number. A
  `startValue`, `endValue`, weight or `at` that is not a JSON number is
  a positional error (JSON-26, JSON-27) for `speedscope profiles`,
  `speedscope weights` or `speedscope events`. "invalid or overflowing
  speedscope time" is left for a number that is too large. A weight
  written with a leading `-` is negative, `-0` included (JSON-24).
- **SPEEDSCOPE-47** Replaces the last sentence of SPEEDSCOPE-35.
  `samples` and `weights` are read side by side, one stack and one
  weight at a time, and nothing is kept per sample. Of pair `k` the
  stack is read first. Unequal lengths are found when one list ends
  before the other, so after any flaw in the pairs before that point.
  The path of every sample is interned, also when its weight is 0, so
  the depth limit applies to it too.
- **SPEEDSCOPE-48** The limits of SPEEDSCOPE-35 on frames, on samples
  plus events and on the bytes of a `file` belong to the decoder and are
  fixed. The limits of the model are the caller's (`model.md`, Limits)
  and their messages are the model's. Every profile counts as a track
  when its header is read, empty or not, and the header is all that is
  held of a profile, so the track limit bounds that memory.

Still open: `none` as `count` or `samples` (weakness 2), the unchecked
`$schema` (3), strict evented profiles (4), profiles that do not share
a clock or a unit (5, 6), which sample receives a sub-nanosecond (7),
`[no stack]`, vanished gaps and vanished zero-width calls on `bytes`
and `none` profiles (8, 9), marks without nesting (10), the unused
`endValue` of sampled profiles (11), strict frame members (12), unused
frames as symbols (13) and the top-level `name` (15).
