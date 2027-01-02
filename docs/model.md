# How a profile becomes an answer

A profile does not say "the program was slow". It contains measurements, and those measurements only make sense with their unit, collection method and selected scope. EV Profiler normalizes recordings into an immutable data model; this guide defines the numbers reported by every query.

```mermaid
flowchart LR
    P[Profile] --> T[Tracks]
    T --> S[Samples: weight, position, stack]
    T --> W[Spans and marks]
    S --> A[Selection]
    W --> A
    A --> C[Costs and coverage]
    C --> Q[Query result]
```

## Tracks and measurements

A track is a series of measurements. It might represent a thread, an event lane or one value type within a profile. It has a name, kind, unit and optional event (for example `cycles:u` or `alloc_space`). Track numbers start at one. Sample weights are positive unsigned 64-bit integers; the unit determines their meaning. Every sample has a nonempty call path.

| Kind | What one record means | Clock position | Time window selection |
| --- | --- | --- | --- |
| `points` | A stack observed at an instant, with statistical weight | Instant | Yes; count the entire weight when inside the window |
| `intervals` | The leaf ran alone for a duration | Start; weight is length | Yes; count only the overlapping duration |
| `aggregate` | A stack accumulated some cost | None | No; it has no clock |

The units are `time` (ns), `bytes`, `count` (such as allocated objects), and `samples` (observations). Formatting uses integer rounding: two decimals half up for time (ns/us/ms/s) or bytes (B/KiB/MiB/GiB) at the largest unit with a whole part; count and samples are plain integers. JSON retains exact integer weights. A point with a time weight is not an interval of actual execution. Track CPU time, where available, is CPU time since the previous observation and is reported separately; it does not enter a cost.

All timed tracks share a nanosecond clock normalized to zero. `origin_ns` preserves the original clock origin. The recording end is the maximum interval end or one past the latest point, mark or stated instant. Equal-time samples and marks preserve file order. A span names an open interval, optionally labelled (for example `serial=60`); a mark names an instant and has no weight. Where present, `pid`, `tid` and process name describe a thread; matching a thread requires both tracks to state the same tid and equal pid. In a Firefox file the thread that holds a marker is known without them, so its spans and its samples match also when its tid is missing, is no integer (`44.1`) or is shared. Across two files only the ids match.

A span track contains nested or disjoint spans, not a mixture of spans and plain intervals. The innermost open span contributes the exclusive interval at any instant, with its enclosing spans as callers. Equal ranges use file order for nesting. Crossing spans are placed in additional tracks of the same thread with an overlap note; their combined weights can exceed elapsed time. Plain intervals in one track may not overlap. Tracks with no samples or marks are removed before numbering, and a profile without usable tracks is rejected. Import notes explain unusual input or gaps.

## Functions, source sites and call paths

A function is identified by its name, module (binary, library, script or category), definition file and line when known, and name origin (literal or synthesized address). Instruments can additionally distinguish different source identities that have the same path. Missing locations are empty or zero. Span names and mark labels also occupy function identities; the header's function count includes these, not only the selected hot functions.

A physical frame site pairs the logical function with an observed file and line, when the recording supplies them. It can also retain positive recorder-reported inline evidence independently of the source location. The same logical function and location may occur in both inline and unmarked contexts; the physical paths remain distinct, while logical queries aggregate them. An absent marker does not establish that a call was not inlined. A physical call path stores a parent path plus one frame site; common prefixes are shared. Logical call paths ignore sampled sites but keep recursive depth. In particular, `perf script` with source lines records observed locations, not definitions. A source query uses a known definition location only when there is no observed location. Comparing functions across recordings uses name, module and name origin rather than definition location.

## Select before counting

Queries operate on a selection rather than the entire input by default.

| Component | Rule |
| --- | --- |
| Tracks (`--track`) | Multiple tracks must have matching kind, unit and event. `all` selects the preferred/default track and every compatible track. |
| Default track | Format preference, otherwise most samples, then marks, then lowest track number. Range or span selection restricts to timed tracks. With `--during`, prefer a track whose thread provides the named span: the preferred track of the format if it is one of these, then point tracks, then interval tracks that hold recorded stacks and not spans. |
| Range (`--range`) | Half-open `[start, end)`; without a range, use the whole clock. Clip to the recording end; reject a range with no remaining time. An empty selection of measurements is valid and weighs zero. |
| Windows (`--during`) | Clip chosen occurrences to the range. Merge overlapping occurrences, not merely touching ones. |
| Stack filter (`--focus`, `--ignore`) | Names are matched by case-sensitive substring at any depth, not by source path. Apply the filter after the clock. |
| Skipped frames (`--skip`) | Leave frames out of the stacks that the filter kept. Selects nothing: samples and weight stay as they are. |

