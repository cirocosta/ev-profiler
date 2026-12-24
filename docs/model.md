# The model: what a recording is and what the numbers mean

`ev-profiler` reads every format into one model: a recording made of
tracks, each a series of samples that carry a weight and a call path.
Every answer is computed from a selection of it: some tracks, a part of
the clock, optionally a filter on the stacks. This document defines
those words and how each printed number follows from them. Examples are
real output, cut to the lines discussed. See [cli.md](cli.md) for
commands and options, [json.md](json.md) for the machine form, and
[formats.md](formats.md) for what each format provides.

```mermaid
flowchart LR
    R[recording] --> T[tracks]
    T --> S["samples: position, weight, call path"]
    T --> M[spans and marks]
    S --> SEL["selection: tracks, range, windows, filter"]
    M -->|"occurrences become windows"| SEL
    SEL --> C["costs: own and total"]
    C --> A["top, tree, callers, stacks, diff, flame graph"]
```

## Vocabulary

| Term | Meaning |
| --- | --- |
| Recording | One file once it is read: tracks, functions, call paths, one clock, notes. Nothing in it changes afterwards. |
| Track | One series of measurements: a thread, a lane of events, or one value type of a profile. It has a name, a kind, a unit and optionally an event, which says what was counted when the unit does not (`cycles:u`, `alloc_space`). Tracks are numbered from 1 in the order of the recording. |
| Sample | One measurement on a track: a position, a weight above zero (an unsigned 64-bit integer in the unit of the track), and a call path of at least one function. |
| Call path | The physical frames on a stack, outermost caller first. A path is its parent path plus one frame site, so a shared prefix is stored once. A logical call path ignores sampled locations and keeps the sequence of functions; recursion stays at its original depth. |
| Frame site | A logical function and, when recorded, the observed source file and line of the instruction or call site. Sampled locations are not part of function identity. When no observed location exists, source queries use a known function definition location. |
| Function | `name`, `module` (binary, library, script or event category), and the `file` and `line` of its definition when known. [Perf with source lines](formats.md#perf-script) instead retains sampled locations on frame sites, leaving the function's definition location unknown. Empty or 0 means the recording did not say. Two functions are the same one when all four are equal and their names have the same origin (literal or synthesized address). The Instruments reader also keeps apart two that come from two source files with the same path. `diff` matches functions by name, module and name origin. Span names and mark labels are stored with the functions, and the `N functions` of the first output line counts them all, with or without a cost in the selection. |
| Span | One time a named thing was open on an `intervals` track: a frame, a phase, a signpost interval. It has a name, a start, an end, and optionally a label: text the recording gives this one span, such as `serial=60`. |
| Mark | A named instant on a track that has a clock. It has no weight. |
| Thread | The `pid`, `tid` and process name of a track, where the format states them. Two tracks are of one thread when both state a `tid`, the `tid`s are equal and the `pid`s are equal. |
| Thread CPU | On a track with a clock, where the format has it: for each sample, the CPU time the thread used since the sample before. JSON reports it per track. It never enters a cost. |
| Note | A sentence from the reader about how the file was read. `summary` and `report` print the notes; JSON always carries them. |
| Tick | One nanosecond on the clock of the recording. Tick 0 is the earliest instant the recording holds; JSON gives its original value as `origin_ns`. |

### Kinds and units

| Kind | A sample says | Position | Weight | A record is called | `--range`, `--during` |
| --- | --- | --- | --- | --- | --- |
| `intervals` | the leaf of the path ran alone from here, for this long | start tick | length in ticks; the unit is always `time` | interval | yes |
| `points` | the path was observed at this instant | the tick | a statistical cost in the unit of the track; for `time` the output adds `Time is the statistical weight of samples, not a measured duration.` | sample | yes |
| `aggregate` | the path added up to this much | none: no clock | a cost in the unit of the track | stack | refused: `a range needs a clock`, `a span needs a clock` |

| Unit | A weight is | Printed as (JSON carries the exact integer) |
| --- | --- | --- |
| `time` | nanoseconds | the largest of `ns`, `us`, `ms`, `s` that leaves a whole part, with two decimals rounded half up, in integers: `999 ns`, `8.13 ms`, `1.75 s` |
| `bytes` | bytes | `B`, `KiB`, `MiB`, `GiB` in steps of 1024, rounded the same way: `193.31 MiB` |
| `count` | occurrences of something, such as objects | a plain integer |
| `samples` | observations | a plain integer |

## What a valid recording is

Every format goes through the same checks, so these facts hold for any
recording that opens.

| Fact | Detail |
| --- | --- |
| One clock | All tracks with a clock share it. It starts at tick 0, and its length (`100 ns recorded`) is the largest end on any of them: the end of an interval, or one past the tick of a point, of a mark, or of an instant that the file states without a cost. |
| Order | Samples and marks of a track are in order of position. Equal positions keep the order of the file. |
| No overlap | The intervals of one track do not overlap. A file that says otherwise is refused. |
| Spans nest | An `intervals` track holds spans or plain intervals, never both. Two spans of a track are apart (they may touch) or one lies inside the other. Of two with the same range, the first in the file is the outer. |
| Derived samples | On a track of spans, the innermost open span runs alone at every tick. A span gets one interval for each stretch of its range that no span inside it covers; its call path is the names of the spans around it, then its own. The weight of the track is the time a span was open, not the length of the clock (`chrome/node.trace.json`: `80.12 ms recorded`, weight `8.13 ms`). |
| Crossing spans | A span that starts inside another and ends after it cannot be on that track. The readers put it on a further track of the same thread (its name carries `overlap 1` or `signposts 2`) and add a note. The tracks of one thread can then add up to more than its time. |
| Empty tracks | A track with no sample and no mark is left out before the tracks are numbered. A recording with no track left is refused: `no samples, intervals or marks that can be used`. |

## Selection

| Part | Option | Rule |
| --- | --- | --- |
| Tracks | `--track` | Several tracks must agree in kind, unit and event; their samples add up. `all` is the default track and every other track that agrees with it. |
| Default track | no `--track` | The one the format prefers, if it names one; otherwise the track with the most samples, then the most marks, then the lowest number. With `--range` or `--during` only tracks with a clock are candidates. With `--during`, the `points` tracks of a thread that has the span are tried first, by the same rule. |
| Range | `--range` | Half-open, `[start, end)`, in ticks. Without it: the whole clock, also for a track that starts late. The end is cut to the end of the clock; a range with nothing left is an error. A range that holds no sample is valid and weighs 0. |
| Windows | `--during NAME` | The chosen occurrences of a span (see below), each cut to the range. Occurrences that overlap become one window; two that only touch stay two. Costs add up over all windows. |
| Filter | `--focus`, `--ignore` | `--focus TEXT` keeps the samples whose call path has, at any depth, a function whose name contains TEXT; `--ignore TEXT` drops them. The match is a case-sensitive substring of the name only: `--focus a` keeps every stack through `main`. The filter is applied last. |

The `Selection:` line gives the records that count (each once), the
marks inside, and the weight. With a filter, the `Filter:` line gives
what it kept: `7 of 108 samples, 6.48% of the weight`. Marks, coverage
and the rows of `spans` are counted before the filter.

### How a sample counts in a range or window `[a, b)`

| Kind | The sample occupies | It counts when | Weight counted |
| --- | --- | --- | --- |
| `points` | the tick `at` | `a <= at < b` | all of it, or none |
| `intervals` | `[at, at + weight)` | the two ranges share a tick | the ticks inside `[a, b)` |

A sample that reaches into two windows adds the part inside each to the
weight and is one sample in the count. The file below has a `points`
track (samples of 20 ns at 0, 20, 40, 60, 80), a track with two spans
`tick` (`[40, 60)` and `[70, 85)`), and a track with the span `work`
(`[0, 100)`) around `inner` (`[50, 80)`).

```json tiny.speedscope.json
{"$schema":"https://www.speedscope.app/file-format-schema.json","shared":{"frames":[{"name":"main"},{"name":"a"},{"name":"b"},{"name":"tick"},{"name":"work"},{"name":"inner"}]},"profiles":[
 {"type":"sampled","name":"cpu","unit":"nanoseconds","startValue":0,"endValue":100,"samples":[[0,1],[0,1],[0,2],[0,1],[0,2]],"weights":[20,20,20,20,20]},
 {"type":"evented","name":"phases","unit":"nanoseconds","startValue":0,"endValue":100,"events":[{"type":"O","frame":3,"at":40},{"type":"C","frame":3,"at":60},{"type":"O","frame":3,"at":70},{"type":"C","frame":3,"at":85}]},
 {"type":"evented","name":"work","unit":"nanoseconds","startValue":0,"endValue":100,"events":[{"type":"O","frame":4,"at":0},{"type":"O","frame":5,"at":50},{"type":"C","frame":5,"at":80},{"type":"C","frame":4,"at":100}]}]}
```

```
$ ev-profiler top tiny.speedscope.json --during tick
Selection: track 1, 2 windows (35 ns): 2 samples, 40 ns
Coverage: 2 of 2 windows hold samples; the samples weigh 114.29% of the windows' time
$ ev-profiler top tiny.speedscope.json --during tick --track 3
Selection: track 3, 2 windows (35 ns): 3 intervals, 35 ns
    own    own%  total   total%  function
  20 ns  57.14%  20 ns   57.14%  inner
  15 ns  42.86%  35 ns  100.00%  work
```

On track 1 the points at 40 and 80 count whole; the point at 60 is
outside `[40, 60)`. On track 3 `inner` gives 10 ns to each window and
is one of the 3 intervals.

## Cost

| Cost | Of a call path | Of a function |
| --- | --- | --- |
| own | the weight counted from the selected samples that have exactly this path | the sum of the own costs of all paths that end in it |
| total | its own cost plus the totals of the paths that extend it by one function | the sum of the totals of the paths that end in it and hold it nowhere further out |

A stack therefore counts once in the total of a function, however often
the function is on it. The weight of the selection is the sum of all
own costs, and the total of the row `(all)` of `tree`. Totals overlap
and do not add up.

```
$ printf 'main;f;g;f 4\nmain;f 2\nmain;g 1\n' | ev-profiler top - --format folded
Selection: track 1, all of it: 3 stacks, weight 7
  own    own%  total   total%  function
    6  85.71%      6   85.71%  f
    1  14.29%      5   71.43%  g
    0   0.00%      7  100.00%  main
```

`f` is twice on the first stack and its total is 6, not 10. In `tree`,
the path `main;f` has own 2 and total 6; `main;f;g;f` has own 4.

A share is a part of the weight of the selection, after the filter. It
is computed in integers to a hundredth of a percent, rounded half up. A
part above zero never prints as `0.00%` but as `<0.01%`, and a part
below the whole never prints as `100.00%` but as `99.99%`.

| Order | Rows by | Ties by ("stored first": the order in which the reader stored the functions or paths, the same on every run) |
| --- | --- | --- |
| `--sort own` (default) | own cost, largest first | total, largest first; then stored first |
| `--sort total` | total cost, largest first | own, largest first; then stored first |
| `--sort name` | name, ascending by bytes | module, file, line; then stored first |
| children in `tree` | total, largest first | first stored logical path, independent of which source sites are selected |

With `top --by module`, `--by file` or `--by line`, the own cost of a group is the
sum over its frames, and its total counts a stack once, however many
frames of the group are on it. `functions` counts distinct logical
functions with cost in that group; a function may contribute to
several source groups. Functions without the grouping module or file form the group
`(unknown)`; for line groups an unknown file also implies an unknown
line, since a number alone cannot locate source code.
Groups go in the same orders, with their name (and numeric line for
line groups) as the last tie-break.

## Callers and stacks

`callers` starts at each function that has an own cost; a first-level
row weighs that own cost. A row below it is the caller one step further
out and weighs the own cost of the stacks that reach the function
through this chain: on the input above, `f` (6) is called by `g` (4)
and by `main` (2). A stack whose outermost caller is a row adds no row
below it, so the rows under a row can add up to less than it. Rows of
one level go by weight, largest first, then stored first. `stacks`
lists whole call paths by own cost in the same order, leaf first.

## Spans, occurrences and coverage

An occurrence of a name on a track is a span of that name that does not
lie inside another span of that name. Only the name is compared. Its
length is its end minus its start. `spans FILE` lists each name with
the number of its occurrences, their time together, the shortest and
the longest.

With `--during NAME`, occurrences are numbered from 1 in order of start
(of two that start together, the lower track first) over the tracks
that are used: those of the thread of a selected track when that thread
has the span, otherwise every track that has it. `--nth`, `--longer`
(length at least), `--labelled` (label equal) and `--slowest` (the N
longest of what the others leave; of two equally long, the earlier)
choose among them.

```
$ ev-profiler top frames.xml.gz --during paint --longer 4ms
Selection: track 1, 12 windows (108.01 ms): 108 samples, 108.00 ms
During: 12 of 120 occurrences of "paint" on track 2: at least 4.00 ms
Coverage: 12 of 12 windows hold samples; the samples weigh 99.99% of the windows' time
```

`During` gives how many occurrences were chosen and found. `Coverage`
says what the selected tracks recorded inside the windows.

| Part of the line | Meaning |
| --- | --- |
| `N of M windows hold samples` | M windows after merging and cutting; N hold at least one sample of a selected track |
| `, N hold none` (`holds` for one) | no sample, but the window overlaps the stretch from the first sample to the end of the last one of the selected tracks |
| `, N lie before the first or after the last of the samples` | no sample, and outside that stretch: the recorder was not running, or the thread had nothing to sample |
| `, N more lie outside the range` | chosen occurrences that do not reach into the range; they are not among the M |
| `; the samples weigh P% of the windows' time` | `points` tracks of unit `time` only: the weight held over the length of the windows (108,000,000 of 108,013,833 ns above) |

P can exceed 100%, because a point counts whole wherever it stands in a
window. A low P, or windows that hold none, means the answer rests on
few samples. `spans FILE --during NAME` lists the chosen occurrences
with the samples and weight each holds. A sample that reaches into two
of them is in both rows, so the rows can add up to more than the
selection.

## The flame graph layout

The layout is computed from the costs of a selection and nothing else.
Its axis is weight, not time. A bar is one call path with a cost: it
starts at an integer offset and is as wide as the total of the path, so
the whole graph is as wide as the weight of the selection. Row 0 holds
the outermost callers. The children of a bar lie on the next row from
its left edge, largest total first, then stored first; what they leave
free at its right is the own cost of the path. Two paths that end in
one function are two bars, and another selection moves every bar.

## Limits

A limit bounds one table of a recording: samples and marks, spans,
functions, call paths, frames in one call path, tracks, bytes of names.
[formats.md](formats.md) has the values. A recording that exceeds one
is refused whole, and the message names the limit: `the recording
exceeds 1024 frames in one call path`. Nothing is cut short to fit.
Only notes are: a note past the 32nd, or one above 4096 bytes, is
dropped silently.
