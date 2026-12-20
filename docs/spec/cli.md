# The command line and its output

This spec defines the new command line: its commands, how a selection is
named, and the text and JSON it prints. It replaces the old flags
recorded in `cli-old.md`. What the old tool printed is recorded in
`output-summary.md`, `output-report.md` and `compare.md`; this spec says
which of their weaknesses it answers.

Rule ids are stable. Tests cite them as `CMD-n` (commands and options),
`PICK-n` (track and range), `TEXT-n` (the human form), `JSON-OUT-n` (the
machine form) and `DIFF-n` (comparison).

Recording (`record`), the frame recording commands and the viewer are
later milestones and are not in this spec.

## Principles

- One selection, one answer. Every command computes from one selection:
  tracks, a range, an optional filter. Text and JSON are two renderings
  of the same result value, so they cannot disagree.
- Text is for a person at a terminal. It may round, shorten and align.
- JSON is for a program. It carries exact integers and raw strings, and
  it is versioned. No fact exists in text only.
- Nothing is cut silently. Where rows are left out, the output says how
  many.

## Commands

**CMD-1.** The program is `ev-profiler COMMAND [OPTIONS] [FILE...]`.

| Command | Files | Prints |
| --- | --- | --- |
| `summary` | 1 | the recording, the selection, the hottest functions |
| `top` | 1 | functions by cost |
| `tree` | 1 | the call tree, heaviest first |
| `callers` | 1 | hot functions with the chains of callers that lead to them |
| `stacks` | 1 | the call stacks with the largest own cost |
| `spans` | 1 | the names of the spans of the recording; with `--during`, the occurrences of one |
| `diff` | 2: before, after | what changed between two selections |
| `report` | 1, or 2: before, after | a Markdown document about one selection, or about what changed between two |
| `folded` | 1 | the selection as folded stacks |
| `formats` | 0 | the names of the input formats |
| `help` | 0 | usage |

**CMD-2.** When the first argument is not a command name, the command is
`summary` and the argument is its file. A file whose name is a command
name is given as `ev-profiler summary NAME` or `./NAME`.

**CMD-3.** `-h` and `--help` anywhere print usage and exit 0.
`--version` prints `ev-profiler VERSION` and exits 0. Usage and version
go to standard output.

**CMD-4.** A file named `-` is standard input. At most one file of a
command may be standard input.

**CMD-5.** Options may stand before, between or after the files.
`--name value` and `--name=value` are the same. `--` ends the options.
An option that is not known, an option without its value, an option
given twice (except `--alias`), an option that the command does not
take, or a wrong number of files is a usage error. `report` takes some
options with one file only and some with two only (CMD-9, CMD-11,
CMD-15); the other kind is a usage error too:
`report with one file does not take --alias`.

**CMD-6.** Exit status: 0 on success, 1 when a recording cannot be read
or a selection cannot be made, 2 on a usage error. On failure nothing is
written to standard output. The message goes to standard error as one
line, `ev-profiler: MESSAGE`. When it concerns a file the message starts
with the path as given and `: `. A usage error adds the line
`Try: ev-profiler help`. A message can quote the recording (the name of
a track, of an event), so the whole line is made safe as TEXT-2.

**CMD-7.** Options that read:

| Option | Meaning |
| --- | --- |
| `--format NAME` | read the files as this format (DETECT-33). `ev-profiler formats` lists the names. |
| `--run N` | the run of an Instruments `.trace` bundle to read (CMD-13) |

**CMD-13.** A FILE that is a directory is an Instruments `.trace`
bundle, read through `xctrace export` on macOS
(`import-instruments.md`, BUNDLE rules). A bundle of one run needs no
option. A bundle of several runs needs `--run N`, counted from 1, and
the error that asks for it lists the runs. `diff` and `report` with two
files take `--before-run N` for the first file where it differs. Of two
files, `--run` is for those that are bundles, so a bundle can be
compared with a file of another format.
`--run` with no bundle among the files, and `--before-run` with a first
file that is not one, is an error:
`run N was asked for, but only a .trace bundle has runs`.
When the signposts of a bundle cannot be exported for another reason
than the run having none (BUNDLE-18), the command goes on with the time
profile and writes one line to standard error first:
`ev-profiler: warning: PATH: the signposts of the run were not read: xctrace export <what went wrong>`.

**CMD-14.** Options that narrow the selection to the occurrences of a
span (model, OCCUR rules; PICK-10 to PICK-12). Every command that
reads takes them.

| Option | Meaning |
| --- | --- |
| `--during NAME` | only while a span whose name is exactly NAME was open |
| `--longer TIME` | of its occurrences, those at least this long. TIME is written as a bound of `--range` (PICK-6) |
| `--nth LIST` | the ones with these numbers, joined by commas. Numbers are the ones `spans` prints |
| `--labelled TEXT` | the ones whose label is exactly TEXT |
| `--slowest N` | of what the three above leave, the N longest. N is at least 1 |