The `Selection` line counts contributing records once and shows their total weight. With a stack filter, `Filter` reports what was retained. Marks, span rows and time-window coverage are evaluated before stack filtering.

### Example: point samples versus intervals

The following synthetic recording contains timed points, two `tick` spans and a nested pair of named intervals. It is intentionally tiny so that the overlap arithmetic is visible.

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

The 20 ns points at ticks 40 and 80 count whole even though the two windows cover only 35 ns; the point at 60 is excluded by the half-open boundary. For track 3, `inner` contributes 10 ns within each window but counts as one interval. An interval that reaches several windows counts each intersection in the weight and is counted once overall.

## Own and inclusive cost

**Own** cost of a path sums selected measurements with that exact path. **Total** (inclusive) cost includes every descendant path. The root `(all)` in a call tree therefore has the selection's total weight. A function's own cost sums paths that end in that function. For inclusive function cost, count a stack once if it contains the function at any depth. Recursion does not multiply it.

```
$ printf 'main;f;g;f 4\nmain;f 2\nmain;g 1\n' | ev-profiler top - --format folded
Selection: track 1, all of it: 3 stacks, weight 7
  own    own%  total   total%  function
    6  85.71%      6   85.71%  f
    1  14.29%      5   71.43%  g
    0   0.00%      7  100.00%  main
```

The first stack contains `f` twice, but its weight counts once towards the inclusive cost of `f`. The total is 6, not 10. In a call tree, `main;f` has own 2 and total 6, while `main;f;g;f` has own 4. Total rows can overlap; do not sum them. Shares use the selection's weight after filtering, computed to hundredths of a percent with integer half-up rounding. A nonzero sub-hundredth share prints `<0.01%`; a share below the whole does not round to `100.00%` (it prints `99.99%`).

| Ranking | Primary | Tie order |
| --- | --- | --- |
| `--sort own` | Own descending | Total descending, stored order |
| `--sort total` | Total descending | Own descending, stored order |
| `--sort name` | Name by byte order | Module, file, line, stored order |
| `tree` children | Total descending | First stored logical path (independent of selected sites) |

`top --by module`, `--by file`, and `--by line` group physical frames, using source sites or appropriate definition fallback. Own cost is summed per group and an inclusive group counts each matching stack once. A logical function can contribute to multiple source groups; `functions` counts distinct logical functions with cost in that group. Missing grouping information forms `(unknown)`; a line number alone without a file is not a known source location. Groups use the same ranking with group name and numeric line as final ties.

`top --by inline` uses positive recorder-reported inline evidence on physical frame sites. The same logical function can belong to both `recorded_inline` and `unknown` (no positive evidence). Own weights partition the selection by leaf context. An inclusive weight counts a stack once if any frame has that class; a mixed stack contributes to both inclusive weights but repeated inline frames do not multiply it. These are selection weights, not number of calls, execution time of an inline expansion, or verified machine identity.

`callers` starts from a function's own cost and walks from callee to caller, allocating that cost to the matching caller chains. When a stack ends at a row's outermost caller there is no deeper row, so child rows need not add to the parent. For the folded example `f` has own 6, with callers `g` (4) and `main` (2). `stacks` ranks complete paths by own cost, leaf first. Caller rows and stacks rank by weight then stored order.

### Leave frames out

`--skip` takes the frames of some modules or functions out of every selected path before costs are summed. The frames around one that is left out become neighbors, and paths that are then the same are one path. So the own cost of a skipped function goes to the nearest frame further out that is left, and no weight is lost:

```text waits.folded
main;take;lock;futex 5
main;take;syscall;futex 2
main;take 1
futex 1
```

```
$ ev-profiler tree waits.folded --skip function:futex --skip function:lock --skip function:syscall
Selection: track 1, all of it: 4 stacks, weight 9
Skip: function "futex", function "lock", function "syscall": 3 functions left out of the stacks; their own cost was 88.89% of the weight

Call tree (3 of 3 paths, down to 1% of the selection)
  total   total%  own  function
      9  100.00%    -  (all)
      8   88.89%    -    main
      8   88.89%    8    > take
      1   11.11%    1    [skipped]
```