An occurrence is chosen when it satisfies all of `--longer`, `--nth`
and `--labelled` that were given. `--slowest` is applied after them,
wherever it stands on the command line (OCCUR-5).
`--longer`, `--slowest`, `--nth` and `--labelled` without `--during`
are a usage error. So are `--track`, `--range`, `--focus` and
`--ignore` for `spans` without `--during`, which lists the names of
the whole recording:
`spans lists the names of every span: --track needs --during NAME`. In `diff` and in `report` with two files the options
apply to both files.

**CMD-15.** Options that take the spans of `--during` from another
recording of the same run (PICK-13). Every command that reads one
recording takes them; `diff` does not, and `report` with two files does
not (CMD-5).

| Option | Meaning |
| --- | --- |
| `--spans FILE` | the recording that has the spans. Its format is detected. |
| `--anchor THERE=HERE` | one instant that both recorded: THERE on the clock of the spans, HERE on the clock of FILE. Each is a time as its file writes it, with a unit as in PICK-6 |

Each needs the other and `--during`. Two clocks are never taken for
one without being told: files that share a clock say so with
`--anchor 0=0`.

**CMD-8.** Options that select (PICK rules):

| Option | Meaning |
| --- | --- |
| `--track LIST` | track numbers joined by commas, or `all` |
| `--range START..END` | a part of the recording clock |
| `--focus TEXT` | keep only stacks with a function whose name contains TEXT |
| `--ignore TEXT` | drop stacks with a function whose name contains TEXT |

**CMD-9.** Options that shape the output:

| Option | Commands | Meaning | Default |
| --- | --- | --- | --- |
| `--json` | all but `folded`, `report`, `help` | print the machine form | text |
| `--limit N` | `summary`, `top`, `tree`, `callers`, `stacks`, `spans`, `diff`, `report` | at most N rows; `0` is no limit | 20; `tree` and `callers` 60; `spans` 40; `stacks` and `report` 10 |
| `--sort KEY` | `top` | `own`, `total` or `name` | `own` |
| `--sort KEY` | `diff`, `report` with two files | `share` or `weight` | `share` |
| `--cost KEY` | `diff`, `report` with two files | `own` or `total`: the cost of a function that is compared (DIFF-10) | `own` |
| `--by KEY` | `top` | add functions up by `function`, `module` or `file` | `function` |
| `--min PERCENT` | `tree`, `callers` | leave out rows below this share of the selection | `1` |
| `--depth N` | `tree`, `callers`, `stacks` | at most N levels | 64; `callers` 8; `stacks` 12 |

`--min` takes a decimal number from 0 to 100 with at most 4 fractional
digits. It is converted without floating point.

**CMD-10.** `callers` takes `--function TEXT`: only functions whose name
contains TEXT start a chain. Without it the hottest functions do.

**CMD-11.** `diff`, and `report` with two files, take `--before-track LIST` and `--before-range
START..END` for the first file where it differs from the second, and
`--alias OLD=NEW`, which may be repeated (DIFF-4).

**CMD-12.** `--focus`, `--ignore` and `--function` match a function's
name as plain text, case-sensitive, anywhere in the name. They are not
patterns. Empty text is a usage error.

## Choosing tracks and range

**PICK-1.** Track numbers start at 1 and follow the order of the
recording. A number outside `1..=N` fails with
`track K is not in 1..=N`.

**PICK-2.** Without `--track` the track is the one the format prefers
(model, `preferred`), when it does so. Otherwise it is the track with
the most samples; ties go to the most marks, then the lowest number.

**PICK-3.** `--track all` selects every track that is compatible with
the track of PICK-2: same kind, unit and event (model, SEL-1).

**PICK-4.** A list of several tracks selects them together. They must
be compatible; otherwise the command fails with the model's message
(SEL-1). A number given twice counts once.

**PICK-5.** When the selection is PICK-2's own choice and other tracks
are compatible with it, text output says how many and names
`--track all`. JSON always carries the numbers of the tracks that are
compatible with the selection and not part of it.

**PICK-6.** `--range START..END` is on the recording clock, where 0 is
the first tick of the recording. Each bound is a decimal number with a
unit: `ns`, `us`, `ms` or `s`. Without a unit it is milliseconds. A
bound may be left out: `..2s` starts at 0, `5ms..` runs to the end. The
number is converted without floating point and may have as many
fractional digits as its unit has below it (`1.5ms`, `0.000001ms`); a
finer fraction is a usage error.

**PICK-7.** The end is clipped to the end of the recording. A range that
is then empty, or whose start is not below its end, fails with
`the range is outside the recording (0..LENGTH ns)`.

**PICK-8.** A range on a track without a clock fails with
`a range needs a clock. Track N holds weights without timestamps`.
The model would take a weight range there (SEL-4); the command line
speaks time only.

**PICK-9.** With `--range` and no `--track`, PICK-2 looks at tracks with
a clock only. When there is none the command fails with
`a range needs a clock. No track of this recording has timestamps`.
`--during` needs a clock in the same way, and without `--range` the
message says `a span needs a clock`, here and in PICK-8.

**PICK-10.** `--during NAME` narrows the selection to the occurrences
of the span NAME (SEL-10). The spans are looked for on every track
that has spans (model, SPAN-1). When no track has one, the command
fails with `no span is named "NAME". The spans command lists the names`.
`--range` applies as well: an occurrence is cut to the range, and one
that lies outside it is counted as outside. Occurrences are counted
one by one, also where two of them overlap and are one window.

**PICK-11.** Spans and samples go together by thread. Two tracks are of
one thread when both state a `tid` and the two are equal, and their
`pid`s are equal.
- Without `--track`, the track is chosen by PICK-2 among the `points`
  tracks of a thread that has the span, ties included. When there is none, PICK-9
  applies.
- When a selected track is of a thread that has the span, only the
  occurrences on that thread's tracks are used. Otherwise the
  occurrences of every track that has the span are used: the samples of
  a worker can be asked what ran during the frames of the UI thread.
- Occurrences are numbered (OCCUR-3) over the tracks that are used.

**PICK-12.** The choice (CMD-14) is applied by OCCUR-5. When it keeps
nothing the command fails with
`none of the N occurrences of "NAME" is chosen. The spans command lists them`.
A number of `--nth` that no occurrence has is a mistake and not a
choice that keeps less: the command fails with
`no occurrence of "NAME" has the number K: there are N. The spans command lists them`.
When every chosen occurrence lies outside the range the command fails
with `no window lies inside the selection`.

**PICK-13.** With `--spans OTHER`, the spans are looked for in OTHER
only, and PICK-10 to PICK-12 apply with OTHER's tracks in the place of
the recording's own `intervals` tracks. Threads match across the two
files by PICK-11. Track numbers of occurrences are OTHER's. A failure
that is about the spans (no span of the name, no occurrence chosen, a
number that none has) names OTHER, and any other names the recording.

The anchor says where OTHER's clock is on the recording's. Both
recordings count ticks from their first one and know what that tick
was on the clock of their file (`origin_ns`). A tick `t` of OTHER is
the tick `t + (origin of OTHER - THERE) + (HERE - origin of the
recording)` of the recording. An occurrence that begins before the
recording's first tick is cut there. One that ends before it is counted
as outside (COVER-4), like one that lies beyond the range.

The anchor is the user's to state, and a wrong one gives a wrong
answer that looks right. Coverage is the check: samples that weigh much
less than the windows' time, or windows that hold none, say that the
spans are not where the anchor puts them.

## The human form

**TEXT-1.** Text is UTF-8 and ends with a line feed. No line has
trailing whitespace. No color and no cursor control is used.

**TEXT-2.** In names taken from the recording, each control character
(Unicode category Cc) and each of U+200E, U+200F, U+202A to U+202E and
U+2066 to U+2069 is printed as U+FFFD, so a name cannot break a line or
reorder what a terminal shows. JSON carries the raw name.

**TEXT-3.** Counts (samples, marks, tracks, functions, and weights of
unit `samples` or `count`) print as decimal integers with no separator.
A noun after a count is singular for 1.

**TEXT-4.** A weight of unit `time`, and any time on the clock, is
nanoseconds printed with the largest unit that leaves a whole part:

| Nanoseconds | Printed |
| --- | --- |
| below 1,000 | `N ns` |
| below 1,000,000 | `N.NN us` |
| below 1,000,000,000 | `N.NN ms` |
| above | `N.NN s` |

A weight of unit `bytes` prints as `N B`, `N.NN KiB`, `N.NN MiB` or
`N.NN GiB`, in steps of 1,024. Two decimals, rounded half up in integer
arithmetic.

**TEXT-5.** A share is `part * 100 / whole` with two decimals, computed
in integers and rounded half up. A part that is not zero never prints as
`0.00%`: it prints `<0.01%`. A part below the whole never prints as
`100.00%`: it prints `99.99%`. When the whole is 0 the share prints as
`-`.

**TEXT-6.** Every text output starts with the recording block:

```
stdin: perf-script, 3.00 ms recorded, 3 tracks, 5 functions

     #  kind    unit     samples  weight  name
  >  1  points  samples        3       3  main 10/10  cycles:u
     2  points  samples        1       1  pool 10/11  cycles:u
     3  points  samples        1       1  pool 10/11  instructions:u
```