A path that loses every frame is the single path `[skipped]`. It differs from `[no stack]`, which is a sample that the recorder had no stack for. Every grouping of `top` and `diff` has it as a group of that name, apart from `(unknown)`, since what it lost was recorded. A recording can have a function named `[skipped]` itself, for example folded stacks that `--skip` wrote. It stays apart from the stacks that are skipped now, so `top` and `tree` then list two rows of that name. In JSON the row of the stacks that are skipped now has `"skipped": true`, and text does not tell them apart. Folded stacks hold names only: after `folded --skip` and reading the result, both are one recorded function. Filters are evaluated on the recorded paths, so `--focus futex --skip function:futex` keeps the stacks that reach `futex` and charges what called it. Recursion is judged on what is left. Source-line and inline evidence is that of the frame that is left, so own cost that moved counts at the line of a call, at the line where the caller is defined, or as unknown, whichever that frame has; the evidence states how much moved, over all of its classes together. Inclusive cost of the functions that remain is the same as without `--skip`. The header still counts the functions of the whole recording.

## Spans and coverage

A span occurrence is a named interval not nested within another span of the same name on that track. `spans` lists names with occurrence count, total lengths, shortest and longest. `--during NAME` chooses occurrences from the selected tracks' threads when those threads have the name, otherwise all matching tracks. Where a file lists threads, as Firefox profiles do, the entry of a track is its thread. An entry without the name takes the occurrences of entries that state the same process and thread id, or the same thread id where neither states a process. That is a match of ids and no proof of one thread: an id can be used again, and some files give several threads the same. `During` names the tracks that were used. Number them by start time (lower track number for ties), from one. `--nth`, `--longer` (inclusive lower bound), and `--labelled` (exact label) narrow the set. `--slowest N` then keeps the longest of those remaining, earliest first for equal lengths.

```
$ ev-profiler top frames.xml.gz --during paint --longer 4ms
Selection: track 1, 12 windows (108.01 ms): 108 samples, 108.00 ms
During: 12 of 120 occurrences of "paint" on track 2: at least 4.00 ms
Coverage: 12 of 12 windows hold samples; the samples weigh 99.99% of the windows' time
```

`During` shows selected versus available occurrences. `Coverage` reports how much observation exists: number of windows with one or more samples, empty windows inside the span from first to last sample, empty windows outside that span, and chosen occurrences entirely outside the selected range. For time-weighted points it also divides sample weight by window duration. This ratio can exceed 100% because whole samples are counted at their timestamps. It is not CPU utilization. Low coverage means conclusions rest on less observation. `spans FILE --during NAME` reports individual occurrences; overlapping occurrences can each count the same sample in their individual rows, while the merged selection counts it once.

### Comparing per occurrence

`diff --each` divides the weight of a selection, and every cost in it, by its counted occurrences. An occurrence counts when it reaches into the range and into the time from the first to the last sample of the selected tracks. One that the range cuts counts as one. One inside that time without a sample counts as well: its weight is zero, as observed. One outside of it is left out, because nothing was recorded there and missing data is not zero.

The weight is that of the merged windows. Where occurrences overlap, which needs spans on several tracks, a sample that they share is in the weight once, and the mean can be less than the average of the rows of `spans`. With several selected tracks the weight is that of all of them during the occurrences. The answer says how many start while an earlier one is open. Stack filters change the weight and not the number.

The mean of time-weighted samples is not a measured duration: compare it with the lengths that `spans` lists. Few occurrences hold few samples, so a mean of them is a rough one.

The order is exact: with costs `b` of `m` and `a` of `n` occurrences, rows are ranked by `|a*m - b*n|`, which is the change of the mean times `m*n`. Only text rounds, each mean and each change once, so a change can differ from the difference of the two printed means in the last digit.

## Flame layout and limits

A flame graph's horizontal axis is weight, not a recording clock. The root is the selection weight. A bar represents one call path and is as wide as its total weight. Children are placed on the next level from left to right in total-descending order then stored order, leaving the parent's own cost on the right. The same logical function can appear in several call paths; changing selection can rearrange the graph.

Every imported profile has [resource limits](formats.md#limits) for records, spans, functions, paths, depth, tracks and names. Exceeding a limit rejects the recording rather than truncating its measurements. Reader notes alone are bounded and silently dropped after 32 notes or above 4096 bytes per note.

See [the CLI reference](cli.md) and the [JSON contract](json.md) for the output forms.