The first line is the path as given (`-` prints as `stdin`), the format
name, the length of the recording clock (left out when no track has a
clock), the number of tracks and the number of distinct functions. The
table lists every track. `>` marks the selected ones. `samples` is the
number of records of the track and `weight` their sum, for the whole
track, whatever the range. Every line of a table starts with two
spaces, and two spaces separate its columns. When more than 12 tracks exist and the
command is not `summary`, only the selected tracks are listed, followed
by `(N more tracks; ev-profiler summary lists them)`.

**TEXT-7.** The selection line follows after a blank line:

```
Selection: track 2, all of it: 108 stacks, 1.75 s
Selection: tracks 1,2 from 1.00 ms to 3.00 ms: 3 samples, 1 mark, weight 3
```

The records are called samples on a `points` track, intervals on an
`intervals` track and stacks on an `aggregate` one. A weight of unit
`samples` or `count` is introduced by the word `weight`. Marks are
named when there are any. With a filter, a second line says
what it kept:

```
Filter: focus "sync.": 2 of 4 stacks, 40.53% of the weight
```

**TEXT-8.** When PICK-5 applies, the next line is
`2 more tracks measure the same: --track all`, or
`1 more track measures the same: --track all`.

**TEXT-9.** A points track of unit `time` adds the line
`Time is the statistical weight of samples, not a measured duration.`

**TEXT-10.** `summary` and `top` then print the function table after a
blank line:

```
Functions by own cost (20 of 23)
        own    own%      total  total%  function
  490.00 ms  28.00%  490.00 ms  28.00%  slices.partitionOrdered[go.shape.int]  workload zsortordered.go:137
  410.00 ms  23.43%  410.00 ms  23.43%  crypto/internal/fips140/sha256.blockSHA2  workload sha256block_arm64.s:15
```

Number columns are right-aligned and as wide as their widest cell. The
function is the name and, after two spaces, where it lives. Show the
module and source separated by a space (`workload main.go:16`). Omit
either part when absent. The source is the last nonempty path component
(split on `/` or `\`), followed by `:LINE` when the start line is known.
A line without a file is omitted. In the function tables of `summary`,
`top` and Markdown reports, extend matching basenames with just enough
parent directories to distinguish visible rows with the same function
name, module and start line. For example, `a/src/mod.rs` and `b/src/mod.rs`
need two parents. Rows beyond the limit have no effect. Equivalent paths
can remain identical. Trees, callers and stacks keep the basename.
JSON retains the full path. DIFF-3 still matches functions by name and module.

The heading names the order and says how many rows of how many are
shown. `summary` always orders by own cost and lists functions with own
cost only; `top` lists every function with a cost, in the order asked
for. An empty selection prints `The selection holds no samples.` in
place of the table, here and in `tree` and `callers`. The examples in
this spec are taken from the files in `crates/cli/tests/golden`,
which pin the exact text.

**TEXT-11.** `summary` ends with the notes of the recording, each as a
line `Note: TEXT`, after a blank line. Other commands do not print
notes.

**TEXT-12.** `tree` prints the call tree in depth-first order, heaviest
child first (COST-4):

```
Call tree (12 of 91 paths, down to 5% of the selection)
      total   total%        own  function
     1.75 s  100.00%          -  (all)
     1.71 s   97.71%          -    runtime.main  workload proc.go:153
     1.71 s   97.71%          -      main.main  workload main.go:80
     1.01 s   57.71%   30.00 ms        main.hash  workload main.go:26
  600.00 ms   34.29%   10.00 ms        main.order  workload main.go:35
  590.00 ms   33.71%          -          sort.Ints  workload sort.go:170
                                           (1 more, 590.00 ms)
```

Each level indents the function by two spaces. An own cost of 0 prints
as `-`. A path is listed when its total is at least `--min` of the
selection and its depth is at most `--depth`, up to `--limit` rows.
Under a path whose children were left out for any of the three reasons,
a line at child depth says `(N more, WEIGHT)`, with the number of
children left out and their summed total. The line is printed only when
that sum is at least `--min` of the selection: what `--min` itself cut
below one small child is in the heading's count and in JSON, not in a
line of its own.

**TEXT-13.** `callers` prints, for each starting function, the function
and under it the chains of callers, nearest caller first:

```
Callers (bottom-up, down to 1% of the selection)
        own    own%  function
  410.00 ms  23.43%  crypto/internal/fips140/sha256.blockSHA2  workload sha256block_arm64.s:15
  410.00 ms  23.43%    crypto/internal/fips140/sha256.block  workload sha256block_arm64.go:23
  410.00 ms  23.43%      crypto/internal/fips140/sha256.(*Digest).Write  workload sha256.go:172
                           (1 more, 410.00 ms)
```

A row's cost is the own cost of the starting function that was observed
under that chain (CALL-2). Rows are cut by `--min`, `--depth` and
`--limit` as in TEXT-12, with the same `(N more, WEIGHT)` line.

**TEXT-14.** `folded` prints one line per call path with an own cost,
`FRAME;FRAME;... WEIGHT`, root first, in path order. The weight is the
exact integer. In a frame, `;` prints as `:` and whitespace runs as one
space, so the output reads back as folded stacks (FOLDED-2, FOLDED-4).
Nothing else is printed: no recording block, no selection line.

**TEXT-15.** `stacks` prints the call paths with the largest own cost,
heaviest first; ties go to the path seen first. Each is its leaf with
the cost, then its callers from the nearest outward, indented by two
spaces, up to `--depth` frames. When frames are left out, a last line
says `(N more frames)`.

```
Heaviest stacks (3 of 38, leaf first)
        own    own%  function
  410.00 ms  23.43%  crypto/internal/fips140/sha256.blockSHA2  workload sha256block_arm64.s:15
                       crypto/internal/fips140/sha256.block  workload sha256block_arm64.go:23
                       crypto/internal/fips140/sha256.(*Digest).Write  workload sha256.go:172
                       (6 more frames)
  120.00 ms   6.86%  crypto/internal/fips140/sha256.(*Digest).Write  workload sha256.go:172
                       crypto/sha256.Sum256  workload sha256.go:53
```

**TEXT-16.** `top --by module` and `top --by file` print one row per
module or per source file in place of one per function. The cost of a
row is the cost of its functions together, and its total counts a stack
once however many of those functions are on the stack (COST-10). The
`functions` column says how many of its functions have a cost.
Functions whose module or file is not known share the row `(unknown)`.
`--sort` and `--limit` apply as in TEXT-10, with the name of the row in
place of the function's name.

```
Files by total cost (5 of 23)
        own    own%      total  total%  functions  file
       0 ns   0.00%     1.73 s  98.86%          5  runtime/proc.go
  140.00 ms   8.00%     1.71 s  97.71%          4  example.com/workload/main.go
```

**TEXT-17.** `spans` without `--during` prints the header of TEXT-6
with every track, and one row per span name: how many occurrences it
has (OCCUR-1, OCCUR-2), their time together, the shortest, the longest,
and the tracks it is on. Rows are in order of time, the largest first,
then of name. `--limit` applies (40). No selection is made and none is
printed. A recording without a span prints
`The recording holds no spans: nothing in it says when a named thing began and ended.`
A track of intervals that were recorded as samples has none (OCCUR-2);
`--focus` chooses by the functions on a call path.

```
Spans by time (3 of 3)
  occurrences       time  shortest   longest  tracks  name
          120  390.34 ms   2.50 ms  10.01 ms       2  frame
          120  270.13 ms   1.50 ms   9.00 ms       2  paint
          120  120.13 ms   1.00 ms   1.01 ms       2  build
```

**TEXT-18.** `spans --during NAME` prints the header and the selection,
then one row per chosen occurrence in order of start: its number, its
track, where it starts on the recording clock, its length, the samples
and the weight that the selected tracks hold of it (COVER-1, before the
filter), and its label. `--limit` applies (40). This is where a short
occurrence shows that it caught one sample or none.

```
Occurrences in order of start (4 of 4)
    #  track      start    length  samples    weight  label
   30      2  373.40 ms  10.01 ms       10  10.00 ms  serial=30
   60      2  758.06 ms  10.01 ms       10  10.00 ms  serial=60
```

**TEXT-19.** A narrowed selection says so. The selection line names the
number of windows and their length together in place of `all of it`,
and after the range when there is one. Two lines follow it:

```
Selection: track 1, 12 windows (108.01 ms): 108 samples, 108.00 ms
During: 12 of 120 occurrences of "paint" on track 2: at least 4.00 ms
Coverage: 12 of 12 windows hold samples; the samples weigh 99.99% of the windows' time
```

- `During` gives the chosen and the found occurrences, the span, the
  tracks they are on, and the choice in the order number, length,
  label, rank: `number 3, 7`, `at least T`, `labelled "TEXT"`,
  `the N longest`.
- With `--spans`, `During` names the file after the tracks
  (`on track 1 of "draw.json"`), and a line `Anchor` follows it:
  `Anchor: THERE ns on the clock of "draw.json" is HERE ns on the clock of this recording`,
  both in whole nanoseconds.
- `Coverage` gives the sampled windows (COVER-3). It adds
  `, N hold none` for empty windows,
  `, N lie before the first or after the last of the samples` for
  unrecorded ones, and `, N more lie outside the range` for the
  occurrences that do not reach into the selection (PICK-10), each
  only when N is not 0. For `points` tracks of
  unit `time` it ends with the share of COVER-4. The noun is `samples`
  for a `points` track and `intervals` otherwise.

## The machine form

**JSON-OUT-1.** `--json` prints one JSON object and a line feed. Keys
keep the order given here. Every number is an integer. There are no
floating point values: shares are for the reader to compute.

**JSON-OUT-2.** Common members:

| Member | Value |
| --- | --- |
| `schema` | `1`. It grows by one whenever a member is removed, renamed or changes meaning. New members may appear without a change. |
| `command` | the command name |
| `recording` | JSON-OUT-3. In `diff`: `before` and `after`, each with `recording` and `selection`. |
| `selection` | JSON-OUT-4 |

**JSON-OUT-3.** `recording`:

| Member | Value |
| --- | --- |
| `path` | as given; `-` for standard input |
| `format` | the format name |
| `origin_ns` | the input clock tick at time 0, as a decimal string (it can exceed 64 bits) |
| `duration_ns` | length of the recording clock; 0 without a clock |
| `functions` | number of distinct symbols |
| `tracks` | array, in order: `number`, `name`, `kind` (`points`, `intervals`, `aggregate`), `unit` (`time`, `samples`, `bytes`, `count`), `event` or null, `process` or null, `pid` or null, `tid` or null, `samples`, `marks`, `weight`, `extent_ns` (`[first, end]` of its samples and marks, or null without a clock), `cpu` (`{"attributed_ns", "raw_ns", "missing"}` or null) |
| `preferred` | number of the track the format prefers, or null |
| `notes` | array of strings |

**JSON-OUT-4.** `selection`:

| Member | Value |
| --- | --- |
| `tracks` | numbers of the selected tracks |
| `compatible` | numbers of the tracks that are not selected and measure the same: same kind, unit and event |
| `kind`, `unit`, `event` | of the selected tracks |
| `range` | `[start, end]`: nanoseconds on the clock, or weight on a track without one |
| `explicit` | whether `--range` was given |
| `samples`, `marks`, `weight` | what the selection holds, after the filter |
| `filter` | null, or `{"focus", "ignore", "samples", "weight"}` with the texts (or null) and what the selection held before the filter |
| `during` | null, or JSON-OUT-13 |
| `windows` | null, or JSON-OUT-13 |

**JSON-OUT-13.** A narrowed selection has both members.

`during`: `name`; `file` and `anchor_ns`, null without `--spans`, else
the path as given and `[there, here]` in nanoseconds; `tracks`, the
numbers of the tracks whose occurrences were used, in `file` when there
is one; `occurrences`, how many they hold; `chosen`, how many the
choice kept; and the choice as given, each null when it was not:
`numbers`, `longer_ns`, `label`, `slowest`.

`windows` (COVER-3, COVER-4): `count`; `time_ns`, their length
together; `sampled`, `empty`, `unrecorded`; `outside`, the chosen
occurrences that do not reach into the selection (PICK-10); `samples` and `weight`, what the tracks hold of the
windows before the filter; and `ranges_ns`, every window as
`[start, end]` in order. `range` stays the bounds that the windows lie
in.

`spans` without `--during` prints `schema`, `command`, `recording` and
`spans`: `{"names", "total"}`, each name with `name`, `tracks`,
`occurrences`, `time_ns`, `shortest_ns`, `longest_ns`. There is no
`selection`. `spans --during` adds `occurrences` to the common members:
`{"rows", "total"}`, each row with `number`, `track`, `range_ns`,
`label` (or null), `samples`, `weight`.

**JSON-OUT-5.** A function is an object `name`, `module`, `file`,
`line` (strings may be empty, line 0 is unknown), followed by its
costs.

**JSON-OUT-6.** `summary` and `top` add `functions`:
`{"sort", "count", "rows"}`. `count` is the number of functions that
qualify, `rows` the ones shown, each a function with `own` and `total`.
`summary` adds nothing else: its `recording.notes` are the notes.

**JSON-OUT-7.** `tree` adds `tree`: `{"min_weight", "depth", "count",
"omitted", "rows"}`. `count` is the number of paths with a cost. A row is a
function with `depth` (0 is a root frame), `own`, `total`, and
`omitted`: `{"count", "weight"}` for its children that are not listed.
Rows are in depth-first order, so a row's parent is the nearest row
above with a smaller depth. The selection total is not a row. `tree`
itself has `omitted` too, for root frames that are not listed.

**JSON-OUT-8.** `callers` adds `callers`: `{"min_weight", "depth",
"omitted", "rows"}`. A row is a function with `depth` (0 is a starting function,
1 its caller), `weight`, and `omitted` as in JSON-OUT-7. `callers`
itself has `omitted` for starting functions that are not listed.

**JSON-OUT-9.** `diff` adds `diff` (DIFF-9).

**JSON-OUT-12.** `top --by module` and `top --by file` add `groups` in
place of `functions`: `{"by", "sort", "count", "rows"}`. `by` is
`module` or `file`. A row is `name` (empty when not known),
`functions`, `own` and `total`.

**JSON-OUT-11.** `stacks` adds `stacks`: `{"count", "rows"}`. `count`
is the number of call paths with an own cost. A row is `own`, `frames`
(functions from the leaf outward, at most `--depth`) and `omitted`, the
number of frames further out.

**JSON-OUT-10.** `formats --json` prints `{"schema", "command",
"formats": [NAME...]}`.

## The report

A report is a Markdown document for a pull request or an issue: what a
person would otherwise assemble from `summary`, `stacks` and `diff`.
It replaces the report directory of `output-report.md`; screenshots
come back with the viewer.

**MD-1.** `report` writes the document to standard output. The same
input gives the same bytes. Under the lead sentences stands the line
`Names of functions, modules and tracks below come from the recording.
Read them before you share this.` (answers report weakness 21).

**MD-2.** Every piece of text from a recording (path, track name,
function, module, note, filter text) is written as one inline code
span, by these rules per character, so that it can never start a
heading, a link or a table cell, break a line or reorder one:

| Input | Output |
| --- | --- |
| the empty string | `(empty)`, without backticks |
| backtick | `\x60` |
| vertical bar | `\|` |
| backslash | `\\` |
| line feed, carriage return, tab | `\n`, `\r`, `\t` |
| another control character, U+061C, U+200E, U+200F, U+2028, U+2029, U+202A to U+202E, U+2066 to U+2069 | `\u{hex}`, lowercase, not padded |
| anything else | unchanged |

**MD-3.** The title is `# Profile of PATH`. Two sentences follow: the
function with the largest own cost, with its share (TEXT-5) and its
cost in the selection's weight (TEXT-4); and, when there are at least
two, the share of the top five together. An empty selection has the
one sentence `The selection holds no samples.`

**MD-4.** `## Selection` is a list: the recording (path, format,
tracks, functions, length of the clock when there is one), and under
it each selected track with its kind and unit, the range with samples
and weight as in TEXT-7, and the filter as in TEXT-7.

**MD-5.** `## Functions` is a table of the functions with the largest
own cost, `--limit` rows: rank, function, `In`, own cost, own share,
total cost, total share. The column `In` is where the function lives, as
in TEXT-10. A line under it says how many of how many are
shown and that total shares overlap.

**MD-6.** `## Heaviest stacks` lists the five call paths with the
largest own cost (TEXT-15), each as its cost, its share and at most six
frames from the leaf outward, joined by ` <- `, with
`(N more frames)` when frames are left out. `## Notes` lists the notes
of the recording. Both sections are left out when they would be empty.

**MD-7.** With two files the title is
`# Profile of AFTER against BEFORE`. The lead sentence names the
largest change of DIFF-6 with its change in weight and in share.
`## Selection` lists both sides, labelled `before:` and `after:`.
`## Change in own cost, by MEASURE` (or `total cost`, DIFF-10) holds the warning of DIFF-8 when it
applies, the table of DIFF-8 with a rank and a last column that says
`new` or `gone`, and a line `N of M changed; K unchanged.` Then come
`## After: functions` and `## Before: functions` as in MD-5, and the
notes of both recordings.

**MD-8.** A narrowed selection replaces `all of it` by the windows, as
TEXT-19 does, and adds the `During` and `Coverage` lines as list items
`during: ...` and `coverage: ...`. Names in them are inert code spans
(MD-2).

## Comparing two recordings

**DIFF-1.** Each side is selected on its own by the PICK rules.
`--track` and `--range` apply to both sides; `--before-track` and
`--before-range` replace them for the first file. `--focus` and
`--ignore` apply to both.

**DIFF-2.** The two selections must have the same unit. When both carry
an event, the events must be equal. Otherwise the command fails and
names both units or events. Kinds may differ: a sampled profile can be
compared with an aggregate one of the same unit.

**DIFF-3.** Functions are matched by name and module. Source file and
line are not part of the match, so a function that moved in its file
still matches itself (answers `compare.md` weakness 3). All symbols of
one side with the same name and module are one function there; its
total counts a stack once, however many of its symbols the stack holds.

**DIFF-4.** `--alias OLD=NEW` reads a module named OLD in the first
file as NEW, for matching only. The text is split at the first `=`;
both parts must not be empty. Several aliases may be given. Two aliases
with the same OLD are a usage error. An OLD that no function of the
first selection has fails with `no function is in module OLD`.

**DIFF-5.** For a function let `b` and `a` be its cost before and
after (its own cost, unless DIFF-10 says its total), and `B` and `A` the weights of the two selections. Its change in
weight is `a - b`. Its change in share is `a/A - b/B`, in percentage
points. Direction and order of share changes are decided in integers:
with `left = b * A` and `right = a * B`, computed in 128 bits, the
function is unchanged when they are equal, grew when `right > left`,
and the size of the change is their difference (COMPARE-24).

**DIFF-6.** Rows are the functions whose own cost or total cost is not
zero on either side. With `--sort share` (the default) they are ordered
by the size of the share change of the compared cost, largest first; with
`--sort weight` by the size of `a - b`. Ties are ordered by name, then
module, as plain strings. Functions that did not change in the chosen
measure are not rows; they are counted.

**DIFF-7.** When `B` or `A` is 0, shares are undefined. `--sort share`
then fails with `one selection holds no samples`; `--sort weight`
still works and share cells print `-`.

**DIFF-8.** Text. Each side prints a line `Before` or `After`, its
recording block and its selection lines. Then:

```
Change in own cost, by weight (3 of 3 changed; 4 unchanged)
    before     after     change      share  function
  38.32 ms         -  -38.32 ms  -100.00pp  sync.(*Mutex).Unlock  workload  (gone)
         -  38.25 ms  +38.25 ms   +63.71pp  sync.(*Mutex).Lock  workload  (new)
         -  21.79 ms  +21.79 ms   +36.29pp  sync.(*WaitGroup).Wait  workload  (new)
```

A cost of 0 prints as `-`. A function with no cost at all on one side
is marked `(new)` or `(gone)`. A share change prints with two decimals
and a sign; one that is not zero and rounds to zero prints as
`+<0.01pp` or `-<0.01pp`. When the two selection weights differ by more
than a tenth of the larger, a line before the table says
`The selections differ in weight (BEFORE, AFTER): share shows the mix, change shows the cost.`

**DIFF-9.** JSON. `diff` is `{"sort", "cost", "aliases": [[OLD, NEW]...],
"changed", "unchanged", "rows"}`. `cost` is `own` or `total`
(DIFF-10). `changed` and `unchanged` count functions in that cost. A row is `name`, `module`, `before`: `{"own", "total"}`,
`after`: `{"own", "total"}`, and `status`: `changed`, `new` or `gone`.
The selection weights are in `before.selection.weight` and
`after.selection.weight`, so every share can be computed exactly.

**DIFF-10.** `--cost total` compares the total cost of each function,
what it cost with everything it called, in place of its own cost.
`b` and `a` of DIFF-5 are then totals; the order, the counts of changed
and unchanged functions and the columns `before`, `after`, `change` and
`share` follow. The default is `--cost own`.

A compiler that inlines a function moves its own cost into the caller,
so a function can have no own cost on either side and still be where
the time went or was saved. By own cost it is not a row; by total cost
it is.

Totals overlap: a change shows in the function and in every function
above it on the stack, and the rows do not add up to the change of the
selection. Text and Markdown say so in a line before the table:
`Total cost includes callees: one change shows in every function above it; rows do not add up.`
The heading is `Change in total cost, by MEASURE`, and in Markdown the
lead sentence names the largest change in total cost. `(new)` and
`(gone)` mean the same in both modes.

## What this answers

| Old weakness | Answer |
| --- | --- |
| summary 1, 2, 3: output cannot be parsed | JSON is the form for programs; text has no trailing space |
| summary 4, 5: `1 tracks`, two spellings | TEXT-3 |
| summary 6: bidirectional controls pass | TEXT-2 |
| summary 9: track totals ignore the range | TEXT-6 says so in the column's meaning; the selection line carries the range |
| summary 11, 12: two percent formulas, float precision | TEXT-5, one integer formula everywhere |
| summary 13: 12-digit nanoseconds | TEXT-4; exact integers in JSON |
| summary 14, 23: silent 20-row limit | TEXT-10 heading, `count` in JSON |
| summary 17: empty selection says nothing | TEXT-10 |
| summary 19: no file name | TEXT-6, JSON-OUT-3 |
| summary 20: thread CPU and event invisible | JSON-OUT-3 |
| summary 22: no tree, no callers | `tree`, `callers` |
| compare 1: shares only | DIFF-5, DIFF-8: weight and share side by side, and a warning |
| compare 2: own cost only | `--cost total` (DIFF-10); both costs of every row are in JSON (DIFF-9) |
| compare 3: source line in the match | DIFF-3 |
| compare 4: ambiguous keys hidden | DIFF-3: same name and module is one function, nothing is left out |
| compare 12: silent 5-row limit, no counts | DIFF-8 heading, DIFF-9 |
| compare 18: no comparison in text | `diff` |
| compare 19: one alias | DIFF-4 |

Open: the presentation section
(`presentation.md`, with the frame recording milestone), heaviest path
per function in `summary`, and a share normalized by a unit of work in
`diff`.
